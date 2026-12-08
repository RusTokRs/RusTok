use std::sync::Arc;

use rustok_api::{Action, PortContext, Resource, normalize_locale_tag};
use rustok_core::SecurityContext;
use sea_orm::{
    AccessMode, ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseConnection,
    DatabaseTransaction, EntityTrait, IsolationLevel, QueryFilter, TransactionTrait,
};
use uuid::Uuid;

use crate::audience::SharedForumAudienceFactsPort;
use crate::dto::ForumQuoteContentResponse;
use crate::entities::{
    forum_quote_content_publication, forum_quote_content_snapshot, forum_quote_revision_content,
    forum_relation_revision, forum_reply, forum_topic,
};
use crate::error::{ForumError, ForumResult};
use crate::mentions::{ForumContentTarget, ForumContentTargetKind, ForumQuoteReference};
use crate::ports::taxonomy::ForumTaxonomyPort;
use crate::richtext::project_stored_discussion;
use crate::services::engagement_mode::ForumSettingsProviders;
use crate::services::pending_visibility::can_read_non_public;
use crate::services::rbac::enforce_owned_scope;
use crate::services::topic_audience_visibility::{
    ForumTopicAudienceViewer, ForumTopicAudienceVisibilityService,
};
use crate::services::topic_visibility::{ForumTopicVisibilityScope, apply_storefront_visibility};
use crate::state_machine::{ReplyStatus, TopicStatus};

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
        let Ok(viewer) = ForumTopicAudienceViewer::authenticated(security.clone(), context) else {
            return Ok(None);
        };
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
        let Ok(viewer) = ForumTopicAudienceViewer::authenticated(security.clone(), context) else {
            return Ok(None);
        };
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
        if tenant_id.is_nil() {
            return Ok(None);
        }
        let Ok(reference) = ForumQuoteReference::new(target, revision_id) else {
            return Ok(None);
        };
        // The supplied locale is an assertion, not a fallback or authority.
        let Some(locale) = normalize_locale_tag(locale) else {
            return Ok(None);
        };
        let visibility = ForumTopicAudienceVisibilityService::new(
            self.db.clone(), self.audience_facts.clone(),
        )
        .with_taxonomy_port(self.taxonomy_port.clone())
        .with_settings_providers(self.settings.clone());
        if !viewer.is_authenticated() {
            match visibility.anonymous_reading_allowed(tenant_id).await {
                Ok(true) => {}
                Ok(false) => return Ok(None),
                Err(error) => {
                    tracing::warn!(error = %error, "forum quote anonymous admission unavailable");
                    return Ok(None);
                }
            }
        }

        // All persisted admission inputs and the immutable mapping are read in
        // one snapshot. Remote audience facts are not a distributed snapshot.
        let txn = match self.db.get_database_backend() {
            DatabaseBackend::Postgres => self.db.begin_with_config(
                Some(IsolationLevel::RepeatableRead), Some(AccessMode::ReadOnly),
            ).await?,
            DatabaseBackend::Sqlite => self.db.begin().await?,
            _ => return Ok(None),
        };
        let result = resolve_in_tx(
            &txn, &visibility, tenant_id, &reference, &locale, security,
            &viewer, channel_slug, owner_read,
        ).await;
        match result {
            Ok(response) => {
                txn.commit().await?;
                Ok(response)
            }
            Err(error) => {
                if let Err(rollback_error) = txn.rollback().await {
                    tracing::warn!(error = %rollback_error, "forum quote read rollback failed");
                }
                Err(error)
            }
        }
    }
}

