use rustok_api::StorageScope;
use std::collections::HashMap;

use chrono::Utc;
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, TransactionTrait,
};
use tracing::instrument;
use uuid::Uuid;

use rustok_api::{Action, PortContext, Resource};
use rustok_core::SecurityContext;

use crate::dto::{
    ForumSubscriptionResponse, ForumSubscriptionTargetType, UpdateForumSubscriptionInput,
};
use crate::entities::forum_category_subscription;
use crate::error::{ForumError, ForumResult};
use crate::services::category_audience_visibility::{
    ForumCategoryAudienceViewer, ForumCategoryAudienceVisibilityService,
};
use crate::services::rbac::enforce_scope;
use crate::subscription::ForumSubscriptionLevel;

use super::SubscriptionService;
use super::helpers::{
    INITIAL_REVISION, category_response, ensure_revision_update, implicit_response, next_revision,
    require_authenticated_user, resolve_preferences, validate_expected_revision,
    validate_new_revision,
};

impl SubscriptionService {
    #[instrument(skip(self, security, context))]
    pub async fn set_category_subscription(
        &self,
        storage: StorageScope,
        category_id: Uuid,
        security: SecurityContext,
        context: PortContext,
    ) -> ForumResult<()> {
        self.update_category_subscription(
            storage,
            category_id,
            security,
            context,
            UpdateForumSubscriptionInput::watching(),
        )
        .await?;
        Ok(())
    }

    #[instrument(skip(self, security, context))]
    pub async fn clear_category_subscription(
        &self,
        storage: StorageScope,
        category_id: Uuid,
        security: SecurityContext,
        context: PortContext,
    ) -> ForumResult<()> {
        // Keep the existing category audience requirement, even for a no-op,
        // and decide whether a subscription exists only under the writer lock.
        self.write_category_subscription(
            storage,
            category_id,
            security,
            context,
            UpdateForumSubscriptionInput {
                level: ForumSubscriptionLevel::Normal,
                notify_mentions: None,
                notify_replies: None,
                notify_new_topics: None,
                digest_mode: None,
                expected_revision: None,
            },
            true,
        )
        .await?;
        Ok(())
    }

    #[instrument(skip(self, security, context))]
    pub async fn get_category_subscription(
        &self,
        storage: StorageScope,
        category_id: Uuid,
        security: SecurityContext,
        context: PortContext,
    ) -> ForumResult<ForumSubscriptionResponse> {
        if category_id.is_nil() {
            return Err(ForumError::Validation(
                "Category ID must not be nil".to_string(),
            ));
        }
        enforce_scope(&security, Resource::ForumCategories, Action::Read)?;
        let user_id = require_authenticated_user(&security)?;
        self.require_category_visible(storage, category_id, &security, context)
            .await?;
        Ok(
            match self
                .find_category_subscription(storage, category_id, user_id)
                .await?
            {
                Some(model) => category_response(storage, model),
                None => implicit_response(
                    storage,
                    ForumSubscriptionTargetType::Category,
                    category_id,
                    user_id,
                ),
            },
        )
    }

    /// Reads and writes are gated by the same category owner audience contract.
    /// Absent and audience-denied categories both return `CategoryNotFound`.
    #[instrument(skip(self, security, context, input))]
    pub async fn update_category_subscription(
        &self,
        storage: StorageScope,
        category_id: Uuid,
        security: SecurityContext,
        context: PortContext,
        input: UpdateForumSubscriptionInput,
    ) -> ForumResult<ForumSubscriptionResponse> {
        self.write_category_subscription(storage, category_id, security, context, input, false)
            .await
    }

