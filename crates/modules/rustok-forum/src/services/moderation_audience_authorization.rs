use rustok_api::{Action, PortActorKind, PortContext, Resource, StorageScope};
use rustok_core::SecurityContext;
use sea_orm::{ColumnTrait, ConnectionTrait, DatabaseTransaction, QueryFilter};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audience::{
    ForumAudienceDecisionReason, ForumAudienceEvaluator, ForumAudienceFactsResolver,
    SharedForumAudienceFactsPort,
};
use crate::entities::{forum_reply, forum_topic};
use crate::error::{ForumError, ForumResult};

use super::category_moderation_audience::load_category_moderation_audience_policy;
use super::rbac::enforce_scope;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ForumModerationAudienceAuthorization {
    pub category_id: Uuid,
    pub evaluated_layers: usize,
    pub allowed: bool,
    pub denied_by_category_id: Option<Uuid>,
    pub reason: ForumAudienceDecisionReason,
}

/// Evaluates inherited category moderation audience layers before domain mutation.
/// Moderation commands re-evaluate inside their writer transaction under the
/// category-tree lock; read-only previews use their supplied connection.
pub struct ForumModerationAudienceAuthorizationService {
    db: sea_orm::DatabaseConnection,
    facts_resolver: ForumAudienceFactsResolver,
    taxonomy_port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
}

impl ForumModerationAudienceAuthorizationService {
    pub fn new(
        db: sea_orm::DatabaseConnection,
        facts_port: Option<SharedForumAudienceFactsPort>,
    ) -> Self {
        Self {
            db,
            facts_resolver: ForumAudienceFactsResolver::new(facts_port),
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

    pub fn without_facts_provider(db: sea_orm::DatabaseConnection) -> Self {
        Self::new(db, None)
    }

    pub async fn evaluate_topic(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
        security: &SecurityContext,
        context: Option<PortContext>,
    ) -> ForumResult<ForumModerationAudienceAuthorization> {
        enforce_scope(security, Resource::ForumTopics, Action::Moderate)?;
        let context = exact_transport_context(storage, security, context)?;
        let topic = storage
            .rows::<forum_topic::Entity>()
            .filter(forum_topic::Column::Id.eq(topic_id))
            .one(&self.db)
            .await?
            .ok_or(ForumError::TopicNotFound(topic_id))?;
        self.evaluate_category(storage, topic.category_id, security, context)
            .await
    }

    /// Transaction-scoped variant of [`Self::evaluate_topic`]. Moderation
    /// write paths call this after taking the category-tree lock inside
    /// their write transaction, so an audience change committed between a
    /// pre-transaction check and the write cannot slip through.
    pub async fn evaluate_topic_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
        security: &SecurityContext,
        context: Option<PortContext>,
    ) -> ForumResult<ForumModerationAudienceAuthorization> {
        enforce_scope(security, Resource::ForumTopics, Action::Moderate)?;
        let context = exact_transport_context(storage, security, context)?;
        let topic = storage
            .rows::<forum_topic::Entity>()
            .filter(forum_topic::Column::Id.eq(topic_id))
            .one(txn)
            .await?
            .ok_or(ForumError::TopicNotFound(topic_id))?;
        self.evaluate_category_with_conn(txn, storage, topic.category_id, security, context)
            .await
    }

    pub async fn require_topic_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
        security: &SecurityContext,
        context: Option<PortContext>,
    ) -> ForumResult<ForumModerationAudienceAuthorization> {
        let authorization = self
            .evaluate_topic_in_tx(txn, storage, topic_id, security, context)
            .await?;
        self.require_allowed(authorization)
    }

