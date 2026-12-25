use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseBackend,
    DatabaseConnection, DatabaseTransaction, EntityTrait, PaginatorTrait, QueryFilter, Statement,
    TransactionTrait,
};
use tracing::instrument;
use uuid::Uuid;

use rustok_api::{Action, PortContext, Resource};
use rustok_core::SecurityContext;
use rustok_core::events::TransactionalEventBus;
use rustok_events::DomainEvent;

use crate::dto::{ListTopicsFilter, TopicListItem, TopicPage, TopicResponse};
use crate::entities::{forum_reply, forum_solution, forum_topic, forum_topic_merge_operation};
use crate::error::{ForumError, ForumResult};
use crate::services::engagement_mode::ForumSettingsProviders;
use crate::state_machine::{ReplyStatus, TopicStatus};

use self::route_tombstone_visibility::ForumTopicRouteTombstoneVisibilityService;
use super::category::CategoryService;
use super::category_audience::lock_category_tree_in_tx;
use super::category_lifecycle::ensure_category_restore_target_is_active_in_tx;
use super::projection_invalidation::{
    publish_forum_category_projection_in_tx, publish_forum_topic_projection_in_tx,
};
use super::rbac::{
    DeleteSnapshotReason, enforce_author_deletion_policy, enforce_owned_scope, enforce_scope,
};
use super::topic;
use super::topic_create_audience_authorization::ForumTopicCreateAudienceAuthorizationService;
use super::topic_route::{
    ForumTopicRouteService, ForumTopicSlugRenameResult, RenameForumTopicSlugInput,
};
use super::user_stats::UserStatsService;

const FORUM_TOPIC_DELETED_ROUTE_REASON: &str = "Topic deleted";

/// Public owner service for topic commands.
///
/// Explicit root-service lifecycle writes happen here. The wrapped persistence
/// implementation remains private to the owner, while database triggers provide
/// the final consistency barrier for direct SQL and older deployments.
pub struct TopicService {
    db: DatabaseConnection,
    event_bus: TransactionalEventBus,
    inner: topic::TopicService,
    settings: ForumSettingsProviders,
    taxonomy_port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
}

impl TopicService {
    pub fn with_flex_runtime(mut self, runtime: Option<crate::ForumTopicFlexRuntime>) -> Self {
        self.inner = self.inner.with_flex_runtime(runtime);
        self
    }

    pub(super) fn event_bus(&self) -> &TransactionalEventBus {
        &self.event_bus
    }

    pub fn new(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        Self {
            inner: topic::TopicService::new(db.clone(), event_bus.clone()),
            db,
            event_bus,
            settings: ForumSettingsProviders::default(),
            taxonomy_port: std::sync::Arc::new(crate::NoopForumTaxonomyPort),
        }
    }

    pub(crate) fn with_mention_reader(
        mut self,
        reader: Option<crate::SharedForumMentionReader>,
    ) -> Self {
        self.inner = self.inner.with_mention_reader(reader);
        self
    }

    pub fn with_settings_providers(mut self, settings: ForumSettingsProviders) -> Self {
        self.inner = self.inner.with_settings_providers(settings.clone());
        self.settings = settings;
        self
    }

    pub fn with_taxonomy_port(
        mut self,
        port: std::sync::Arc<dyn crate::ports::taxonomy::ForumTaxonomyPort>,
    ) -> Self {
        self.inner = self.inner.with_taxonomy_port(port.clone());
        self.taxonomy_port = port;
        self
    }

    pub(crate) fn with_quote_audience_facts(
        mut self,
        facts: Option<crate::SharedForumAudienceFactsPort>,
    ) -> Self {
        self.inner = self.inner.with_quote_audience_facts(facts);
        self
    }

    pub(crate) fn with_quote_audience_context(mut self, context: PortContext) -> Self {
        self.inner = self.inner.with_quote_audience_context(context);
        self
    }

    pub fn with_posting_policy_facts(
        mut self,
        composer: crate::SharedForumPostingPolicyFactsComposer,
    ) -> Self {
        self.inner = self.inner.with_posting_policy_facts(composer);
        self
    }