    async fn write_category_subscription(
        &self,
        storage: StorageScope,
        category_id: Uuid,
        security: SecurityContext,
        context: PortContext,
        input: UpdateForumSubscriptionInput,
        clear_only: bool,
    ) -> ForumResult<ForumSubscriptionResponse> {
        if category_id.is_nil() {
            return Err(ForumError::Validation(
                "Category ID must not be nil".to_string(),
            ));
        }
        enforce_scope(&security, Resource::ForumCategories, Action::Read)?;
        let user_id = require_authenticated_user(&security)?;
        let preferences = resolve_preferences(&input)?;
        let txn = self.db.begin().await?;
        crate::services::category_audience::lock_category_tree_in_tx(&txn, storage.for_adapter())
            .await?;
        let viewer = ForumCategoryAudienceViewer::authenticated(security, context)?;
        if !ForumCategoryAudienceVisibilityService::new(
            self.db.clone(),
            self.audience_facts.clone(),
        )
        .with_taxonomy_port(self.taxonomy_port.clone())
        .is_authenticated_category_visible_in_tx(&txn, storage.for_adapter(), category_id, &viewer)
        .await?
        {
            return Err(ForumError::CategoryNotFound(category_id));
        }
        let existing = storage
            .rows::<forum_category_subscription::Entity>()
            .filter(forum_category_subscription::Column::CategoryId.eq(category_id))
            .filter(forum_category_subscription::Column::UserId.eq(user_id))
            .one(&txn)
            .await?;
        let now = Utc::now();

        let model = match existing {
            Some(existing) => {
                validate_expected_revision(input.expected_revision, existing.revision)?;
                let previous_revision = existing.revision;
                let next_revision = next_revision(previous_revision)?;
                let result = forum_category_subscription::Entity::update_many()
                    .filter(storage.predicate::<forum_category_subscription::Entity>())
                    .filter(forum_category_subscription::Column::CategoryId.eq(category_id))
                    .filter(forum_category_subscription::Column::UserId.eq(user_id))
                    .filter(forum_category_subscription::Column::Revision.eq(previous_revision))
                    .set(forum_category_subscription::ActiveModel {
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
                storage
                    .rows::<forum_category_subscription::Entity>()
                    .filter(forum_category_subscription::Column::CategoryId.eq(category_id))
                    .filter(forum_category_subscription::Column::UserId.eq(user_id))
                    .one(&txn)
                    .await?
                    .ok_or_else(|| {
                        ForumError::Validation(
                            "Forum category subscription disappeared during update".to_string(),
                        )
                    })?
            }
            None if clear_only => {
                txn.commit().await?;
                return Ok(implicit_response(
                    storage,
                    ForumSubscriptionTargetType::Category,
                    category_id,
                    user_id,
                ));
            }
            None => {
                validate_new_revision(input.expected_revision)?;
                let row = forum_category_subscription::Model {
                    category_id,
                    user_id,
                    level: input.level,
                    notify_mentions: preferences.notify_mentions,
                    notify_replies: preferences.notify_replies,
                    notify_new_topics: preferences.notify_new_topics,
                    digest_mode: preferences.digest_mode,
                    last_notified_at: None,
                    revision: INITIAL_REVISION,
                    created_at: now.into(),
                    updated_at: now.into(),
                };
                storage
                    .insert_on::<forum_category_subscription::Entity>(&txn, [row.clone()])
                    .await?;
                row
            }
        };
        txn.commit().await?;
        Ok(category_response(storage, model))
    }

    pub async fn category_subscription_flags(
        &self,
        storage: StorageScope,
        category_ids: &[Uuid],
        user_id: Option<Uuid>,
    ) -> ForumResult<HashMap<Uuid, bool>> {
        Self::category_subscription_flags_on(&self.db, storage, category_ids, user_id).await
    }

    pub(in crate::services) async fn category_subscription_flags_on(
        conn: &impl ConnectionTrait,
        storage: StorageScope,
        category_ids: &[Uuid],
        user_id: Option<Uuid>,
    ) -> ForumResult<HashMap<Uuid, bool>> {
        let Some(user_id) = user_id else {
            return Ok(HashMap::new());
        };
        if category_ids.is_empty() {
            return Ok(HashMap::new());
        }
        Ok(storage
            .rows::<forum_category_subscription::Entity>()
            .filter(forum_category_subscription::Column::UserId.eq(user_id))
            .filter(forum_category_subscription::Column::CategoryId.is_in(category_ids.to_vec()))
            .all(conn)
            .await?
            .into_iter()
            .map(|subscription| {
                (
                    subscription.category_id,
                    subscription.level.is_explicitly_subscribed(),
                )
            })
            .collect())
    }

    async fn find_category_subscription(
        &self,
        storage: StorageScope,
        category_id: Uuid,
        user_id: Uuid,
    ) -> ForumResult<Option<forum_category_subscription::Model>> {
        Ok(storage
            .rows::<forum_category_subscription::Entity>()
            .filter(forum_category_subscription::Column::CategoryId.eq(category_id))
            .filter(forum_category_subscription::Column::UserId.eq(user_id))
            .one(&self.db)
            .await?)
    }

    async fn require_category_visible(
        &self,
        storage: StorageScope,
        category_id: Uuid,
        security: &SecurityContext,
        context: PortContext,
    ) -> ForumResult<()> {
        let viewer = ForumCategoryAudienceViewer::authenticated(security.clone(), context)?;
        if !ForumCategoryAudienceVisibilityService::new(
            self.db.clone(),
            self.audience_facts.clone(),
        )
        .with_taxonomy_port(self.taxonomy_port.clone())
        .is_category_visible(storage.for_adapter(), category_id, &viewer)
        .await?
        {
            return Err(ForumError::CategoryNotFound(category_id));
        }
        Ok(())
    }
}
