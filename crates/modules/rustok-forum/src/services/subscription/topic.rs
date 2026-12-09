use std::collections::HashMap;

use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, EntityTrait, QueryFilter, TransactionTrait,
};
use tracing::instrument;
use uuid::Uuid;

use rustok_api::{Action, PortContext, Resource};
use rustok_core::SecurityContext;

use crate::dto::{
    ForumSubscriptionResponse, ForumSubscriptionTargetType, UpdateForumSubscriptionInput,
};
use crate::entities::forum_topic_subscription;
use crate::error::{ForumError, ForumResult};
use crate::services::category_audience::lock_category_tree_in_tx;
use crate::services::rbac::enforce_scope;
use crate::services::topic_subscription_lock::{
    lock_active_topic_subscription_write_in_tx, lock_topic_subscription_scopes_in_tx,
};
use crate::services::topic_write_audience::{
    topic_write_audience_allows, topic_write_audience_allows_in_tx,
};
use crate::subscription::ForumSubscriptionLevel;

use super::SubscriptionService;
use super::helpers::{
    INITIAL_REVISION, ensure_revision_update, implicit_response, next_revision,
    require_authenticated_user, resolve_preferences, topic_response, validate_expected_revision,
    validate_new_revision,
};

impl SubscriptionService {
    #[instrument(skip(self, security, context))]
    pub async fn set_topic_subscription(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
        context: PortContext,
    ) -> ForumResult<()> {
        self.update_topic_subscription(
            tenant_id,
            topic_id,
            security,
            context,
            UpdateForumSubscriptionInput::watching(),
        )
        .await?;
        Ok(())
    }

