use chrono::Utc;
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction,
    EntityTrait, QueryFilter, TransactionTrait,
};
use serde::{Deserialize, Serialize};
use tracing::instrument;
use utoipa::ToSchema;
use uuid::Uuid;

use rustok_api::{Action, Resource, StorageScope, bound_table::begin_storage_write};
use rustok_core::SecurityContext;

use crate::audience::ForumAudienceConstraints;
use crate::entities::{forum_topic, forum_topic_audience_policy};
use crate::error::{ForumError, ForumResult};

/// Topic row type owned by this policy module. Audience consumers use this
/// alias instead of reaching into `crate::entities` directly, so storage
/// access stays behind the topic/policy owners.
pub(super) type ForumTopicModel = forum_topic::Model;
use crate::services::category_audience::{
    ForumCategoryAudiencePolicyLayer, lock_category_tree_in_tx,
};
use crate::services::rbac::enforce_scope;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ForumTopicAudiencePolicy {
    pub topic_id: Uuid,
    pub category_id: Uuid,
    /// Ordered root-to-category layers. Every layer remains independently required.
    pub inherited_category_layers: Vec<ForumCategoryAudiencePolicyLayer>,
    /// Optional final topic layer. It can only narrow the inherited category policy.
    pub configured_constraints: Option<ForumAudienceConstraints>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SetForumTopicAudiencePolicyInput {
    /// An empty constraint set clears only the topic layer.
    pub constraints: ForumAudienceConstraints,
}

/// Forum-owned topic narrowing persistence.
///
/// Effective evaluation is the conjunction of every inherited category layer
/// followed by the optional topic layer. A topic rule therefore cannot broaden
/// any category rule, even when its local positive selectors match another actor.
pub struct ForumTopicAudiencePolicyService {
    db: DatabaseConnection,
    taxonomy_port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
}

impl ForumTopicAudiencePolicyService {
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

    /// Policy details may contain explicit user and group identifiers and are
    /// restricted to topic managers rather than ordinary readers.
    pub async fn get(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<ForumTopicAudiencePolicy> {
        enforce_scope(&security, Resource::ForumTopics, Action::Manage)?;
        let txn = self.db.begin().await?;
        lock_category_tree_in_tx(&txn, storage.for_adapter()).await?;
        super::topic_audience_lock::lock_topic_audience_scopes_in_tx(&txn, storage, &[topic_id])
            .await?;
        let topic = find_topic(&txn, storage, topic_id).await?;
        let result = load_policy_for_topic_with_port(
            self.taxonomy_port.as_ref(),
            &txn,
            (&txn).into(),
            storage,
            &topic,
        )
        .await?;
        txn.commit().await?;
        Ok(result)
    }
}

async fn insert_roles(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    subject_id: Uuid,
    constraints: &ForumAudienceConstraints,
) -> ForumResult<()> {
    crate::services::audience_storage::insert_roles_raw(
        txn,
        "forum_topic_audience_roles",
        storage.for_adapter(),
        subject_id,
        "topic_id",
        &constraints
            .roles_any
            .iter()
            .map(|r| r.to_string())
            .collect::<Vec<_>>(),
    )
    .await
}

async fn insert_channels(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    subject_id: Uuid,
    constraints: &ForumAudienceConstraints,
) -> ForumResult<()> {
    crate::services::audience_storage::insert_channels_raw(
        txn,
        "forum_topic_audience_channels",
        storage.for_adapter(),
        subject_id,
        "topic_id",
        &constraints.channel_members_any,
    )
    .await
}

async fn insert_groups(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    subject_id: Uuid,
    constraints: &ForumAudienceConstraints,
) -> ForumResult<()> {
    crate::services::audience_storage::insert_groups_raw(
        txn,
        "forum_topic_audience_groups",
        storage.for_adapter(),
        subject_id,
        "topic_id",
        &constraints.group_members_any,
    )
    .await
}

async fn insert_users(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    subject_id: Uuid,
    constraints: &ForumAudienceConstraints,
) -> ForumResult<()> {
    crate::services::audience_storage::insert_users_raw(
        txn,
        "forum_topic_audience_users",
        storage.for_adapter(),
        subject_id,
        "topic_id",
        &constraints.allow_user_ids,
        "allow",
    )
    .await?;
    crate::services::audience_storage::insert_users_raw(
        txn,
        "forum_topic_audience_users",
        storage.for_adapter(),
        subject_id,
        "topic_id",
        &constraints.deny_user_ids,
        "deny",
    )
    .await
}

pub(super) async fn load_policy_for_topic_with_port<C: ConnectionTrait>(
    port: &dyn crate::ForumTaxonomyPort,
    db: &C,
    taxonomy_connection: crate::ForumTaxonomyConnection<'_>,
    storage: StorageScope,
    topic: &forum_topic::Model,
) -> ForumResult<ForumTopicAudiencePolicy> {
    if !storage.matches(topic.tenant_id) {
        return Err(ForumError::TopicNotFound(topic.id));
    }
    let inherited_category_layers =
        super::category_audience::load_category_audience_policy_with_port(
            port,
            db,
            taxonomy_connection,
            storage,
            topic.category_id,
        )
        .await?
        .effective_layers;
    let configured_constraints = load_topic_layer(db, storage, topic.id).await?;
    Ok(ForumTopicAudiencePolicy {
        topic_id: topic.id,
        category_id: topic.category_id,
        inherited_category_layers,
        configured_constraints,
    })
}

/// The same normalized layer reader serves policy management, visibility and
/// structural reconciliation. Preserve bounded orphan/empty-layer rejection.
pub(super) async fn load_topic_layer<C: ConnectionTrait>(
    db: &C,
    storage: StorageScope,
    topic_id: Uuid,
) -> ForumResult<Option<ForumAudienceConstraints>> {
    let mut layers = super::audience_storage::load_audience_layers_raw(
        db,
        storage,
        &[topic_id],
        "forum_topic_audience",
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

pub(super) async fn insert_topic_layer_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    topic_id: Uuid,
    constraints: &ForumAudienceConstraints,
    updated_at: sea_orm::prelude::DateTimeWithTimeZone,
) -> ForumResult<()> {
    let constraints = constraints.clone().normalize()?;
    if constraints_are_empty(&constraints) {
        return Err(ForumError::Validation(
            "Forum topic audience cannot persist an empty local layer".into(),
        ));
    }
    storage
        .insert_legacy_on::<forum_topic_audience_policy::Entity>(
            txn,
            forum_topic_audience_policy::ActiveModel {
                topic_id: Set(topic_id),
                minimum_trust_level: Set(constraints.minimum_trust_level.map(i16::from)),
                updated_at: Set(updated_at),
                ..Default::default()
            },
        )
        .await?;
    insert_roles(txn, storage, topic_id, &constraints).await?;
    insert_channels(txn, storage, topic_id, &constraints).await?;
    insert_groups(txn, storage, topic_id, &constraints).await?;
    insert_users(txn, storage, topic_id, &constraints).await?;
    Ok(())
}

pub(super) async fn find_topic<C>(
    db: &C,
    storage: StorageScope,
    topic_id: Uuid,
) -> ForumResult<forum_topic::Model>
where
    C: ConnectionTrait,
{
    storage
        .rows::<forum_topic::Entity>()
        .filter(forum_topic::Column::Id.eq(topic_id))
        .one(db)
        .await?
        .ok_or(ForumError::TopicNotFound(topic_id))
}

/// Transactional owner facade for topic-local audience replacement.
///
/// The original service remains the read delegate. This facade uses the same
/// private normalized persistence helpers and writes a topic projection
/// invalidation before the policy transaction commits.
pub struct ForumTopicAudiencePolicyOwnerService {
    event_bus: Option<rustok_core::events::TransactionalEventBus>,
    inner: ForumTopicAudiencePolicyService,
    db: DatabaseConnection,
}

impl ForumTopicAudiencePolicyOwnerService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            event_bus: None,
            inner: ForumTopicAudiencePolicyService::new(db.clone()),
            db,
        }
    }

    pub fn with_event_bus(mut self, event_bus: rustok_core::events::TransactionalEventBus) -> Self {
        self.event_bus = Some(event_bus);
        self
    }

    pub fn with_taxonomy_port(
        mut self,
        port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
    ) -> Self {
        self.inner = self.inner.with_taxonomy_port(port);
        self
    }

    pub async fn get(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<ForumTopicAudiencePolicy> {
        self.inner.get(storage, topic_id, security).await
    }

    #[instrument(skip_all)]
    pub async fn set(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
        security: SecurityContext,
        input: SetForumTopicAudiencePolicyInput,
    ) -> ForumResult<ForumTopicAudiencePolicy> {
        enforce_scope(&security, Resource::ForumTopics, Action::Manage)?;
        let constraints = input.constraints.normalize()?;

        let txn = begin_storage_write(&self.db).await?;
        lock_category_tree_in_tx(&txn, storage.for_adapter()).await?;
        let topic = super::topic_audience_lock::lock_active_topic_audience_write_in_tx(
            &txn, storage, topic_id,
        )
        .await?;
        super::topic_audience_lock::lock_topic_audience_scopes_in_tx(&txn, storage, &[topic_id])
            .await?;
        super::category_audience::load_category_audience_policy_with_port(
            self.inner.taxonomy_port.as_ref(),
            &txn,
            (&txn).into(),
            storage,
            topic.category_id,
        )
        .await?;

        forum_topic_audience_policy::Entity::delete_many()
            .filter(storage.predicate::<forum_topic_audience_policy::Entity>())
            .filter(forum_topic_audience_policy::Column::TopicId.eq(topic_id))
            .exec(&txn)
            .await?;

        if !constraints_are_empty(&constraints) {
            insert_topic_layer_in_tx(&txn, storage, topic_id, &constraints, Utc::now().into())
                .await?;
        }

        let result = load_policy_for_topic_with_port(
            self.inner.taxonomy_port.as_ref(),
            &txn,
            (&txn).into(),
            storage,
            &topic,
        )
        .await?;
        super::projection_invalidation::publish_forum_topic_projection_on_postgres_in_tx(
            self.event_bus.as_ref(),
            &txn,
            storage,
            security.user_id,
            topic_id,
        )
        .await?;
        txn.commit().await?;
        Ok(result)
    }
}
