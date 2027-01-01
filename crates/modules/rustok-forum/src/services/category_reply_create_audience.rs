use tracing::instrument;

use chrono::Utc;
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter,
    TransactionTrait,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use rustok_api::{Action, Resource, StorageScope, bound_table::begin_storage_write};
use rustok_core::SecurityContext;

use crate::audience::ForumAudienceConstraints;
use crate::entities::forum_category_reply_create_audience_policy;
use crate::error::ForumResult;
use crate::services::audience_policy::{AudiencePolicy, CategoryReplyCreateScope};
use crate::services::category_audience::{
    category_audience_policy_from_ancestors, load_category_ancestor_ids_with_port,
    lock_category_tree_in_tx,
};
use crate::services::rbac::enforce_scope;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ForumCategoryReplyCreateAudiencePolicyLayer {
    pub category_id: Uuid,
    pub constraints: ForumAudienceConstraints,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ForumCategoryReplyCreateAudiencePolicy {
    pub category_id: Uuid,
    pub configured_constraints: Option<ForumAudienceConstraints>,
    /// Ordered root-to-target non-empty layers. Every layer remains required.
    pub effective_layers: Vec<ForumCategoryReplyCreateAudiencePolicyLayer>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SetForumCategoryReplyCreateAudiencePolicyInput {
    /// An empty constraint set clears the local layer and restores inheritance.
    pub constraints: ForumAudienceConstraints,
}

/// Forum-owned persistence for category reply-creation audience layers.
///
/// This policy is separate from content visibility and topic-creation eligibility.
/// Every category contributes at most one normalized local reply-create layer, and
/// root-to-leaf inheritance is a conjunction. This slice publishes managed owner
/// persistence only; command-time enforcement remains a separate composition step.
pub struct ForumCategoryReplyCreateAudiencePolicyService {
    db: DatabaseConnection,
    taxonomy_port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
}

impl ForumCategoryReplyCreateAudiencePolicyService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            taxonomy_port: std::sync::Arc::new(crate::NoopForumTaxonomyPort),
        }
    }

    pub fn with_taxonomy_port(
        mut self,
        port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
    ) -> Self {
        self.taxonomy_port = port;
        self
    }

    pub async fn get(
        &self,
        storage: StorageScope,
        category_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<ForumCategoryReplyCreateAudiencePolicy> {
        enforce_scope(&security, Resource::ForumCategories, Action::Manage)?;
        let txn = self.db.begin().await?;
        lock_category_tree_in_tx(&txn, storage.for_adapter()).await?;
        let result = load_category_reply_create_audience_policy(
            self.taxonomy_port.as_ref(),
            &txn,
            storage,
            category_id,
        )
        .await?;
        txn.commit().await?;
        Ok(result)
    }

    #[instrument(skip_all)]
    pub async fn set(
        &self,
        storage: StorageScope,
        category_id: Uuid,
        security: SecurityContext,
        input: SetForumCategoryReplyCreateAudiencePolicyInput,
    ) -> ForumResult<ForumCategoryReplyCreateAudiencePolicy> {
        enforce_scope(&security, Resource::ForumCategories, Action::Manage)?;
        let constraints = input.constraints.normalize()?;

        let txn = begin_storage_write(&self.db).await?;
        lock_category_tree_in_tx(&txn, storage.for_adapter()).await?;
        load_category_ancestor_ids_with_port(
            self.taxonomy_port.as_ref(),
            &txn,
            (&txn).into(),
            storage,
            category_id,
        )
        .await?;

        forum_category_reply_create_audience_policy::Entity::delete_many()
            .filter(storage.predicate::<forum_category_reply_create_audience_policy::Entity>())
            .filter(forum_category_reply_create_audience_policy::Column::CategoryId.eq(category_id))
            .exec(&txn)
            .await?;

        if !constraints_are_empty(&constraints) {
            storage
                .insert_legacy_on::<forum_category_reply_create_audience_policy::Entity>(
                    &txn,
                    forum_category_reply_create_audience_policy::ActiveModel {
                        category_id: Set(category_id),
                        minimum_trust_level: Set(constraints.minimum_trust_level.map(i16::from)),
                        updated_at: Set(Utc::now().into()),
                        ..Default::default()
                    },
                )
                .await?;
            super::audience_storage::insert_audience_selectors_in_tx::<CategoryReplyCreateScope>(
                &txn,
                storage,
                category_id,
                "category_id",
                &constraints,
            )
            .await?;
        }

        let result = load_category_reply_create_audience_policy(
            self.taxonomy_port.as_ref(),
            &txn,
            storage,
            category_id,
        )
        .await?;
        txn.commit().await?;
        Ok(result)
    }
}

pub(crate) async fn load_category_reply_create_audience_policy<C>(
    port: &dyn crate::ForumTaxonomyPort,
    db: &C,
    storage: StorageScope,
    category_id: Uuid,
) -> ForumResult<ForumCategoryReplyCreateAudiencePolicy>
where
    C: ConnectionTrait + crate::AsForumTaxonomyConnection,
{
    let generic =
        load_category_reply_create_audience_policy_generic(port, db, storage, category_id).await?;
    Ok(ForumCategoryReplyCreateAudiencePolicy {
        category_id: generic.subject_id,
        configured_constraints: generic.configured_constraints,
        effective_layers: generic
            .effective_layers
            .into_iter()
            .map(|l| ForumCategoryReplyCreateAudiencePolicyLayer {
                category_id: l.subject_id,
                constraints: l.constraints,
            })
            .collect(),
    })
}

/// Ideal generic store: single `AudiencePolicy<Scope>` replaces 4× copy-paste `ForumCategoryReplyCreateAudiencePolicy`.
pub(crate) async fn load_category_reply_create_audience_policy_generic<C>(
    port: &dyn crate::ForumTaxonomyPort,
    db: &C,
    storage: StorageScope,
    category_id: Uuid,
) -> ForumResult<AudiencePolicy<CategoryReplyCreateScope>>
where
    C: ConnectionTrait + crate::AsForumTaxonomyConnection,
{
    let ancestor_ids = load_category_ancestor_ids_with_port(
        port,
        db,
        db.as_forum_taxonomy_connection(),
        storage,
        category_id,
    )
    .await?;
    category_audience_policy_from_ancestors::<C, CategoryReplyCreateScope>(
        db,
        storage,
        category_id,
        ancestor_ids,
    )
    .await
}

fn constraints_are_empty(constraints: &ForumAudienceConstraints) -> bool {
    constraints.roles_any.is_empty()
        && constraints.minimum_trust_level.is_none()
        && constraints.channel_members_any.is_empty()
        && constraints.group_members_any.is_empty()
        && constraints.allow_user_ids.is_empty()
        && constraints.deny_user_ids.is_empty()
}