async fn resolve_in_tx(
    txn: &DatabaseTransaction,
    visibility: &ForumTopicAudienceVisibilityService,
    tenant_id: Uuid,
    reference: &ForumQuoteReference,
    locale: &str,
    security: &SecurityContext,
    viewer: &ForumTopicAudienceViewer,
    channel_slug: Option<&str>,
    owner_read: bool,
) -> ForumResult<Option<ForumQuoteContentResponse>> {
    let target = reference.target();
    let topic_id = match target.kind() {
        ForumContentTargetKind::Topic => target.id(),
        ForumContentTargetKind::Reply => {
            let Some(reply) = forum_reply::Entity::find_by_id(target.id())
                .filter(forum_reply::Column::TenantId.eq(tenant_id))
                .one(txn).await?
            else {
                return Ok(None);
            };
            if enforce_owned_scope(security, Resource::ForumReplies, Action::Read, reply.author_id).is_err()
                || reply.status == ReplyStatus::Deleted
                || (reply.status != ReplyStatus::Approved
                    && (!owner_read || !can_read_non_public(security, Resource::ForumReplies, reply.author_id)))
            {
                return Ok(None);
            }
            reply.topic_id
        }
    };
    let Some(topic) = forum_topic::Entity::find_by_id(topic_id)
        .filter(forum_topic::Column::TenantId.eq(tenant_id))
        .one(txn).await?
    else {
        return Ok(None);
    };
    // Parent Read is mandatory even when the caller can read the reply itself.
    if enforce_owned_scope(security, Resource::ForumTopics, Action::Read, topic.author_id).is_err()
        || topic.status == TopicStatus::Archived
    {
        return Ok(None);
    }
    if !owner_read {
        let Ok(scope) = ForumTopicVisibilityScope::storefront_for_viewer(
            channel_slug, viewer.is_authenticated(),
        ) else {
            return Ok(None);
        };
        // Reuse the canonical channel/status predicate. Category and richer
        // audience admission is checked below against the very same snapshot.
        if apply_storefront_visibility(
            forum_topic::Entity::find_by_id(topic_id)
                .filter(forum_topic::Column::TenantId.eq(tenant_id)),
            tenant_id, &scope, &[],
        ).one(txn).await?.is_none() {
            return Ok(None);
        }
    }
    match visibility.is_topic_owner_visible_in_tx(txn, tenant_id, topic_id, viewer).await {
        Ok(true) => {}
        Ok(false) => return Ok(None),
        Err(error) => {
            tracing::warn!(error = %error, "forum quote audience admission unavailable");
            return Ok(None);
        }
    }

    let snapshot = match load_published_quote_snapshot(txn, tenant_id, reference).await {
        Ok(snapshot) if snapshot.locale == locale => snapshot,
        Ok(_) | Err(ForumError::QuoteTargetUnavailable) => return Ok(None),
        Err(error) => return Err(error),
    };
    let projection = match project_stored_discussion(&snapshot.body) {
        Ok(projection) => projection,
        Err(_) => {
            tracing::warn!("forum quote snapshot contains invalid rich text");
            return Ok(None);
        }
    };
    Ok(Some(ForumQuoteContentResponse {
        target_kind: snapshot.target_kind,
        target_id: snapshot.target_id,
        revision_id: reference.revision_id(),
        snapshot_id: snapshot.snapshot_id,
        locale: snapshot.locale,
        title: snapshot.title,
        content: snapshot.body,
        content_html: projection.view.html,
        content_plain_text: projection.plain_text,
    }))
}

/// Shared immutable admission for both quote creation and resolution. A caller
/// must separately authorize the current target and parent topic.
pub(super) async fn load_published_quote_snapshot(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    reference: &ForumQuoteReference,
) -> ForumResult<forum_quote_content_snapshot::Model> {
    let unavailable = ForumError::quote_target_unavailable;
    let target = reference.target();
    let (kind, public_status) = match target.kind() {
        ForumContentTargetKind::Topic => ("topic", "open"),
        ForumContentTargetKind::Reply => ("reply", "approved"),
    };
    let revision = forum_relation_revision::Entity::find_by_id(reference.revision_id())
        .filter(forum_relation_revision::Column::TenantId.eq(tenant_id))
        .filter(forum_relation_revision::Column::TargetKind.eq(kind))
        .filter(forum_relation_revision::Column::TargetId.eq(target.id()))
        .one(txn).await?.ok_or_else(unavailable)?;
    let mapping = forum_quote_revision_content::Entity::find_by_id((tenant_id, reference.revision_id()))
        .filter(forum_quote_revision_content::Column::TargetKind.eq(kind))
        .filter(forum_quote_revision_content::Column::TargetId.eq(target.id()))
        .filter(forum_quote_revision_content::Column::Locale.eq(&revision.locale))
        .one(txn).await?.ok_or_else(unavailable)?;
    let publication = forum_quote_content_publication::Entity::find_by_id((tenant_id, mapping.snapshot_id))
        .filter(forum_quote_content_publication::Column::PublicStatus.eq(public_status))
        .one(txn).await?.ok_or_else(unavailable)?;
    let snapshot = forum_quote_content_snapshot::Entity::find_by_id(mapping.snapshot_id)
        .filter(forum_quote_content_snapshot::Column::TenantId.eq(tenant_id))
        .filter(forum_quote_content_snapshot::Column::TargetKind.eq(kind))
        .filter(forum_quote_content_snapshot::Column::TargetId.eq(target.id()))
        .filter(forum_quote_content_snapshot::Column::Locale.eq(&revision.locale))
        .one(txn).await?.ok_or_else(unavailable)?;
    let evidence_matches = match publication.evidence_kind.as_str() {
        "content_capture" => publication.evidence_event_sequence_no == snapshot.content_event_sequence_no,
        "status_transition" => publication.evidence_event_sequence_no > snapshot.content_event_sequence_no,
        _ => false,
    };
    if (kind == "topic") != snapshot.title.is_some() || !evidence_matches {
        return Err(unavailable());
    }
    Ok(snapshot)
}
