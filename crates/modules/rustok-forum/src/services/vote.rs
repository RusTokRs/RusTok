use std::collections::HashMap;

use chrono::Utc;
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseConnection,
    DatabaseTransaction, EntityTrait, QueryFilter, QuerySelect,
};
use tracing::instrument;
use uuid::Uuid;

use sea_orm::sea_query::{Expr, Func, OnConflict};

use rustok_core::SecurityContext;

use rustok_api::{Action, PortContext, Resource};

use crate::audience::SharedForumAudienceFactsPort;
use crate::entities::{forum_reply, forum_reply_vote, forum_topic_vote};
use crate::error::{ForumError, ForumResult};
use crate::services::category_audience::lock_category_tree_in_tx;
use crate::services::engagement_mode::{ForumEngagementMode, ForumSettingsProviders};
use crate::services::projection_invalidation::publish_forum_topic_projection_on_postgres_in_tx;
use crate::services::rbac::enforce_scope;
use crate::services::topic_engagement_guard::{TopicEngagementKind, enforce_topic_engagement};
use crate::services::topic_vote_lock::{
    lock_active_topic_vote_write_in_tx, lock_topic_vote_scopes_in_tx,
};
use crate::services::topic_write_audience::topic_write_audience_allows_in_tx;
use crate::state_machine::ReplyStatus;

#[derive(Debug, Clone, Copy, Default)]
pub struct VoteSummary {
    pub score: i32,
    pub current_user_vote: Option<i32>,
}

/// SQL `SUM(value)` widens to `i64`; the public score contract is `i32`.
/// Clamp instead of wrapping so an extreme aggregate saturates visibly
/// rather than flipping sign.
fn clamp_vote_score(score: i64) -> i32 {
    score.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// Tenant vote rules from `ForumModuleSettings`, read inside the vote write transaction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ForumVotePolicy {
    allow_downvotes: bool,
    allow_self_voting: bool,
}

impl ForumVotePolicy {
    async fn resolve_in_tx(
        providers: &ForumSettingsProviders,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
    ) -> ForumResult<Self> {
        let settings = providers.module_settings_in_tx(txn, tenant_id).await?;
        Ok(Self {
            allow_downvotes: settings.allow_downvotes,
            allow_self_voting: settings.allow_self_voting,
        })
    }

    fn require_value_allowed(self, value: i32) -> ForumResult<()> {
        if value == -1 && !self.allow_downvotes {
            return Err(ForumError::Validation(
                "Forum downvotes are disabled for this tenant".to_string(),
            ));
        }
        Ok(())
    }
}

pub struct VoteService {
    event_bus: Option<rustok_core::events::TransactionalEventBus>,
    db: DatabaseConnection,
    settings: ForumSettingsProviders,
    audience_facts: Option<SharedForumAudienceFactsPort>,
    taxonomy_port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
}