    pub async fn get_with_locale_fallback(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        topic_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> ForumResult<TopicResponse> {
        self.inner
            .get_with_locale_fallback(tenant_id, security, topic_id, locale, fallback_locale)
            .await
    }

    pub(crate) async fn list_with_locale_fallback_and_hidden_categories(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        filter: ListTopicsFilter,
        fallback_locale: Option<&str>,
        hidden_category_ids: &[Uuid],
    ) -> ForumResult<TopicPage<TopicListItem>> {
        self.inner
            .list_with_locale_fallback_and_hidden_categories(
                tenant_id,
                security,
                filter,
                fallback_locale,
                hidden_category_ids,
            )
            .await
    }

    pub(crate) async fn list_widget_preview_owner_visible(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        context: PortContext,
        visibility: &super::topic_audience_visibility::ForumTopicAudienceVisibilityService,
        query: super::topic::WidgetTopicListQuery<'_>,
        fallback_locale: Option<&str>,
    ) -> ForumResult<(Vec<TopicListItem>, u64)> {
        self.inner
            .list_widget_preview_owner_visible(
                tenant_id,
                security,
                context,
                visibility,
                query,
                fallback_locale,
            )
            .await
    }

    pub(crate) async fn list_storefront_visible_with_locale_fallback_and_hidden_categories(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        filter: ListTopicsFilter,
        fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
        hidden_category_ids: &[Uuid],
    ) -> ForumResult<TopicPage<TopicListItem>> {
        self.inner
            .list_storefront_visible_with_locale_fallback_and_hidden_categories(
                tenant_id,
                security,
                filter,
                fallback_locale,
                channel_slug,
                hidden_category_ids,
            )
            .await
    }

    #[instrument(skip(self, security, input))]
    pub async fn rename_slug(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
        input: RenameForumTopicSlugInput,
    ) -> ForumResult<ForumTopicSlugRenameResult> {
        if tenant_id.is_nil() {
            return Err(ForumError::Validation("tenant_id must not be nil".into()));
        }
        if topic_id.is_nil() {
            return Err(ForumError::Validation("topic_id must not be nil".into()));
        }
        let txn = super::engagement_mode::begin_settings_write(&self.db).await?;
        lock_category_tree_in_tx(&txn, tenant_id).await?;
        let existing =
            topic::TopicService::find_topic_for_update_in_tx(&txn, tenant_id, topic_id).await?;
        enforce_owned_scope(
            &security,
            Resource::ForumTopics,
            Action::Update,
            existing.author_id,
        )?;
        if existing.status == TopicStatus::Archived {
            return Err(ForumError::TopicArchived);
        }
        let settings = self.settings.module_settings_in_tx(&txn, tenant_id).await?;
        super::edit_window::enforce_author_edit_window(
            &security,
            Resource::ForumTopics,
            existing.author_id,
            existing.created_at,
            settings.max_edit_window_minutes,
            Utc::now(),
        )?;
        let result =
            ForumTopicRouteService::rename_topic_slug_in_tx(&txn, tenant_id, topic_id, &input)
                .await?;
        if result.changed {
            let topic = topic::TopicService::find_topic_in_tx(&txn, tenant_id, topic_id).await?;
            let mut active: forum_topic::ActiveModel = topic.into();
            active.updated_at = Set(Utc::now().into());
            active.update(&txn).await?;
            publish_forum_topic_projection_in_tx(
                &self.event_bus,
                &txn,
                tenant_id,
                security.user_id,
                topic_id,
            )
            .await?;
        }
        txn.commit().await?;
        Ok(result)
    }

    #[instrument(skip(self, security))]
    pub async fn delete(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<()> {
        if tenant_id.is_nil() {
            return Err(ForumError::Validation("tenant_id must not be nil".into()));
        }
        if topic_id.is_nil() {
            return Err(ForumError::Validation("topic_id must not be nil".into()));
        }
        let existing = self.inner.find_topic(tenant_id, topic_id).await?;
        enforce_owned_scope(
            &security,
            Resource::ForumTopics,
            Action::Delete,
            existing.author_id,
        )?;
        let settings = self.settings.module_settings(tenant_id).await?;
        enforce_author_deletion_policy(
            &security,
            Resource::ForumTopics,
            settings.allow_user_content_deletion,
        )?;

        let txn = super::engagement_mode::begin_settings_write(&self.db).await?;
        lock_topic_delete_tenant_in_tx(&txn, tenant_id).await?;
        lock_category_tree_in_tx(&txn, tenant_id).await?;
        ForumTopicRouteTombstoneVisibilityService::lock_category_scope_in_tx(&txn, tenant_id)
            .await?;
        claim_topic_delete_in_tx(&txn, tenant_id, topic_id).await?;
        ForumTopicRouteTombstoneVisibilityService::lock_topic_audience_scope_in_tx(
            &txn, tenant_id, topic_id,
        )
        .await?;
        let topic = topic::TopicService::find_topic_in_tx(&txn, tenant_id, topic_id).await?;
        enforce_owned_scope(
            &security,
            Resource::ForumTopics,
            Action::Delete,
            topic.author_id,
        )?;
        let settings = self.settings.module_settings_in_tx(&txn, tenant_id).await?;
        let delete_reason = enforce_author_deletion_policy(
            &security,
            Resource::ForumTopics,
            settings.allow_user_content_deletion,
        )?;

        let public_reply_count = forum_reply::Entity::find()
            .filter(forum_reply::Column::TenantId.eq(tenant_id))
            .filter(forum_reply::Column::TopicId.eq(topic_id))
            .filter(forum_reply::Column::Status.eq(ReplyStatus::Approved))
            .count(&txn)
            .await?;
        let public_reply_count = i32::try_from(public_reply_count).map_err(|_| {
            ForumError::Validation("Forum reply count exceeds supported range".to_string())
        })?;

        let solution = forum_solution::Entity::find()
            .filter(forum_solution::Column::TenantId.eq(tenant_id))
            .filter(forum_solution::Column::TopicId.eq(topic_id))
            .one(&txn)
            .await?;
        let solution_author_id = match &solution {
            Some(solution) => forum_reply::Entity::find_by_id(solution.reply_id)
                .filter(forum_reply::Column::TenantId.eq(tenant_id))
                .filter(forum_reply::Column::TopicId.eq(topic_id))
                .one(&txn)
                .await?
                .and_then(|reply| reply.author_id),
            None => None,
        };

        record_topic_delete_snapshot_in_tx(
            &txn,
            tenant_id,
            &topic,
            solution.as_ref(),
            delete_reason,
        )
        .await?;
        ForumTopicRouteTombstoneVisibilityService::record_locked_delete_snapshot_in_tx(
            self.taxonomy_port.as_ref(),
            &txn,
            tenant_id,
            &topic,
        )
        .await?;
        ForumTopicRouteService::record_delete_tombstones_in_tx(
            &txn,
            tenant_id,
            topic_id,
            FORUM_TOPIC_DELETED_ROUTE_REASON,
        )
        .await?;

        forum_solution::Entity::delete_many()
            .filter(forum_solution::Column::TenantId.eq(tenant_id))
            .filter(forum_solution::Column::TopicId.eq(topic_id))
            .exec(&txn)
            .await?;

        mark_topic_thread_deleted_in_tx(&txn, tenant_id, topic_id).await?;

        UserStatsService::reconcile_topic_thread_user_stats_in_tx(
            &txn,
            tenant_id,
            topic_id,
            topic.author_id,
            solution_author_id,
        )
        .await?;

        // Counter invariant: decrement release applies only when the topic was
        // still counted at delete time. A topic already archived before the
        // delete had its aggregate contribution released by the archive
        // transition, so decrementing here would double-release it.
        if topic.status != TopicStatus::Archived {
            CategoryService::adjust_counters_in_tx(
                &txn,
                tenant_id,
                topic.category_id,
                -1,
                -public_reply_count,
            )
            .await?;
            self.event_bus
                .publish_in_tx(
                    &txn,
                    tenant_id,
                    security.user_id,
                    DomainEvent::ForumTopicStatusChanged {
                        topic_id,
                        old_status: topic.status.to_string(),
                        new_status: TopicStatus::Archived.to_string(),
                        moderator_id: security.user_id,
                    },
                )
                .await?;
        }
        publish_forum_topic_projection_in_tx(
            &self.event_bus,
            &txn,
            tenant_id,
            security.user_id,
            topic_id,
        )
        .await?;
        publish_forum_category_projection_in_tx(
            &self.event_bus,
            &txn,
            tenant_id,
            security.user_id,
            topic.category_id,
        )
        .await?;

        txn.commit().await?;
        Ok(())
    }

    /// Restore a previously soft-deleted topic from its immutable delete snapshot.
    ///
    /// Restore intentionally bypasses the normal reply/topic transition graph:
    /// Deleted is terminal for ordinary moderation commands, while this lifecycle
    /// operation is the explicit inverse of the delete transaction.
    #[instrument(skip(self, security))]
    pub async fn restore(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<()> {
        if tenant_id.is_nil() {
            return Err(ForumError::Validation("tenant_id must not be nil".into()));
        }
        if topic_id.is_nil() {
            return Err(ForumError::Validation("topic_id must not be nil".into()));
        }
        enforce_scope(&security, Resource::ForumTopics, Action::Manage)?;

        let txn = self.db.begin().await?;
        lock_topic_delete_tenant_in_tx(&txn, tenant_id).await?;
        lock_category_tree_in_tx(&txn, tenant_id).await?;
        ForumTopicRouteTombstoneVisibilityService::lock_category_scope_in_tx(&txn, tenant_id)
            .await?;
        ForumTopicRouteTombstoneVisibilityService::lock_topic_audience_scope_in_tx(
            &txn, tenant_id, topic_id,
        )
        .await?;

        // Restore is the inverse of the delete transaction: it must be able to
        // read the soft-deleted (archived + deleted_at set) row, so it uses the
        // variant that does not filter the tombstone.
        let topic =
            topic::TopicService::find_topic_in_tx_including_deleted(&txn, tenant_id, topic_id)
                .await?;
        if forum_topic_merge_operation::Entity::find()
            .filter(forum_topic_merge_operation::Column::TenantId.eq(tenant_id))
            .filter(forum_topic_merge_operation::Column::SourceTopicId.eq(topic_id))
            .one(&txn)
            .await?
            .is_some()
        {
            return Err(ForumError::TopicRestoreUnavailable(topic_id));
        }
        ensure_category_restore_target_is_active_in_tx(
            self.taxonomy_port.as_ref(),
            &txn,
            tenant_id,
            topic.category_id,
        )
        .await?;
        if topic::TopicService::is_topic_deleted(&txn, tenant_id, topic_id).await? != Some(true) {
            return Err(ForumError::TopicRestoreUnavailable(topic_id));
        }

        let snapshot = load_topic_delete_snapshot_in_tx(&txn, tenant_id, topic_id)
            .await?
            .ok_or(ForumError::TopicRestoreUnavailable(topic_id))?;
        let reply_snapshots =
            load_topic_reply_delete_snapshots_in_tx(&txn, tenant_id, topic_id).await?;

        for reply_snapshot in &reply_snapshots {
            let reply = forum_reply::Entity::find_by_id(reply_snapshot.reply_id)
                .filter(forum_reply::Column::TenantId.eq(tenant_id))
                .filter(forum_reply::Column::TopicId.eq(topic_id))
                .one(&txn)
                .await?
                .ok_or(ForumError::TopicRestoreUnavailable(topic_id))?;
            // The snapshot is authoritative for the previous status, not
            // for changing ownership or crediting another member's counters.
            if reply.status != ReplyStatus::Deleted || reply.author_id != reply_snapshot.author_id {
                return Err(ForumError::TopicRestoreUnavailable(topic_id));
            }
        }

        if let Some(solution_reply_id) = snapshot.solution_reply_id {
            let solution_snapshot = reply_snapshots
                .iter()
                .find(|reply| reply.reply_id == solution_reply_id)
                .ok_or(ForumError::TopicRestoreUnavailable(topic_id))?;
            if solution_snapshot.previous_status != ReplyStatus::Approved
                || solution_snapshot.author_id != snapshot.solution_author_id
            {
                return Err(ForumError::TopicRestoreUnavailable(topic_id));
            }
            let _marked_at = snapshot
                .solution_marked_at
                .as_deref()
                .ok_or(ForumError::TopicRestoreUnavailable(topic_id))?
                .parse::<chrono::DateTime<chrono::FixedOffset>>()
                .map_err(|_| ForumError::TopicRestoreUnavailable(topic_id))?;
        } else if snapshot.solution_author_id.is_some()
            || snapshot.solution_marked_by_user_id.is_some()
            || snapshot.solution_marked_at.is_some()
        {
            return Err(ForumError::TopicRestoreUnavailable(topic_id));
        }

        unarchive_topic_for_restore_in_tx(&txn, tenant_id, topic_id, &snapshot).await?;
        // The parent restoration write acquires its row before the solution
        // scope, which must precede child writes and historical solution replay.
        super::topic_solution_lock::lock_topic_solution_scopes_in_tx(&txn, tenant_id, &[topic_id])
            .await?;

        for reply_snapshot in &reply_snapshots {
            restore_reply_from_delete_snapshot_in_tx(&txn, tenant_id, topic_id, reply_snapshot)
                .await?;

            if snapshot.previous_status != TopicStatus::Archived
                && reply_snapshot.previous_status == ReplyStatus::Approved
            {
                UserStatsService::adjust_reply_count_in_tx(
                    &txn,
                    tenant_id,
                    reply_snapshot.author_id,
                    1,
                )
                .await?;
            }
        }

        if let Some(solution_reply_id) = snapshot.solution_reply_id {
            let marked_at = snapshot
                .solution_marked_at
                .as_deref()
                .ok_or(ForumError::TopicRestoreUnavailable(topic_id))?
                .parse::<chrono::DateTime<chrono::FixedOffset>>()
                .map_err(|_| ForumError::TopicRestoreUnavailable(topic_id))?;

            restore_solution_in_tx(
                &txn,
                tenant_id,
                topic_id,
                solution_reply_id,
                snapshot.solution_marked_by_user_id,
                marked_at,
            )
            .await?;

            if snapshot.previous_status != TopicStatus::Archived {
                UserStatsService::adjust_solution_count_in_tx(
                    &txn,
                    tenant_id,
                    snapshot.solution_author_id,
                    1,
                )
                .await?;
            }
        }

        let public_reply_count = count_approved_replies_in_tx(&txn, tenant_id, topic_id).await?;
        if public_reply_count > i32::MAX as i64 {
            return Err(ForumError::Validation(
                "Forum reply count exceeds supported range".to_string(),
            ));
        }

        finalize_topic_restore_in_tx(&txn, tenant_id, topic_id, public_reply_count as i32).await?;

        // Counter invariant: only a topic restored to a non-`Archived` status
        // re-enters the public aggregates. Restoring a topic that had been
        // archived before its delete must not duplicate the contribution that
        // the archive transition already released.
        if snapshot.previous_status != TopicStatus::Archived {
            UserStatsService::adjust_topic_count_in_tx(&txn, tenant_id, topic.author_id, 1).await?;
            CategoryService::adjust_counters_in_tx(
                &txn,
                tenant_id,
                topic.category_id,
                1,
                public_reply_count as i32,
            )
            .await?;
        }

        if snapshot.previous_status != TopicStatus::Archived {
            self.event_bus
                .publish_in_tx(
                    &txn,
                    tenant_id,
                    security.user_id,
                    DomainEvent::ForumTopicStatusChanged {
                        topic_id,
                        old_status: TopicStatus::Archived.to_string(),
                        new_status: snapshot.previous_status.to_string(),
                        moderator_id: security.user_id,
                    },
                )
                .await?;
        }

        publish_forum_topic_projection_in_tx(
            &self.event_bus,
            &txn,
            tenant_id,
            security.user_id,
            topic_id,
        )
        .await?;
        publish_forum_category_projection_in_tx(
            &self.event_bus,
            &txn,
            tenant_id,
            security.user_id,
            topic.category_id,
        )
        .await?;

        clear_topic_delete_snapshots_in_tx(&txn, tenant_id, topic_id).await?;

        txn.commit().await?;
        Ok(())
    }

    pub(crate) async fn find_topic_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        topic_id: Uuid,
    ) -> ForumResult<crate::entities::forum_topic::Model> {
        topic::TopicService::find_topic_in_tx(txn, tenant_id, topic_id).await
    }

    pub(crate) async fn find_topic_for_update_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        topic_id: Uuid,
    ) -> ForumResult<crate::entities::forum_topic::Model> {
        topic::TopicService::find_topic_for_update_in_tx(txn, tenant_id, topic_id).await
    }

    pub(crate) async fn adjust_reply_count_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        topic_id: Uuid,
        delta: i32,
    ) -> ForumResult<crate::entities::forum_topic::Model> {
        topic::TopicService::adjust_reply_count_in_tx(txn, tenant_id, topic_id, delta).await
    }

