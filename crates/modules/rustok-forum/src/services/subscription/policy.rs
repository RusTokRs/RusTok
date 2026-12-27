use chrono::Utc;
use rustok_api::StorageScope;
use sea_orm::TransactionTrait;
use tracing::instrument;

use rustok_core::SecurityContext;

use crate::dto::{ForumSubscriptionPolicyResponse, UpdateForumSubscriptionPolicyInput};
use crate::entities::forum_subscription_policy;
use crate::error::{ForumError, ForumResult};
use crate::services::category_audience::lock_category_tree_in_tx;

use super::SubscriptionService;
use super::helpers::{
    INITIAL_REVISION, default_policy, enforce_policy_scope, ensure_revision_update, next_revision,
    policy_response, validate_expected_revision, validate_new_revision, validate_policy,
};

impl SubscriptionService {
    #[instrument(skip(self, security))]
    pub async fn get_policy(
        &self,
        storage: StorageScope,
        security: SecurityContext,
    ) -> ForumResult<ForumSubscriptionPolicyResponse> {
        enforce_policy_scope(&security)?;
        let model = forum_subscription_policy::Model::load(&self.db, storage).await?;
        Ok(model
            .map(|model| policy_response(storage, model))
            .unwrap_or_else(|| default_policy(storage)))
    }

    #[instrument(skip(self, security, input))]
    pub async fn update_policy(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        input: UpdateForumSubscriptionPolicyInput,
    ) -> ForumResult<ForumSubscriptionPolicyResponse> {
        enforce_policy_scope(&security)?;
        validate_policy(&input)?;
        let txn = self.db.begin().await?;
        // The implicit revision-zero policy has no row to lock. Reuse the
        // category-tree writer scope so concurrent first saves observe the committed
        // revision, and policy writes serialize with Forum auto-subscription.
        lock_category_tree_in_tx(&txn, storage.for_adapter()).await?;
        let existing = forum_subscription_policy::Model::load(&txn, storage).await?;
        let now = Utc::now().fixed_offset();
        let (revision, created_at) = match &existing {
            Some(previous) => {
                validate_expected_revision(input.expected_revision, previous.revision)?;
                (next_revision(previous.revision)?, previous.created_at)
            }
            None => {
                validate_new_revision(input.expected_revision)?;
                (INITIAL_REVISION, now)
            }
        };
        let policy = forum_subscription_policy::Model {
            auto_subscribe_topic_authors: input.auto_subscribe_topic_authors,
            topic_author_level: input.topic_author_level,
            auto_subscribe_reply_participants: input.auto_subscribe_reply_participants,
            reply_participant_level: input.reply_participant_level,
            revision,
            created_at,
            updated_at: now,
        };
        if let Some(previous) = existing {
            let affected = policy.replace(&txn, storage, previous.revision).await?;
            ensure_revision_update(affected)?;
        } else {
            policy.insert(&txn, storage).await?;
        }
        let model = forum_subscription_policy::Model::load(&txn, storage)
            .await?
            .ok_or_else(|| {
                ForumError::Validation("Forum subscription policy disappeared during update".into())
            })?;
        txn.commit().await?;
        Ok(policy_response(storage, model))
    }
}
