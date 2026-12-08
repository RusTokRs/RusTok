use crate::entities::{
    forum_audience_mention, forum_domain_event, forum_quote,
    forum_quote_content_publication, forum_quote_revision_content, forum_relation_revision,
    forum_reply, forum_reply_body, forum_topic, forum_topic_translation, forum_user_mention,
};
use crate::error::{ForumError, ForumResult};
use crate::mentions::{
    FORUM_MAX_QUOTE_REFERENCES_PER_REVISION, ForumContentTarget, ForumContentTargetKind,
    ForumMentionAudience, ForumMentionPolicy, ForumQuoteReference, ForumResolvedMentions,
    ForumRevisionIdentity, extract_forum_mention_candidates, resolve_forum_mentions,
    validate_forum_quote_references,
};
use chrono::Utc;
use rustok_api::{
    Action, PLATFORM_FALLBACK_LOCALE, PortContext, Resource, RichTextDocument, normalize_locale_tag,
};
use rustok_core::events::TransactionalEventBus;
use rustok_core::{PermissionScope, SecurityContext};
use rustok_events::ForumMentionEvent;
use rustok_profiles::{ProfileService, ProfilesReader};
use sea_orm::{
    ActiveModelTrait,
    ActiveValue::{NotSet, Set},
    ColumnTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, EntityTrait,
    QueryFilter, QueryOrder, QuerySelect,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::sync::Arc;
use uuid::Uuid;

impl MentionRelationService {
    /// Persist one already-admitted FORUM-34M relation projection inside an
    /// existing Forum owner transaction.
    ///
    /// The bridge deliberately reuses the established relation persistence
    /// path so source locking, persisted-body fingerprint validation, replay
    /// detection and relation revision writes stay single-owned. Import callers
    /// provide the historical actor explicitly; no operator security context is
    /// consulted or substituted for the source author.
    pub(crate) async fn persist_import_admitted_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        relation: &crate::import_relation_preparation::ForumPreparedImportContentRelations,
        document: &RichTextDocument,
        actor_id: Option<Uuid>,
        event_mode: crate::import_relation_preparation::ForumImportRelationEventMode,
    ) -> ForumResult<Option<MentionRelationSyncResult>> {
        if tenant_id.is_nil() || relation.target.id().is_nil() {
            return Err(ForumError::Validation(
                "Forum import relation persistence requires non-nil tenant and target IDs"
                    .to_string(),
            ));
        }
        if actor_id.is_some_and(|actor_id| actor_id.is_nil()) {
            return Err(ForumError::Validation(
                "Forum import relation persistence actor ID cannot be nil".to_string(),
            ));
        }
        validate_import_relation_source(relation)?;

        let locale = normalize_locale_tag(&relation.locale).ok_or_else(|| {
            ForumError::Validation(
                "Forum import relation persistence requires a valid locale".to_string(),
            )
        })?;
        if locale != relation.locale {
            return Err(ForumError::Validation(
                "Forum import relation persistence locale must already be normalized".to_string(),
            ));
        }
        if !relation.quotes.is_empty() {
            return Err(ForumError::Validation(
                "Forum import relation persistence does not support admitted quote revisions yet"
                    .to_string(),
            ));
        }

        let policy = ForumMentionPolicy {
            max_targets: crate::mentions::FORUM_MAX_MENTION_TARGETS_PER_REVISION,
            allow_moderator_audience: true,
        };
        let extracted = extract_forum_mention_candidates(document, policy)?;

        match relation.mode {
            crate::import_relation_preparation::ForumImportRelationMode::SuppressRelations => {
                if !relation.mentions.is_empty()
                    || !relation.audiences.is_empty()
                    || !relation.quotes.is_empty()
                {
                    return Err(ForumError::Validation(
                        "Suppressed Forum import relations must not contain relation facts"
                            .to_string(),
                    ));
                }
                if event_mode
                    == crate::import_relation_preparation::ForumImportRelationEventMode::EmitAddedTargetEvents
                    && extracted.target_count() > 0
                {
                    return Err(ForumError::Validation(
                        "Forum import relation event emission requires mention relation materialization"
                            .to_string(),
                    ));
                }
                Ok(None)
            }
            crate::import_relation_preparation::ForumImportRelationMode::MaterializeRelations => {
                let resolved = ForumResolvedMentions::from_import_admission(
                    relation
                        .mentions
                        .iter()
                        .map(|mention| (mention.user_id, mention.handle.clone())),
                    relation.audiences.iter().copied(),
                )?;
                let handles = resolved
                    .users()
                    .iter()
                    .map(|mention| mention.handle().to_string())
                    .collect::<Vec<_>>();
                if handles.as_slice() != extracted.handles() {
                    return Err(ForumError::Validation(
                        "Forum import admitted mention handles do not match source RichText"
                            .to_string(),
                    ));
                }
                if resolved.audiences() != extracted.audiences() {
                    return Err(ForumError::Validation(
                        "Forum import admitted mention audiences do not match source RichText"
                            .to_string(),
                    ));
                }

                let quotes = Vec::new();
                let canonical_body = crate::richtext::serialize_discussion(document.clone())?;
                let projection_fingerprint = projection_fingerprint(
                    &canonical_body,
                    resolved.users(),
                    resolved.audiences(),
                    &quotes,
                );
                let prepared = PreparedMentionRelations {
                    tenant_id,
                    actor_id,
                    quote_security: None,
                    quote_context: None,
                    quote_facts: None,
                    quote_taxonomy: Arc::new(crate::NoopForumTaxonomyPort),
                    target: relation.target,
                    locale,
                    projection_fingerprint,
                    resolved,
                    quotes,
                };

                let result = match event_mode {
                    crate::import_relation_preparation::ForumImportRelationEventMode::SuppressAddedTargetEvents => {
                        let persistence = MentionRelationService {
                            db: self.db.clone(),
                            profiles: self.profiles.clone(),
                            event_bus: None,
                        };
                        persistence.persist_in_tx(txn, prepared).await?
                    }
                    crate::import_relation_preparation::ForumImportRelationEventMode::EmitAddedTargetEvents => {
                        if extracted.target_count() > 0 && self.event_bus.is_none() {
                            return Err(ForumError::Validation(
                                "Forum import relation event emission requires an owner event bus"
                                    .to_string(),
                            ));
                        }
                        self.persist_in_tx(txn, prepared).await?
                    }
                };
                Ok(Some(result))
            }
        }
    }
}