    #[instrument(skip_all)]
    pub(crate) async fn set_pinned_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        topic_id: Uuid,
        is_pinned: bool,
    ) -> ForumResult<()> {
        topic::TopicService::set_pinned_in_tx(txn, tenant_id, topic_id, is_pinned).await
    }

    #[instrument(skip_all)]
    pub(crate) async fn set_locked_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        topic_id: Uuid,
        is_locked: bool,
    ) -> ForumResult<()> {
        topic::TopicService::set_locked_in_tx(txn, tenant_id, topic_id, is_locked).await
    }

    #[instrument(skip_all)]
    pub(crate) async fn set_status_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        topic_id: Uuid,
        status: TopicStatus,
    ) -> ForumResult<()> {
        topic::TopicService::set_status_in_tx(txn, tenant_id, topic_id, status).await
    }
}

#[derive(Clone, Debug)]
struct TopicDeleteSnapshot {
    previous_status: TopicStatus,
    previous_is_locked: bool,
    solution_reply_id: Option<Uuid>,
    solution_author_id: Option<Uuid>,
    solution_marked_by_user_id: Option<Uuid>,
    solution_marked_at: Option<String>,
}

#[derive(Clone, Debug)]
struct ReplyDeleteSnapshot {
    reply_id: Uuid,
    author_id: Option<Uuid>,
    previous_status: ReplyStatus,
}

