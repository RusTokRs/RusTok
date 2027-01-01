use std::collections::BTreeSet;
use tracing::instrument;

use rustok_api::{Action, Resource, RichTextDocument, normalize_locale_tag};
use rustok_core::SecurityContext;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, EntityTrait,
    QueryFilter, QueryOrder, QuerySelect, Statement,
};
use uuid::Uuid;

use crate::dto::{
    ForumQuoteReferenceInput, ForumQuoteTargetKindInput, ForumRelationQuoteResponse,
    ForumRelationSnapshotResponse, SetForumQuotesInput,
};
use crate::entities::{
    forum_audience_mention, forum_quote, forum_relation_revision, forum_reply, forum_reply_body,
    forum_topic, forum_topic_translation, forum_user_mention,
};
use crate::error::{ForumError, ForumResult};
use crate::mentions::{
    FORUM_MAX_MENTION_TARGETS_PER_REVISION, FORUM_MAX_QUOTE_REFERENCES_PER_REVISION,
    ForumContentTarget, ForumQuoteReference,
};

use super::edit_window::enforce_author_edit_window;
use super::engagement_mode::ForumSettingsProviders;
use super::mention_relation::MentionRelationService;
use super::rbac::enforce_owned_scope;
use super::relation_quote_input::{InlineQuoteExpectation, lock_source_and_assert_latest_in_tx};
use super::revision::{begin_localized_quote_read, localized_quote_revision_ids_in};
use super::topic_engagement_guard::{TopicEngagementKind, enforce_topic_engagement};
use super::topic_facade::TopicService;

#[derive(Clone, Copy)]
enum ForumQuoteSource {
    Topic(Uuid),
    Reply(Uuid),
}

impl ForumQuoteSource {
    fn target(self) -> ForumContentTarget {
        match self {
            Self::Topic(id) => ForumContentTarget::topic(id),
            Self::Reply(id) => ForumContentTarget::reply(id),
        }
    }

    fn resource(self) -> Resource {
        match self {
            Self::Topic(_) => Resource::ForumTopics,
            Self::Reply(_) => Resource::ForumReplies,
        }
    }
}

#[derive(Clone)]
pub struct ForumQuoteCommandService {
    event_bus: Option<rustok_core::events::TransactionalEventBus>,
    db: DatabaseConnection,
    settings: ForumSettingsProviders,
    quote_taxonomy: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
    quote_facts: Option<crate::SharedForumAudienceFactsPort>,
    mention_reader: Option<crate::SharedForumMentionReader>,
    quote_context: Option<rustok_api::PortContext>,
}