fn validate_import_relation_source(
    relation: &crate::import_relation_preparation::ForumPreparedImportContentRelations,
) -> ForumResult<()> {
    if relation.source.source != crate::import_mapping::FORUM_IMPORT_SOURCE_NODEBB {
        return Err(ForumError::Validation(
            "Forum import relation persistence requires a NodeBB source reference".to_string(),
        ));
    }
    let expected_target_kind = match relation.source.kind {
        crate::import_mapping::ForumImportEntityKind::Topic => ForumContentTargetKind::Topic,
        crate::import_mapping::ForumImportEntityKind::Post => ForumContentTargetKind::Reply,
        _ => {
            return Err(ForumError::Validation(
                "Forum import relation persistence source kind cannot target content relations"
                    .to_string(),
            ));
        }
    };
    if relation.target.kind() != expected_target_kind {
        return Err(ForumError::Validation(
            "Forum import relation persistence source kind does not match owner target kind"
                .to_string(),
        ));
    }
    Ok(())
}

pub(crate) struct MentionRelationService {
    db: DatabaseConnection,
    profiles: Arc<dyn ProfilesReader>,
    event_bus: Option<TransactionalEventBus>,
}

pub(crate) struct PreparedMentionRelations {
    tenant_id: Uuid,
    actor_id: Option<Uuid>,
    quote_security: Option<SecurityContext>,
    quote_context: Option<PortContext>,
    quote_facts: Option<crate::SharedForumAudienceFactsPort>,
    quote_taxonomy: Arc<dyn crate::ForumTaxonomyPort>,
    target: ForumContentTarget,
    locale: String,
    projection_fingerprint: String,
    resolved: ForumResolvedMentions,
    quotes: Vec<ForumQuoteReference>,
}