async fn record_topic_delete_snapshot_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    topic: &forum_topic::Model,
    solution: Option<&forum_solution::Model>,
    reason: DeleteSnapshotReason,
) -> ForumResult<()> {
    let solution_author_id = match solution {
        Some(solution) => forum_reply::Entity::find_by_id(solution.reply_id)
            .filter(forum_reply::Column::TenantId.eq(tenant_id))
            .filter(forum_reply::Column::TopicId.eq(topic.id))
            .one(txn)
            .await?
            .and_then(|reply| reply.author_id),
        None => None,
    };

    let solution_marked_at = solution.map(|solution| solution.marked_at.to_rfc3339());
    let statement = match txn.get_database_backend() {
        DatabaseBackend::Postgres => Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            r#"
            INSERT INTO forum_topic_delete_snapshots (
                tenant_id, topic_id, previous_status, previous_is_locked,
                solution_reply_id, solution_author_id,
                solution_marked_by_user_id, solution_marked_at, reason, created_at
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, CURRENT_TIMESTAMP)
            "#,
            vec![
                tenant_id.into(),
                topic.id.into(),
                topic.status.to_string().into(),
                topic.is_locked.into(),
                solution.map(|value| value.reply_id).into(),
                solution_author_id.into(),
                solution.and_then(|value| value.marked_by_user_id).into(),
                solution_marked_at.clone().into(),
                reason.as_str().into(),
            ],
        ),
        DatabaseBackend::Sqlite => Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            r#"
            INSERT INTO forum_topic_delete_snapshots (
                tenant_id, topic_id, previous_status, previous_is_locked,
                solution_reply_id, solution_author_id,
                solution_marked_by_user_id, solution_marked_at, reason, created_at
            )
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP)
            "#,
            vec![
                tenant_id.into(),
                topic.id.into(),
                topic.status.to_string().into(),
                topic.is_locked.into(),
                solution.map(|value| value.reply_id).into(),
                solution_author_id.into(),
                solution.and_then(|value| value.marked_by_user_id).into(),
                solution_marked_at.into(),
                reason.as_str().into(),
            ],
        ),
        backend => {
            return Err(ForumError::Validation(format!(
                "Forum topic delete snapshots do not support database backend {backend:?}"
            )));
        }
    };
    txn.execute_raw(statement).await?;

    let statement = match txn.get_database_backend() {
        DatabaseBackend::Postgres => Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            r#"
            INSERT INTO forum_topic_reply_delete_snapshots (
                tenant_id, topic_id, reply_id, author_id, previous_status, reason
            )
            SELECT tenant_id, topic_id, id, author_id, status, $3
            FROM forum_replies
            WHERE tenant_id = $1
              AND topic_id = $2
              AND deleted_at IS NULL
              AND status <> 'deleted'
            "#,
            vec![tenant_id.into(), topic.id.into(), reason.as_str().into()],
        ),
        DatabaseBackend::Sqlite => Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            r#"
            INSERT INTO forum_topic_reply_delete_snapshots (
                tenant_id, topic_id, reply_id, author_id, previous_status, reason
            )
            SELECT tenant_id, topic_id, id, author_id, status, ?
            FROM forum_replies
            WHERE tenant_id = ?
              AND topic_id = ?
              AND deleted_at IS NULL
              AND status <> 'deleted'
            "#,
            vec![reason.as_str().into(), tenant_id.into(), topic.id.into()],
        ),
        backend => {
            return Err(ForumError::Validation(format!(
                "Forum topic reply delete snapshots do not support database backend {backend:?}"
            )));
        }
    };
    txn.execute_raw(statement).await?;
    Ok(())
}