impl ForumQuoteCommandService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            event_bus: None,
            db,
            settings: ForumSettingsProviders::default(),
            quote_taxonomy: std::sync::Arc::new(crate::NoopForumTaxonomyPort),
            quote_facts: None,
            mention_reader: None,
            quote_context: None,
        }
    }

    pub fn with_event_bus(mut self, event_bus: rustok_core::events::TransactionalEventBus) -> Self {
        self.event_bus = Some(event_bus);
        self
    }

    pub fn with_mention_reader(mut self, reader: Option<crate::SharedForumMentionReader>) -> Self {
        self.mention_reader = reader;
        self
    }

    pub fn with_settings_providers(mut self, settings: ForumSettingsProviders) -> Self {
        self.settings = settings;
        self
    }

    pub fn with_quote_audience_facts(
        mut self,
        facts: Option<crate::SharedForumAudienceFactsPort>,
    ) -> Self {
        self.quote_facts = facts;
        self
    }

    pub fn with_taxonomy_port(
        mut self,
        port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
    ) -> Self {
        self.quote_taxonomy = port;
        self
    }

    pub fn with_quote_audience_context(mut self, context: rustok_api::PortContext) -> Self {
        self.quote_context = Some(context);
        self
    }

    #[instrument(skip_all)]
    pub async fn set_topic_quotes(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        security: SecurityContext,
        input: SetForumQuotesInput,
    ) -> ForumResult<ForumRelationSnapshotResponse> {
        self.set_quotes(
            tenant_id,
            ForumQuoteSource::Topic(topic_id),
            security,
            input,
        )
        .await
    }

    #[instrument(skip_all)]
    pub async fn set_reply_quotes(
        &self,
        tenant_id: Uuid,
        reply_id: Uuid,
        security: SecurityContext,
        input: SetForumQuotesInput,
    ) -> ForumResult<ForumRelationSnapshotResponse> {
        self.set_quotes(
            tenant_id,
            ForumQuoteSource::Reply(reply_id),
            security,
            input,
        )
        .await
    }

    async fn set_quotes(
        &self,
        tenant_id: Uuid,
        source: ForumQuoteSource,
        security: SecurityContext,
        input: SetForumQuotesInput,
    ) -> ForumResult<ForumRelationSnapshotResponse> {
        if tenant_id.is_nil() {
            return Err(ForumError::relation_revision_unavailable());
        }
        let locale = normalize_locale_tag(&input.locale)
            .ok_or_else(ForumError::relation_revision_unavailable)?;
        let target = source.target();
        if target.id().is_nil() {
            return Err(ForumError::relation_revision_unavailable());
        }

        // Capture the body and its relation revision from one database snapshot.
        let read_txn = begin_localized_quote_read(&self.db).await?;
        let (owner_id, created_at, document) = self
            .load_source(&read_txn, tenant_id, source, &locale)
            .await?;
        enforce_owned_scope(&security, source.resource(), Action::Update, owner_id)?;
        let expected_revision = localized_quote_revision_ids_in(
            &read_txn,
            crate::services::storage_scope(tenant_id)?,
            target.kind(),
            &[target.id()],
        )
        .await?
        .get(&(target.id(), locale.clone()))
        .copied()
        .ok_or_else(ForumError::relation_revision_unavailable)?;
        read_txn.commit().await?;
        let settings = self.settings.module_settings(tenant_id).await?;
        enforce_author_edit_window(
            &security,
            source.resource(),
            owner_id,
            created_at,
            settings.max_edit_window_minutes,
            chrono::Utc::now(),
        )?;
        let quotes = normalize_quote_references(input.quotes)?;

        let event_bus = self.event_bus.clone().ok_or_else(|| {
            ForumError::Internal(rustok_core::Error::External(
                "Forum quote publication requires the host event publisher".to_owned(),
            ))
        })?;
        let relations = MentionRelationService::new(self.db.clone(), Some(event_bus))
            .with_mention_reader(self.mention_reader.clone());
        let prepared = relations
            .prepare(tenant_id, target, &locale, &document, &security, quotes)
            .await?
            .with_quote_audience(
                self.quote_taxonomy.clone(),
                self.quote_facts.clone(),
                self.quote_context.clone(),
            );
        let txn = super::engagement_mode::begin_settings_write(&self.db).await?;
        crate::services::category_audience::lock_category_tree_in_tx(&txn, tenant_id).await?;
        self.enforce_source_edit_in_tx(&txn, tenant_id, source, &security)
            .await?;
        // A competing relation-only edit can change the revision without changing the body.
        lock_source_and_assert_latest_in_tx(
            &txn,
            tenant_id,
            target,
            &locale,
            InlineQuoteExpectation::Exact(Some(expected_revision)),
        )
        .await?;
        let result = relations.persist_in_tx(&txn, prepared).await?;
        let response = load_snapshot_in_tx(
            &txn,
            tenant_id,
            target,
            &locale,
            result.source().revision_id(),
        )
        .await?;
        txn.commit().await?;
        Ok(response)
    }

    // A relation-only edit is still a content edit. Recheck lifecycle and
    // ownership under the same category -> topic -> source lock order as the
    // content writers, rather than trusting the pre-transaction preparation.
    async fn enforce_source_edit_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        source: ForumQuoteSource,
        security: &SecurityContext,
    ) -> ForumResult<()> {
        let initial_reply = match source {
            ForumQuoteSource::Reply(id) => Some(
                super::reply_facade::ReplyService::find_reply_in_tx(
                    txn,
                    crate::services::storage_scope(tenant_id)?,
                    id,
                )
                .await?,
            ),
            ForumQuoteSource::Topic(_) => None,
        };
        let topic_id = match source {
            ForumQuoteSource::Topic(id) => id,
            ForumQuoteSource::Reply(_) => {
                initial_reply
                    .as_ref()
                    .ok_or_else(ForumError::relation_revision_unavailable)?
                    .topic_id
            }
        };
        let topic = TopicService::find_topic_for_update_in_tx(
            txn,
            super::storage_scope(tenant_id)?,
            topic_id,
        )
        .await?;
        enforce_topic_engagement(
            &topic,
            match source {
                ForumQuoteSource::Topic(_) => TopicEngagementKind::UpdateTopic,
                ForumQuoteSource::Reply(_) => TopicEngagementKind::UpdateReply,
            },
            security,
            source.resource(),
        )?;
        let (owner_id, created_at) = match source {
            ForumQuoteSource::Topic(_) => (topic.author_id, topic.created_at),
            ForumQuoteSource::Reply(id) => {
                let reply = super::reply_facade::ReplyService::find_reply_for_update_in_tx(
                    txn,
                    crate::services::storage_scope(tenant_id)?,
                    id,
                )
                .await?;
                if reply.topic_id != topic_id {
                    return Err(ForumError::TopicUpdateConflict(topic_id));
                }
                ensure_not_deleted(
                    txn,
                    "forum_replies",
                    "id",
                    tenant_id,
                    id,
                    ForumError::ReplyDeleted,
                )
                .await?;
                (reply.author_id, reply.created_at)
            }
        };
        enforce_owned_scope(security, source.resource(), Action::Update, owner_id)?;
        let settings = self.settings.module_settings_in_tx(txn, tenant_id).await?;
        enforce_author_edit_window(
            security,
            source.resource(),
            owner_id,
            created_at,
            settings.max_edit_window_minutes,
            chrono::Utc::now(),
        )
    }

    async fn load_source(
        &self,
        db: &DatabaseTransaction,
        tenant_id: Uuid,
        source: ForumQuoteSource,
        locale: &str,
    ) -> ForumResult<(
        Option<Uuid>,
        sea_orm::prelude::DateTimeWithTimeZone,
        RichTextDocument,
    )> {
        match source {
            ForumQuoteSource::Topic(topic_id) => {
                let topic = forum_topic::Entity::find_by_id(topic_id)
                    .filter(forum_topic::Column::TenantId.eq(tenant_id))
                    .one(db)
                    .await?
                    .ok_or(ForumError::TopicNotFound(topic_id))?;
                ensure_not_deleted(
                    db,
                    "forum_topics",
                    "id",
                    tenant_id,
                    topic_id,
                    ForumError::TopicDeleted,
                )
                .await?;
                let translation = forum_topic_translation::Entity::find()
                    .filter(forum_topic_translation::Column::TenantId.eq(tenant_id))
                    .filter(forum_topic_translation::Column::TopicId.eq(topic_id))
                    .filter(forum_topic_translation::Column::Locale.eq(locale))
                    .one(db)
                    .await?
                    .ok_or_else(ForumError::relation_revision_unavailable)?;
                let document = crate::richtext::project_stored_discussion(&translation.body)?
                    .view
                    .document;
                Ok((topic.author_id, topic.created_at, document))
            }
            ForumQuoteSource::Reply(reply_id) => {
                let reply = forum_reply::Entity::find_by_id(reply_id)
                    .filter(forum_reply::Column::TenantId.eq(tenant_id))
                    .one(db)
                    .await?
                    .ok_or(ForumError::ReplyNotFound(reply_id))?;
                ensure_not_deleted(
                    db,
                    "forum_replies",
                    "id",
                    tenant_id,
                    reply_id,
                    ForumError::ReplyDeleted,
                )
                .await?;
                let body = forum_reply_body::Entity::find()
                    .filter(forum_reply_body::Column::TenantId.eq(tenant_id))
                    .filter(forum_reply_body::Column::ReplyId.eq(reply_id))
                    .filter(forum_reply_body::Column::Locale.eq(locale))
                    .one(db)
                    .await?
                    .ok_or_else(ForumError::relation_revision_unavailable)?;
                let document = crate::richtext::project_stored_discussion(&body.body)?
                    .view
                    .document;
                Ok((reply.author_id, reply.created_at, document))
            }
        }
    }
}

