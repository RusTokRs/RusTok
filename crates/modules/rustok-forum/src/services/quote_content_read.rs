use std::sync::Arc;

use rustok_api::{Action, PortContext, Resource, normalize_locale_tag};
use rustok_core::SecurityContext;
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter};
use uuid::Uuid;

use crate::audience::SharedForumAudienceFactsPort;
use crate::dto::ForumQuoteContentResponse;
use crate::entities::{
    forum_quote_content_publication, forum_quote_content_snapshot, forum_quote_revision_content,
    forum_reply,
};
use crate::error::{ForumError, ForumResult};
use crate::mentions::{ForumContentTarget, ForumContentTargetKind};
use crate::ports::taxonomy::ForumTaxonomyPort;
use crate::richtext::project_stored_discussion;
use crate::services::engagement_mode::ForumSettingsProviders;
use crate::services::pending_visibility::can_read_non_public;
use crate::services::rbac::enforce_scope;
use crate::services::topic_audience_visibility::{
    ForumTopicAudienceViewer, ForumTopicAudienceVisibilityService,
};
use crate::state_machine::ReplyStatus;

/// Canonical quote-content resolver. It never trusts a relation revision alone:
/// the revision must map to an immutable body snapshot with publication evidence,
/// and the current target/topic audience must still allow the caller to read it.
pub struct ForumQuoteContentReadService {
    db: DatabaseConnection,
    audience_facts: Option<SharedForumAudienceFactsPort>,
    settings: ForumSettingsProviders,
    taxonomy_port: Arc<dyn ForumTaxonomyPort>,
}

impl ForumQuoteContentReadService {
    pub fn new(
        db: DatabaseConnection,
        audience_facts: Option<SharedForumAudienceFactsPort>,
    ) -> Self {
        Self {
            db,
            audience_facts,
            settings: ForumSettingsProviders::default(),
            taxonomy_port: Arc::new(crate::NoopForumTaxonomyPort),
        }
    }

    pub fn with_settings_providers(mut self, settings: ForumSettingsProviders) -> Self {
        self.settings = settings;
        self
    }

    pub fn with_taxonomy_port(mut self, port: Arc<dyn ForumTaxonomyPort>) -> Self {
        self.taxonomy_port = port;
        self
    }

    /// Public/storefront read. Only open topics and approved replies in a
    /// currently visible topic can resolve, even when the requested revision
    /// itself was once published.
    pub async fn resolve_public_storefront_visible(
        &self,
        tenant_id: Uuid,
        target: ForumContentTarget,
        revision_id: i64,
        locale: &str,
        channel_slug: Option<&str>,
    ) -> ForumResult<Option<ForumQuoteContentResponse>> {
        let security = SecurityContext::public_read();
        self.resolve_visible(
            tenant_id,
            target,
            revision_id,
            locale,
            &security,
            ForumTopicAudienceViewer::public(),
            channel_slug,
            false,
        )
        .await
    }

    /// Authenticated storefront read with the exact transport facts context.
    pub async fn resolve_authenticated_storefront_visible(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        context: PortContext,
        target: ForumContentTarget,
        revision_id: i64,
        locale: &str,
    ) -> ForumResult<Option<ForumQuoteContentResponse>> {
        let channel_slug = context.channel.clone();
        let viewer = ForumTopicAudienceViewer::authenticated(security.clone(), context)?;
        self.resolve_visible(
            tenant_id,
            target,
            revision_id,
            locale,
            &security,
            viewer,
            channel_slug.as_deref(),
            false,
        )
        .await
    }

    /// Owner read for authors/moderators. Non-public targets still pass the
    /// same author/moderator and inherited audience checks as normal owner reads.
    pub async fn resolve_authenticated_owner_visible(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        context: PortContext,
        target: ForumContentTarget,
        revision_id: i64,
        locale: &str,
    ) -> ForumResult<Option<ForumQuoteContentResponse>> {
        let viewer = ForumTopicAudienceViewer::authenticated(security.clone(), context)?;
        self.resolve_visible(
            tenant_id,
            target,
            revision_id,
            locale,
            &security,
            viewer,
            None,
            true,
        )
        .await
    }