async fn load_topic_delete_snapshot_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    topic_id: Uuid,
) -> ForumResult<Option<TopicDeleteSnapshot>> {
    let statement = match txn.get_database_backend() {
        DatabaseBackend::Postgres => Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            r#"
            SELECT previous_status, previous_is_locked,
                   solution_reply_id, solution_author_id,
                   solution_marked_by_user_id, solution_marked_at
            FROM forum_topic_delete_snapshots
            WHERE tenant_id = $1 AND topic_id = $2
            "#,
            vec![tenant_id.into(), topic_id.into()],
        ),
        DatabaseBackend::Sqlite => Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            r#"
            SELECT previous_status, previous_is_locked,
                   solution_reply_id, solution_author_id,
                   solution_marked_by_user_id, solution_marked_at
            FROM forum_topic_delete_snapshots
            WHERE tenant_id = ? AND topic_id = ?
            "#,
            vec![tenant_id.into(), topic_id.into()],
        ),
        backend => {
            return Err(ForumError::Validation(format!(
                "Forum topic restore does not support database backend {backend:?}"
            )));
        }
    };

    let Some(row) = txn.query_one_raw(statement).await? else {
        return Ok(None);
    };
    let previous_status_value: String = row.try_get("", "previous_status")?;
    let previous_status = TopicStatus::from_str_value(&previous_status_value)
        .ok_or(ForumError::TopicRestoreUnavailable(topic_id))?;
    Ok(Some(TopicDeleteSnapshot {
        previous_status,
        previous_is_locked: row.try_get("", "previous_is_locked")?,
        solution_reply_id: row.try_get("", "solution_reply_id")?,
        solution_author_id: row.try_get("", "solution_author_id")?,
        solution_marked_by_user_id: row.try_get("", "solution_marked_by_user_id")?,
        solution_marked_at: row.try_get("", "solution_marked_at")?,
    }))
}

