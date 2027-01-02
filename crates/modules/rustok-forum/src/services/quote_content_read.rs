use std::sync::Arc;

use rustok_api::{Action, PortContext, Resource, normalize_locale_tag};
use rustok_core::SecurityContext;
use sea_orm::{
    AccessMode, ColumnTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction, EntityTrait,
    IsolationLevel, QueryFilter, QuerySelect, TransactionTrait, sea_query::Expr,
};
use uuid::Uuid;

use crate::audience::SharedForumAudienceFactsPort;
use crate::dto::ForumQuoteContentResponse;
use crate::entities::{
    forum_domain_event, forum_quote_content_publication, forum_quote_content_snapshot,
    forum_quote_revision_content, forum_relation_revision, forum_reply, forum_topic,
};
use crate::error::{ForumError, ForumResult};
use crate::mentions::{ForumContentTarget, ForumContentTargetKind, ForumQuoteReference};
use crate::ports::taxonomy::ForumTaxonomyPort;
use crate::richtext::project_stored_discussion;
use crate::services::engagement_mode::ForumSettingsProviders;
use crate::services::pending_visibility::can_read_non_public;
use crate::services::rbac::enforce_owned_scope;
use crate::services::topic::TopicService;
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
    publication: Option<rustok_api::SiteLocaleAdmission>,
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
            publication: None,
        }
    }

    pub fn with_publication_locales(
        mut self,
        policy: Option<&rustok_api::SiteLocaleAdmission>,
    ) -> Self {
        self.publication = policy.cloned();
        self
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
        if tenant_id.is_nil() || security.user_id.is_some_and(|id| id.is_nil()) {
            return Ok(None);
        }
        let Ok(reference) = ForumQuoteReference::new(target, revision_id) else {
            return Ok(None);
        };
        // The supplied locale is an assertion, not a fallback or authority.
        let Some(locale) = normalize_locale_tag(locale) else {
            return Ok(None);
        };
        if !owner_read
            && self.publication.as_ref().is_some_and(|policy| {
                !channel_slug
                    .is_some_and(|slug| policy.matches_publication(tenant_id, slug, &locale))
            })
        {
            return Ok(None);
        }
        let visibility =
            ForumTopicAudienceVisibilityService::new(self.db.clone(), self.audience_facts.clone())
                .with_taxonomy_port(self.taxonomy_port.clone())
                .with_settings_providers(self.settings.clone());
        // Reject foreign or malformed authenticated context before any owner
        // data or settings reads, including when a target happens to exist.
        if visibility
            .validate_viewer_context(crate::services::storage_scope(tenant_id)?, &viewer)
            .is_err()
        {
            return Ok(None);
        }

        // All persisted admission inputs and the immutable mapping are read in
        // one snapshot. Remote audience facts are not a distributed snapshot.
        // An anonymous quote reads the tenant policy in the same read-only
        // snapshot as its target and audience information.
        let txn = match self.db.get_database_backend() {
            DatabaseBackend::Postgres => {
                self.db
                    .begin_with_config(
                        Some(IsolationLevel::RepeatableRead),
                        Some(AccessMode::ReadOnly),
                    )
                    .await?
            }
            DatabaseBackend::Sqlite => self.db.begin().await?,
            _ => return Ok(None),
        };
        if !viewer.is_authenticated() {
            match self
                .settings
                .anonymous_reading_allowed_in_tx(&txn, tenant_id)
                .await
            {
                Ok(true) => {}
                Ok(false) => {
                    txn.rollback().await?;
                    return Ok(None);
                }
                Err(error) => {
                    tracing::warn!(error = %error, "forum quote anonymous admission unavailable");
                    if let Err(rollback_error) = txn.rollback().await {
                        tracing::warn!(error = %rollback_error, "forum quote admission rollback failed");
                    }
                    return Ok(None);
                }
            }
        }
        let result = resolve_in_tx(
            &txn,
            &visibility,
            tenant_id,
            &reference,
            &locale,
            security,
            &viewer,
            channel_slug,
            owner_read,
        )
        .await;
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
    let Some(topic_id) = quote_target_topic_if_readable_in_tx(
        txn,
        tenant_id,
        reference.target(),
        security,
        owner_read,
    )
    .await?
    else {
        return Ok(None);
    };
    if !owner_read {
        let Ok(scope) = ForumTopicVisibilityScope::storefront_for_viewer(
            channel_slug,
            viewer.is_authenticated(),
        ) else {
            return Ok(None);
        };
        // Reuse the canonical channel/status predicate. Category and richer
        // audience admission is checked below against the very same snapshot.
        if apply_storefront_visibility(
            forum_topic::Entity::find_by_id(topic_id)
                .filter(forum_topic::Column::TenantId.eq(tenant_id)),
            super::storage_scope(tenant_id)?,
            &scope,
            &[],
        )
        .one(txn)
        .await?
        .is_none()
        {
            return Ok(None);
        }
    }
    match visibility
        .is_topic_owner_visible_in_tx(
            txn,
            crate::services::storage_scope(tenant_id)?,
            topic_id,
            viewer,
        )
        .await
    {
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

/// Shared current target admission for new quote links and historical reads.
/// The caller separately checks topic audience and, for storefront reads,
/// channel/anonymous policy. Tombstones never become readable through RBAC.
pub(super) async fn quote_target_topic_if_readable_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    target: ForumContentTarget,
    security: &SecurityContext,
    owner_read: bool,
) -> ForumResult<Option<Uuid>> {
    let topic_id = match target.kind() {
        ForumContentTargetKind::Topic => target.id(),
        ForumContentTargetKind::Reply => {
            let Some(reply) = forum_reply::Entity::find_by_id(target.id())
                .filter(forum_reply::Column::TenantId.eq(tenant_id))
                // Tombstone columns are not exposed by the SeaORM model.
                .filter(Expr::cust("forum_replies.deleted_at IS NULL"))
                .one(txn)
                .await?
            else {
                return Ok(None);
            };
            if enforce_owned_scope(
                security,
                Resource::ForumReplies,
                Action::Read,
                reply.author_id,
            )
            .is_err()
                || reply.status == ReplyStatus::Deleted
                || (reply.status != ReplyStatus::Approved
                    && (!owner_read
                        || !can_read_non_public(security, Resource::ForumReplies, reply.author_id)))
            {
                return Ok(None);
            }
            reply.topic_id
        }
    };
    let Some(topic) = forum_topic::Entity::find_by_id(topic_id)
        .filter(forum_topic::Column::TenantId.eq(tenant_id))
        .one(txn)
        .await?
    else {
        return Ok(None);
    };
    // Parent Read is mandatory even when the caller can read the reply itself.
    // Archived topics are denied by the storefront predicate, while the canonical
    // owner audience below may still admit their author or a moderator.
    if enforce_owned_scope(
        security,
        Resource::ForumTopics,
        Action::Read,
        topic.author_id,
    )
    .is_err()
        || TopicService::is_topic_deleted(txn, crate::services::storage_scope(tenant_id)?, topic_id)
            .await?
            != Some(false)
        || (!matches!(topic.status, TopicStatus::Open | TopicStatus::Closed)
            && (!owner_read
                || !can_read_non_public(security, Resource::ForumTopics, topic.author_id)))
    {
        return Ok(None);
    }
    Ok(Some(topic_id))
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
        .one(txn)
        .await?
        .ok_or_else(unavailable)?;
    let mapping =
        forum_quote_revision_content::Entity::find_by_id((tenant_id, reference.revision_id()))
            .filter(forum_quote_revision_content::Column::TargetKind.eq(kind))
            .filter(forum_quote_revision_content::Column::TargetId.eq(target.id()))
            .filter(forum_quote_revision_content::Column::Locale.eq(&revision.locale))
            .one(txn)
            .await?
            .ok_or_else(unavailable)?;
    let publication =
        forum_quote_content_publication::Entity::find_by_id((tenant_id, mapping.snapshot_id))
            .filter(forum_quote_content_publication::Column::PublicStatus.eq(public_status))
            .one(txn)
            .await?
            .ok_or_else(unavailable)?;
    let snapshot = forum_quote_content_snapshot::Entity::find_by_id(mapping.snapshot_id)
        .filter(forum_quote_content_snapshot::Column::TenantId.eq(tenant_id))
        .filter(forum_quote_content_snapshot::Column::TargetKind.eq(kind))
        .filter(forum_quote_content_snapshot::Column::TargetId.eq(target.id()))
        .filter(forum_quote_content_snapshot::Column::Locale.eq(&revision.locale))
        .one(txn)
        .await?
        .ok_or_else(unavailable)?;
    if (kind == "topic") != snapshot.title.is_some() {
        return Err(unavailable());
    }
    // Historical evidence must come from the immutable journal, not current
    // status, current text, or a numerically plausible event sequence alone.
    let storage = super::storage_scope(tenant_id)?;
    let capture = storage
        .rows::<forum_domain_event::Entity>()
        .filter(forum_domain_event::Column::SequenceNo.eq(snapshot.content_event_sequence_no))
        .filter(forum_domain_event::Column::AggregateType.eq(kind))
        .filter(forum_domain_event::Column::AggregateId.eq(target.id()))
        .one(txn)
        .await?
        .ok_or_else(unavailable)?;
    let scope = if kind == "topic" {
        "translation"
    } else {
        "body"
    };
    let marker = capture.payload.get("quote_content_snapshot");
    let captured = marker.and_then(serde_json::Value::as_bool) == Some(true)
        || marker.and_then(serde_json::Value::as_i64) == Some(1);
    let capture_status = capture
        .payload
        .get("capture_status")
        .and_then(serde_json::Value::as_str);
    if capture.schema_version != 1
        || capture.event_type != format!("forum.{kind}.updated")
        || capture
            .payload
            .get("locale")
            .and_then(serde_json::Value::as_str)
            != Some(snapshot.locale.as_str())
        || capture
            .payload
            .get("change_scope")
            .and_then(serde_json::Value::as_str)
            != Some(scope)
        || !captured
        || capture_status.is_none()
        || capture
            .payload
            .get("new_status")
            .is_some_and(|value| !value.is_null())
    {
        return Err(unavailable());
    }
    let evidence_matches = match publication.evidence_kind.as_str() {
        "content_capture" => {
            publication.evidence_event_sequence_no == snapshot.content_event_sequence_no
                && capture_status == Some(public_status)
        }
        "status_transition"
            if publication.evidence_event_sequence_no > snapshot.content_event_sequence_no =>
        {
            let transition = storage
                .rows::<forum_domain_event::Entity>()
                .filter(
                    forum_domain_event::Column::SequenceNo
                        .eq(publication.evidence_event_sequence_no),
                )
                .filter(forum_domain_event::Column::AggregateType.eq(kind))
                .filter(forum_domain_event::Column::AggregateId.eq(target.id()))
                .one(txn)
                .await?
                .ok_or_else(unavailable)?;
            transition.schema_version == 1
                && transition.event_type == format!("forum.{kind}.status_changed")
                && transition
                    .payload
                    .get("new_status")
                    .and_then(serde_json::Value::as_str)
                    == Some(public_status)
                && transition
                    .payload
                    .get("old_status")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|old| old != public_status && !old.is_empty())
        }
        _ => false,
    };
    if !evidence_matches {
        return Err(unavailable());
    }

    // A transition admits the latest snapshot of the exact locale at that
    // event, not every prior pending body. Recheck the historical interval
    // rather than comparing to today's body: later edits cannot revoke proof.
    if publication.evidence_kind == "status_transition"
        && forum_quote_content_snapshot::Entity::find()
            .filter(forum_quote_content_snapshot::Column::TenantId.eq(tenant_id))
            .filter(forum_quote_content_snapshot::Column::TargetKind.eq(kind))
            .filter(forum_quote_content_snapshot::Column::TargetId.eq(target.id()))
            .filter(forum_quote_content_snapshot::Column::Locale.eq(&snapshot.locale))
            .filter(
                forum_quote_content_snapshot::Column::ContentEventSequenceNo
                    .gt(snapshot.content_event_sequence_no),
            )
            .filter(
                forum_quote_content_snapshot::Column::ContentEventSequenceNo
                    .lte(publication.evidence_event_sequence_no),
            )
            .select_only()
            .column(forum_quote_content_snapshot::Column::SnapshotId)
            .into_tuple::<i64>()
            .one(txn)
            .await?
            .is_some()
    {
        return Err(unavailable());
    }
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{
        ConnectOptions, ConnectionTrait, Database, DbBackend, Statement, TransactionTrait,
    };

    async fn quote_history_db() -> DatabaseConnection {
        let mut options = ConnectOptions::new(format!(
            "sqlite:file:forum_quote_history_{}?mode=memory&cache=shared",
            Uuid::new_v4()
        ));
        options
            .max_connections(1)
            .min_connections(1)
            .sqlx_logging(false);
        let db = Database::connect(options).await.expect("sqlite connection");
        db.execute_unprepared(
            "CREATE TABLE forum_relation_revisions (
                revision_id INTEGER PRIMARY KEY,
                tenant_id TEXT NOT NULL,
                target_kind TEXT NOT NULL,
                target_id TEXT NOT NULL,
                locale TEXT NOT NULL,
                projection_fingerprint TEXT NOT NULL,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE forum_quote_content_snapshots (
                snapshot_id INTEGER PRIMARY KEY,
                tenant_id TEXT NOT NULL,
                target_kind TEXT NOT NULL,
                target_id TEXT NOT NULL,
                locale TEXT NOT NULL,
                title TEXT,
                body TEXT NOT NULL,
                content_event_sequence_no INTEGER NOT NULL,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE forum_quote_revision_content (
                tenant_id TEXT NOT NULL,
                target_kind TEXT NOT NULL,
                target_id TEXT NOT NULL,
                locale TEXT NOT NULL,
                relation_revision_id INTEGER NOT NULL,
                snapshot_id INTEGER NOT NULL,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                PRIMARY KEY (tenant_id, relation_revision_id)
            );
            CREATE TABLE forum_domain_events (
                sequence_no INTEGER PRIMARY KEY,
                event_id TEXT NOT NULL,
                tenant_id TEXT NOT NULL,
                aggregate_type TEXT NOT NULL,
                aggregate_id TEXT NOT NULL,
                event_type TEXT NOT NULL,
                schema_version INTEGER NOT NULL DEFAULT 1,
                actor_id TEXT,
                payload TEXT NOT NULL,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE forum_quote_content_publications (
                tenant_id TEXT NOT NULL,
                snapshot_id INTEGER NOT NULL,
                evidence_kind TEXT NOT NULL,
                evidence_event_sequence_no INTEGER NOT NULL,
                public_status TEXT NOT NULL,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                PRIMARY KEY (tenant_id, snapshot_id)
            );",
        )
        .await
        .expect("quote history fixture schema");
        db
    }

    #[tokio::test]
    async fn quote_reads_reject_foreign_context_before_touching_owner_storage() {
        use rustok_api::{Permission, PortActor};
        let db = Database::connect("sqlite::memory:").await.unwrap();
        // Intentionally no Forum tables: a rejected principal must not reach SQL.
        let service = ForumQuoteContentReadService::new(db, None);
        let tenant = Uuid::new_v4();
        let user = Uuid::new_v4();
        let target = ForumContentTarget::topic(Uuid::new_v4());
        let security =
            SecurityContext::from_permission_snapshot(Some(user), &[Permission::FORUM_TOPICS_READ]);
        for context_tenant in [Uuid::new_v4().to_string(), "invalid".to_string()] {
            let context = PortContext::new(
                context_tenant,
                PortActor::user(user.to_string()),
                "en",
                "quote-tenant",
            );
            assert!(
                service
                    .resolve_authenticated_owner_visible(
                        tenant,
                        security.clone(),
                        context.clone(),
                        target,
                        1,
                        "en",
                    )
                    .await
                    .unwrap()
                    .is_none()
            );
            assert!(
                service
                    .resolve_authenticated_storefront_visible(
                        tenant,
                        security.clone(),
                        context,
                        target,
                        1,
                        "en",
                    )
                    .await
                    .unwrap()
                    .is_none()
            );
        }
    }

    struct QuoteAnonymousPolicy;
    #[async_trait::async_trait]
    impl rustok_api::StaticModuleSettingsReader for QuoteAnonymousPolicy {
        async fn settings(
            &self,
            _: Uuid,
            _: &str,
        ) -> Result<Option<rustok_api::StaticModuleSettingsSnapshot>, rustok_api::PortError>
        {
            panic!("quote admission must not use a pretransaction policy snapshot");
        }
    }
    #[async_trait::async_trait]
    impl rustok_api::StaticModuleSettingsTransactionReader for QuoteAnonymousPolicy {
        async fn settings_in_tx(
            &self,
            _: &DatabaseTransaction,
            _: Uuid,
            _: &str,
        ) -> Result<Option<rustok_api::StaticModuleSettingsSnapshot>, rustok_api::PortError>
        {
            Ok(Some(rustok_api::StaticModuleSettingsSnapshot {
                enabled: Some(true),
                settings: serde_json::json!({"allow_anonymous_reading": false}),
            }))
        }
    }

    #[tokio::test]
    async fn quote_anonymous_policy_denial_and_missing_transaction_reader_fail_closed() {
        use rustok_api::{
            SharedStaticModuleSettingsReader, SharedStaticModuleSettingsTransactionReader,
        };
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let tenant = Uuid::new_v4();
        let target = ForumContentTarget::topic(Uuid::new_v4());
        for with_transaction_reader in [false, true] {
            let providers = ForumSettingsProviders::from_optional_readers(
                Some(SharedStaticModuleSettingsReader(Arc::new(
                    QuoteAnonymousPolicy,
                ))),
                with_transaction_reader.then(|| {
                    SharedStaticModuleSettingsTransactionReader(Arc::new(QuoteAnonymousPolicy))
                }),
            );
            let service = ForumQuoteContentReadService::new(db.clone(), None)
                .with_settings_providers(providers);
            // No Forum tables: denial must occur before any target lookup.
            assert!(
                service
                    .resolve_public_storefront_visible(tenant, target, 1, "en", None)
                    .await
                    .unwrap()
                    .is_none()
            );
        }
    }

    #[tokio::test]
    async fn published_quote_snapshot_requires_exact_mapping_tenant_and_evidence() {
        let db = quote_history_db().await;
        let tenant_id = Uuid::new_v4();
        let foreign_tenant_id = Uuid::new_v4();
        let topic_id = Uuid::new_v4();
        let revision_id = 41_i64;
        let snapshot_id = 71_i64;
        let body = r#"{"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"Pinned body"}]}]}"#;

        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO forum_relation_revisions \
             (revision_id, tenant_id, target_kind, target_id, locale, projection_fingerprint) \
             VALUES (?, ?, 'topic', ?, 'en', ?)",
            [
                revision_id.into(),
                tenant_id.into(),
                topic_id.into(),
                "a".repeat(64).into(),
            ],
        ))
        .await
        .expect("relation revision fixture");
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO forum_quote_content_snapshots \
             (snapshot_id, tenant_id, target_kind, target_id, locale, title, body, content_event_sequence_no) \
             VALUES (?, ?, 'topic', ?, 'en', 'Pinned title', ?, 100)",
            [
                snapshot_id.into(),
                tenant_id.into(),
                topic_id.into(),
                body.into(),
            ],
        ))
        .await
        .expect("content snapshot fixture");
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO forum_quote_revision_content \
             (tenant_id, target_kind, target_id, locale, relation_revision_id, snapshot_id) \
             VALUES (?, 'topic', ?, 'en', ?, ?)",
            [
                tenant_id.into(),
                topic_id.into(),
                revision_id.into(),
                snapshot_id.into(),
            ],
        ))
        .await
        .expect("revision mapping fixture");
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO forum_quote_content_publications \
             (tenant_id, snapshot_id, evidence_kind, evidence_event_sequence_no, public_status) \
             VALUES (?, ?, 'content_capture', 100, 'open')",
            [tenant_id.into(), snapshot_id.into()],
        ))
        .await
        .expect("publication fixture");

        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO forum_domain_events
             (sequence_no, event_id, tenant_id, aggregate_type, aggregate_id, event_type, payload)
             VALUES (100, ?, ?, 'topic', ?, 'forum.topic.updated', ?)",
            [
                Uuid::new_v4().into(),
                tenant_id.into(),
                topic_id.into(),
                serde_json::json!({"locale": "en", "change_scope": "translation",
                 "capture_status": "open", "quote_content_snapshot": 1})
                .to_string()
                .into(),
            ],
        ))
        .await
        .expect("capture journal fixture");

        let reference = ForumQuoteReference::new(ForumContentTarget::topic(topic_id), revision_id)
            .expect("valid quote reference");
        let txn = db.begin().await.expect("read transaction");
        let snapshot = load_published_quote_snapshot(&txn, tenant_id, &reference)
            .await
            .expect("exact published snapshot should resolve");
        assert_eq!(snapshot.snapshot_id, snapshot_id);
        assert_eq!(snapshot.title.as_deref(), Some("Pinned title"));
        assert_eq!(snapshot.body, body);
        txn.commit().await.expect("commit read transaction");

        let txn = db.begin().await.expect("foreign tenant transaction");
        assert!(
            load_published_quote_snapshot(&txn, foreign_tenant_id, &reference)
                .await
                .is_err(),
            "a foreign tenant must not resolve the same revision ID"
        );
        txn.rollback()
            .await
            .expect("rollback foreign tenant transaction");

        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE forum_quote_content_publications \
             SET evidence_kind = 'status_transition', evidence_event_sequence_no = 99 \
             WHERE tenant_id = ? AND snapshot_id = ?",
            [tenant_id.into(), snapshot_id.into()],
        ))
        .await
        .expect("invalid evidence fixture update");
        let txn = db.begin().await.expect("invalid evidence transaction");
        assert!(
            load_published_quote_snapshot(&txn, tenant_id, &reference)
                .await
                .is_err(),
            "a status transition must follow the captured content event"
        );
        txn.rollback()
            .await
            .expect("rollback invalid evidence transaction");

        db.execute_unprepared(
            "UPDATE forum_quote_content_publications SET evidence_event_sequence_no = 101",
        )
        .await
        .unwrap();
        // Missing journal entry, wrong target, and wrong public status all fail closed.
        for event_target in [None, Some(Uuid::new_v4()), Some(topic_id)] {
            if let Some(event_target) = event_target {
                db.execute_unprepared("DELETE FROM forum_domain_events WHERE sequence_no = 101")
                    .await
                    .unwrap();
                db.execute_raw(Statement::from_sql_and_values(
                    DbBackend::Sqlite,
                    "INSERT INTO forum_domain_events
                     (sequence_no, event_id, tenant_id, aggregate_type, aggregate_id, event_type, payload)
                     VALUES (101, ?, ?, 'topic', ?, 'forum.topic.status_changed', ?)",
                    [Uuid::new_v4().into(), tenant_id.into(), event_target.into(),
                     serde_json::json!({"old_status": "pending", "new_status": "closed"}).to_string().into()],
                )).await.unwrap();
            }
            let txn = db.begin().await.unwrap();
            assert!(matches!(
                load_published_quote_snapshot(&txn, tenant_id, &reference).await,
                Err(ForumError::QuoteTargetUnavailable)
            ));
            txn.rollback().await.unwrap();
        }
        db.execute_unprepared(
            "UPDATE forum_domain_events SET payload = json_object('old_status', 'pending', 'new_status', 'open')
             WHERE sequence_no = 101",
        ).await.unwrap();
        let txn = db.begin().await.unwrap();
        assert_eq!(
            load_published_quote_snapshot(&txn, tenant_id, &reference)
                .await
                .unwrap()
                .snapshot_id,
            snapshot_id
        );
        txn.commit().await.unwrap();
        // The evidence at sequence 110 can admit only the latest body of
        // this locale at that point. Future edits and other locales are not
        // grounds to invalidate the already published snapshot.
        db.execute_unprepared(
            "UPDATE forum_domain_events SET sequence_no = 110 WHERE sequence_no = 101;
             UPDATE forum_quote_content_publications SET evidence_event_sequence_no = 110;
             INSERT INTO forum_quote_content_snapshots
                 (snapshot_id, tenant_id, target_kind, target_id, locale, title, body, content_event_sequence_no)
             SELECT 72, tenant_id, target_kind, target_id, locale, title, body, 120
             FROM forum_quote_content_snapshots WHERE snapshot_id = 71;
             INSERT INTO forum_quote_content_snapshots
                 (snapshot_id, tenant_id, target_kind, target_id, locale, title, body, content_event_sequence_no)
             SELECT 73, tenant_id, target_kind, target_id, 'de', title, body, 105
             FROM forum_quote_content_snapshots WHERE snapshot_id = 71;",
        ).await.unwrap();
        let txn = db.begin().await.unwrap();
        assert_eq!(
            load_published_quote_snapshot(&txn, tenant_id, &reference)
                .await
                .unwrap()
                .snapshot_id,
            snapshot_id,
        );
        txn.commit().await.unwrap();

        db.execute_unprepared(
            "INSERT INTO forum_quote_content_snapshots
                 (snapshot_id, tenant_id, target_kind, target_id, locale, title, body, content_event_sequence_no)
             SELECT 74, tenant_id, target_kind, target_id, locale, title, body, 105
             FROM forum_quote_content_snapshots WHERE snapshot_id = 71;",
        ).await.unwrap();
        let txn = db.begin().await.unwrap();
        assert!(
            matches!(
                load_published_quote_snapshot(&txn, tenant_id, &reference).await,
                Err(ForumError::QuoteTargetUnavailable)
            ),
            "a later same-locale capture before approval invalidates the claimed evidence even with identical text"
        );
        txn.rollback().await.unwrap();
        db.execute_unprepared("DELETE FROM forum_quote_content_snapshots WHERE snapshot_id = 74")
            .await
            .unwrap();

        db.execute_unprepared(
            "UPDATE forum_domain_events SET payload = json_object('locale', 'ru', 'change_scope', 'translation',
             'capture_status', 'open', 'quote_content_snapshot', 1) WHERE sequence_no = 100",
        ).await.unwrap();
        let txn = db.begin().await.unwrap();
        assert!(matches!(
            load_published_quote_snapshot(&txn, tenant_id, &reference).await,
            Err(ForumError::QuoteTargetUnavailable)
        ));
        txn.rollback().await.unwrap();
    }
}