    #[instrument(skip(self, security))]
    pub async fn clear_topic_subscription(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<()> {
        enforce_scope(&security, Resource::ForumTopics, Action::Read)?;
        let user_id = require_authenticated_user(&security)?;
        // A blind clear resets only the caller's existing row to Normal.
        // Decide whether that row exists inside the writer transaction: an
        // auto-subscribe may have inserted it, or a merge may have moved it,
        // while this operation was waiting for the owner scopes.
        self.write_topic_subscription(
            tenant_id,
            topic_id,
            user_id,
            None,
            UpdateForumSubscriptionInput {
                level: ForumSubscriptionLevel::Normal,
                notify_mentions: None,
                notify_replies: None,
                notify_new_topics: None,
                digest_mode: None,
                expected_revision: None,
            },
        )
        .await?;
        Ok(())
    }

    #[instrument(skip(self, security, context))]
    pub async fn get_topic_subscription(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
        context: PortContext,
    ) -> ForumResult<ForumSubscriptionResponse> {
        if tenant_id.is_nil() {
            return Err(ForumError::Validation(
                "Tenant ID must not be nil".to_string(),
            ));
        }
        if topic_id.is_nil() {
            return Err(ForumError::Validation(
                "Topic ID must not be nil".to_string(),
            ));
        }
        enforce_scope(&security, Resource::ForumTopics, Action::Read)?;
        let user_id = require_authenticated_user(&security)?;
        if !topic_write_audience_allows(
            &self.db,
            self.audience_facts.clone(),
            self.taxonomy_port.clone(),
            tenant_id,
            topic_id,
            &security,
            context,
        )
        .await?
        {
            return Err(ForumError::TopicNotFound(topic_id));
        }
        Ok(
            match self
                .find_topic_subscription(tenant_id, topic_id, user_id)
                .await?
            {
                Some(model) => topic_response(model),
                None => implicit_response(
                    tenant_id,
                    ForumSubscriptionTargetType::Topic,
                    topic_id,
                    user_id,
                ),
            },
        )
    }

    /// Writes the caller's topic subscription after the owner audience gate allows the
    /// topic. Missing and audience-denied topics both return `TopicNotFound`.
    #[instrument(skip(self, security, context, input))]
    pub async fn update_topic_subscription(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
        context: PortContext,
        input: UpdateForumSubscriptionInput,
    ) -> ForumResult<ForumSubscriptionResponse> {
        if tenant_id.is_nil() {
            return Err(ForumError::Validation(
                "Tenant ID must not be nil".to_string(),
            ));
        }
        if topic_id.is_nil() {
            return Err(ForumError::Validation(
                "Topic ID must not be nil".to_string(),
            ));
        }
        enforce_scope(&security, Resource::ForumTopics, Action::Read)?;
        let user_id = require_authenticated_user(&security)?;
        self.write_topic_subscription(
            tenant_id,
            topic_id,
            user_id,
            Some((security, context)),
            input,
        )
        .await
    }

    /// Persists the subscription row. Set/update authorizes on transaction-scoped
    /// Forum policy rows while holding the category-tree writer lock. Blind
    /// clear needs no audience gate and may run after topic archival. The
    /// database permits only the same-row Normal reset on an archived target;
    /// it still rejects new subscriptions and arbitrary preference changes.
    async fn write_topic_subscription(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        user_id: Uuid,
        audience: Option<(SecurityContext, PortContext)>,
        input: UpdateForumSubscriptionInput,
    ) -> ForumResult<ForumSubscriptionResponse> {
        let preferences = resolve_preferences(&input)?;
        let txn = self.db.begin().await?;
        // Auto-subscription, structural writes and policy changes share the
        // category-tree scope. Take it before the subscription scope even
        // for blind clears; a clear does not need to authorize the topic.
        lock_category_tree_in_tx(&txn, tenant_id).await?;
        let clear_only = audience.is_none();
        if let Some((security, context)) = audience {
            if !topic_write_audience_allows_in_tx(
                &self.db,
                &txn,
                self.audience_facts.clone(),
                self.taxonomy_port.clone(),
                tenant_id,
                topic_id,
                &security,
                context,
            )
            .await?
            {
                return Err(ForumError::TopicNotFound(topic_id));
            }
            lock_active_topic_subscription_write_in_tx(&txn, tenant_id, topic_id).await?;
        }
        lock_topic_subscription_scopes_in_tx(&txn, tenant_id, &[topic_id]).await?;
        let existing = forum_topic_subscription::Entity::find()
            .filter(forum_topic_subscription::Column::TenantId.eq(tenant_id))
            .filter(forum_topic_subscription::Column::TopicId.eq(topic_id))
            .filter(forum_topic_subscription::Column::UserId.eq(user_id))
            .one(&txn)
            .await?;
        let now = Utc::now();

        let model = match existing {
            Some(existing) => {
                validate_expected_revision(input.expected_revision, existing.revision)?;
                let previous_revision = existing.revision;
                let next_revision = next_revision(previous_revision)?;
                let result = forum_topic_subscription::Entity::update_many()
                    .filter(forum_topic_subscription::Column::TenantId.eq(tenant_id))
                    .filter(forum_topic_subscription::Column::TopicId.eq(topic_id))
                    .filter(forum_topic_subscription::Column::UserId.eq(user_id))
                    .filter(forum_topic_subscription::Column::Revision.eq(previous_revision))
                    .set(forum_topic_subscription::ActiveModel {
                        level: Set(input.level),
                        notify_mentions: Set(preferences.notify_mentions),
                        notify_replies: Set(preferences.notify_replies),
                        notify_new_topics: Set(preferences.notify_new_topics),
                        digest_mode: Set(preferences.digest_mode),
                        revision: Set(next_revision),
                        updated_at: Set(now.into()),
                        ..Default::default()
                    })
                    .exec(&txn)
                    .await?;
                ensure_revision_update(result.rows_affected)?;
                forum_topic_subscription::Entity::find()
                    .filter(forum_topic_subscription::Column::TenantId.eq(tenant_id))
                    .filter(forum_topic_subscription::Column::TopicId.eq(topic_id))
                    .filter(forum_topic_subscription::Column::UserId.eq(user_id))
                    .one(&txn)
                    .await?
                    .ok_or_else(|| {
                        ForumError::Validation(
                            "Forum topic subscription disappeared during update".to_string(),
                        )
                    })?
            }
            None if clear_only => {
                txn.commit().await?;
                return Ok(implicit_response(
                    tenant_id,
                    ForumSubscriptionTargetType::Topic,
                    topic_id,
                    user_id,
                ));
            }
            None => {
                validate_new_revision(input.expected_revision)?;
                forum_topic_subscription::ActiveModel {
                    topic_id: Set(topic_id),
                    user_id: Set(user_id),
                    tenant_id: Set(tenant_id),
                    level: Set(input.level),
                    notify_mentions: Set(preferences.notify_mentions),
                    notify_replies: Set(preferences.notify_replies),
                    notify_new_topics: Set(preferences.notify_new_topics),
                    digest_mode: Set(preferences.digest_mode),
                    last_notified_at: Set(None),
                    revision: Set(INITIAL_REVISION),
                    created_at: Set(now.into()),
                    updated_at: Set(now.into()),
                }
                .insert(&txn)
                .await?
            }
        };
        txn.commit().await?;
        Ok(topic_response(model))
    }

    pub async fn topic_subscription_flags(
        &self,
        tenant_id: Uuid,
        topic_ids: &[Uuid],
        user_id: Option<Uuid>,
    ) -> ForumResult<HashMap<Uuid, bool>> {
        let Some(user_id) = user_id else {
            return Ok(HashMap::new());
        };
        if topic_ids.is_empty() {
            return Ok(HashMap::new());
        }
        Ok(forum_topic_subscription::Entity::find()
            .filter(forum_topic_subscription::Column::TenantId.eq(tenant_id))
            .filter(forum_topic_subscription::Column::UserId.eq(user_id))
            .filter(forum_topic_subscription::Column::TopicId.is_in(topic_ids.to_vec()))
            .all(&self.db)
            .await?
            .into_iter()
            .map(|subscription| {
                (
                    subscription.topic_id,
                    subscription.level.is_explicitly_subscribed(),
                )
            })
            .collect())
    }

    async fn find_topic_subscription(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        user_id: Uuid,
    ) -> ForumResult<Option<forum_topic_subscription::Model>> {
        Ok(forum_topic_subscription::Entity::find()
            .filter(forum_topic_subscription::Column::TenantId.eq(tenant_id))
            .filter(forum_topic_subscription::Column::TopicId.eq(topic_id))
            .filter(forum_topic_subscription::Column::UserId.eq(user_id))
            .one(&self.db)
            .await?)
    }
}