async fn load_topic_reply_delete_snapshots_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    topic_id: Uuid,
) -> ForumResult<Vec<ReplyDeleteSnapshot>> {
    let statement = match txn.get_database_backend() {
        DatabaseBackend::Postgres => Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            r#"
            SELECT reply_id, author_id, previous_status
            FROM forum_topic_reply_delete_snapshots
            WHERE tenant_id = $1 AND topic_id = $2
            ORDER BY reply_id
            "#,
            vec![tenant_id.into(), topic_id.into()],
        ),
        DatabaseBackend::Sqlite => Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            r#"
            SELECT reply_id, author_id, previous_status
            FROM forum_topic_reply_delete_snapshots
            WHERE tenant_id = ? AND topic_id = ?
            ORDER BY reply_id
            "#,
            vec![tenant_id.into(), topic_id.into()],
        ),
        backend => {
            return Err(ForumError::Validation(format!(
                "Forum topic restore does not support database backend {backend:?}"
            )));
        }
    };
    txn.query_all_raw(statement)
        .await?
        .into_iter()
        .map(|row| {
            let status_value: String = row.try_get("", "previous_status")?;
            let previous_status = ReplyStatus::from_str_value(&status_value)
                .filter(|status| *status != ReplyStatus::Deleted)
                .ok_or(ForumError::TopicRestoreUnavailable(topic_id))?;
            Ok(ReplyDeleteSnapshot {
                reply_id: row.try_get("", "reply_id")?,
                author_id: row.try_get("", "author_id")?,
                previous_status,
            })
        })
        .collect()
}

async fn restore_reply_from_delete_snapshot_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    topic_id: Uuid,
    snapshot: &ReplyDeleteSnapshot,
) -> ForumResult<()> {
    let statement = match txn.get_database_backend() {
        DatabaseBackend::Postgres => Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            r#"
            UPDATE forum_replies
            SET status = $3, deleted_at = NULL, updated_at = CURRENT_TIMESTAMP
            WHERE tenant_id = $1 AND topic_id = $2 AND id = $4 AND deleted_at IS NOT NULL
            "#,
            vec![
                tenant_id.into(),
                topic_id.into(),
                snapshot.previous_status.to_string().into(),
                snapshot.reply_id.into(),
            ],
        ),
        DatabaseBackend::Sqlite => Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            r#"
            UPDATE forum_replies
            SET status = ?, deleted_at = NULL, updated_at = CURRENT_TIMESTAMP
            WHERE tenant_id = ? AND topic_id = ? AND id = ? AND deleted_at IS NOT NULL
            "#,
            vec![
                snapshot.previous_status.to_string().into(),
                tenant_id.into(),
                topic_id.into(),
                snapshot.reply_id.into(),
            ],
        ),
        backend => {
            return Err(ForumError::Validation(format!(
                "Forum topic restore does not support database backend {backend:?}"
            )));
        }
    };
    let result = txn.execute_raw(statement).await?;
    if result.rows_affected() != 1 {
        return Err(ForumError::TopicRestoreUnavailable(topic_id));
    }
    Ok(())
}

async fn restore_solution_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    topic_id: Uuid,
    reply_id: Uuid,
    marked_by_user_id: Option<Uuid>,
    marked_at: chrono::DateTime<chrono::FixedOffset>,
) -> ForumResult<()> {
    let statement = match txn.get_database_backend() {
        DatabaseBackend::Postgres => Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            r#"
            INSERT INTO forum_solutions (
                tenant_id, topic_id, reply_id,
                marked_by_user_id, marked_at
            )
            VALUES ($1, $2, $3, $4, $5)
            "#,
            vec![
                tenant_id.into(),
                topic_id.into(),
                reply_id.into(),
                marked_by_user_id.into(),
                marked_at.into(),
            ],
        ),
        DatabaseBackend::Sqlite => Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            r#"
            INSERT INTO forum_solutions (
                tenant_id, topic_id, reply_id,
                marked_by_user_id, marked_at
            )
            VALUES (?, ?, ?, ?, ?)
            "#,
            vec![
                tenant_id.into(),
                topic_id.into(),
                reply_id.into(),
                marked_by_user_id.into(),
                marked_at.into(),
            ],
        ),
        backend => {
            return Err(ForumError::Validation(format!(
                "Forum topic restore does not support database backend {backend:?}"
            )));
        }
    };
    txn.execute_raw(statement).await?;
    Ok(())
}