impl PreparedMentionRelations {
    pub(crate) fn with_quote_audience(
        mut self,
        taxonomy: Arc<dyn crate::ForumTaxonomyPort>,
        facts: Option<crate::SharedForumAudienceFactsPort>,
        context: Option<PortContext>,
    ) -> Self {
        self.quote_taxonomy = taxonomy;
        self.quote_facts = facts;
        self.quote_context = context;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MentionRelationSyncResult {
    source: ForumRevisionIdentity,
    replayed: bool,
    added_user_ids: Vec<Uuid>,
    added_audiences: Vec<ForumMentionAudience>,
    mention_count: usize,
    quote_count: usize,
}

impl MentionRelationSyncResult {
    pub(crate) fn source(&self) -> &ForumRevisionIdentity {
        &self.source
    }

    #[cfg(test)]
    pub(crate) fn replayed(&self) -> bool {
        self.replayed
    }

    pub(crate) fn added_user_ids(&self) -> &[Uuid] {
        &self.added_user_ids
    }

    pub(crate) fn added_audiences(&self) -> &[ForumMentionAudience] {
        &self.added_audiences
    }

    #[cfg(test)]
    pub(crate) fn mention_count(&self) -> usize {
        self.mention_count
    }

    #[cfg(test)]
    pub(crate) fn quote_count(&self) -> usize {
        self.quote_count
    }
}

impl MentionRelationService {
    pub(crate) fn new(db: DatabaseConnection, event_bus: Option<TransactionalEventBus>) -> Self {
        Self {
            profiles: Arc::new(ProfileService::new(db.clone())),
            db,
            event_bus,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_profiles(db: DatabaseConnection, profiles: Arc<dyn ProfilesReader>) -> Self {
        Self {
            db,
            profiles,
            event_bus: None,
        }
    }

    async fn revalidate_resolved(&self, prepared: &PreparedMentionRelations) -> ForumResult<()> {
        if prepared.resolved.users().is_empty() {
            return Ok(());
        }
        let handles = prepared
            .resolved
            .users()
            .iter()
            .map(|m| m.handle().to_string())
            .collect::<Vec<_>>();
        let fresh = self
            .profiles
            .find_profile_records_by_handles(
                prepared.tenant_id,
                &handles,
                Some(prepared.locale.as_str()),
                Some(PLATFORM_FALLBACK_LOCALE),
            )
            .await
            .map_err(|_| ForumError::MentionTargetUnavailable)?;
        if fresh.len() != prepared.resolved.users().len() {
            return Err(ForumError::MentionTargetUnavailable);
        }
        let mut expected: std::collections::BTreeMap<String, Uuid> = prepared
            .resolved
            .users()
            .iter()
            .map(|m| (m.handle().to_ascii_lowercase(), m.user_id()))
            .collect();
        for (handle_key, record) in fresh {
            let key = handle_key.to_ascii_lowercase();
            let Some(expected_id) = expected.remove(&key) else {
                return Err(ForumError::MentionTargetUnavailable);
            };
            if record.user_id != expected_id {
                return Err(ForumError::MentionTargetUnavailable);
            }
            if record.status != rustok_profiles::ProfileStatus::Active {
                return Err(ForumError::MentionTargetUnavailable);
            }
            if record.visibility != rustok_profiles::ProfileVisibility::Public
                && record.visibility != rustok_profiles::ProfileVisibility::Authenticated
            {
                return Err(ForumError::MentionTargetUnavailable);
            }
        }
        if !expected.is_empty() {
            return Err(ForumError::MentionTargetUnavailable);
        }
        Ok(())
    }

    pub(crate) async fn prepare(
        &self,
        tenant_id: Uuid,
        target: ForumContentTarget,
        locale: &str,
        document: &RichTextDocument,
        security: &SecurityContext,
        quotes: impl IntoIterator<Item = ForumQuoteReference>,
    ) -> ForumResult<PreparedMentionRelations> {
        if tenant_id.is_nil() || target.id().is_nil() {
            return Err(ForumError::Validation(
                "Forum relation source requires non-nil tenant and target IDs".to_string(),
            ));
        }
        let locale = normalize_locale_tag(locale).ok_or_else(|| {
            ForumError::Validation("Forum relation source requires a valid locale".to_string())
        })?;
        let policy = ForumMentionPolicy {
            allow_moderator_audience: !matches!(
                security.get_scope(source_resource(target.kind()), Action::Moderate),
                PermissionScope::None
            ),
            ..ForumMentionPolicy::default()
        };
        let candidates = extract_forum_mention_candidates(document, policy)?;
        let resolved = resolve_forum_mentions(
            self.profiles.as_ref(),
            tenant_id,
            candidates,
            Some(&locale),
            Some(&locale),
        )
        .await?;
        let quotes = quotes.into_iter().collect::<BTreeSet<_>>();
        if quotes.len() > FORUM_MAX_QUOTE_REFERENCES_PER_REVISION {
            return Err(ForumError::Validation(format!(
                "Forum revision exceeds the {FORUM_MAX_QUOTE_REFERENCES_PER_REVISION}-quote limit"
            )));
        }
        let quotes = quotes.into_iter().collect::<Vec<_>>();
        let canonical_body = crate::richtext::serialize_discussion(document.clone())?;
        let projection_fingerprint = projection_fingerprint(
            &canonical_body,
            resolved.users(),
            resolved.audiences(),
            &quotes,
        );

        Ok(PreparedMentionRelations {
            tenant_id,
            actor_id: security.user_id,
            quote_security: Some(security.clone()),
            quote_context: None,
            quote_facts: None,
            quote_taxonomy: Arc::new(crate::NoopForumTaxonomyPort),
            target,
            locale,
            projection_fingerprint,
            resolved,
            quotes,
        })
    }

    pub(crate) async fn persist_in_tx(
        &self,
        txn: &DatabaseTransaction,
        prepared: PreparedMentionRelations,
    ) -> ForumResult<MentionRelationSyncResult> {
        lock_source_in_tx(txn, prepared.tenant_id, prepared.target).await?;
        ensure_prepared_matches_source_in_tx(txn, &prepared).await?;
        // Re-validate resolved handles inside the write transaction window so a
        // profile that became blocked/private/deleted between prepare and persist
        // does not create a stale mention.
        self.revalidate_resolved(&prepared).await?;
        let latest =
            latest_revision_in_tx(txn, prepared.tenant_id, prepared.target, &prepared.locale)
                .await?;
        // Database content triggers append an unmaterialized revision before
        // this owner resolves semantic relations. Diff against the latest
        // materialized projection so automatic revisions never make existing
        // mentions or quotes appear newly added.
        let previous_materialized =
            latest_materialized_revision_in_tx(
                txn,
                prepared.tenant_id,
                prepared.target,
                &prepared.locale,
            )
            .await?;
        let previous_snapshot = if let Some(previous) = previous_materialized.as_ref() {
            load_snapshot_in_tx(txn, prepared.tenant_id, previous.revision_id).await?
        } else {
            ProjectionSnapshot::default()
        };
        validate_new_quote_read_access_in_tx(&self.db, txn, &prepared, &previous_snapshot).await?;
        validate_quote_targets_in_tx(txn, prepared.tenant_id, &prepared.quotes).await?;
        let current_snapshot = ProjectionSnapshot::from_prepared(&prepared);

        if let Some(latest) = latest.as_ref()
            && latest.projection_fingerprint != UNMATERIALIZED_PROJECTION_FINGERPRINT
            && latest.projection_fingerprint == prepared.projection_fingerprint
        {
            if previous_snapshot != current_snapshot {
                return Err(ForumError::Validation(
                    "Forum relation replay fingerprint does not match persisted targets"
                        .to_string(),
                ));
            }
            return Ok(MentionRelationSyncResult {
                source: ForumRevisionIdentity::new(
                    prepared.tenant_id,
                    prepared.target,
                    latest.revision_id,
                    prepared.locale,
                )?,
                replayed: true,
                added_user_ids: Vec::new(),
                added_audiences: Vec::new(),
                mention_count: current_snapshot.users.len() + current_snapshot.audiences.len(),
                quote_count: current_snapshot.quotes.len(),
            });
        }

        let revision = forum_relation_revision::ActiveModel {
            revision_id: NotSet,
            tenant_id: Set(prepared.tenant_id),
            target_kind: Set(target_kind_value(prepared.target.kind()).to_string()),
            target_id: Set(prepared.target.id()),
            locale: Set(prepared.locale.clone()),
            projection_fingerprint: Set(prepared.projection_fingerprint),
            created_at: Set(Utc::now().into()),
        }
        .insert(txn)
        .await?;
        let source = ForumRevisionIdentity::new(
            prepared.tenant_id,
            prepared.target,
            revision.revision_id,
            prepared.locale.clone(),
        )?;
        let quotes = validate_forum_quote_references(&source, prepared.quotes)?;

        for mention in prepared.resolved.users() {
            forum_user_mention::ActiveModel {
                tenant_id: Set(prepared.tenant_id),
                source_kind: Set(target_kind_value(prepared.target.kind()).to_string()),
                source_id: Set(prepared.target.id()),
                source_locale: Set(prepared.locale.clone()),
                source_revision_id: Set(revision.revision_id),
                mentioned_user_id: Set(mention.user_id()),
                handle_snapshot: Set(mention.handle().to_string()),
                created_at: Set(Utc::now().into()),
            }
            .insert(txn)
            .await?;
        }
        for audience in prepared.resolved.audiences() {
            forum_audience_mention::ActiveModel {
                tenant_id: Set(prepared.tenant_id),
                source_kind: Set(target_kind_value(prepared.target.kind()).to_string()),
                source_id: Set(prepared.target.id()),
                source_locale: Set(prepared.locale.clone()),
                source_revision_id: Set(revision.revision_id),
                audience: Set(audience_value(*audience).to_string()),
                created_at: Set(Utc::now().into()),
            }
            .insert(txn)
            .await?;
        }
        for quote in &quotes {
            forum_quote::ActiveModel {
                tenant_id: Set(prepared.tenant_id),
                source_kind: Set(target_kind_value(prepared.target.kind()).to_string()),
                source_id: Set(prepared.target.id()),
                source_locale: Set(prepared.locale.clone()),
                source_revision_id: Set(revision.revision_id),
                quoted_kind: Set(target_kind_value(quote.target().kind()).to_string()),
                quoted_id: Set(quote.target().id()),
                quoted_revision_id: Set(quote.revision_id()),
                created_at: Set(Utc::now().into()),
            }
            .insert(txn)
            .await?;
        }

        let current_user_ids = current_snapshot
            .users
            .iter()
            .map(|(user_id, _)| *user_id)
            .collect::<BTreeSet<_>>();
        let previous_user_ids = previous_snapshot
            .users
            .iter()
            .map(|(user_id, _)| *user_id)
            .collect::<BTreeSet<_>>();
        let added_user_ids = current_user_ids
            .difference(&previous_user_ids)
            .copied()
            .collect();
        let added_audiences = current_snapshot
            .audiences
            .difference(&previous_snapshot.audiences)
            .copied()
            .collect();

        let result = MentionRelationSyncResult {
            source,
            replayed: false,
            added_user_ids,
            added_audiences,
            mention_count: current_snapshot.users.len() + current_snapshot.audiences.len(),
            quote_count: current_snapshot.quotes.len(),
        };
        if let Some(event_bus) = self.event_bus.as_ref() {
            publish_added_target_events_in_tx(event_bus, txn, prepared.actor_id, &result).await?;
        }
        Ok(result)
    }
}

async fn publish_added_target_events_in_tx(
    event_bus: &TransactionalEventBus,
    txn: &DatabaseTransaction,
    actor_id: Option<Uuid>,
    result: &MentionRelationSyncResult,
) -> ForumResult<()> {
    let source = result.source();
    let source_kind = target_kind_value(source.target().kind());

    for mentioned_user_id in result.added_user_ids() {
        let event = ForumMentionEvent::UserMentionAdded {
            source_kind: source_kind.to_string(),
            source_id: source.target().id(),
            source_revision_id: source.revision_id(),
            source_locale: source.locale().to_string(),
            mentioned_user_id: *mentioned_user_id,
        };
        publish_forum_mention_event_in_tx(event_bus, txn, source.tenant_id(), actor_id, event)
            .await?;
    }

    for audience in result.added_audiences() {
        let event = ForumMentionEvent::AudienceMentionAdded {
            source_kind: source_kind.to_string(),
            source_id: source.target().id(),
            source_revision_id: source.revision_id(),
            source_locale: source.locale().to_string(),
            audience: audience_value(*audience).to_string(),
        };
        publish_forum_mention_event_in_tx(event_bus, txn, source.tenant_id(), actor_id, event)
            .await?;
    }
    Ok(())
}

async fn publish_forum_mention_event_in_tx(
    event_bus: &TransactionalEventBus,
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    actor_id: Option<Uuid>,
    event: ForumMentionEvent,
) -> ForumResult<()> {
    let event_id = event_bus
        .publish_contract_in_tx_with_envelope_id(txn, tenant_id, actor_id, event.clone())
        .await?;
    let (aggregate_type, aggregate_id, event_type, payload) = match event {
        ForumMentionEvent::UserMentionAdded {
            source_kind,
            source_id,
            source_revision_id,
            source_locale,
            mentioned_user_id,
        } => {
            let aggregate_type = source_kind.clone();
            let payload = serde_json::json!({
                "source_kind": source_kind,
                "source_id": source_id,
                "source_revision_id": source_revision_id,
                "source_locale": source_locale,
                "mentioned_user_id": mentioned_user_id,
            });
            (
                aggregate_type,
                source_id,
                "forum.mention.user_added".to_string(),
                payload,
            )
        }
        ForumMentionEvent::AudienceMentionAdded {
            source_kind,
            source_id,
            source_revision_id,
            source_locale,
            audience,
        } => {
            let aggregate_type = source_kind.clone();
            let payload = serde_json::json!({
                "source_kind": source_kind,
                "source_id": source_id,
                "source_revision_id": source_revision_id,
                "source_locale": source_locale,
                "audience": audience,
            });
            (
                aggregate_type,
                source_id,
                "forum.mention.audience_added".to_string(),
                payload,
            )
        }
    };

    forum_domain_event::ActiveModel {
        sequence_no: NotSet,
        event_id: Set(event_id),
        tenant_id: Set(tenant_id),
        aggregate_type: Set(aggregate_type),
        aggregate_id: Set(aggregate_id),
        event_type: Set(event_type),
        schema_version: Set(1),
        actor_id: Set(actor_id),
        payload: Set(payload),
        // Use the journal's database timestamp for ordering against email consent.
        created_at: NotSet,
    }
    .insert(txn)
    .await?;
    Ok(())
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct ProjectionSnapshot {
    users: BTreeSet<(Uuid, String)>,
    audiences: BTreeSet<ForumMentionAudience>,
    quotes: BTreeSet<(ForumContentTarget, i64)>,
}

impl ProjectionSnapshot {
    fn from_prepared(prepared: &PreparedMentionRelations) -> Self {
        Self {
            users: prepared
                .resolved
                .users()
                .iter()
                .map(|mention| (mention.user_id(), mention.handle().to_string()))
                .collect(),
            audiences: prepared.resolved.audiences().iter().copied().collect(),
            quotes: prepared
                .quotes
                .iter()
                .map(|quote| (quote.target(), quote.revision_id()))
                .collect(),
        }
    }
}

async fn ensure_prepared_matches_source_in_tx(
    txn: &DatabaseTransaction,
    prepared: &PreparedMentionRelations,
) -> ForumResult<()> {
    let body = match prepared.target.kind() {
        ForumContentTargetKind::Topic => {
            let row = forum_topic_translation::Entity::find()
                .filter(forum_topic_translation::Column::TenantId.eq(prepared.tenant_id))
                .filter(forum_topic_translation::Column::TopicId.eq(prepared.target.id()))
                .filter(forum_topic_translation::Column::Locale.eq(&prepared.locale))
                .one(txn)
                .await?
                .ok_or_else(|| {
                    ForumError::Validation(
                        "Forum relation source translation is unavailable".to_string(),
                    )
                })?;
            row.body
        }
        ForumContentTargetKind::Reply => {
            let row = forum_reply_body::Entity::find()
                .filter(forum_reply_body::Column::TenantId.eq(prepared.tenant_id))
                .filter(forum_reply_body::Column::ReplyId.eq(prepared.target.id()))
                .filter(forum_reply_body::Column::Locale.eq(&prepared.locale))
                .one(txn)
                .await?
                .ok_or_else(|| {
                    ForumError::Validation("Forum relation source body is unavailable".to_string())
                })?;
            row.body
        }
    };
    let fingerprint = projection_fingerprint(
        &body,
        prepared.resolved.users(),
        prepared.resolved.audiences(),
        &prepared.quotes,
    );
    if fingerprint != prepared.projection_fingerprint {
        return Err(ForumError::Validation(
            "Prepared Forum relation projection does not match persisted source body".to_string(),
        ));
    }
    Ok(())
}

const UNMATERIALIZED_PROJECTION_FINGERPRINT: &str = "unmaterialized";

async fn latest_revision_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    target: ForumContentTarget,
    locale: &str,
) -> ForumResult<Option<forum_relation_revision::Model>> {
    Ok(forum_relation_revision::Entity::find()
        .filter(forum_relation_revision::Column::TenantId.eq(tenant_id))
        .filter(forum_relation_revision::Column::TargetKind.eq(target_kind_value(target.kind())))
        .filter(forum_relation_revision::Column::TargetId.eq(target.id()))
        .filter(forum_relation_revision::Column::Locale.eq(locale))
        .order_by_desc(forum_relation_revision::Column::RevisionId)
        .one(txn)
        .await?)
}

async fn latest_materialized_revision_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    target: ForumContentTarget,
    locale: &str,
) -> ForumResult<Option<forum_relation_revision::Model>> {
    Ok(forum_relation_revision::Entity::find()
        .filter(forum_relation_revision::Column::TenantId.eq(tenant_id))
        .filter(forum_relation_revision::Column::TargetKind.eq(target_kind_value(target.kind())))
        .filter(forum_relation_revision::Column::TargetId.eq(target.id()))
        .filter(forum_relation_revision::Column::Locale.eq(locale))
        .filter(
            forum_relation_revision::Column::ProjectionFingerprint
                .ne(UNMATERIALIZED_PROJECTION_FINGERPRINT),
        )
        .order_by_desc(forum_relation_revision::Column::RevisionId)
        .one(txn)
        .await?)
}

async fn load_snapshot_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    revision_id: i64,
) -> ForumResult<ProjectionSnapshot> {
    let users = forum_user_mention::Entity::find()
        .filter(forum_user_mention::Column::TenantId.eq(tenant_id))
        .filter(forum_user_mention::Column::SourceRevisionId.eq(revision_id))
        .all(txn)
        .await?
        .into_iter()
        .map(|row| (row.mentioned_user_id, row.handle_snapshot))
        .collect();
    let audiences = forum_audience_mention::Entity::find()
        .filter(forum_audience_mention::Column::TenantId.eq(tenant_id))
        .filter(forum_audience_mention::Column::SourceRevisionId.eq(revision_id))
        .all(txn)
        .await?
        .into_iter()
        .map(|row| parse_audience(&row.audience))
        .collect::<ForumResult<BTreeSet<_>>>()?;
    let quotes = forum_quote::Entity::find()
        .filter(forum_quote::Column::TenantId.eq(tenant_id))
        .filter(forum_quote::Column::SourceRevisionId.eq(revision_id))
        .all(txn)
        .await?
        .into_iter()
        .map(|row| {
            Ok((
                target_from_persisted(&row.quoted_kind, row.quoted_id)?,
                row.quoted_revision_id,
            ))
        })
        .collect::<ForumResult<BTreeSet<_>>>()?;
    Ok(ProjectionSnapshot {
        users,
        audiences,
        quotes,
    })
}

// Preserve previously admitted immutable references on an ordinary edit, but
// never let a newly added reference use a revision ID as read authority.
async fn validate_new_quote_read_access_in_tx(
    db: &DatabaseConnection,
    txn: &DatabaseTransaction,
    prepared: &PreparedMentionRelations,
    previous: &ProjectionSnapshot,
) -> ForumResult<()> {
    use crate::services::pending_visibility::can_read_non_public;
    use crate::services::rbac::enforce_owned_scope;
    use crate::state_machine::{ReplyStatus, TopicStatus};
    use super::topic_audience_visibility::{ForumTopicAudienceViewer, ForumTopicAudienceVisibilityService};

    let visibility = ForumTopicAudienceVisibilityService::new(db.clone(), prepared.quote_facts.clone())
        .with_taxonomy_port(prepared.quote_taxonomy.clone());
    let mut admitted_topics = BTreeSet::new();
    for quote in &prepared.quotes {
        let target = quote.target();
        if previous.quotes.contains(&(target, quote.revision_id())) {
            continue;
        }
        let security = prepared
            .quote_security
            .as_ref()
            .ok_or_else(ForumError::quote_target_unavailable)?;
        let resource = source_resource(target.kind());
        if security.get_scope(resource, Action::Read) == PermissionScope::None {
            return Err(ForumError::quote_target_unavailable());
        }
        let topic_id = match target.kind() {
            ForumContentTargetKind::Topic => target.id(),
            ForumContentTargetKind::Reply => {
                let reply = forum_reply::Entity::find_by_id(target.id())
                    .filter(forum_reply::Column::TenantId.eq(prepared.tenant_id))
                    .one(txn)
                    .await?
                    .ok_or_else(ForumError::quote_target_unavailable)?;
                enforce_owned_scope(security, resource, Action::Read, reply.author_id)
                    .map_err(|_| ForumError::quote_target_unavailable())?;
                if reply.status != ReplyStatus::Approved
                    && !can_read_non_public(security, resource, reply.author_id)
                {
                    return Err(ForumError::quote_target_unavailable());
                }
                reply.topic_id
            }
        };
        let topic = forum_topic::Entity::find_by_id(topic_id)
            .filter(forum_topic::Column::TenantId.eq(prepared.tenant_id))
            .one(txn)
            .await?
            .ok_or_else(ForumError::quote_target_unavailable)?;
        // A reply belongs to a topic: its audience cannot grant access when
        // the actor has lost the parent topic's resource Read permission.
        enforce_owned_scope(security, Resource::ForumTopics, Action::Read, topic.author_id)
            .map_err(|_| ForumError::quote_target_unavailable())?;
        if !matches!(topic.status, TopicStatus::Open | TopicStatus::Closed)
            && !can_read_non_public(security, Resource::ForumTopics, topic.author_id)
        {
            return Err(ForumError::quote_target_unavailable());
        }
        if admitted_topics.insert(topic_id) {
            let viewer = ForumTopicAudienceViewer::for_owner_command(
                security.clone(), prepared.quote_context.clone(),
            ).map_err(|_| ForumError::quote_target_unavailable())?;
            if !visibility.is_topic_owner_visible_in_tx(
                txn, prepared.tenant_id, topic_id, &viewer,
            ).await.map_err(|_| ForumError::quote_target_unavailable())? {
                return Err(ForumError::quote_target_unavailable());
            }
        }
    }
    Ok(())
}

async fn validate_quote_targets_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    quotes: &[ForumQuoteReference],
) -> ForumResult<()> {
    for quote in quotes {
        let target = quote.target();
        let revision_exists = forum_relation_revision::Entity::find_by_id(quote.revision_id())
            .filter(forum_relation_revision::Column::TenantId.eq(tenant_id))
            .filter(
                forum_relation_revision::Column::TargetKind.eq(target_kind_value(target.kind())),
            )
            .filter(forum_relation_revision::Column::TargetId.eq(target.id()))
            .one(txn)
            .await?
            .is_some();
        if !revision_exists {
            return Err(ForumError::quote_target_unavailable());
        }

        let mapping = forum_quote_revision_content::Entity::find()
            .filter(forum_quote_revision_content::Column::TenantId.eq(tenant_id))
            .filter(
                forum_quote_revision_content::Column::RelationRevisionId.eq(quote.revision_id()),
            )
            .filter(
                forum_quote_revision_content::Column::TargetKind.eq(target_kind_value(target.kind())),
            )
            .filter(forum_quote_revision_content::Column::TargetId.eq(target.id()))
            .one(txn)
            .await?
            .ok_or_else(ForumError::quote_target_unavailable)?;

        let publication_exists = forum_quote_content_publication::Entity::find()
            .filter(forum_quote_content_publication::Column::TenantId.eq(tenant_id))
            .filter(
                forum_quote_content_publication::Column::SnapshotId.eq(mapping.snapshot_id),
            )
            .one(txn)
            .await?
            .is_some();
        if !publication_exists {
            return Err(ForumError::quote_target_unavailable());
        }
    }
    Ok(())
}

async fn lock_source_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    target: ForumContentTarget,
) -> ForumResult<()> {
    match target.kind() {
        ForumContentTargetKind::Topic => {
            let query = || {
                forum_topic::Entity::find_by_id(target.id())
                    .filter(forum_topic::Column::TenantId.eq(tenant_id))
            };
            let found = match txn.get_database_backend() {
                DbBackend::Sqlite => query().one(txn).await?,
                _ => query().lock_exclusive().one(txn).await?,
            };
            if found.is_none() {
                return Err(ForumError::TopicNotFound(target.id()));
            }
        }
        ForumContentTargetKind::Reply => {
            let query = || {
                forum_reply::Entity::find_by_id(target.id())
                    .filter(forum_reply::Column::TenantId.eq(tenant_id))
            };
            let found = match txn.get_database_backend() {
                DbBackend::Sqlite => query().one(txn).await?,
                _ => query().lock_exclusive().one(txn).await?,
            };
            if found.is_none() {
                return Err(ForumError::ReplyNotFound(target.id()));
            }
        }
    }
    Ok(())
}

