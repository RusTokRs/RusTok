use rustok_api::{Action, PortContext, Resource};
use rustok_core::SecurityContext;
use rustok_moderation_ports::{
    ModerationReasonCode, ModerationScopeRef, ModerationSubjectKind, ModerationSubjectRef,
};
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, TransactionTrait};
use uuid::Uuid;

use crate::audience::SharedForumAudienceFactsPort;
use crate::entities::forum_reply;
use crate::error::{ForumError, ForumResult};
use crate::moderation_report::{
    FORUM_MODERATION_REPORT_CAPABILITY, ForumModerationReportCommand,
    SharedForumModerationReportPort,
};
use crate::moderation_subject::{FORUM_MODERATION_MODULE, current_subject_revision};
use crate::services::category_audience::lock_category_tree_in_tx;
use crate::services::pending_visibility::can_read_non_public;
use crate::services::rbac::enforce_scope;
use crate::services::topic_facade::TopicService;
use crate::services::topic_write_audience::topic_write_audience_allows_in_tx;
use crate::state_machine::{ReplyStatus, TopicStatus};

/// Files user reports about forum topics and replies with the Moderation owner.
///
/// The reporter must be an authenticated user who can read the subject through the
/// owner audience contract. Missing and audience-hidden subjects return the same
/// not-found error. Authors cannot report their own content. The subject revision is
/// read from the Forum moderation revision table, the same source that the moderation
/// decision adapter checks, so a later decision on a changed subject is rejected.
///
/// The Moderation owner stores the report and decides on it. Forum does not open
/// cases, apply decisions, or count reports for automatic escalation.
pub struct ForumModerationReportService {
    db: DatabaseConnection,
    audience_facts: Option<SharedForumAudienceFactsPort>,
    taxonomy_port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
    intake: Option<SharedForumModerationReportPort>,
}

impl ForumModerationReportService {
    pub fn new(
        db: DatabaseConnection,
        audience_facts: Option<SharedForumAudienceFactsPort>,
        intake: Option<SharedForumModerationReportPort>,
    ) -> Self {
        Self {
            db,
            audience_facts,
            taxonomy_port: std::sync::Arc::new(crate::NoopForumTaxonomyPort),
            intake,
        }
    }

    pub fn with_taxonomy_port(
        mut self,
        port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
    ) -> Self {
        self.taxonomy_port = port;
        self
    }

    pub fn parse_reason_code(value: &str) -> ForumResult<ModerationReasonCode> {
        ModerationReasonCode::parse(value.trim())
            .ok_or_else(|| ForumError::Validation("Unknown moderation reason code".to_string()))
    }

    pub async fn report_topic(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
        context: PortContext,
        reason_code: ModerationReasonCode,
    ) -> ForumResult<Uuid> {
        enforce_scope(&security, Resource::ForumTopics, Action::Read)?;
        let reporter_id = require_reporter(&security)?;

        // Use the same category-tree boundary as Forum lifecycle and audience
        // writers, and the canonical topic lookup that excludes soft deletes.
        let txn = self.db.begin().await?;
        lock_category_tree_in_tx(&txn, tenant_id).await?;
        let topic = TopicService::find_topic_in_tx(
            &txn,
            crate::services::storage_scope(tenant_id)?,
            topic_id,
        )
        .await?;
        if !reportable_topic_status(&topic, &security) {
            return Err(ForumError::TopicNotFound(topic_id));
        }
        if !topic_write_audience_allows_in_tx(
            &self.db,
            &txn,
            self.audience_facts.clone(),
            self.taxonomy_port.clone(),
            super::storage_scope(tenant_id)?,
            topic_id,
            &security,
            context.clone(),
        )
        .await?
        {
            return Err(ForumError::TopicNotFound(topic_id));
        }
        if topic.author_id == Some(reporter_id) {
            return Err(ForumError::Validation(
                "Forum authors cannot report their own topic".to_string(),
            ));
        }

        // Hidden subjects must be indistinguishable from missing ones even
        // when a later revision lookup would fail. Keep the revision read in
        // the same locked transaction, after the audience and author gates.
        let revision =
            current_subject_revision(&txn, tenant_id, ModerationSubjectKind::ForumTopic, topic_id)
                .await
                .map_err(map_intake_port_error)?;

        // Release the Forum transaction before calling the Moderation owner.
        txn.commit().await?;
        self.submit(
            ModerationSubjectRef {
                module: FORUM_MODERATION_MODULE.to_string(),
                kind: ModerationSubjectKind::ForumTopic,
                id: topic_id,
                revision,
            },
            reporter_id,
            reason_code,
            context,
        )
        .await
    }