async fn count_approved_replies_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    topic_id: Uuid,
) -> ForumResult<i64> {
    let statement = match txn.get_database_backend() {
        DatabaseBackend::Postgres => Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT COUNT(*) AS reply_count FROM forum_replies WHERE tenant_id = $1 AND topic_id = $2 AND status = 'approved' AND deleted_at IS NULL",
            vec![tenant_id.into(), topic_id.into()],
        ),
        DatabaseBackend::Sqlite => Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "SELECT COUNT(*) AS reply_count FROM forum_replies WHERE tenant_id = ? AND topic_id = ? AND status = 'approved' AND deleted_at IS NULL",
            vec![tenant_id.into(), topic_id.into()],
        ),
        backend => {
            return Err(ForumError::Validation(format!(
                "Forum topic restore does not support database backend {backend:?}"
            )));
        }
    };
    let row = txn
        .query_one_raw(statement)
        .await?
        .ok_or(ForumError::TopicRestoreUnavailable(topic_id))?;
    Ok(row.try_get("", "reply_count")?)
}

async fn unarchive_topic_for_restore_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    topic_id: Uuid,
    snapshot: &TopicDeleteSnapshot,
) -> ForumResult<()> {
    let statement = match txn.get_database_backend() {
        DatabaseBackend::Postgres => Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            r#"
            UPDATE forum_topics
            SET status = $3, is_locked = $4, deleted_at = NULL, updated_at = CURRENT_TIMESTAMP
            WHERE tenant_id = $1 AND id = $2 AND deleted_at IS NOT NULL
            "#,
            vec![
                tenant_id.into(),
                topic_id.into(),
                snapshot.previous_status.to_string().into(),
                snapshot.previous_is_locked.into(),
            ],
        ),
        DatabaseBackend::Sqlite => Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            r#"
            UPDATE forum_topics
            SET status = ?, is_locked = ?, deleted_at = NULL, updated_at = CURRENT_TIMESTAMP
            WHERE tenant_id = ? AND id = ? AND deleted_at IS NOT NULL
            "#,
            vec![
                snapshot.previous_status.to_string().into(),
                snapshot.previous_is_locked.into(),
                tenant_id.into(),
                topic_id.into(),
            ],
        ),
        backend => {
            return Err(ForumError::Validation(format!(
                "Forum topic restore does not support database backend {backend:?}"
            )));
        }
    };
    let result = txn.execute_raw(statement).await?;
    if result.rows_affected() != 1 {
        return Err(ForumError::TopicRestoreUnavailable(topic_id));
    }
    Ok(())
}

async fn finalize_topic_restore_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    topic_id: Uuid,
    reply_count: i32,
) -> ForumResult<()> {
    let statement = match txn.get_database_backend() {
        DatabaseBackend::Postgres => Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            r#"
            UPDATE forum_topics
            SET reply_count = $3,
                last_reply_at = (
                    SELECT MAX(created_at)
                    FROM forum_replies
                    WHERE tenant_id = $1
                      AND topic_id = $2
                      AND status = 'approved'
                      AND deleted_at IS NULL
                ),
                updated_at = CURRENT_TIMESTAMP
            WHERE tenant_id = $1 AND id = $2 AND deleted_at IS NULL
            "#,
            vec![tenant_id.into(), topic_id.into(), reply_count.into()],
        ),
        DatabaseBackend::Sqlite => Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            r#"
            UPDATE forum_topics
            SET reply_count = ?,
                last_reply_at = (
                    SELECT MAX(created_at)
                    FROM forum_replies
                    WHERE tenant_id = ?
                      AND topic_id = ?
                      AND status = 'approved'
                      AND deleted_at IS NULL
                ),
                updated_at = CURRENT_TIMESTAMP
            WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL
            "#,
            vec![
                reply_count.into(),
                tenant_id.into(),
                topic_id.into(),
                tenant_id.into(),
                topic_id.into(),
            ],
        ),
        backend => {
            return Err(ForumError::Validation(format!(
                "Forum topic restore does not support database backend {backend:?}"
            )));
        }
    };
    let result = txn.execute_raw(statement).await?;
    if result.rows_affected() != 1 {
        return Err(ForumError::TopicRestoreUnavailable(topic_id));
    }
    Ok(())
}

async fn clear_topic_delete_snapshots_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    topic_id: Uuid,
) -> ForumResult<()> {
    let statements = match txn.get_database_backend() {
        DatabaseBackend::Postgres => vec![
            Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "DELETE FROM forum_topic_reply_delete_snapshots WHERE tenant_id = $1 AND topic_id = $2",
                vec![tenant_id.into(), topic_id.into()],
            ),
            Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "DELETE FROM forum_topic_delete_snapshots WHERE tenant_id = $1 AND topic_id = $2",
                vec![tenant_id.into(), topic_id.into()],
            ),
        ],
        DatabaseBackend::Sqlite => vec![
            Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                "DELETE FROM forum_topic_reply_delete_snapshots WHERE tenant_id = ? AND topic_id = ?",
                vec![tenant_id.into(), topic_id.into()],
            ),
            Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                "DELETE FROM forum_topic_delete_snapshots WHERE tenant_id = ? AND topic_id = ?",
                vec![tenant_id.into(), topic_id.into()],
            ),
        ],
        backend => {
            return Err(ForumError::Validation(format!(
                "Forum topic restore does not support database backend {backend:?}"
            )));
        }
    };

    for statement in statements {
        txn.execute_raw(statement).await?;
    }
    Ok(())
}