impl VoteService {
    pub fn with_taxonomy_port(
        mut self,
        port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
    ) -> Self {
        self.taxonomy_port = port;
        self
    }

    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            event_bus: None,
            db,
            settings: ForumSettingsProviders::default(),
            audience_facts: None,
            taxonomy_port: std::sync::Arc::new(crate::NoopForumTaxonomyPort),
        }
    }

    pub fn with_event_bus(mut self, event_bus: rustok_core::events::TransactionalEventBus) -> Self {
        self.event_bus = Some(event_bus);
        self
    }

    pub fn with_settings_providers(mut self, settings: ForumSettingsProviders) -> Self {
        self.settings = settings;
        self
    }

    /// Supplies the host audience facts port used by vote writes when a required trust,
    /// channel, or group layer cannot be decided from the caller alone.
    pub fn with_audience_facts(mut self, facts_port: SharedForumAudienceFactsPort) -> Self {
        self.audience_facts = Some(facts_port);
        self
    }

    /// Records a topic vote. The caller must be able to read the topic through the owner
    /// audience contract, and must not be the topic author. Clearing a vote is not gated.
    #[instrument(skip(self, security, context))]
    pub async fn set_topic_vote(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
        context: PortContext,
        value: i32,
    ) -> ForumResult<()> {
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
        validate_vote_value(value)?;

        let txn = super::engagement_mode::begin_settings_write(&self.db).await?;
        lock_category_tree_in_tx(&txn, tenant_id).await?;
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
        ForumEngagementMode::resolve_in_tx(&self.settings, &txn, tenant_id)
            .await?
            .require_internal_voting()?;
        let policy = ForumVotePolicy::resolve_in_tx(&self.settings, &txn, tenant_id).await?;
        policy.require_value_allowed(value)?;
        let topic = lock_active_topic_vote_write_in_tx(&txn, tenant_id, topic_id).await?;
        enforce_topic_engagement(
            &topic,
            TopicEngagementKind::Vote,
            &security,
            Resource::ForumTopics,
        )?;
        lock_topic_vote_scopes_in_tx(&txn, tenant_id, &[topic_id]).await?;
        if topic.author_id == Some(user_id) && !policy.allow_self_voting {
            return Err(ForumError::forbidden(
                "Forum topic authors cannot vote on their own topic",
            ));
        }
        if self
            .upsert_topic_vote_in_tx(&txn, tenant_id, topic_id, user_id, value)
            .await?
        {
            publish_forum_topic_projection_on_postgres_in_tx(
                self.event_bus.as_ref(),
                &txn,
                tenant_id,
                Some(user_id),
                topic_id,
            )
            .await?;
        }
        txn.commit().await?;
        Ok(())
    }

    #[instrument(skip(self, security))]
    pub async fn clear_topic_vote(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<()> {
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

        let txn = super::engagement_mode::begin_settings_write(&self.db).await?;
        ForumEngagementMode::resolve_in_tx(&self.settings, &txn, tenant_id)
            .await?
            .require_internal_voting()?;
        // This is an actor-scoped blind delete, not a topic mutation.
        // The active-topic lock rejects archived or missing topics, which
        // exposes target existence and strands votes after archival.
        // Serialize with merge/recovery before touching the vote tuple. The
        // PostgreSQL advisory scope does not probe or require the topic row.
        // SQLite's scope table has a topic FK; the DELETE itself acquires its
        // single-writer lock without materializing a lock row for an absent topic.
        if txn.get_database_backend() == DatabaseBackend::Postgres {
            lock_topic_vote_scopes_in_tx(&txn, tenant_id, &[topic_id]).await?;
        }
        let deleted = forum_topic_vote::Entity::delete_many()
            .filter(forum_topic_vote::Column::TenantId.eq(tenant_id))
            .filter(forum_topic_vote::Column::TopicId.eq(topic_id))
            .filter(forum_topic_vote::Column::UserId.eq(user_id))
            .exec(&txn)
            .await?;
        if deleted.rows_affected > 0 {
            publish_forum_topic_projection_on_postgres_in_tx(
                self.event_bus.as_ref(),
                &txn,
                tenant_id,
                Some(user_id),
                topic_id,
            )
            .await?;
        }
        txn.commit().await?;
        Ok(())
    }

    /// Records a reply vote. The reply's parent topic must be readable by the caller
    /// through the owner audience contract, and the caller must not be the reply author.
    /// Denied and missing replies both return `ReplyNotFound`.
    #[instrument(skip(self, security, context))]
    pub async fn set_reply_vote(
        &self,
        tenant_id: Uuid,
        reply_id: Uuid,
        security: SecurityContext,
        context: PortContext,
        value: i32,
    ) -> ForumResult<()> {
        if tenant_id.is_nil() {
            return Err(ForumError::Validation(
                "Tenant ID must not be nil".to_string(),
            ));
        }
        if reply_id.is_nil() {
            return Err(ForumError::Validation(
                "Reply ID must not be nil".to_string(),
            ));
        }
        enforce_scope(&security, Resource::ForumReplies, Action::Read)?;
        let user_id = require_authenticated_user(&security)?;
        validate_vote_value(value)?;

        // Load the reply -> topic binding under the category-tree scope
        // shared with reply moves, in the vote transaction. Never disclose
        // whether a reply exists when its parent is audience-denied.
        let txn = super::engagement_mode::begin_settings_write(&self.db).await?;
        lock_category_tree_in_tx(&txn, tenant_id).await?;
        let parent = forum_reply::Entity::find_by_id(reply_id)
            .filter(forum_reply::Column::TenantId.eq(tenant_id))
            .one(&txn)
            .await?
            .ok_or(ForumError::ReplyNotFound(reply_id))?;
        if !topic_write_audience_allows_in_tx(
            &self.db,
            &txn,
            self.audience_facts.clone(),
            self.taxonomy_port.clone(),
            tenant_id,
            parent.topic_id,
            &security,
            context,
        )
        .await?
        {
            return Err(ForumError::ReplyNotFound(reply_id));
        }

        ForumEngagementMode::resolve_in_tx(&self.settings, &txn, tenant_id)
            .await?
            .require_internal_voting()?;
        let policy = ForumVotePolicy::resolve_in_tx(&self.settings, &txn, tenant_id).await?;
        policy.require_value_allowed(value)?;
        // Match topic-vote rules and the category -> topic -> reply lock
        // order. An approved reply must not be votable after its parent
        // topic left the public engagement set while authorization ran.
        let parent_topic = crate::services::TopicService::find_topic_for_update_in_tx(
            &txn,
            tenant_id,
            parent.topic_id,
        )
        .await?;
        enforce_topic_engagement(
            &parent_topic,
            TopicEngagementKind::Vote,
            &security,
            Resource::ForumReplies,
        )?;
        let reply =
            crate::services::ReplyService::find_reply_for_update_in_tx(&txn, tenant_id, reply_id)
                .await?;
        if reply.status != ReplyStatus::Approved {
            return Err(ForumError::Validation(
                "Only approved replies can receive votes".to_string(),
            ));
        }
        if reply.author_id == Some(user_id) && !policy.allow_self_voting {
            return Err(ForumError::forbidden(
                "Forum reply authors cannot vote on their own reply",
            ));
        }

        if self
            .upsert_reply_vote_in_tx(&txn, tenant_id, reply_id, user_id, value)
            .await?
        {
            publish_forum_topic_projection_on_postgres_in_tx(
                self.event_bus.as_ref(),
                &txn,
                tenant_id,
                Some(user_id),
                parent.topic_id,
            )
            .await?;
        }
        txn.commit().await?;
        Ok(())
    }

    #[instrument(skip(self, security))]
    pub async fn clear_reply_vote(
        &self,
        tenant_id: Uuid,
        reply_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<()> {
        if tenant_id.is_nil() {
            return Err(ForumError::Validation(
                "Tenant ID must not be nil".to_string(),
            ));
        }
        if reply_id.is_nil() {
            return Err(ForumError::Validation(
                "Reply ID must not be nil".to_string(),
            ));
        }
        enforce_scope(&security, Resource::ForumReplies, Action::Read)?;
        let user_id = require_authenticated_user(&security)?;
        let txn = super::engagement_mode::begin_settings_write(&self.db).await?;
        // Reply moves, splits and merges take this same scope. Keep the
        // parent binding stable through deletion and projection publication,
        // without requiring a visible or even existing reply.
        lock_category_tree_in_tx(&txn, tenant_id).await?;
        ForumEngagementMode::resolve_in_tx(&self.settings, &txn, tenant_id)
            .await?
            .require_internal_voting()?;
        // Blindly delete only this principal's vote. Requiring the reply row
        // here leaks whether an inaccessible or deleted reply still exists
        // and contradicts the accepted vote-clear owner contract.
        let deleted = forum_reply_vote::Entity::delete_many()
            .filter(forum_reply_vote::Column::TenantId.eq(tenant_id))
            .filter(forum_reply_vote::Column::ReplyId.eq(reply_id))
            .filter(forum_reply_vote::Column::UserId.eq(user_id))
            .exec(&txn)
            .await?;
        if deleted.rows_affected > 0
            && let Some(reply) = forum_reply::Entity::find_by_id(reply_id)
                .filter(forum_reply::Column::TenantId.eq(tenant_id))
                .one(&txn)
                .await?
        {
            publish_forum_topic_projection_on_postgres_in_tx(
                self.event_bus.as_ref(),
                &txn,
                tenant_id,
                Some(user_id),
                reply.topic_id,
            )
            .await?;
        }
        txn.commit().await?;
        Ok(())
    }

    async fn internal_voting_enabled_for_read(&self, tenant_id: Uuid) -> ForumResult<bool> {
        match ForumEngagementMode::resolve(&self.settings, tenant_id).await {
            Ok(mode) => Ok(mode.is_internal_voting()),
            Err(ForumError::CapabilityUnavailable {
                capability: "reactions",
                code: "FORUM_REACTIONS_CAPABILITY_UNAVAILABLE",
            }) => {
                // `use_reactions = true` with the reactions module disabled
                // fails vote writes closed; keep reads from silently hiding
                // the vote UI without an operator-visible signal.
                tracing::warn!(
                    tenant_id = %tenant_id,
                    "forum vote summaries hidden: use_reactions is enabled but the reactions module is unavailable"
                );
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    pub async fn topic_vote_summary(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        user_id: Option<Uuid>,
    ) -> ForumResult<VoteSummary> {
        Ok(self
            .topic_vote_summaries(tenant_id, &[topic_id], user_id)
            .await?
            .remove(&topic_id)
            .unwrap_or_default())
    }

    pub async fn topic_vote_summaries(
        &self,
        tenant_id: Uuid,
        topic_ids: &[Uuid],
        user_id: Option<Uuid>,
    ) -> ForumResult<HashMap<Uuid, VoteSummary>> {
        if topic_ids.is_empty() {
            return Ok(HashMap::new());
        }

        if !self.internal_voting_enabled_for_read(tenant_id).await? {
            return Ok(HashMap::new());
        }

        // A single grouped statement reads the score and the viewer's vote
        // from the same snapshot, without loading individual vote rows.
        let viewer_vote: Expr = match user_id {
            Some(user_id) => Func::max(
                Expr::case(
                    forum_topic_vote::Column::UserId.eq(user_id),
                    Expr::col((forum_topic_vote::Entity, forum_topic_vote::Column::Value)),
                )
                .finally(Expr::val(None::<i32>)),
            )
            .into(),
            None => Expr::val(None::<i32>),
        };
        let rows = forum_topic_vote::Entity::find()
            .select_only()
            .column(forum_topic_vote::Column::TopicId)
            .column_as(forum_topic_vote::Column::Value.sum(), "score")
            .column_as(viewer_vote, "current_user_vote")
            .filter(forum_topic_vote::Column::TenantId.eq(tenant_id))
            .filter(forum_topic_vote::Column::TopicId.is_in(topic_ids.to_vec()))
            .group_by(forum_topic_vote::Column::TopicId)
            .into_tuple::<(Uuid, Option<i64>, Option<i32>)>()
            .all(&self.db)
            .await?;
        Ok(rows
            .into_iter()
            .map(|(topic_id, score, current_user_vote)| {
                (
                    topic_id,
                    VoteSummary {
                        score: clamp_vote_score(score.unwrap_or(0)),
                        current_user_vote,
                    },
                )
            })
            .collect())
    }

    pub async fn reply_vote_summary(
        &self,
        tenant_id: Uuid,
        reply_id: Uuid,
        user_id: Option<Uuid>,
    ) -> ForumResult<VoteSummary> {
        Ok(self
            .reply_vote_summaries(tenant_id, &[reply_id], user_id)
            .await?
            .remove(&reply_id)
            .unwrap_or_default())
    }

    pub async fn reply_vote_summaries(
        &self,
        tenant_id: Uuid,
        reply_ids: &[Uuid],
        user_id: Option<Uuid>,
    ) -> ForumResult<HashMap<Uuid, VoteSummary>> {
        if reply_ids.is_empty() {
            return Ok(HashMap::new());
        }

        if !self.internal_voting_enabled_for_read(tenant_id).await? {
            return Ok(HashMap::new());
        }

        // A single grouped statement reads the score and the viewer's vote
        // from the same snapshot, without loading individual vote rows.
        let viewer_vote: Expr = match user_id {
            Some(user_id) => Func::max(
                Expr::case(
                    forum_reply_vote::Column::UserId.eq(user_id),
                    Expr::col((forum_reply_vote::Entity, forum_reply_vote::Column::Value)),
                )
                .finally(Expr::val(None::<i32>)),
            )
            .into(),
            None => Expr::val(None::<i32>),
        };
        let rows = forum_reply_vote::Entity::find()
            .select_only()
            .column(forum_reply_vote::Column::ReplyId)
            .column_as(forum_reply_vote::Column::Value.sum(), "score")
            .column_as(viewer_vote, "current_user_vote")
            .filter(forum_reply_vote::Column::TenantId.eq(tenant_id))
            .filter(forum_reply_vote::Column::ReplyId.is_in(reply_ids.to_vec()))
            .group_by(forum_reply_vote::Column::ReplyId)
            .into_tuple::<(Uuid, Option<i64>, Option<i32>)>()
            .all(&self.db)
            .await?;
        Ok(rows
            .into_iter()
            .map(|(reply_id, score, current_user_vote)| {
                (
                    reply_id,
                    VoteSummary {
                        score: clamp_vote_score(score.unwrap_or(0)),
                        current_user_vote,
                    },
                )
            })
            .collect())
    }

    async fn upsert_topic_vote_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        topic_id: Uuid,
        user_id: Uuid,
        value: i32,
    ) -> ForumResult<bool> {
        let now = Utc::now();
        let affected = forum_topic_vote::Entity::insert(forum_topic_vote::ActiveModel {
            topic_id: Set(topic_id),
            user_id: Set(user_id),
            tenant_id: Set(tenant_id),
            value: Set(value),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        })
        .on_conflict(
            OnConflict::columns([
                forum_topic_vote::Column::TopicId,
                forum_topic_vote::Column::UserId,
                forum_topic_vote::Column::TenantId,
            ])
            .update_columns([
                forum_topic_vote::Column::Value,
                forum_topic_vote::Column::UpdatedAt,
            ])
            // Compare and write atomically, including concurrent vote clears.
            .action_and_where(forum_topic_vote::Column::Value.ne(value))
            .to_owned(),
        )
        .exec_without_returning(txn)
        .await?;

        Ok(affected > 0)
    }

    async fn upsert_reply_vote_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        reply_id: Uuid,
        user_id: Uuid,
        value: i32,
    ) -> ForumResult<bool> {
        let now = Utc::now();
        let affected = forum_reply_vote::Entity::insert(forum_reply_vote::ActiveModel {
            reply_id: Set(reply_id),
            user_id: Set(user_id),
            tenant_id: Set(tenant_id),
            value: Set(value),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        })
        .on_conflict(
            OnConflict::columns([
                forum_reply_vote::Column::ReplyId,
                forum_reply_vote::Column::UserId,
                forum_reply_vote::Column::TenantId,
            ])
            .update_columns([
                forum_reply_vote::Column::Value,
                forum_reply_vote::Column::UpdatedAt,
            ])
            // Compare and write atomically, including concurrent vote clears.
            .action_and_where(forum_reply_vote::Column::Value.ne(value))
            .to_owned(),
        )
        .exec_without_returning(txn)
        .await?;

        Ok(affected > 0)
    }
}

fn require_authenticated_user(security: &SecurityContext) -> ForumResult<Uuid> {
    security
        .user_id
        .ok_or_else(|| ForumError::forbidden("Authenticated user context is required for voting"))
}

fn validate_vote_value(value: i32) -> ForumResult<()> {
    if value == -1 || value == 1 {
        return Ok(());
    }

    Err(ForumError::Validation(
        "Vote value must be either -1 or 1".to_string(),
    ))
}
