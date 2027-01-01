use chrono::Utc;
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseConnection,
    DatabaseTransaction, EntityTrait, QueryFilter, Statement, TransactionTrait,
};
use serde::{Deserialize, Serialize};
use tracing::instrument;
use utoipa::ToSchema;
use uuid::Uuid;

use rustok_api::{Action, Resource, StorageScope, bound_table::begin_storage_write};
use rustok_core::SecurityContext;

use super::audience_policy::TopicReplyCreateScope;
use crate::audience::ForumAudienceConstraints;
use crate::entities::{forum_topic, forum_topic_reply_create_audience_policy};
use crate::error::{ForumError, ForumResult};

use super::category_audience::lock_category_tree_in_tx;
use super::category_reply_create_audience::{
    ForumCategoryReplyCreateAudiencePolicyLayer, load_category_reply_create_audience_policy,
};
use super::rbac::enforce_scope;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ForumTopicReplyCreateAudiencePolicy {
    pub topic_id: Uuid,
    pub category_id: Uuid,
    /// Ordered root-to-category layers. Every inherited layer remains required.
    pub inherited_category_layers: Vec<ForumCategoryReplyCreateAudiencePolicyLayer>,
    /// Optional final topic layer. It can only narrow the inherited category policy.
    pub configured_constraints: Option<ForumAudienceConstraints>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SetForumTopicReplyCreateAudiencePolicyInput {
    /// An empty constraint set clears only the local topic layer.
    pub constraints: ForumAudienceConstraints,
}

/// Forum-owned topic-local reply-create narrowing persistence.
///
/// This policy is independent from topic visibility. Effective reply-create
/// authorization evaluates every inherited category layer followed by this
/// optional local topic layer, so a topic cannot broaden its category policy.
pub struct ForumTopicReplyCreateAudiencePolicyService {
    db: DatabaseConnection,
    taxonomy_port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
}

impl ForumTopicReplyCreateAudiencePolicyService {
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
        topic_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<ForumTopicReplyCreateAudiencePolicy> {
        enforce_scope(&security, Resource::ForumTopics, Action::Manage)?;
        let txn = self.db.begin().await?;
        lock_category_tree_in_tx(&txn, storage.for_adapter()).await?;
        lock_topic_reply_create_scopes_in_tx(&txn, storage, &[topic_id]).await?;
        let topic = find_topic(&txn, storage, topic_id).await?;
        let result = load_topic_reply_create_audience_policy_for_topic(
            self.taxonomy_port.as_ref(),
            &txn,
            storage,
            &topic,
        )
        .await?;
        txn.commit().await?;
        Ok(result)
    }

    #[instrument(skip_all)]
    pub async fn set(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
        security: SecurityContext,
        input: SetForumTopicReplyCreateAudiencePolicyInput,
    ) -> ForumResult<ForumTopicReplyCreateAudiencePolicy> {
        enforce_scope(&security, Resource::ForumTopics, Action::Manage)?;
        let constraints = input.constraints.normalize()?;

        let txn = begin_storage_write(&self.db).await?;
        lock_category_tree_in_tx(&txn, storage.for_adapter()).await?;
        lock_topic_reply_create_scopes_in_tx(&txn, storage, &[topic_id]).await?;
        let topic = find_topic(&txn, storage, topic_id).await?;
        load_category_reply_create_audience_policy(
            self.taxonomy_port.as_ref(),
            &txn,
            storage,
            topic.category_id,
        )
        .await?;

        forum_topic_reply_create_audience_policy::Entity::delete_many()
            .filter(storage.predicate::<forum_topic_reply_create_audience_policy::Entity>())
            .filter(forum_topic_reply_create_audience_policy::Column::TopicId.eq(topic_id))
            .exec(&txn)
            .await?;

        if !constraints_are_empty(&constraints) {
            storage
                .insert_legacy_on::<forum_topic_reply_create_audience_policy::Entity>(
                    &txn,
                    forum_topic_reply_create_audience_policy::ActiveModel {
                        topic_id: Set(topic_id),
                        minimum_trust_level: Set(constraints.minimum_trust_level.map(i16::from)),
                        updated_at: Set(Utc::now().into()),
                        ..Default::default()
                    },
                )
                .await?;
            super::audience_storage::insert_audience_selectors_in_tx::<TopicReplyCreateScope>(
                &txn,
                storage,
                topic_id,
                "topic_id",
                &constraints,
            )
            .await?;
        }

        let result = load_topic_reply_create_audience_policy_for_topic(
            self.taxonomy_port.as_ref(),
            &txn,
            storage,
            &topic,
        )
        .await?;
        txn.commit().await?;
        Ok(result)
    }
}

pub(crate) async fn load_topic_reply_create_audience_policy_for_topic<C>(
    port: &dyn crate::ForumTaxonomyPort,
    db: &C,
    storage: StorageScope,
    topic: &forum_topic::Model,
) -> ForumResult<ForumTopicReplyCreateAudiencePolicy>
where
    C: ConnectionTrait + crate::AsForumTaxonomyConnection,
{
    if !storage.matches(topic.tenant_id) {
        return Err(ForumError::TopicNotFound(topic.id));
    }
    let inherited_category_layers =
        load_category_reply_create_audience_policy(port, db, storage, topic.category_id)
            .await?
            .effective_layers;
    let configured_constraints = load_topic_layer(db, storage, topic.id).await?;
    Ok(ForumTopicReplyCreateAudiencePolicy {
        topic_id: topic.id,
        category_id: topic.category_id,
        inherited_category_layers,
        configured_constraints,
    })
}

async fn load_topic_layer<C: ConnectionTrait>(
    db: &C,
    storage: StorageScope,
    topic_id: Uuid,
) -> ForumResult<Option<ForumAudienceConstraints>> {
    let mut layers = super::audience_storage::load_audience_layers_raw(
        db,
        storage,
        &[topic_id],
        "forum_topic_reply_create_audience",
        "topic_id",
    )
    .await?;
    Ok(layers.remove(&topic_id))
}

fn constraints_are_empty(constraints: &ForumAudienceConstraints) -> bool {
    constraints.roles_any.is_empty()
        && constraints.minimum_trust_level.is_none()
        && constraints.channel_members_any.is_empty()
        && constraints.group_members_any.is_empty()
        && constraints.allow_user_ids.is_empty()
        && constraints.deny_user_ids.is_empty()
}

use super::topic_audience::find_topic;

pub(super) async fn lock_topic_reply_create_scopes_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    topic_ids: &[Uuid],
) -> ForumResult<()> {
    match txn.get_database_backend() {
        DatabaseBackend::Postgres => {
            let mut ids = topic_ids.to_vec();
            ids.sort();
            ids.dedup();
            for topic_id in ids {
                txn.execute_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT pg_advisory_xact_lock(hashtextextended($1, 5))",
                    vec![format!("{}:{topic_id}:reply-create", storage.for_adapter()).into()],
                ))
                .await?;
            }
            Ok(())
        }
        DatabaseBackend::Sqlite => Ok(()),
        backend => Err(ForumError::Validation(format!(
            "Forum topic reply-create locking does not support {backend:?}"
        ))),
    }
}