async fn ensure_not_deleted<C: ConnectionTrait>(
    db: &C,
    table: &'static str,
    id_column: &'static str,
    tenant_id: Uuid,
    source_id: Uuid,
    deleted_error: ForumError,
) -> ForumResult<()> {
    let backend = db.get_database_backend();
    let placeholders = match backend {
        DbBackend::Postgres => ("$1", "$2"),
        _ => ("?", "?"),
    };
    let statement = Statement::from_sql_and_values(
        backend,
        format!(
            "SELECT 1 AS active FROM {table} \
             WHERE tenant_id = {} AND {id_column} = {} \
               AND deleted_at IS NULL",
            placeholders.0, placeholders.1
        ),
        [tenant_id.into(), source_id.into()],
    );
    if db.query_one_raw(statement).await?.is_none() {
        return Err(deleted_error);
    }
    Ok(())
}

async fn load_snapshot_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    target: ForumContentTarget,
    locale: &str,
    revision_id: i64,
) -> ForumResult<ForumRelationSnapshotResponse> {
    let target_kind = target_kind(target);
    let revision = forum_relation_revision::Entity::find_by_id(revision_id)
        .filter(forum_relation_revision::Column::TenantId.eq(tenant_id))
        .filter(forum_relation_revision::Column::TargetKind.eq(target_kind))
        .filter(forum_relation_revision::Column::TargetId.eq(target.id()))
        .filter(forum_relation_revision::Column::Locale.eq(locale))
        .one(txn)
        .await?
        .ok_or_else(ForumError::relation_revision_unavailable)?;
    let user_rows = forum_user_mention::Entity::find()
        .filter(forum_user_mention::Column::TenantId.eq(tenant_id))
        .filter(forum_user_mention::Column::SourceKind.eq(target_kind))
        .filter(forum_user_mention::Column::SourceId.eq(target.id()))
        .filter(forum_user_mention::Column::SourceLocale.eq(locale))
        .filter(forum_user_mention::Column::SourceRevisionId.eq(revision_id))
        .order_by_asc(forum_user_mention::Column::MentionedUserId)
        .limit((FORUM_MAX_MENTION_TARGETS_PER_REVISION + 1) as u64)
        .all(txn)
        .await?;
    let audience_rows = forum_audience_mention::Entity::find()
        .filter(forum_audience_mention::Column::TenantId.eq(tenant_id))
        .filter(forum_audience_mention::Column::SourceKind.eq(target_kind))
        .filter(forum_audience_mention::Column::SourceId.eq(target.id()))
        .filter(forum_audience_mention::Column::SourceLocale.eq(locale))
        .filter(forum_audience_mention::Column::SourceRevisionId.eq(revision_id))
        .order_by_asc(forum_audience_mention::Column::Audience)
        .limit((FORUM_MAX_MENTION_TARGETS_PER_REVISION + 1) as u64)
        .all(txn)
        .await?;
    let quote_rows = forum_quote::Entity::find()
        .filter(forum_quote::Column::TenantId.eq(tenant_id))
        .filter(forum_quote::Column::SourceKind.eq(target_kind))
        .filter(forum_quote::Column::SourceId.eq(target.id()))
        .filter(forum_quote::Column::SourceLocale.eq(locale))
        .filter(forum_quote::Column::SourceRevisionId.eq(revision_id))
        .order_by_asc(forum_quote::Column::QuotedKind)
        .order_by_asc(forum_quote::Column::QuotedId)
        .order_by_asc(forum_quote::Column::QuotedRevisionId)
        .limit((FORUM_MAX_QUOTE_REFERENCES_PER_REVISION + 1) as u64)
        .all(txn)
        .await?;
    if user_rows.len() + audience_rows.len() > FORUM_MAX_MENTION_TARGETS_PER_REVISION
        || quote_rows.len() > FORUM_MAX_QUOTE_REFERENCES_PER_REVISION
    {
        return Err(ForumError::Validation(
            "Persisted Forum relation snapshot exceeds owner command limits".to_string(),
        ));
    }
    Ok(ForumRelationSnapshotResponse {
        revision_id,
        target_kind: revision.target_kind,
        target_id: revision.target_id,
        locale: revision.locale,
        user_ids: user_rows
            .into_iter()
            .map(|row| row.mentioned_user_id)
            .collect(),
        audiences: audience_rows.into_iter().map(|row| row.audience).collect(),
        quotes: quote_rows
            .into_iter()
            .map(|row| ForumRelationQuoteResponse {
                target_kind: row.quoted_kind,
                target_id: row.quoted_id,
                revision_id: row.quoted_revision_id,
            })
            .collect(),
        created_at: revision.created_at.to_rfc3339(),
    })
}

