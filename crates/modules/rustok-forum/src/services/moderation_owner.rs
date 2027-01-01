use chrono::Utc;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction,
    EntityTrait, QueryFilter, QueryOrder, Statement, TransactionTrait,
};
use tracing::instrument;
use uuid::Uuid;

use rustok_api::PortContext;
use rustok_core::SecurityContext;
use rustok_core::events::TransactionalEventBus;
use rustok_events::DomainEvent;

use crate::audience::SharedForumAudienceFactsPort;
use crate::entities::{forum_solution, forum_topic_translation};
use crate::error::{ForumError, ForumResult};
use crate::services::category_audience::lock_category_tree_in_tx;
use crate::services::moderation_audience_authorization::ForumModerationAudienceAuthorizationService;
use crate::services::projection_invalidation::{
    publish_forum_category_projection_in_tx, publish_forum_topic_projection_in_tx,
};
use crate::services::rbac::enforce_owned_scope;
use crate::services::topic_solution_lock::lock_topic_solution_scopes_in_tx;
use crate::services::user_stats::UserStatsService;
use crate::services::{CategoryService, ReplyService, TopicService};
use crate::state_machine::{ReplyStatus, TopicStatus};

/// Canonical Forum moderation owner for topic/reply lifecycle and projection effects.
pub struct ModerationService {
    db: DatabaseConnection,
    event_bus: TransactionalEventBus,
    audience: ForumModerationAudienceAuthorizationService,
}

impl ModerationService {
    pub fn new(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        let audience =
            ForumModerationAudienceAuthorizationService::without_facts_provider(db.clone());
        Self {
            db,
            event_bus,
            audience,
        }
    }

    pub fn with_audience_facts(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        facts: SharedForumAudienceFactsPort,
    ) -> Self {
        let audience =
            ForumModerationAudienceAuthorizationService::new(db.clone(), Some(facts.clone()));
        Self {
            db,
            event_bus,
            audience,
        }
    }

    pub fn with_taxonomy_port(
        mut self,
        port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
    ) -> Self {
        self.audience = self.audience.with_taxonomy_port(port);
        self
    }

    /// Storefront hint only; the transaction always re-checks ownership and access.
    pub fn can_manage_solution_as_author(
        tenant_id: Uuid,
        topic: &crate::TopicResponse,
        auth: Option<&rustok_api::AuthContext>,
    ) -> bool {
        !topic.is_deleted
            && topic.status != TopicStatus::Archived.as_str()
            && auth.is_some_and(|auth| {
                auth.tenant_id == tenant_id
                    && auth.is_human_user_principal()
                    && Some(auth.user_id) == topic.author_id
                    && enforce_solution_author_scope(
                        &SecurityContext::from_permission_snapshot(
                            Some(auth.user_id),
                            &auth.permissions,
                        ),
                        topic.author_id,
                    )
                    .is_ok()
            })
    }