fn projection_fingerprint(
    body: &str,
    users: &[crate::mentions::ResolvedForumMention],
    audiences: &[ForumMentionAudience],
    quotes: &[ForumQuoteReference],
) -> String {
    let mut digest = Sha256::new();
    update_digest(&mut digest, body.as_bytes());
    for mention in users {
        update_digest(&mut digest, mention.user_id().as_bytes());
        update_digest(&mut digest, mention.handle().as_bytes());
    }
    for audience in audiences {
        update_digest(&mut digest, audience_value(*audience).as_bytes());
    }
    for quote in quotes {
        update_digest(
            &mut digest,
            target_kind_value(quote.target().kind()).as_bytes(),
        );
        update_digest(&mut digest, quote.target().id().as_bytes());
        update_digest(&mut digest, &quote.revision_id().to_be_bytes());
    }
    let digest = digest.finalize();
    let mut encoded = String::with_capacity(digest.len() * 2);
    for byte in digest {
        // INVARIANT: writing formatted hex bytes to an in-memory String cannot fail.
        std::fmt::Write::write_fmt(&mut encoded, format_args!("{byte:02x}"))
            .expect("writing a SHA-256 digest to a string cannot fail");
    }
    encoded
}

fn update_digest(digest: &mut Sha256, bytes: &[u8]) {
    digest.update((bytes.len() as u64).to_be_bytes());
    digest.update(bytes);
}

