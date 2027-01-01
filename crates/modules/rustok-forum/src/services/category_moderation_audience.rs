use tracing::instrument;

use chrono::Utc;
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseConnection,
    DatabaseTransaction, EntityTrait, QueryFilter, Statement, TransactionTrait,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use rustok_api::{Action, Resource, StorageScope, bound_table::begin_storage_write};
use rustok_core::SecurityContext;

use crate::audience::ForumAudienceConstraints;
use crate::entities::forum_category_moderation_audience_policy;
use crate::error::{ForumError, ForumResult};

use super::category_audience::{
    category_audience_policy_from_ancestors, load_category_ancestor_ids_with_port,
    lock_category_tree_in_tx,
};
use super::rbac::enforce_scope;
use crate::services::audience_policy::{AudiencePolicy, CategoryModerationScope};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ForumCategoryModerationAudiencePolicyLayer {
    pub category_id: Uuid,
    pub constraints: ForumAudienceConstraints,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ForumCategoryModerationAudiencePolicy {
    pub category_id: Uuid,
    pub configured_constraints: Option<ForumAudienceConstraints>,
    /// Ordered root-to-target non-empty layers. Every layer remains required.
    pub effective_layers: Vec<ForumCategoryModerationAudiencePolicyLayer>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SetForumCategoryModerationAudiencePolicyInput {
    /// An empty constraint set clears the local layer and restores inheritance.
    pub constraints: ForumAudienceConstraints,
}

/// Forum-owned persistence for category moderation audience layers.
///
/// This policy is separate from content visibility and posting eligibility. Every
/// category contributes at most one normalized local moderation layer, and the
/// effective root-to-leaf policy is a conjunction.
pub struct ForumCategoryModerationAudiencePolicyService {
    db: DatabaseConnection,
    taxonomy_port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
}

impl ForumCategoryModerationAudiencePolicyService {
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
    ) -> ForumResult<ForumCategoryModerationAudiencePolicy> {
        enforce_scope(&security, Resource::ForumCategories, Action::Manage)?;
        let txn = self.db.begin().await?;
        lock_category_tree_in_tx(&txn, storage.for_adapter()).await?;
        lock_category_moderation_audience_in_tx(&txn, storage, category_id).await?;
        let result = load_category_moderation_audience_policy(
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
        input: SetForumCategoryModerationAudiencePolicyInput,
    ) -> ForumResult<ForumCategoryModerationAudiencePolicy> {
        enforce_scope(&security, Resource::ForumCategories, Action::Manage)?;
        let constraints = input.constraints.normalize()?;

        let txn = begin_storage_write(&self.db).await?;
        lock_category_tree_in_tx(&txn, storage.for_adapter()).await?;
        lock_category_moderation_audience_in_tx(&txn, storage, category_id).await?;
        load_category_ancestor_ids_with_port(
            self.taxonomy_port.as_ref(),
            &txn,
            (&txn).into(),
            storage,
            category_id,
        )
        .await?;

        forum_category_moderation_audience_policy::Entity::delete_many()
            .filter(storage.predicate::<forum_category_moderation_audience_policy::Entity>())
            .filter(forum_category_moderation_audience_policy::Column::CategoryId.eq(category_id))
            .exec(&txn)
            .await?;

        if !constraints_are_empty(&constraints) {
            storage
                .insert_legacy_on::<forum_category_moderation_audience_policy::Entity>(
                    &txn,
                    forum_category_moderation_audience_policy::ActiveModel {
                        category_id: Set(category_id),
                        minimum_trust_level: Set(constraints.minimum_trust_level.map(i16::from)),
                        updated_at: Set(Utc::now().into()),
                        ..Default::default()
                    },
                )
                .await?;
            super::audience_storage::insert_audience_selectors_in_tx::<CategoryModerationScope>(
                &txn,
                storage,
                category_id,
                "category_id",
                &constraints,
            )
            .await?;
        }

        let result = load_category_moderation_audience_policy(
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

pub(crate) async fn load_category_moderation_audience_policy<C>(
    port: &dyn crate::ForumTaxonomyPort,
    db: &C,
    storage: StorageScope,
    category_id: Uuid,
) -> ForumResult<ForumCategoryModerationAudiencePolicy>
where
    C: ConnectionTrait + crate::AsForumTaxonomyConnection,
{
    let generic =
        load_category_moderation_audience_policy_generic(port, db, storage, category_id).await?;
    Ok(ForumCategoryModerationAudiencePolicy {
        category_id: generic.subject_id,
        configured_constraints: generic.configured_constraints,
        effective_layers: generic
            .effective_layers
            .into_iter()
            .map(|l| ForumCategoryModerationAudiencePolicyLayer {
                category_id: l.subject_id,
                constraints: l.constraints,
            })
            .collect(),
    })
}

/// Ideal generic store: single `AudiencePolicy<Scope>` replaces 4× copy-paste `ForumCategoryModerationAudiencePolicy`.
pub(crate) async fn load_category_moderation_audience_policy_generic<C>(
    port: &dyn crate::ForumTaxonomyPort,
    db: &C,
    storage: StorageScope,
    category_id: Uuid,
) -> ForumResult<AudiencePolicy<CategoryModerationScope>>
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
    category_audience_policy_from_ancestors::<C, CategoryModerationScope>(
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

async fn lock_category_moderation_audience_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    category_id: Uuid,
) -> ForumResult<()> {
    match txn.get_database_backend() {
        DatabaseBackend::Postgres => {
            txn.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT pg_advisory_xact_lock(hashtextextended($1, 5))",
                [format!("{}:{category_id}:moderation", storage.for_adapter()).into()],
            ))
            .await?;
            Ok(())
        }
        DatabaseBackend::Sqlite => Ok(()),
        backend => Err(ForumError::Validation(format!(
            "Forum category moderation audience policy does not support {backend:?}"
        ))),
    }
}