    #[instrument(skip(self, security))]
    pub async fn pin_topic(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<()> {
        self.set_topic_pinned(tenant_id, topic_id, security, None, true)
            .await
    }

    #[instrument(skip(self, security, context))]
    pub async fn pin_topic_with_audience_context(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
        context: PortContext,
    ) -> ForumResult<()> {
        self.set_topic_pinned(tenant_id, topic_id, security, Some(context), true)
            .await
    }

    #[instrument(skip(self, security))]
    pub async fn unpin_topic(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<()> {
        self.set_topic_pinned(tenant_id, topic_id, security, None, false)
            .await
    }

    #[instrument(skip(self, security, context))]
    pub async fn unpin_topic_with_audience_context(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
        context: PortContext,
    ) -> ForumResult<()> {
        self.set_topic_pinned(tenant_id, topic_id, security, Some(context), false)
            .await
    }

    #[instrument(skip(self, security))]
    pub async fn close_topic(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<()> {
        self.moderate_topic_status(tenant_id, topic_id, security, None, TopicStatus::Closed)
            .await
    }

    #[instrument(skip(self, security, context))]
    pub async fn close_topic_with_audience_context(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
        context: PortContext,
    ) -> ForumResult<()> {
        self.moderate_topic_status(
            tenant_id,
            topic_id,
            security,
            Some(context),
            TopicStatus::Closed,
        )
        .await
    }

    #[instrument(skip(self, security))]
    pub async fn reopen_topic(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<()> {
        self.moderate_topic_status(tenant_id, topic_id, security, None, TopicStatus::Open)
            .await
    }

    #[instrument(skip(self, security, context))]
    pub async fn reopen_topic_with_audience_context(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
        context: PortContext,
    ) -> ForumResult<()> {
        self.moderate_topic_status(
            tenant_id,
            topic_id,
            security,
            Some(context),
            TopicStatus::Open,
        )
        .await
    }

    #[instrument(skip(self, security))]
    pub async fn archive_topic(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<()> {
        self.moderate_topic_status(tenant_id, topic_id, security, None, TopicStatus::Archived)
            .await
    }

    #[instrument(skip(self, security, context))]
    pub async fn archive_topic_with_audience_context(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
        context: PortContext,
    ) -> ForumResult<()> {
        self.moderate_topic_status(
            tenant_id,
            topic_id,
            security,
            Some(context),
            TopicStatus::Archived,
        )
        .await
    }

    async fn set_topic_pinned(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
        context: Option<PortContext>,
        pinned: bool,
    ) -> ForumResult<()> {
        let txn = self.db.begin().await?;
        // Audience is re-evaluated inside the write transaction under the
        // category-tree lock: a policy change committed between a
        // pre-transaction check and this write must not slip through.
        lock_category_tree_in_tx(&txn, tenant_id).await?;
        self.audience
            .require_topic_in_tx(&txn, tenant_id, topic_id, &security, context)
            .await?;
        let topic = TopicService::find_topic_for_update_in_tx(
            &txn,
            super::storage_scope(tenant_id)?,
            topic_id,
        )
        .await?;
        match topic.status {
            TopicStatus::Archived => return Err(ForumError::TopicArchived),
            TopicStatus::Pending => return Err(ForumError::TopicAwaitingModeration),
            TopicStatus::Open | TopicStatus::Closed => {}
        }
        if topic.is_pinned == pinned {
            // Idempotent no-op: do not emit a duplicate pinned event or
            // projection invalidation for a state the topic already has.
            txn.commit().await?;
            return Ok(());
        }
        TopicService::set_pinned_in_tx(
            &txn,
            crate::services::storage_scope(tenant_id)?,
            topic_id,
            pinned,
        )
        .await?;
        self.event_bus
            .publish_in_tx(
                &txn,
                tenant_id,
                security.user_id,
                DomainEvent::ForumTopicPinned {
                    topic_id,
                    is_pinned: pinned,
                    moderator_id: security.user_id,
                },
            )
            .await?;
        publish_forum_topic_projection_in_tx(
            &self.event_bus,
            &txn,
            crate::services::storage_scope(tenant_id)?,
            security.user_id,
            topic_id,
        )
        .await?;
        txn.commit().await?;
        Ok(())
    }

    async fn moderate_topic_status(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
        context: Option<PortContext>,
        target: TopicStatus,
    ) -> ForumResult<()> {
        self.update_topic_status(tenant_id, topic_id, security, context, target)
            .await
    }

    async fn update_topic_status(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
        context: Option<PortContext>,
        target: TopicStatus,
    ) -> ForumResult<()> {
        let txn = self.db.begin().await?;
        // Match create/delete lock order: category scope precedes topic row.
        // Archiving changes both category counts and all thread author stats.
        lock_category_tree_in_tx(&txn, tenant_id).await?;
        // Audience is evaluated inside the write transaction (see
        // `set_topic_pinned` for the rationale).
        self.audience
            .require_topic_in_tx(&txn, tenant_id, topic_id, &security, context)
            .await?;
        let topic = TopicService::find_topic_for_update_in_tx(
            &txn,
            super::storage_scope(tenant_id)?,
            topic_id,
        )
        .await?;
        let current = topic.status;
        current.validate_transition(&target)?;

        // Pending topics already contribute to authored/category topic counts
        // while their first publication is withheld. Restoring an archived
        // topic re-enters the counters. The append-only owner journal
        // distinguishes a rejected pending topic from a previously published
        // archived topic, so only the first-ever public appearance notifies.
        let first_publication = target == TopicStatus::Open
            && !was_published_before_in_tx(
                &txn,
                super::storage_scope(tenant_id)?,
                "topic",
                topic_id,
            )
            .await?;
        let restores_counted_topic =
            current == TopicStatus::Archived && target == TopicStatus::Open;
        let archives_counted_topic =
            current != TopicStatus::Archived && target == TopicStatus::Archived;

        let old_status = current.to_string();
        let new_status = target.to_string();

        TopicService::set_status_in_tx(
            &txn,
            crate::services::storage_scope(tenant_id)?,
            topic_id,
            target,
        )
        .await?;
        if archives_counted_topic || restores_counted_topic {
            // Topic.reply_count counts approved replies even while archived.
            // Category.reply_count and user statistics only count replies in
            // non-archived topics; undo/redo the whole thread contribution.
            let sign = if archives_counted_topic { -1 } else { 1 };
            let reply_delta = topic.reply_count.checked_mul(sign).ok_or_else(|| {
                ForumError::Validation("Forum topic reply counter delta overflow".to_string())
            })?;
            CategoryService::adjust_counters_in_tx(
                &txn,
                crate::services::storage_scope(tenant_id)?,
                topic.category_id,
                sign,
                reply_delta,
            )
            .await?;
            UserStatsService::reconcile_topic_thread_user_stats_in_tx(
                &txn,
                tenant_id,
                topic_id,
                topic.author_id,
                None,
            )
            .await?;
        }
        self.event_bus
            .publish_in_tx(
                &txn,
                tenant_id,
                security.user_id,
                DomainEvent::ForumTopicStatusChanged {
                    topic_id,
                    old_status,
                    new_status: new_status.clone(),
                    moderator_id: security.user_id,
                },
            )
            .await?;
        if first_publication {
            // Held topics do not emit `ForumTopicCreated` until their first
            // public transition, including an archive restore after rejection.
            // The primary translation was created with the topic and provides
            // the same locale as direct publication.
            let locale = forum_topic_translation::Entity::find()
                .filter(forum_topic_translation::Column::TenantId.eq(tenant_id))
                .filter(forum_topic_translation::Column::TopicId.eq(topic_id))
                .order_by_asc(forum_topic_translation::Column::CreatedAt)
                .one(&txn)
                .await?
                .ok_or(ForumError::TopicNotFound(topic_id))?
                .locale;
            self.event_bus
                .publish_in_tx(
                    &txn,
                    tenant_id,
                    topic.author_id,
                    DomainEvent::ForumTopicCreated {
                        topic_id,
                        category_id: topic.category_id,
                        author_id: topic.author_id,
                        locale,
                    },
                )
                .await?;
        }
        if archives_counted_topic || restores_counted_topic {
            publish_forum_category_projection_in_tx(
                &self.event_bus,
                &txn,
                crate::services::storage_scope(tenant_id)?,
                security.user_id,
                topic.category_id,
            )
            .await?;
        }
        publish_forum_topic_projection_in_tx(
            &self.event_bus,
            &txn,
            crate::services::storage_scope(tenant_id)?,
            security.user_id,
            topic_id,
        )
        .await?;
        txn.commit().await?;
        Ok(())
    }

    #[instrument(skip(self, security))]
    pub async fn approve_reply(
        &self,
        tenant_id: Uuid,
        reply_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<()> {
        self.moderate_reply_status(
            tenant_id,
            reply_id,
            topic_id,
            security,
            None,
            ReplyStatus::Approved,
        )
        .await
    }

    #[instrument(skip(self, security, context))]
    pub async fn approve_reply_with_audience_context(
        &self,
        tenant_id: Uuid,
        reply_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
        context: PortContext,
    ) -> ForumResult<()> {
        self.moderate_reply_status(
            tenant_id,
            reply_id,
            topic_id,
            security,
            Some(context),
            ReplyStatus::Approved,
        )
        .await
    }

    #[instrument(skip(self, security))]
    pub async fn reject_reply(
        &self,
        tenant_id: Uuid,
        reply_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<()> {
        self.moderate_reply_status(
            tenant_id,
            reply_id,
            topic_id,
            security,
            None,
            ReplyStatus::Rejected,
        )
        .await
    }

    #[instrument(skip(self, security, context))]
    pub async fn reject_reply_with_audience_context(
        &self,
        tenant_id: Uuid,
        reply_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
        context: PortContext,
    ) -> ForumResult<()> {
        self.moderate_reply_status(
            tenant_id,
            reply_id,
            topic_id,
            security,
            Some(context),
            ReplyStatus::Rejected,
        )
        .await
    }

    #[instrument(skip(self, security))]
    pub async fn hide_reply(
        &self,
        tenant_id: Uuid,
        reply_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<()> {
        self.moderate_reply_status(
            tenant_id,
            reply_id,
            topic_id,
            security,
            None,
            ReplyStatus::Hidden,
        )
        .await
    }

    #[instrument(skip(self, security, context))]
    pub async fn hide_reply_with_audience_context(
        &self,
        tenant_id: Uuid,
        reply_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
        context: PortContext,
    ) -> ForumResult<()> {
        self.moderate_reply_status(
            tenant_id,
            reply_id,
            topic_id,
            security,
            Some(context),
            ReplyStatus::Hidden,
        )
        .await
    }

    #[instrument(skip(self, security))]
    pub async fn lock_topic(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<()> {
        self.set_topic_locked(tenant_id, topic_id, security, None, true)
            .await
    }

    #[instrument(skip(self, security, context))]
    pub async fn lock_topic_with_audience_context(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
        context: PortContext,
    ) -> ForumResult<()> {
        self.set_topic_locked(tenant_id, topic_id, security, Some(context), true)
            .await
    }

    #[instrument(skip(self, security))]
    pub async fn unlock_topic(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<()> {
        self.set_topic_locked(tenant_id, topic_id, security, None, false)
            .await
    }

    #[instrument(skip(self, security, context))]
    pub async fn unlock_topic_with_audience_context(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
        context: PortContext,
    ) -> ForumResult<()> {
        self.set_topic_locked(tenant_id, topic_id, security, Some(context), false)
            .await
    }

    #[instrument(skip(self, security))]
    pub async fn mark_solution(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        reply_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<()> {
        self.mark_solution_with_optional_audience_context(
            tenant_id, topic_id, reply_id, security, None,
        )
        .await
    }

    #[instrument(skip(self, security, context))]
    pub async fn mark_solution_with_audience_context(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        reply_id: Uuid,
        security: SecurityContext,
        context: PortContext,
    ) -> ForumResult<()> {
        self.mark_solution_with_optional_audience_context(
            tenant_id,
            topic_id,
            reply_id,
            security,
            Some(context),
        )
        .await
    }

    #[instrument(skip(self, security))]
    pub async fn clear_solution(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<()> {
        self.clear_solution_with_optional_audience_context(
            tenant_id, topic_id, security, None, None,
        )
        .await
        .map(|_| ())
    }

    #[instrument(skip(self, security, context))]
    pub async fn clear_solution_with_audience_context(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
        context: PortContext,
    ) -> ForumResult<()> {
        self.clear_solution_with_optional_audience_context(
            tenant_id,
            topic_id,
            security,
            Some(context),
            None,
        )
        .await
        .map(|_| ())
    }

    /// Clear the answer the reader actually saw, not a concurrent replacement.
    #[instrument(skip(self, security, context))]
    pub async fn clear_solution_if_current_with_audience_context(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        expected_reply_id: Uuid,
        security: SecurityContext,
        context: PortContext,
    ) -> ForumResult<bool> {
        self.clear_solution_with_optional_audience_context(
            tenant_id,
            topic_id,
            security,
            Some(context),
            Some(expected_reply_id),
        )
        .await
    }

    async fn moderate_reply_status(
        &self,
        tenant_id: Uuid,
        reply_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
        context: Option<PortContext>,
        target: ReplyStatus,
    ) -> ForumResult<()> {
        self.update_reply_status(tenant_id, reply_id, topic_id, security, context, target)
            .await
    }

    async fn set_topic_locked(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
        context: Option<PortContext>,
        locked: bool,
    ) -> ForumResult<()> {
        let txn = self.db.begin().await?;
        // Audience is evaluated inside the write transaction (see
        // `set_topic_pinned` for the rationale).
        lock_category_tree_in_tx(&txn, tenant_id).await?;
        self.audience
            .require_topic_in_tx(&txn, tenant_id, topic_id, &security, context)
            .await?;
        let topic = TopicService::find_topic_for_update_in_tx(
            &txn,
            super::storage_scope(tenant_id)?,
            topic_id,
        )
        .await?;
        match topic.status {
            TopicStatus::Archived => return Err(ForumError::TopicArchived),
            TopicStatus::Pending => return Err(ForumError::TopicAwaitingModeration),
            TopicStatus::Open | TopicStatus::Closed => {}
        }
        if topic.is_locked == locked {
            txn.commit().await?;
            return Ok(());
        }
        TopicService::set_locked_in_tx(
            &txn,
            crate::services::storage_scope(tenant_id)?,
            topic_id,
            locked,
        )
        .await?;
        publish_forum_topic_projection_in_tx(
            &self.event_bus,
            &txn,
            crate::services::storage_scope(tenant_id)?,
            security.user_id,
            topic_id,
        )
        .await?;
        txn.commit().await?;
        Ok(())
    }

    async fn mark_solution_with_optional_audience_context(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        reply_id: Uuid,
        security: SecurityContext,
        context: Option<PortContext>,
    ) -> ForumResult<()> {
        let storage = super::storage_scope(tenant_id)?;
        let txn = rustok_api::bound_table::begin_storage_write(&self.db).await?;
        // Match the moderation lock order: the category tree precedes the
        // topic row and the solution scopes. Audience is evaluated inside
        // this transaction (see `set_topic_pinned`), so an audience change
        // committed between a pre-transaction check and this write cannot
        // slip through.
        lock_category_tree_in_tx(&txn, tenant_id).await?;
        let locked_topic = TopicService::find_topic_for_update_in_tx(
            &txn,
            super::storage_scope(tenant_id)?,
            topic_id,
        )
        .await?;
        if is_exact_topic_author(&security, locked_topic.author_id) {
            // The author path is an owned update, not an identity-only
            // bypass: a user whose forum role was revoked must not keep
            // solution control over old topics.
            enforce_solution_author_scope(&security, locked_topic.author_id)?;
        } else {
            self.audience
                .require_topic_in_tx(&txn, tenant_id, topic_id, &security, context)
                .await?;
        }
        if locked_topic.status == TopicStatus::Archived {
            // Solutions on archived (including soft-deleted) threads are
            // invisible to every reader, so marking one would only move the
            // author's solution counter for unreachable content.
            return Err(ForumError::TopicArchived);
        }
        lock_topic_solution_scopes_in_tx(&txn, storage, &[topic_id]).await?;
        let reply = ReplyService::find_reply_for_update_in_tx(&txn, storage, reply_id).await?;
        if reply.topic_id != topic_id {
            return Err(ForumError::Validation(
                "Reply belongs to another topic".to_string(),
            ));
        }
        if reply.status != ReplyStatus::Approved {
            return Err(ForumError::Validation(
                "Only approved replies can be marked as solutions".to_string(),
            ));
        }

        let previous_solution_reply_id = storage
            .rows::<forum_solution::Entity>()
            .filter(forum_solution::Column::TopicId.eq(topic_id))
            .one(&txn)
            .await?
            .map(|solution| solution.reply_id);
        // An admitted replay is not a new moderation decision. Preserve the
        // original marker and timestamp, and do not emit journal or Search work.
        if previous_solution_reply_id == Some(reply_id) {
            txn.commit().await?;
            return Ok(());
        }
        let previous_solution_author_id =
            if let Some(previous_reply_id) = previous_solution_reply_id {
                ReplyService::find_reply_in_tx(&txn, storage, previous_reply_id)
                    .await?
                    .author_id
            } else {
                None
            };
        let removed = forum_solution::Entity::delete_many()
            .filter(storage.predicate::<forum_solution::Entity>())
            .filter(forum_solution::Column::TopicId.eq(topic_id))
            .exec(&txn)
            .await?;
        if removed.rows_affected != u64::from(previous_solution_reply_id.is_some()) {
            return Err(ForumError::Validation(
                "Accepted solution changed during replacement".into(),
            ));
        }
        storage
            .insert_on::<forum_solution::Entity>(
                &txn,
                [forum_solution::Model {
                    topic_id,
                    reply_id,
                    marked_by_user_id: security.user_id,
                    marked_at: Utc::now().into(),
                }],
            )
            .await?;
        // Moving the accepted marker between replies by one author does
        // not change that author's count. Do not write a fictitious -1/+1.
        if previous_solution_author_id != reply.author_id {
            UserStatsService::adjust_solution_count_in_tx(
                &txn,
                tenant_id,
                previous_solution_author_id,
                -1,
            )
            .await?;
            UserStatsService::adjust_solution_count_in_tx(&txn, tenant_id, reply.author_id, 1)
                .await?;
        }
        publish_forum_topic_projection_in_tx(
            &self.event_bus,
            &txn,
            storage,
            security.user_id,
            topic_id,
        )
        .await?;
        txn.commit().await?;
        Ok(())
    }

    async fn clear_solution_with_optional_audience_context(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
        context: Option<PortContext>,
        expected_reply_id: Option<Uuid>,
    ) -> ForumResult<bool> {
        let storage = super::storage_scope(tenant_id)?;
        let txn = rustok_api::bound_table::begin_storage_write(&self.db).await?;
        // Match the moderation lock order: the category tree precedes the
        // topic row and the solution scopes. Audience is evaluated inside
        // this transaction (see `set_topic_pinned`), so an audience change
        // committed between a pre-transaction check and this write cannot
        // slip through.
        lock_category_tree_in_tx(&txn, tenant_id).await?;
        let locked_topic = TopicService::find_topic_for_update_in_tx(
            &txn,
            super::storage_scope(tenant_id)?,
            topic_id,
        )
        .await?;
        if is_exact_topic_author(&security, locked_topic.author_id) {
            // The author path is an owned update, not an identity-only
            // bypass: a user whose forum role was revoked must not keep
            // solution control over old topics.
            enforce_solution_author_scope(&security, locked_topic.author_id)?;
        } else {
            self.audience
                .require_topic_in_tx(&txn, tenant_id, topic_id, &security, context)
                .await?;
        }
        if locked_topic.status == TopicStatus::Archived {
            return Err(ForumError::TopicArchived);
        }
        lock_topic_solution_scopes_in_tx(&txn, storage, &[topic_id]).await?;
        let solution = storage
            .rows::<forum_solution::Entity>()
            .filter(forum_solution::Column::TopicId.eq(topic_id))
            .one(&txn)
            .await?;
        let Some(solution) = solution else {
            // Already clear: no statistics mutation or invalidation.
            txn.commit().await?;
            return Ok(true);
        };
        if expected_reply_id.is_some_and(|expected| expected != solution.reply_id) {
            txn.commit().await?;
            return Ok(false);
        }
        let solution_author_id = ReplyService::find_reply_in_tx(&txn, storage, solution.reply_id)
            .await?
            .author_id;
        let removed = forum_solution::Entity::delete_many()
            .filter(storage.predicate::<forum_solution::Entity>())
            .filter(forum_solution::Column::TopicId.eq(topic_id))
            .exec(&txn)
            .await?;
        if removed.rows_affected != 1 {
            return Err(ForumError::Validation(
                "Accepted solution changed during removal".into(),
            ));
        }
        UserStatsService::adjust_solution_count_in_tx(&txn, tenant_id, solution_author_id, -1)
            .await?;
        publish_forum_topic_projection_in_tx(
            &self.event_bus,
            &txn,
            storage,
            security.user_id,
            topic_id,
        )
        .await?;
        txn.commit().await?;
        Ok(true)
    }

    async fn update_reply_status(
        &self,
        tenant_id: Uuid,
        reply_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
        context: Option<PortContext>,
        target: ReplyStatus,
    ) -> ForumResult<()> {
        let txn = self.db.begin().await?;
        // Topic archive and reply moderation both adjust category counters.
        // Acquire the tenant category lock before the topic row in both paths.
        lock_category_tree_in_tx(&txn, tenant_id).await?;
        // Audience is evaluated inside the write transaction (see
        // `set_topic_pinned` for the rationale).
        self.audience
            .require_reply_in_tx(&txn, tenant_id, reply_id, topic_id, &security, context)
            .await?;
        let topic = TopicService::find_topic_for_update_in_tx(
            &txn,
            super::storage_scope(tenant_id)?,
            topic_id,
        )
        .await?;
        lock_topic_solution_scopes_in_tx(
            &txn,
            crate::services::storage_scope(tenant_id)?,
            &[topic_id],
        )
        .await?;
        if topic.status == TopicStatus::Archived {
            // An archived topic (including a soft-deleted thread) is terminal:
            // status changes of its replies would move reply counters for
            // content that is invisible everywhere but suspended moderation
            // views.
            return Err(ForumError::TopicArchived);
        }
        // A topic may re-enter pre-moderation after replies were submitted.
        // Do not admit a reply (or its first-publication event) while its
        // parent is still held. Reject/hide remain valid moderation actions.
        if topic.status == TopicStatus::Pending && target == ReplyStatus::Approved {
            return Err(ForumError::TopicAwaitingModeration);
        }
        let reply = ReplyService::find_reply_for_update_in_tx(
            &txn,
            crate::services::storage_scope(tenant_id)?,
            reply_id,
        )
        .await?;
        if reply.topic_id != topic_id {
            return Err(ForumError::Validation(
                "Reply belongs to another topic".to_string(),
            ));
        }
        let current = reply.status;
        current.validate_transition(&target)?;

        let became_public = current != ReplyStatus::Approved && target == ReplyStatus::Approved;
        let stopped_being_public =
            current == ReplyStatus::Approved && target != ReplyStatus::Approved;
        // A Rejected or Hidden reply may have been public previously. Read
        // the canonical append-only journal before updating the row (and
        // before its status-change trigger records the new Approved state).
        let first_public_appearance = became_public
            && !was_published_before_in_tx(
                &txn,
                super::storage_scope(tenant_id)?,
                "reply",
                reply_id,
            )
            .await?;
        let old_status = current.to_string();
        let new_status = target.to_string();

        ReplyService::set_status_in_tx(
            &txn,
            crate::services::storage_scope(tenant_id)?,
            reply_id,
            target,
        )
        .await?;

        if became_public {
            // First (or renewed) public appearance subscribes the author as a
            // participant. The helper never overwrites an explicit row, so a
            // cleared (`Normal`) or muted subscription survives re-approval.
            crate::services::subscription::auto_subscribe::auto_subscribe_reply_participant_in_tx(
                &txn,
                super::storage_scope(tenant_id)?,
                topic_id,
                reply.author_id,
            )
            .await?;
        }

        let changed_category_id = if became_public || stopped_being_public {
            Some(
                super::reply_publication::apply_publication_change_in_tx(
                    &txn,
                    crate::services::storage_scope(tenant_id)?,
                    &reply,
                    became_public,
                )
                .await?,
            )
        } else {
            None
        };

        self.event_bus
            .publish_in_tx(
                &txn,
                tenant_id,
                security.user_id,
                DomainEvent::ForumReplyStatusChanged {
                    reply_id,
                    topic_id,
                    old_status,
                    new_status,
                    moderator_id: security.user_id,
                },
            )
            .await?;

        if first_public_appearance {
            super::reply_publication::publish_topic_replied_in_tx(
                &self.event_bus,
                &txn,
                crate::services::storage_scope(tenant_id)?,
                topic_id,
                reply_id,
            )
            .await?;
        }
        if let Some(category_id) = changed_category_id {
            publish_forum_category_projection_in_tx(
                &self.event_bus,
                &txn,
                crate::services::storage_scope(tenant_id)?,
                security.user_id,
                category_id,
            )
            .await?;
        }
        if changed_category_id.is_some() {
            publish_forum_topic_projection_in_tx(
                &self.event_bus,
                &txn,
                crate::services::storage_scope(tenant_id)?,
                security.user_id,
                topic_id,
            )
            .await?;
        }

        txn.commit().await?;
        Ok(())
    }
}

fn enforce_solution_author_scope(
    security: &SecurityContext,
    author_id: Option<Uuid>,
) -> ForumResult<()> {
    enforce_owned_scope(
        security,
        rustok_api::Resource::ForumTopics,
        rustok_api::Action::Update,
        author_id,
    )
}

fn is_exact_topic_author(security: &SecurityContext, topic_author_id: Option<Uuid>) -> bool {
    topic_author_id.is_some() && security.user_id == topic_author_id
}

/// Checks immutable Forum-owned creation/status events, not the prunable host
/// delivery outbox. Called while the parent topic row is locked, before the
/// state change, so concurrent moderation cannot emit duplicate first-public
/// events for the same subject.
async fn was_published_before_in_tx(
    txn: &DatabaseTransaction,
    storage: rustok_api::StorageScope,
    aggregate_type: &'static str,
    aggregate_id: Uuid,
) -> ForumResult<bool> {
    use rustok_api::bound_table::PARTITION;
    if !matches!(aggregate_type, "topic" | "reply") {
        return Err(ForumError::Validation(
            "Unsupported Forum publication aggregate type".to_string(),
        ));
    }
    let statement = match txn.get_database_backend() {
        DatabaseBackend::Postgres => Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            format!(
                r#"
            SELECT (CASE WHEN EXISTS (
                SELECT 1
                FROM forum_domain_events
                WHERE {PARTITION} = $1
                  AND aggregate_type = $2
                  AND aggregate_id = $3
                  AND (
                    (event_type = 'forum.topic.created'
                        AND payload->>'status' IN ('open', 'closed'))
                    OR (event_type = 'forum.topic.status_changed'
                        AND payload->>'new_status' = 'open')
                    OR (event_type = 'forum.reply.created'
                        AND payload->>'status' = 'approved')
                    OR (event_type = 'forum.reply.status_changed'
                        AND payload->>'new_status' = 'approved')
                  )
            ) THEN 1 ELSE 0 END)::BIGINT AS value
            "#
            ),
            vec![
                storage.for_adapter().into(),
                aggregate_type.into(),
                aggregate_id.into(),
            ],
        ),
        DatabaseBackend::Sqlite => Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            format!(
                r#"
            SELECT CAST(CASE WHEN EXISTS (
                SELECT 1
                FROM forum_domain_events
                WHERE {PARTITION} = ?1
                  AND aggregate_type = ?2
                  AND aggregate_id = ?3
                  AND (
                    (event_type = 'forum.topic.created'
                        AND json_extract(payload, '$.status') IN ('open', 'closed'))
                    OR (event_type = 'forum.topic.status_changed'
                        AND json_extract(payload, '$.new_status') = 'open')
                    OR (event_type = 'forum.reply.created'
                        AND json_extract(payload, '$.status') = 'approved')
                    OR (event_type = 'forum.reply.status_changed'
                        AND json_extract(payload, '$.new_status') = 'approved')
                  )
            ) THEN 1 ELSE 0 END AS INTEGER) AS value
            "#
            ),
            vec![
                storage.for_adapter().into(),
                aggregate_type.into(),
                aggregate_id.into(),
            ],
        ),
        backend => {
            return Err(ForumError::Validation(format!(
                "Forum publication history does not support database backend {backend:?}"
            )));
        }
    };
    let row = txn.query_one_raw(statement).await?.ok_or_else(|| {
        ForumError::Validation("Forum publication history query returned no row".to_string())
    })?;
    let published: i64 = row.try_get("", "value")?;
    Ok(published != 0)
}