fn source_resource(kind: ForumContentTargetKind) -> Resource {
    match kind {
        ForumContentTargetKind::Topic => Resource::ForumTopics,
        ForumContentTargetKind::Reply => Resource::ForumReplies,
    }
}

fn target_kind_value(kind: ForumContentTargetKind) -> &'static str {
    match kind {
        ForumContentTargetKind::Topic => "topic",
        ForumContentTargetKind::Reply => "reply",
    }
}

fn target_from_persisted(value: &str, id: Uuid) -> ForumResult<ForumContentTarget> {
    if id.is_nil() {
        return Err(ForumError::Validation(
            "Persisted Forum relation target ID is invalid".to_string(),
        ));
    }
    match value {
        "topic" => Ok(ForumContentTarget::topic(id)),
        "reply" => Ok(ForumContentTarget::reply(id)),
        _ => Err(ForumError::Validation(
            "Persisted Forum relation target kind is invalid".to_string(),
        )),
    }
}

fn audience_value(audience: ForumMentionAudience) -> &'static str {
    match audience {
        ForumMentionAudience::Moderators => "moderators",
    }
}

fn parse_audience(value: &str) -> ForumResult<ForumMentionAudience> {
    match value {
        "moderators" => Ok(ForumMentionAudience::Moderators),
        _ => Err(ForumError::Validation(
            "Persisted Forum mention audience is invalid".to_string(),
        )),
    }
}