    pub async fn report_reply(
        &self,
        tenant_id: Uuid,
        reply_id: Uuid,
        security: SecurityContext,
        context: PortContext,
        reason_code: ModerationReasonCode,
    ) -> ForumResult<Uuid> {
        enforce_scope(&security, Resource::ForumReplies, Action::Read)?;
        let reporter_id = require_reporter(&security)?;

        let txn = self.db.begin().await?;
        lock_category_tree_in_tx(&txn, tenant_id).await?;
        let reply = forum_reply::Entity::find_by_id(reply_id)
            .filter(forum_reply::Column::TenantId.eq(tenant_id))
            .one(&txn)
            .await?
            .ok_or(ForumError::ReplyNotFound(reply_id))?;
        // Only approved replies are visible to other readers, so only they can be reported.
        if reply.status != ReplyStatus::Approved {
            return Err(ForumError::ReplyNotFound(reply_id));
        }
        let topic = match TopicService::find_topic_in_tx(
            &txn,
            crate::services::storage_scope(tenant_id)?,
            reply.topic_id,
        )
        .await
        {
            Ok(topic) => topic,
            Err(ForumError::TopicNotFound(_)) => return Err(ForumError::ReplyNotFound(reply_id)),
            Err(error) => return Err(error),
        };
        if !reportable_topic_status(&topic, &security) {
            return Err(ForumError::ReplyNotFound(reply_id));
        }
        if !topic_write_audience_allows_in_tx(
            &self.db,
            &txn,
            self.audience_facts.clone(),
            self.taxonomy_port.clone(),
            super::storage_scope(tenant_id)?,
            reply.topic_id,
            &security,
            context.clone(),
        )
        .await?
        {
            return Err(ForumError::ReplyNotFound(reply_id));
        }
        if reply.author_id == Some(reporter_id) {
            return Err(ForumError::Validation(
                "Forum authors cannot report their own reply".to_string(),
            ));
        }

        let revision =
            current_subject_revision(&txn, tenant_id, ModerationSubjectKind::ForumPost, reply_id)
                .await
                .map_err(map_intake_port_error)?;

        txn.commit().await?;
        self.submit(
            ModerationSubjectRef {
                module: FORUM_MODERATION_MODULE.to_string(),
                kind: ModerationSubjectKind::ForumPost,
                id: reply_id,
                revision,
            },
            reporter_id,
            reason_code,
            context,
        )
        .await
    }

    async fn submit(
        &self,
        subject: ModerationSubjectRef,
        reporter_id: Uuid,
        reason_code: ModerationReasonCode,
        context: PortContext,
    ) -> ForumResult<Uuid> {
        let intake = self.intake.clone().ok_or_else(|| {
            ForumError::capability_failure(
                FORUM_MODERATION_REPORT_CAPABILITY,
                "forum.moderation_report.unavailable",
                "Forum user reports are not composed on this host",
                false,
            )
        })?;
        // The key is stable for one reporter, subject revision and reason, so a retried
        // request replays the same report instead of creating a duplicate.
        let idempotency_key = format!(
            "forum-report:{}:{}:{}:{}:{}",
            reporter_id,
            subject.kind.as_str(),
            subject.id,
            subject.revision,
            reason_code.as_str()
        );
        let command = ForumModerationReportCommand {
            scope: ModerationScopeRef::platform(),
            subject,
            reporter_id,
            reason_code,
        };
        intake
            .submit_forum_report(context.with_idempotency_key(idempotency_key), command)
            .await
            .map_err(map_intake_port_error)
    }
}

fn reportable_topic_status(
    topic: &crate::entities::forum_topic::Model,
    security: &SecurityContext,
) -> bool {
    matches!(topic.status, TopicStatus::Open | TopicStatus::Closed)
        || can_read_non_public(security, Resource::ForumTopics, topic.author_id)
}

fn require_reporter(security: &SecurityContext) -> ForumResult<Uuid> {
    security.user_id.ok_or_else(|| {
        ForumError::forbidden("Authenticated user context is required to report content")
    })
}

fn map_intake_port_error(error: rustok_api::PortError) -> ForumError {
    ForumError::capability_failure(
        FORUM_MODERATION_REPORT_CAPABILITY,
        error.code,
        error.message,
        error.retryable,
    )
}