async fn lock_topic_delete_tenant_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
) -> ForumResult<()> {
    match txn.get_database_backend() {
        DatabaseBackend::Postgres => {
            for (scope, seed) in [
                (format!("forum-topic-delete:{tenant_id}"), 23_i32),
                (tenant_id.to_string(), 0_i32),
            ] {
                txn.execute_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT pg_advisory_xact_lock(hashtextextended($1, $2))",
                    vec![scope.into(), seed.into()],
                ))
                .await?;
            }
            Ok(())
        }
        DatabaseBackend::Sqlite => Ok(()),
        backend => Err(ForumError::Validation(format!(
            "Forum topic delete does not support database backend {backend:?}"
        ))),
    }
}

async fn claim_topic_delete_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    topic_id: Uuid,
) -> ForumResult<()> {
    let stmt = match txn.get_database_backend() {
        DatabaseBackend::Postgres => Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE forum_topics \
             SET updated_at = updated_at \
             WHERE tenant_id = $1 AND id = $2 AND deleted_at IS NULL",
            vec![tenant_id.into(), topic_id.into()],
        ),
        _ => Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "UPDATE forum_topics \
             SET updated_at = updated_at \
             WHERE tenant_id = ?1 AND id = ?2 AND deleted_at IS NULL",
            vec![tenant_id.into(), topic_id.into()],
        ),
    };
    let result = txn.execute_raw(stmt).await?;
    if result.rows_affected() != 1 {
        return Err(ForumError::TopicDeleted);
    }
    Ok(())
}

async fn mark_topic_thread_deleted_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    topic_id: Uuid,
) -> ForumResult<()> {
    let update_replies_stmt = match txn.get_database_backend() {
        DatabaseBackend::Postgres => Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE forum_replies \
             SET status = 'deleted', deleted_at = CURRENT_TIMESTAMP, updated_at = CURRENT_TIMESTAMP \
             WHERE tenant_id = $1 AND topic_id = $2 AND deleted_at IS NULL",
            vec![tenant_id.into(), topic_id.into()],
        ),
        _ => Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "UPDATE forum_replies \
             SET status = 'deleted', deleted_at = CURRENT_TIMESTAMP, updated_at = CURRENT_TIMESTAMP \
             WHERE tenant_id = ?1 AND topic_id = ?2 AND deleted_at IS NULL",
            vec![tenant_id.into(), topic_id.into()],
        ),
    };
    txn.execute_raw(update_replies_stmt).await?;

    let update_topics_stmt = match txn.get_database_backend() {
        DatabaseBackend::Postgres => Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE forum_topics \
             SET status = 'archived', is_locked = TRUE, reply_count = 0, last_reply_at = NULL, \
                 deleted_at = CURRENT_TIMESTAMP, updated_at = CURRENT_TIMESTAMP \
             WHERE tenant_id = $1 AND id = $2 AND deleted_at IS NULL",
            vec![tenant_id.into(), topic_id.into()],
        ),
        _ => Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "UPDATE forum_topics \
             SET status = 'archived', is_locked = TRUE, reply_count = 0, last_reply_at = NULL, \
                 deleted_at = CURRENT_TIMESTAMP, updated_at = CURRENT_TIMESTAMP \
             WHERE tenant_id = ?1 AND id = ?2 AND deleted_at IS NULL",
            vec![tenant_id.into(), topic_id.into()],
        ),
    };
    let result = txn.execute_raw(update_topics_stmt).await?;
    if result.rows_affected() != 1 {
        return Err(ForumError::TopicDeleted);
    }
    Ok(())
}

use super::{category_audience, category_visibility, topic_audience, topic_audience_lock};

#[path = "topic_route_tombstone_visibility.rs"]
pub mod route_tombstone_visibility;

use crate::dto::{CreateTopicCommandInput, UpdateTopicCommandInput};

impl TopicService {
    pub(crate) async fn available_locales_for_topics(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        topic_ids: &[Uuid],
    ) -> ForumResult<Vec<(Uuid, Vec<String>)>> {
        enforce_scope(&security, Resource::ForumTopics, Action::Manage)?;
        self.inner
            .available_locales_for_topics(tenant_id, security, topic_ids)
            .await
    }

    // Retained for quote-command source-contract verification; facade calls
    // `create_with_audience_authorization` directly so audience admission cannot be bypassed.
    #[allow(dead_code)]
    #[instrument(skip(self, security, input))]
    pub async fn create_command(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        input: CreateTopicCommandInput,
    ) -> ForumResult<TopicResponse> {
        self.inner
            .create_with_inline_relations(tenant_id, security, input)
            .await
    }

    pub(crate) async fn create_with_audience_authorization(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        context: Option<PortContext>,
        input: CreateTopicCommandInput,
        create_audience: &ForumTopicCreateAudienceAuthorizationService,
    ) -> ForumResult<TopicResponse> {
        self.inner
            .create_with_audience_authorization(
                tenant_id,
                security,
                context,
                input,
                create_audience,
            )
            .await
    }

    #[instrument(skip(self, security, input))]
    pub async fn update_command(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
        input: UpdateTopicCommandInput,
    ) -> ForumResult<TopicResponse> {
        self.inner
            .update_with_inline_relations(tenant_id, topic_id, security, input)
            .await
    }
}