    pub async fn require_reply_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        reply_id: Uuid,
        expected_topic_id: Uuid,
        security: &SecurityContext,
        context: Option<PortContext>,
    ) -> ForumResult<ForumModerationAudienceAuthorization> {
        enforce_scope(security, Resource::ForumReplies, Action::Moderate)?;
        let context = exact_transport_context(storage, security, context)?;
        let reply = storage
            .rows::<forum_reply::Entity>()
            .filter(forum_reply::Column::Id.eq(reply_id))
            .one(txn)
            .await?
            .ok_or(ForumError::ReplyNotFound(reply_id))?;
        if reply.topic_id != expected_topic_id {
            return Err(ForumError::Validation(
                "Reply belongs to another topic".to_string(),
            ));
        }
        let topic = storage
            .rows::<forum_topic::Entity>()
            .filter(forum_topic::Column::Id.eq(expected_topic_id))
            .one(txn)
            .await?
            .ok_or(ForumError::TopicNotFound(expected_topic_id))?;
        let authorization = self
            .evaluate_category_with_conn(txn, storage, topic.category_id, security, context)
            .await?;
        self.require_allowed(authorization)
    }

    pub async fn evaluate_reply(
        &self,
        storage: StorageScope,
        reply_id: Uuid,
        expected_topic_id: Uuid,
        security: &SecurityContext,
        context: Option<PortContext>,
    ) -> ForumResult<ForumModerationAudienceAuthorization> {
        enforce_scope(security, Resource::ForumReplies, Action::Moderate)?;
        let context = exact_transport_context(storage, security, context)?;
        let reply = storage
            .rows::<forum_reply::Entity>()
            .filter(forum_reply::Column::Id.eq(reply_id))
            .one(&self.db)
            .await?
            .ok_or(ForumError::ReplyNotFound(reply_id))?;
        if reply.topic_id != expected_topic_id {
            return Err(ForumError::Validation(
                "Reply belongs to another topic".to_string(),
            ));
        }
        let topic = storage
            .rows::<forum_topic::Entity>()
            .filter(forum_topic::Column::Id.eq(expected_topic_id))
            .one(&self.db)
            .await?
            .ok_or(ForumError::TopicNotFound(expected_topic_id))?;
        self.evaluate_category(storage, topic.category_id, security, context)
            .await
    }

    pub async fn require_topic(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
        security: &SecurityContext,
        context: Option<PortContext>,
    ) -> ForumResult<ForumModerationAudienceAuthorization> {
        let authorization = self
            .evaluate_topic(storage, topic_id, security, context)
            .await?;
        self.require_allowed(authorization)
    }

    pub async fn require_reply(
        &self,
        storage: StorageScope,
        reply_id: Uuid,
        expected_topic_id: Uuid,
        security: &SecurityContext,
        context: Option<PortContext>,
    ) -> ForumResult<ForumModerationAudienceAuthorization> {
        let authorization = self
            .evaluate_reply(storage, reply_id, expected_topic_id, security, context)
            .await?;
        self.require_allowed(authorization)
    }

    async fn evaluate_category(
        &self,
        storage: StorageScope,
        category_id: Uuid,
        security: &SecurityContext,
        context: Option<PortContext>,
    ) -> ForumResult<ForumModerationAudienceAuthorization> {
        self.evaluate_category_with_conn(&self.db, storage, category_id, security, context)
            .await
    }

    async fn evaluate_category_with_conn<C>(
        &self,
        db: &C,
        storage: StorageScope,
        category_id: Uuid,
        security: &SecurityContext,
        context: Option<PortContext>,
    ) -> ForumResult<ForumModerationAudienceAuthorization>
    where
        C: ConnectionTrait + crate::AsForumTaxonomyConnection,
    {
        let policy = load_category_moderation_audience_policy(
            self.taxonomy_port.as_ref(),
            db,
            storage,
            category_id,
        )
        .await?;
        let mut evaluated_layers = 0usize;
        let mut last_reason = ForumAudienceDecisionReason::Unrestricted;
        for layer in policy.effective_layers {
            evaluated_layers += 1;
            let facts = self
                .facts_resolver
                .resolve_for_command(storage, context.clone(), security, &layer.constraints)
                .await?;
            let decision = ForumAudienceEvaluator::decide(
                storage.for_adapter(),
                &layer.constraints,
                security,
                &facts,
            )?;
            last_reason = decision.reason;
            if !decision.allowed {
                return Ok(ForumModerationAudienceAuthorization {
                    category_id,
                    evaluated_layers,
                    allowed: false,
                    denied_by_category_id: Some(layer.category_id),
                    reason: decision.reason,
                });
            }
        }

        Ok(ForumModerationAudienceAuthorization {
            category_id,
            evaluated_layers,
            allowed: true,
            denied_by_category_id: None,
            reason: last_reason,
        })
    }

    fn require_allowed(
        &self,
        authorization: ForumModerationAudienceAuthorization,
    ) -> ForumResult<ForumModerationAudienceAuthorization> {
        if !authorization.allowed {
            return Err(ForumError::forbidden(
                "Forum moderation is unavailable for the current audience",
            ));
        }
        Ok(authorization)
    }
}

pub(super) fn exact_transport_context(
    storage: StorageScope,
    security: &SecurityContext,
    context: Option<PortContext>,
) -> ForumResult<Option<PortContext>> {
    let Some(context) = context else {
        return Ok(None);
    };

    // INVARIANT: fail-closed port context verification ensures transport caller tenant matches target tenant.
    if context.tenant_id != storage.for_adapter().to_string() {
        return Err(ForumError::Validation(
            "Forum moderation transport tenant does not match the owner command".to_string(),
        ));
    }
    let Some(user_id) = security.user_id else {
        return Err(ForumError::Validation(
            "Forum moderation transport requires an authenticated user actor".to_string(),
        ));
    };
    if context.actor.kind != PortActorKind::User || context.actor.id != user_id.to_string() {
        return Err(ForumError::Validation(
            "Forum moderation transport actor does not match the owner command".to_string(),
        ));
    }

    crate::audience::validate_create_transport_context(storage, security, Some(&context))?;
    Ok(Some(context))
}