fn normalize_quote_references(
    inputs: Vec<ForumQuoteReferenceInput>,
) -> ForumResult<Vec<ForumQuoteReference>> {
    if inputs.len() > FORUM_MAX_QUOTE_REFERENCES_PER_REVISION {
        return Err(ForumError::Validation(format!(
            "Forum revision exceeds the {FORUM_MAX_QUOTE_REFERENCES_PER_REVISION}-quote limit"
        )));
    }
    let inputs = inputs.into_iter().collect::<BTreeSet<_>>();
    inputs
        .into_iter()
        .map(|input| {
            let target = match input.target_kind {
                ForumQuoteTargetKindInput::Topic => ForumContentTarget::topic(input.target_id),
                ForumQuoteTargetKindInput::Reply => ForumContentTarget::reply(input.target_id),
            };
            ForumQuoteReference::new(target, input.revision_id)
        })
        .collect()
}

fn target_kind(target: ForumContentTarget) -> &'static str {
    match target.kind() {
        crate::mentions::ForumContentTargetKind::Topic => "topic",
        crate::mentions::ForumContentTargetKind::Reply => "reply",
    }
}

#[cfg(test)]
mod tests {
    use super::normalize_quote_references;
    use crate::dto::{ForumQuoteReferenceInput, ForumQuoteTargetKindInput};
    use crate::mentions::FORUM_MAX_QUOTE_REFERENCES_PER_REVISION;
    use uuid::Uuid;