    async fn resolve_visible(
        &self,
        tenant_id: Uuid,
        target: ForumContentTarget,
        revision_id: i64,
        locale: &str,
        security: &SecurityContext,
        viewer: ForumTopicAudienceViewer,
        channel_slug: Option<&str>,
        owner_read: bool,
    ) -> ForumResult<Option<ForumQuoteContentResponse>> {
        if tenant_id.is_nil() || target.id().is_nil() || revision_id <= 0 {
            return Err(ForumError::Validation(
                "Forum quote content requires non-nil tenant/target IDs and a positive revision ID"
                    .to_string(),
            ));
        }
        let locale = normalize_locale_tag(locale).ok_or_else(|| {
            ForumError::Validation("Forum quote content locale is invalid".to_string())
        })?;
        let resource = match target.kind() {
            ForumContentTargetKind::Topic => Resource::ForumTopics,
            ForumContentTargetKind::Reply => Resource::ForumReplies,
        };
        enforce_scope(security, resource, Action::Read)?;

        let visibility = ForumTopicAudienceVisibilityService::new(
            self.db.clone(),
            self.audience_facts.clone(),
        )
        .with_taxonomy_port(self.taxonomy_port.clone())
        .with_settings_providers(self.settings.clone());

        let topic_id = match target.kind() {
            ForumContentTargetKind::Topic => target.id(),
            ForumContentTargetKind::Reply => {
                let Some(reply) = forum_reply::Entity::find()
                    .filter(forum_reply::Column::TenantId.eq(tenant_id))
                    .filter(forum_reply::Column::Id.eq(target.id()))
                    .one(&self.db)
                    .await?
                else {
                    return Ok(None);
                };

                if reply.status != ReplyStatus::Approved
                    && !can_read_non_public(security, Resource::ForumReplies, reply.author_id)
                {
                    return Ok(None);
                }
                reply.topic_id
            }
        };

        let topic_visible = if owner_read {
            visibility
                .is_topic_owner_visible(tenant_id, topic_id, &viewer)
                .await?
        } else {
            visibility
                .is_topic_visible(tenant_id, topic_id, channel_slug, &viewer)
                .await?
        };
        if !topic_visible {
            return Ok(None);
        }

        let target_kind = target_kind_value(target.kind());
        let Some(mapping) = forum_quote_revision_content::Entity::find()
            .filter(forum_quote_revision_content::Column::TenantId.eq(tenant_id))
            .filter(forum_quote_revision_content::Column::TargetKind.eq(target_kind))
            .filter(forum_quote_revision_content::Column::TargetId.eq(target.id()))
            .filter(forum_quote_revision_content::Column::Locale.eq(locale.clone()))
            .filter(
                forum_quote_revision_content::Column::RelationRevisionId.eq(revision_id),
            )
            .one(&self.db)
            .await?
        else {
            return Ok(None);
        };

        let published = forum_quote_content_publication::Entity::find()
            .filter(forum_quote_content_publication::Column::TenantId.eq(tenant_id))
            .filter(
                forum_quote_content_publication::Column::SnapshotId.eq(mapping.snapshot_id),
            )
            .one(&self.db)
            .await?
            .is_some();
        if !published {
            return Ok(None);
        }

        let Some(snapshot) = forum_quote_content_snapshot::Entity::find_by_id(mapping.snapshot_id)
            .filter(forum_quote_content_snapshot::Column::TenantId.eq(tenant_id))
            .filter(forum_quote_content_snapshot::Column::TargetKind.eq(target_kind))
            .filter(forum_quote_content_snapshot::Column::TargetId.eq(target.id()))
            .filter(forum_quote_content_snapshot::Column::Locale.eq(locale.clone()))
            .one(&self.db)
            .await?
        else {
            return Ok(None);
        };

        let projection = project_stored_discussion(&snapshot.body)?;
        Ok(Some(ForumQuoteContentResponse {
            target_kind: target_kind.to_string(),
            target_id: target.id(),
            revision_id,
            snapshot_id: snapshot.snapshot_id,
            locale,
            title: snapshot.title,
            content: snapshot.body,
            content_html: projection.view.html,
            content_plain_text: projection.plain_text,
        }))
    }
}

fn target_kind_value(kind: ForumContentTargetKind) -> &'static str {
    match kind {
        ForumContentTargetKind::Topic => "topic",
        ForumContentTargetKind::Reply => "reply",
    }
}