    #[test]
    fn quote_inputs_are_deduplicated_and_bounded() {
        let target_id = Uuid::new_v4();
        let quote = ForumQuoteReferenceInput {
            target_kind: ForumQuoteTargetKindInput::Reply,
            target_id,
            revision_id: 7,
        };
        let normalized = normalize_quote_references(vec![quote.clone(), quote])
            .expect("duplicate references should normalize");
        assert_eq!(normalized.len(), 1);

        let oversized = (0..=FORUM_MAX_QUOTE_REFERENCES_PER_REVISION)
            .map(|index| ForumQuoteReferenceInput {
                target_kind: ForumQuoteTargetKindInput::Topic,
                target_id: Uuid::new_v4(),
                revision_id: index as i64 + 1,
            })
            .collect();
        assert!(normalize_quote_references(oversized).is_err());
    }

    #[test]
    fn quote_inputs_reject_nil_targets_and_non_positive_revisions() {
        assert!(
            normalize_quote_references(vec![ForumQuoteReferenceInput {
                target_kind: ForumQuoteTargetKindInput::Topic,
                target_id: Uuid::nil(),
                revision_id: 1,
            }])
            .is_err()
        );
        assert!(
            normalize_quote_references(vec![ForumQuoteReferenceInput {
                target_kind: ForumQuoteTargetKindInput::Reply,
                target_id: Uuid::new_v4(),
                revision_id: 0,
            }])
            .is_err()
        );
    }
}
