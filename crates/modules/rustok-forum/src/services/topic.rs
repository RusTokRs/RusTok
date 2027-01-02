use flex_ports::{
    FlexAttachedBatchScope, FlexAttachedValueScope, FlexAttachedValuesTransactionPort, FlexDonorId,
    MAX_ATTACHED_VALUES_BATCH, SharedFlexAttachedValuesTransactionPort,
    delete_verified_all_locales, read_verified_exact_locale, read_verified_localized_batch,
    replace_verified_exact_locale,
};
use rustok_core::field_schema::attached_values::{
    AttachedPayloadResolver, PreparedAttachedValuesWrite, canonical_locale,
    merge_reserved_donor_metadata, prepare_attached_values_update_from_values,
    prepare_donor_attached_values_create, prepare_donor_attached_values_update_from_values,
    split_donor_metadata,
};
use rustok_core::field_schema::generation::FieldSchemaGeneration;
use sea_orm::QuerySelect;

pub(crate) struct PreparedImportTopicInsert {
    record: crate::import_write_preparation::ForumPreparedImportTopic,
    document: RichTextDocument,
    stored_body: String,
    normalized_slug: Option<String>,
    normalized_tags: Vec<String>,
    created_at: chrono::DateTime<Utc>,
}

impl PreparedImportTopicInsert {
    pub(crate) fn id(&self) -> Uuid {
        self.record.id
    }

    pub(crate) fn author_id(&self) -> Option<Uuid> {
        self.record.author.as_ref().map(|author| author.user_id)
    }
}

impl TopicService {
    pub(crate) async fn prepare_import_topic(
        &self,
        record: &crate::import_write_preparation::ForumPreparedImportTopic,
    ) -> ForumResult<PreparedImportTopicInsert> {
        if record.id.is_nil() || record.category_id.is_nil() {
            return Err(ForumError::Validation(
                "Forum import topic preparation requires non-nil topic and category IDs"
                    .to_string(),
            ));
        }
        validate_topic_title(&record.title)?;
        let locale = normalize_locale(&record.locale)?;
        if locale != record.locale {
            return Err(ForumError::Validation(
                "Forum import topic locale must already be normalized".to_string(),
            ));
        }
        let normalized_tags = normalize_tags(&record.tags);
        validate_normalized_topic_tags(&normalized_tags)?;
        let document = crate::richtext::normalize_discussion(record.body.clone())?;
        let stored_body = crate::richtext::serialize_discussion(document.clone())?;
        let normalized_slug = record
            .slug
            .as_ref()
            .map(|value| normalize_slug(value))
            .filter(|value| !value.is_empty());
        let created_at = chrono::DateTime::<Utc>::from_timestamp_millis(record.created_at_ms)
            .ok_or_else(|| {
                ForumError::Validation(
                    "Forum import topic creation timestamp is outside owner range".to_string(),
                )
            })?;

        Ok(PreparedImportTopicInsert {
            record: record.clone(),
            document,
            stored_body,
            normalized_slug,
            normalized_tags,
            created_at,
        })
    }

    pub(crate) async fn insert_import_topic_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        prepared: &PreparedImportTopicInsert,
        relation: &crate::import_relation_preparation::ForumPreparedImportContentRelations,
        relations: &super::mention_relation::MentionRelationService,
        relation_event_mode: crate::import_relation_preparation::ForumImportRelationEventMode,
        write_event_mode: crate::import_write_preparation::ForumImportWriteEventMode,
    ) -> ForumResult<()> {
        if relation.source != prepared.record.source
            || relation.target != crate::mentions::ForumContentTarget::topic(prepared.record.id)
            || relation.locale != prepared.record.locale
        {
            return Err(ForumError::Validation(
                "Forum import topic relation admission does not match prepared topic".to_string(),
            ));
        }

        CategoryService::ensure_exists_in_tx(txn, storage, prepared.record.category_id).await?;
        let prepared_custom_fields = self
            .prepare_topic_custom_fields_for_create(
                txn,
                storage,
                &prepared.record.locale,
                prepared.record.metadata.clone(),
            )
            .await?;
        let author_id = prepared.author_id();

        // Topics are materialized open/unlocked inside the private transaction so
        // owner reply-insert guards can admit historical replies. The exact
        // prepared status/lock is restored by finalize_import_topic_in_tx before
        // the transaction can commit.
        storage
            .insert_legacy_on::<forum_topic::Entity>(
                txn,
                forum_topic::ActiveModel {
                    id: Set(prepared.record.id),
                    category_id: Set(prepared.record.category_id),
                    author_id: Set(author_id),
                    status: Set(TopicStatus::Open),
                    metadata: Set(prepared_custom_fields
                        .metadata
                        .clone()
                        .unwrap_or_else(|| serde_json::json!({}))),
                    is_pinned: Set(prepared.record.is_pinned),
                    is_locked: Set(false),
                    reply_count: Set(0),
                    created_at: Set(prepared.created_at.into()),
                    updated_at: Set(prepared.created_at.into()),
                    last_reply_at: Set(None),
                    ..Default::default()
                },
            )
            .await?;

        super::topic_tag_lock::lock_active_topic_tag_write_in_tx(txn, storage, prepared.record.id)
            .await?;
        super::topic_tag_lock::lock_topic_tag_scopes_in_tx(txn, storage, &[prepared.record.id])
            .await?;

        storage
            .insert_legacy_on::<forum_topic_translation::Entity>(
                txn,
                forum_topic_translation::ActiveModel {
                    id: Set(Uuid::new_v4()),
                    topic_id: Set(prepared.record.id),
                    locale: Set(prepared.record.locale.clone()),
                    title: Set(prepared.record.title.clone()),
                    slug: Set(prepared.normalized_slug.clone()),
                    body: Set(prepared.stored_body.clone()),
                    created_at: Set(prepared.created_at.into()),
                    updated_at: Set(prepared.created_at.into()),
                    ..Default::default()
                },
            )
            .await?;

        relations
            .persist_import_admitted_in_tx(
                txn,
                storage.for_adapter(),
                relation,
                &prepared.document,
                author_id,
                relation_event_mode,
            )
            .await?;

        if let (Some(persist_locale), Some(values)) = (
            prepared_custom_fields.locale.as_deref(),
            prepared_custom_fields.localized_values.as_ref(),
        ) {
            self.persist_topic_localized_in_tx(
                txn,
                storage,
                prepared.record.id,
                persist_locale,
                values,
            )
            .await?;
        }

        self.sync_channel_access_in_tx(
            txn,
            storage,
            prepared.record.id,
            prepared.record.channel_slugs.as_deref(),
        )
        .await?;
        self.sync_topic_tags_in_tx(
            txn,
            storage,
            prepared.record.id,
            &prepared.record.locale,
            &prepared.normalized_tags,
        )
        .await?;

        CategoryService::adjust_counters_in_tx(txn, storage, prepared.record.category_id, 1, 0)
            .await?;
        UserStatsService::adjust_topic_count_in_tx(txn, storage.for_adapter(), author_id, 1)
            .await?;

        if write_event_mode
            == crate::import_write_preparation::ForumImportWriteEventMode::EmitDomainEvents
        {
            self.event_bus
                .publish_in_tx(
                    txn,
                    storage.for_adapter(),
                    author_id,
                    DomainEvent::ForumTopicCreated {
                        topic_id: prepared.record.id,
                        category_id: prepared.record.category_id,
                        author_id,
                        locale: prepared.record.locale.clone(),
                    },
                )
                .await?;
        }

        Ok(())
    }

    pub(crate) async fn finalize_import_topic_in_tx(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        prepared: &PreparedImportTopicInsert,
        approved_reply_count: i32,
        last_reply_at: Option<chrono::DateTime<Utc>>,
    ) -> ForumResult<()> {
        let topic = Self::find_topic_in_tx(txn, storage, prepared.record.id).await?;
        let mut active: forum_topic::ActiveModel = topic.into();
        active.status = Set(prepared.record.status);
        active.is_locked =
            Set(prepared.record.is_locked || prepared.record.status == TopicStatus::Archived);
        active.reply_count = Set(approved_reply_count.max(0));
        active.last_reply_at = Set(last_reply_at.map(Into::into));
        active.updated_at = Set(prepared.created_at.into());
        let update = forum_topic::Entity::update(active)
            .validate()?
            .filter(storage.predicate::<forum_topic::Entity>());
        let topic = if txn.get_database_backend().support_returning() {
            update.exec(txn).await?
        } else {
            update.exec_without_returning(txn).await?;
            Self::find_topic_in_tx(txn, storage, prepared.record.id).await?
        };
        reconcile_finalized_import_topic_aggregates_in_tx(txn, storage, &topic).await
    }
}

/// The provisional Open topic and its approved replies were counted on insert.
/// Only archival releases stored category/member contributions, as in ordinary
/// moderation and the database counter guards. Closed/Pending visibility is a
/// separate read policy. The archived topic retains its own reply count.
async fn reconcile_finalized_import_topic_aggregates_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    topic: &forum_topic::Model,
) -> ForumResult<()> {
    if topic.status != TopicStatus::Archived {
        return Ok(());
    }
    let reply_delta = topic.reply_count.checked_neg().ok_or_else(|| {
        ForumError::Validation("Forum imported reply counter delta overflow".to_string())
    })?;
    CategoryService::adjust_counters_in_tx(txn, storage, topic.category_id, -1, reply_delta)
        .await?;
    // Reconcile all affected authors, not only the topic author. Reply authors
    // may differ, and the canonical recount also preserves unrelated threads.
    UserStatsService::reconcile_topic_thread_user_stats_in_tx(
        txn,
        storage.for_adapter(),
        topic.id,
        topic.author_id,
        None,
    )
    .await
}

#[cfg(test)]
#[path = "topic_import_aggregate_tests.rs"]
mod import_aggregate_tests;

use std::collections::{HashMap, HashSet};

struct TopicTranslationUpsertInput {
    title: Option<String>,
    body: Option<rustok_api::RichTextDocument>,
}

struct TopicResponseParts {
    channel_slugs: Vec<String>,
    tag_terms: Vec<crate::dto::TopicTag>,
    metadata: Value,
    vote_summary: VoteSummary,
    is_subscribed: bool,
    solution_reply_id: Option<Uuid>,
    is_deleted: bool,
    quote_revision_ids: super::revision::LocalizedQuoteRevisionIds,
    saved_quote_references: super::revision::SavedQuoteReferences,
}

use chrono::Utc;
use rustok_api::bound_table::{PARTITION, begin_storage_write};
use rustok_api::impl_field_definition_source;
use rustok_core::field_schema::field_definition_from_source;
use sea_orm::{
    ActiveValue::Set,
    ColumnTrait, Condition, ConnectionTrait, DatabaseBackend, DatabaseConnection,
    DatabaseTransaction, EntityTrait, Order, PaginatorTrait, QueryFilter, QueryOrder, Select,
    Statement,
    sea_query::{Expr, NullOrdering, Query, SelectStatement},
};
use serde_json::Value;
use tracing::instrument;
use uuid::Uuid;

use std::sync::Arc;

use rustok_api::locale::{
    available_locales_from, normalize_locale_code, resolve_by_locale_with_fallback,
};
use rustok_api::{Action, PLATFORM_FALLBACK_LOCALE, Resource, RichTextDocument, StorageScope};
use rustok_core::SecurityContext;
use rustok_core::events::TransactionalEventBus;
use rustok_core::field_schema::{CustomFieldsSchema, FieldDefinition};
use rustok_events::DomainEvent;

use crate::dto::{
    ListTopicsFilter, TopicListCursor, TopicListItem, TopicPage, TopicResponse, UpdateTopicInput,
};
use crate::entities::{
    forum_reply, forum_solution, forum_topic, forum_topic_channel_access, forum_topic_tag,
    forum_topic_translation,
};
use crate::error::{ForumError, ForumResult};
use crate::ports::taxonomy::{ForumTaxonomyPort, NoopForumTaxonomyPort};
use crate::richtext::{
    normalize_discussion, project_discussion, project_stored_discussion, serialize_discussion,
};
use crate::services::category::CategoryService;
use crate::services::content_limits::ForumContentLimits;
use crate::services::engagement_mode::ForumSettingsProviders;
use crate::services::rbac::{enforce_owned_scope, enforce_scope};
use crate::services::subscription::SubscriptionService;
use crate::services::user_stats::UserStatsService;
use crate::services::vote::{VoteService, VoteSummary};
use crate::state_machine::{ReplyStatus, TopicStatus};

mod topic_field_definitions_storage {
    rustok_core::define_field_definitions_entity!("topic_field_definitions");
}
impl_field_definition_source!(topic_field_definitions_storage::Model);

/// Explicit owner composition for localized Topic fields. The existing Flex
/// contract owns storage; the Forum owner keeps its transaction and schema.
#[derive(Clone)]
pub struct ForumTopicFlexRuntime {
    attached_values: SharedFlexAttachedValuesTransactionPort<DatabaseTransaction>,
}

impl ForumTopicFlexRuntime {
    pub fn new(
        attached_values: SharedFlexAttachedValuesTransactionPort<DatabaseTransaction>,
    ) -> Self {
        Self { attached_values }
    }
}

pub struct TopicService {
    flex_runtime: Option<ForumTopicFlexRuntime>,
    db: DatabaseConnection,
    event_bus: TransactionalEventBus,
    settings: ForumSettingsProviders,
    taxonomy_port: Arc<dyn ForumTaxonomyPort>,
    quote_facts: Option<crate::SharedForumAudienceFactsPort>,
    mention_reader: Option<crate::SharedForumMentionReader>,
    quote_context: Option<rustok_api::PortContext>,
    posting_policy_facts: Option<crate::SharedForumPostingPolicyFactsComposer>,
    list_publication: Option<rustok_api::SiteLocaleAdmission>,
}

pub(crate) fn live_topic_rows(
    storage: rustok_api::StorageScope,
) -> sea_orm::Select<forum_topic::Entity> {
    use sea_orm::sea_query::{Alias, ExprTrait};
    storage
        .rows::<forum_topic::Entity>()
        .filter(Expr::col((forum_topic::Entity, Alias::new("deleted_at"))).is_null())
}

/// Read live parents in lock order for engagement, read state and merge recovery.
pub(crate) async fn lock_live_topic_rows_in_tx(
    txn: &DatabaseTransaction,
    storage: rustok_api::StorageScope,
    topic_ids: &[Uuid],
) -> ForumResult<Vec<forum_topic::Model>> {
    let mut ids = topic_ids.to_vec();
    ids.sort();
    ids.dedup();

    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let query = live_topic_rows(storage)
        .filter(forum_topic::Column::Id.is_in(ids.clone()))
        .order_by_asc(forum_topic::Column::Id);
    // PostgreSQL FOR SHARE locks the ordered rows in the same statement that reads them.
    let topics = match txn.get_database_backend() {
        DatabaseBackend::Postgres => query.lock_shared().all(txn).await?,
        DatabaseBackend::Sqlite => query.all(txn).await?,
        backend => {
            return Err(ForumError::Validation(format!(
                "Forum topic locking does not support database backend {backend:?}"
            )));
        }
    };

    if topics.len() != ids.len() {
        let missing = ids
            .iter()
            .find(|id| topics.binary_search_by_key(*id, |row| row.id).is_err())
            .ok_or_else(|| ForumError::Validation("Unexpected forum topic lock rows".into()))?;
        return Err(ForumError::TopicNotFound(*missing));
    }
    Ok(topics)
}

impl TopicService {
    pub fn new(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        Self {
            flex_runtime: None,
            db,
            event_bus,
            settings: ForumSettingsProviders::default(),
            taxonomy_port: Arc::new(NoopForumTaxonomyPort),
            quote_facts: None,
            mention_reader: None,
            quote_context: None,
            posting_policy_facts: None,
            list_publication: None,
        }
    }

    pub fn with_list_publication(
        mut self,
        policy: Option<&rustok_api::SiteLocaleAdmission>,
    ) -> Self {
        self.list_publication = policy.cloned();
        self
    }

    pub fn with_flex_runtime(mut self, runtime: Option<ForumTopicFlexRuntime>) -> Self {
        self.flex_runtime = runtime;
        self
    }

    fn flex_participant(
        &self,
    ) -> ForumResult<&dyn FlexAttachedValuesTransactionPort<DatabaseTransaction>> {
        self.flex_runtime
            .as_ref()
            .map(|r| r.attached_values.as_ref())
            .ok_or_else(|| {
                ForumError::capability_unavailable("flex", "FORUM_FLEX_ATTACHED_VALUES_UNAVAILABLE")
            })
    }

    fn flex_storage_error(error: rustok_api::PortError) -> ForumError {
        ForumError::capability_failure(
            "flex",
            error.code,
            "Forum attached value storage failed",
            error.retryable,
        )
    }

    pub(crate) async fn persist_topic_localized_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
        locale: &str,
        values: &Value,
    ) -> ForumResult<()> {
        let scope = FlexAttachedValueScope {
            tenant_id: storage.for_adapter(),
            donor: FlexDonorId("topic".into()),
            entity_id: topic_id,
        };
        replace_verified_exact_locale(self.flex_participant()?, txn, &scope, locale, values)
            .await
            .map_err(Self::flex_storage_error)
    }

    pub(crate) fn with_mention_reader(
        mut self,
        reader: Option<crate::SharedForumMentionReader>,
    ) -> Self {
        self.mention_reader = reader;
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

    pub(crate) fn with_quote_audience_facts(
        mut self,
        facts: Option<crate::SharedForumAudienceFactsPort>,
    ) -> Self {
        self.quote_facts = facts;
        self
    }

    pub(crate) fn with_quote_audience_context(mut self, context: rustok_api::PortContext) -> Self {
        self.quote_context = Some(context);
        self
    }

    /// Attaches the host-published posting policy fact composer used by the
    /// create path when the tenant configured window rules.
    pub fn with_posting_policy_facts(
        mut self,
        composer: crate::SharedForumPostingPolicyFactsComposer,
    ) -> Self {
        self.posting_policy_facts = Some(composer);
        self
    }

    #[instrument(skip(self, security))]
    pub async fn get(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        topic_id: Uuid,
        locale: &str,
    ) -> ForumResult<TopicResponse> {
        self.get_with_locale_fallback(storage, security, topic_id, locale, None)
            .await
    }

    #[instrument(skip(self, security))]
    pub async fn get_with_locale_fallback(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        topic_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> ForumResult<TopicResponse> {
        enforce_scope(&security, Resource::ForumTopics, Action::Read)?;
        let locale = normalize_locale(locale)?;
        let fallback_locale = fallback_locale.map(normalize_locale).transpose()?;
        // Read the tombstone-aware row so an owner can still resolve a soft-deleted
        // topic and receive `is_deleted = true`; ordinary readers that must not see
        // deleted topics go through `find_topic` instead.
        let txn = super::revision::begin_localized_quote_read(&self.db).await?;
        let topic = Self::find_topic_in_tx_including_deleted(&txn, storage, topic_id).await?;
        let is_deleted = Self::is_topic_deleted(&txn, storage, topic_id)
            .await?
            .ok_or(ForumError::TopicNotFound(topic_id))?;
        let metadata = self
            .resolve_topic_metadata_in(
                &txn,
                storage,
                topic.id,
                &topic.metadata,
                &locale,
                fallback_locale.as_deref(),
            )
            .await?;
        let translations = self.load_translations(&txn, storage, topic_id).await?;
        let quote_revision_ids = super::revision::localized_quote_revision_ids_in(
            &txn,
            storage,
            crate::mentions::ForumContentTargetKind::Topic,
            &[topic_id],
        )
        .await?;
        let saved_quote_references = super::revision::saved_quote_references_in(
            &txn,
            storage,
            crate::mentions::ForumContentTargetKind::Topic,
            &quote_revision_ids,
        )
        .await?;
        txn.commit().await?;
        let channel_slugs = self.load_channel_slugs(storage, topic_id).await?;
        let tag_terms = self
            .load_topic_tag_terms(storage, topic.id, &locale, fallback_locale.as_deref())
            .await?;
        let solution_reply_id = self.load_solution_reply_id(storage, topic_id).await?;
        let vote_summary = VoteService::new(self.db.clone())
            .with_settings_providers(self.settings.clone())
            .topic_vote_summary(storage, topic_id, security.user_id)
            .await?;
        let is_subscribed = SubscriptionService::new(self.db.clone())
            .topic_subscription_flags(storage, &[topic_id], security.user_id)
            .await?
            .get(&topic_id)
            .copied()
            .unwrap_or(false);
        to_topic_response(
            topic,
            translations,
            TopicResponseParts {
                channel_slugs,
                tag_terms,
                metadata,
                vote_summary,
                is_subscribed,
                solution_reply_id,
                is_deleted,
                quote_revision_ids,
                saved_quote_references,
            },
            &locale,
            fallback_locale.as_deref(),
        )
    }
    /// Reads a topic by id, excluding soft-deleted rows (`deleted_at IS NOT
    /// NULL`). Every ordinary reader should use this; the restore lifecycle
    /// operation uses [`Self::find_topic_in_tx_including_deleted`], which returns the
    /// tombstone so the delete transaction can be inverted.
    pub(crate) async fn find_topic(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
    ) -> ForumResult<forum_topic::Model> {
        Self::find_topic_raw(&self.db, storage, topic_id, true).await
    }

    pub(crate) async fn find_topic_in_tx(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
    ) -> ForumResult<forum_topic::Model> {
        Self::find_topic_raw(txn, storage, topic_id, true).await
    }

    /// Transactional read that ignores the `deleted_at` tombstone. Reserved for
    /// the restore operation.
    pub(crate) async fn find_topic_in_tx_including_deleted(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
    ) -> ForumResult<forum_topic::Model> {
        Self::find_topic_raw(txn, storage, topic_id, false).await
    }

    /// Loads a topic row by primary key. When `exclude_deleted` is set, the
    /// `deleted_at` tombstone is honoured with a `deleted_at IS NULL` predicate.
    /// The column lives in the database (see migration
    /// `m20260713_000009_add_forum_soft_delete_revisions`) but is intentionally
    /// not modelled on `forum_topic::Model`, so the filter is expressed as raw
    /// SQL, consistent with the other soft-delete helpers in this module.
    pub(super) async fn find_topic_raw<
        C: ConnectionTrait + std::marker::Send + std::marker::Sync,
    >(
        db: &C,
        storage: StorageScope,
        topic_id: Uuid,
        exclude_deleted: bool,
    ) -> ForumResult<forum_topic::Model> {
        let query = if exclude_deleted {
            live_topic_rows(storage)
        } else {
            storage.rows::<forum_topic::Entity>()
        };
        query
            .filter(forum_topic::Column::Id.eq(topic_id))
            .one(db)
            .await?
            .ok_or(ForumError::TopicNotFound(topic_id))
    }

    /// Embedded owner read for attached values on the caller's snapshot.
    pub(crate) async fn read_flex_attached_values_on(
        db: &DatabaseTransaction,
        port: &dyn FlexAttachedValuesTransactionPort<DatabaseTransaction>,
        storage: StorageScope,
        topic_id: Uuid,
        preferred_locale: &str,
        tenant_default_locale: &str,
    ) -> Result<Option<Value>, rustok_core::field_schema::FlexError> {
        use rustok_core::field_schema::FlexError;
        let topic = forum_topic::Entity::find_by_id(topic_id)
            .filter(storage.predicate::<forum_topic::Entity>())
            .one(db)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?
            .ok_or(FlexError::NotFound(topic_id))?;
        if Self::is_topic_deleted(db, storage, topic_id)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?
            != Some(false)
        {
            return Err(FlexError::NotFound(topic_id));
        }
        let schema = load_topic_custom_fields_schema(db, storage)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        let scope = FlexAttachedBatchScope {
            tenant_id: storage.for_adapter(),
            donor: FlexDonorId("topic".into()),
            entity_ids: vec![topic_id],
        };
        let resolver =
            AttachedPayloadResolver::new(&schema, preferred_locale, tenant_default_locale);
        if !schema
            .active_definitions()
            .iter()
            .any(|definition| definition.is_localized)
        {
            return resolver.resolve_active(&topic.metadata, None);
        }
        let localized = read_verified_localized_batch(port, db, &scope)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        resolver.resolve_active(&topic.metadata, localized.get(&topic_id))
    }

    /// Embedded transaction participant for Flex administration. The host
    /// owns lifecycle admission and commit; this owner controls its row lock
    /// and the mutation of its aggregate and locale-specific attached values.
    pub(crate) async fn update_flex_attached_values_in_tx(
        txn: &DatabaseTransaction,
        port: &dyn FlexAttachedValuesTransactionPort<DatabaseTransaction>,
        storage: StorageScope,
        topic_id: Uuid,
        locale: &str,
        payload: Option<Value>,
    ) -> Result<(), rustok_core::field_schema::FlexError> {
        use rustok_core::field_schema::FlexError;
        let topic = Self::find_topic_for_update_in_tx(txn, storage, topic_id)
            .await
            .map_err(|error| match error {
                ForumError::TopicNotFound(_) | ForumError::TopicDeleted => {
                    FlexError::NotFound(topic_id)
                }
                error => FlexError::Database(error.to_string()),
            })?;
        let flex_fence = FieldSchemaGeneration::observe_in_tx(txn)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        let schema = load_topic_custom_fields_schema(txn, storage)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        if let Some(payload) = &payload {
            rustok_core::field_schema::attached_values::validate_explicit_field_patch(
                &schema, payload,
            )?;
        }
        let scope = FlexAttachedValueScope {
            tenant_id: storage.for_adapter(),
            donor: FlexDonorId("topic".into()),
            entity_id: topic_id,
        };
        let locale = canonical_locale(locale)?;
        let exact = read_verified_exact_locale(port, txn, &scope, &locale)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        let prepared = prepare_attached_values_update_from_values(
            schema.clone(),
            &locale,
            &topic.metadata,
            Value::Object(exact),
            payload,
        )?;
        let (reserved, _) = split_donor_metadata(&schema, &topic.metadata);
        let metadata = merge_reserved_donor_metadata(reserved, prepared.metadata);
        let mut active: forum_topic::ActiveModel = topic.into();
        active.metadata = Set(metadata);
        active.updated_at = Set(Utc::now().into());
        forum_topic::Entity::update(active)
            .validate()
            .map_err(|error| FlexError::Database(error.to_string()))?
            .filter(storage.predicate::<forum_topic::Entity>())
            .exec_without_returning(txn)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        if let (Some(locale), Some(values)) = (
            prepared.locale.as_deref(),
            prepared.localized_values.as_ref(),
        ) {
            replace_verified_exact_locale(port, txn, &scope, locale, values)
                .await
                .map_err(|error| FlexError::Database(error.to_string()))?;
        }
        flex_fence
            .verify_before_commit(txn)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        Ok(())
    }

    /// Remove only attached Flex values in the admitted owner transaction.
    /// Non-Flex operational metadata remains with the aggregate.
    pub(crate) async fn delete_flex_attached_values_in_tx(
        txn: &DatabaseTransaction,
        port: &dyn FlexAttachedValuesTransactionPort<DatabaseTransaction>,
        storage: StorageScope,
        topic_id: Uuid,
    ) -> Result<(), rustok_core::field_schema::FlexError> {
        use rustok_core::field_schema::FlexError;
        let topic = Self::find_topic_for_update_in_tx(txn, storage, topic_id)
            .await
            .map_err(|error| match error {
                ForumError::TopicNotFound(_) | ForumError::TopicDeleted => {
                    FlexError::NotFound(topic_id)
                }
                error => FlexError::Database(error.to_string()),
            })?;
        let flex_fence = FieldSchemaGeneration::observe_in_tx(txn)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        let schema = load_topic_custom_fields_schema(txn, storage)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        let (reserved, _) = split_donor_metadata(&schema, &topic.metadata);
        let mut active: forum_topic::ActiveModel = topic.into();
        active.metadata = Set(Value::Object(reserved));
        active.updated_at = Set(Utc::now().into());
        forum_topic::Entity::update(active)
            .validate()
            .map_err(|error| FlexError::Database(error.to_string()))?
            .filter(storage.predicate::<forum_topic::Entity>())
            .exec_without_returning(txn)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        let scope = FlexAttachedValueScope {
            tenant_id: storage.for_adapter(),
            donor: FlexDonorId("topic".into()),
            entity_id: topic_id,
        };
        delete_verified_all_locales(port, txn, &scope)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        flex_fence
            .verify_before_commit(txn)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        Ok(())
    }

    pub(crate) async fn find_topic_for_update_in_tx(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
    ) -> ForumResult<forum_topic::Model> {
        let query = storage
            .rows::<forum_topic::Entity>()
            .filter(forum_topic::Column::Id.eq(topic_id));
        let statement = match txn.get_database_backend() {
            DatabaseBackend::Postgres => Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                format!(
                    "UPDATE forum_topics SET updated_at = updated_at WHERE {PARTITION} = $1 AND id = $2 AND deleted_at IS NULL"
                ),
                vec![storage.for_adapter().into(), topic_id.into()],
            ),
            DatabaseBackend::Sqlite => Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                format!(
                    "UPDATE forum_topics SET updated_at = updated_at WHERE {PARTITION} = ?1 AND id = ?2 AND deleted_at IS NULL"
                ),
                vec![storage.for_adapter().into(), topic_id.into()],
            ),
            backend => {
                return Err(ForumError::Validation(format!(
                    "Forum topic row locking does not support database backend {backend:?}"
                )));
            }
        };

        if txn.execute_raw(statement).await?.rows_affected() != 1 {
            if Self::is_topic_deleted(txn, storage, topic_id).await? == Some(true) {
                return Err(ForumError::TopicDeleted);
            }
            return Err(ForumError::TopicNotFound(topic_id));
        }

        query
            .one(txn)
            .await?
            .ok_or(ForumError::TopicNotFound(topic_id))
    }

    pub(crate) async fn claim_topic_update_in_tx(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
        expected_updated_at: chrono::DateTime<chrono::FixedOffset>,
    ) -> ForumResult<chrono::DateTime<chrono::Utc>> {
        let claimed_at = Utc::now();
        let statement = match txn.get_database_backend() {
            DatabaseBackend::Postgres => Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                format!(
                    "UPDATE forum_topics SET updated_at = $3 WHERE {PARTITION} = $1 AND id = $2 AND deleted_at IS NULL AND updated_at = $4"
                ),
                vec![
                    storage.for_adapter().into(),
                    topic_id.into(),
                    claimed_at.fixed_offset().into(),
                    expected_updated_at.into(),
                ],
            ),
            DatabaseBackend::Sqlite => Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                format!(
                    "UPDATE forum_topics SET updated_at = ?3 WHERE {PARTITION} = ?1 AND id = ?2 AND deleted_at IS NULL AND updated_at = ?4"
                ),
                vec![
                    storage.for_adapter().into(),
                    topic_id.into(),
                    claimed_at.fixed_offset().into(),
                    expected_updated_at.into(),
                ],
            ),
            backend => {
                return Err(ForumError::Validation(format!(
                    "Forum topic update locking does not support database backend {backend:?}"
                )));
            }
        };

        let result = txn.execute_raw(statement).await?;
        if result.rows_affected() != 1 {
            return Err(ForumError::TopicUpdateConflict(topic_id));
        }
        Ok(claimed_at)
    }

    pub(crate) async fn adjust_reply_count_in_tx(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
        delta: i32,
    ) -> ForumResult<forum_topic::Model> {
        if delta == 0 {
            return Self::find_topic_in_tx(txn, storage, topic_id).await;
        }

        let now = Utc::now();
        use sea_orm::sea_query::ExprTrait;
        let mut query = forum_topic::Entity::update_many()
            .filter(storage.predicate::<forum_topic::Entity>())
            .filter(forum_topic::Column::Id.eq(topic_id))
            .filter(forum_topic::Column::ReplyCount.gte(0));

        if delta > 0 {
            query = query.col_expr(
                forum_topic::Column::ReplyCount,
                Expr::col(forum_topic::Column::ReplyCount).add(delta),
            );
        } else {
            let decrement = delta.checked_abs().ok_or_else(|| {
                ForumError::Validation("Forum reply counter delta overflow".to_string())
            })?;
            query = query
                .filter(forum_topic::Column::ReplyCount.gte(decrement))
                .col_expr(
                    forum_topic::Column::ReplyCount,
                    Expr::col(forum_topic::Column::ReplyCount).sub(decrement),
                );
        }

        let updated = query
            .col_expr(forum_topic::Column::UpdatedAt, Expr::val(now))
            .exec(txn)
            .await?;
        if updated.rows_affected != 1 {
            if Self::find_topic_in_tx(txn, storage, topic_id)
                .await?
                .reply_count
                < 0
            {
                return Err(ForumError::Validation(
                    "Forum topic reply counter is inconsistent".to_string(),
                ));
            }
            return Err(ForumError::Validation(
                "Forum topic reply counter does not permit the requested delta".to_string(),
            ));
        }

        // `last_reply_at` is a derived projection of the newest approved reply, so
        // both directions recompute it from the reply rows instead of trusting the
        // wall clock. Stamp it from the counter bump and a reply that carries its
        // own timestamp (starter import, restore after moderation) moves the topic
        // to a recency the data does not support, which skews the fixed
        // recent-activity order and the keyset cursor built on it.
        let last_reply_at = storage
            .rows::<forum_reply::Entity>()
            .filter(forum_reply::Column::TopicId.eq(topic_id))
            .filter(forum_reply::Column::Status.eq(ReplyStatus::Approved))
            .order_by_desc(forum_reply::Column::CreatedAt)
            .one(txn)
            .await?
            .map(|reply| reply.created_at);

        let topic = Self::find_topic_in_tx(txn, storage, topic_id).await?;
        let mut active: forum_topic::ActiveModel = topic.into();
        active.last_reply_at = Set(last_reply_at);
        active.updated_at = Set(now.into());
        let update = forum_topic::Entity::update(active)
            .validate()?
            .filter(storage.predicate::<forum_topic::Entity>());
        if txn.get_database_backend().support_returning() {
            return Ok(update.exec(txn).await?);
        }
        update.exec_without_returning(txn).await?;
        Self::find_topic_in_tx(txn, storage, topic_id).await
    }

    #[instrument(skip_all)]
    pub(crate) async fn set_pinned_in_tx(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
        is_pinned: bool,
    ) -> ForumResult<()> {
        let topic = Self::find_topic_for_update_in_tx(txn, storage, topic_id).await?;
        let mut active: forum_topic::ActiveModel = topic.into();
        active.is_pinned = Set(is_pinned);
        active.updated_at = Set(Utc::now().into());
        forum_topic::Entity::update(active)
            .validate()?
            .filter(storage.predicate::<forum_topic::Entity>())
            .exec_without_returning(txn)
            .await?;
        Ok(())
    }

    #[instrument(skip_all)]
    pub(crate) async fn set_locked_in_tx(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
        is_locked: bool,
    ) -> ForumResult<()> {
        let topic = Self::find_topic_for_update_in_tx(txn, storage, topic_id).await?;
        let mut active: forum_topic::ActiveModel = topic.into();
        active.is_locked = Set(is_locked);
        active.updated_at = Set(Utc::now().into());
        forum_topic::Entity::update(active)
            .validate()?
            .filter(storage.predicate::<forum_topic::Entity>())
            .exec_without_returning(txn)
            .await?;
        Ok(())
    }

    #[instrument(skip_all)]
    pub(crate) async fn set_status_in_tx(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
        status: TopicStatus,
    ) -> ForumResult<()> {
        let topic = Self::find_topic_for_update_in_tx(txn, storage, topic_id).await?;
        let mut active: forum_topic::ActiveModel = topic.into();
        active.status = Set(status);
        if status == TopicStatus::Archived {
            active.is_locked = Set(true);
        }
        active.updated_at = Set(Utc::now().into());
        forum_topic::Entity::update(active)
            .validate()?
            .filter(storage.predicate::<forum_topic::Entity>())
            .exec_without_returning(txn)
            .await?;
        Ok(())
    }

    async fn load_translations(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
    ) -> ForumResult<Vec<forum_topic_translation::Model>> {
        Ok(storage
            .rows::<forum_topic_translation::Entity>()
            .filter(forum_topic_translation::Column::TopicId.eq(topic_id))
            .all(txn)
            .await?)
    }

    async fn load_translations_for_topics(
        &self,
        storage: StorageScope,
        topic_ids: &[Uuid],
    ) -> ForumResult<Vec<forum_topic_translation::Model>> {
        if topic_ids.is_empty() {
            return Ok(Vec::new());
        }
        Ok(storage
            .rows::<forum_topic_translation::Entity>()
            .filter(forum_topic_translation::Column::TopicId.is_in(topic_ids.to_vec()))
            .all(&self.db)
            .await?)
    }

    async fn load_translations_map_for_topics(
        &self,
        storage: StorageScope,
        topic_ids: &[Uuid],
    ) -> ForumResult<HashMap<Uuid, Vec<forum_topic_translation::Model>>> {
        let mut map: HashMap<Uuid, Vec<forum_topic_translation::Model>> = HashMap::new();
        for translation in self
            .load_translations_for_topics(storage, topic_ids)
            .await?
        {
            map.entry(translation.topic_id)
                .or_default()
                .push(translation);
        }
        Ok(map)
    }

    async fn load_channel_slugs(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
    ) -> ForumResult<Vec<String>> {
        Ok(storage
            .rows::<forum_topic_channel_access::Entity>()
            .filter(forum_topic_channel_access::Column::TopicId.eq(topic_id))
            .order_by_asc(forum_topic_channel_access::Column::ChannelSlug)
            .all(&self.db)
            .await?
            .into_iter()
            .map(|item| item.channel_slug)
            .collect())
    }

    async fn load_solution_reply_id(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
    ) -> ForumResult<Option<Uuid>> {
        Ok(storage
            .rows::<forum_solution::Entity>()
            .filter(forum_solution::Column::TopicId.eq(topic_id))
            .one(&self.db)
            .await?
            .map(|solution| solution.reply_id))
    }

    async fn load_topic_tag_terms(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> ForumResult<Vec<crate::dto::TopicTag>> {
        let mut tags = self
            .load_topic_tag_terms_map(storage, &[topic_id], locale, fallback_locale, None, None)
            .await?;
        Ok(tags.remove(&topic_id).unwrap_or_default())
    }

    /// The caller supplies only topics already admitted into this result page.
    /// Bound each preview before name resolution; shared tags resolve only once.
    async fn load_topic_tag_terms_map(
        &self,
        storage: StorageScope,
        topic_ids: &[Uuid],
        locale: &str,
        fallback_locale: Option<&str>,
        per_topic_limit: Option<usize>,
        publication: Option<&rustok_api::SiteLocaleAdmission>,
    ) -> ForumResult<HashMap<Uuid, Vec<crate::dto::TopicTag>>> {
        let relations = storage
            .rows::<forum_topic_tag::Entity>()
            .select_only()
            .columns([
                forum_topic_tag::Column::TopicId,
                forum_topic_tag::Column::TermId,
            ])
            .filter(forum_topic_tag::Column::TopicId.is_in(topic_ids.iter().copied()))
            .order_by_asc(forum_topic_tag::Column::TopicId)
            .order_by_asc(forum_topic_tag::Column::CreatedAt)
            .order_by_asc(forum_topic_tag::Column::TermId)
            .into_tuple::<(Uuid, Uuid)>()
            .all(&self.db)
            .await?;

        let mut terms_by_topic: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
        let mut term_ids = HashSet::new();
        for (topic_id, term_id) in relations {
            let topic_terms = terms_by_topic.entry(topic_id).or_default();
            if per_topic_limit.is_none_or(|limit| topic_terms.len() < limit) {
                topic_terms.push(term_id);
                term_ids.insert(term_id);
            }
        }
        if term_ids.is_empty() {
            return Ok(HashMap::new());
        }

        let mut term_ids = term_ids.into_iter().collect::<Vec<_>>();
        term_ids.sort_unstable();
        let resolved_names = if let Some(policy) = publication {
            self.taxonomy_port
                .resolve_term_names_for_publication(
                    (&self.db).into(),
                    storage.for_adapter(),
                    &term_ids,
                    locale,
                    policy,
                )
                .await?
        } else {
            self.taxonomy_port
                .resolve_term_names(
                    (&self.db).into(),
                    storage.for_adapter(),
                    &term_ids,
                    locale,
                    fallback_locale,
                )
                .await?
        };
        Ok(terms_by_topic
            .into_iter()
            .map(|(topic_id, ids)| {
                let mut tags = ids
                    .into_iter()
                    .filter_map(|id| {
                        resolved_names.get(&id).map(|name| crate::dto::TopicTag {
                            id,
                            name: name.clone(),
                        })
                    })
                    .collect::<Vec<_>>();
                tags.sort_by(|left, right| {
                    left.name
                        .cmp(&right.name)
                        .then_with(|| left.id.cmp(&right.id))
                });
                (topic_id, tags)
            })
            .collect())
    }

    pub(super) async fn is_topic_deleted<C: ConnectionTrait>(
        db: &C,
        storage: StorageScope,
        topic_id: Uuid,
    ) -> ForumResult<Option<bool>> {
        let statement = match db.get_database_backend() {
            DatabaseBackend::Postgres => Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                format!(
                    "SELECT deleted_at IS NOT NULL AS is_deleted FROM forum_topics WHERE {PARTITION} = $1 AND id = $2"
                ),
                vec![storage.for_adapter().into(), topic_id.into()],
            ),
            DatabaseBackend::Sqlite => Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                format!(
                    "SELECT deleted_at IS NOT NULL AS is_deleted FROM forum_topics WHERE {PARTITION} = ?1 AND id = ?2"
                ),
                vec![storage.for_adapter().into(), topic_id.into()],
            ),
            backend => {
                return Err(ForumError::Validation(format!(
                    "Forum topic deleted-state lookup does not support database backend {backend:?}"
                )));
            }
        };
        Ok(db
            .query_one_raw(statement)
            .await?
            .map(|row| row.try_get("", "is_deleted"))
            .transpose()?)
    }

    async fn load_deleted_topic_ids(
        db: &impl ConnectionTrait,
        storage: StorageScope,
        topic_ids: &[Uuid],
    ) -> ForumResult<HashSet<Uuid>> {
        if topic_ids.is_empty() {
            return Ok(HashSet::new());
        }

        let backend = db.get_database_backend();
        let placeholders = (0..topic_ids.len())
            .map(|index| match backend {
                DatabaseBackend::Postgres => format!("{}{}", "$", index + 2),
                DatabaseBackend::Sqlite => format!("?{}", index + 2),
                _ => "?".to_string(),
            })
            .collect::<Vec<_>>()
            .join(", ");
        let tenant_placeholder = match backend {
            DatabaseBackend::Postgres => "$1",
            DatabaseBackend::Sqlite => "?1",
            backend => {
                return Err(ForumError::Validation(format!(
                    "Forum topic deleted-state lookup does not support database backend {backend:?}"
                )));
            }
        };
        let sql = format!(
            "SELECT id FROM forum_topics WHERE {PARTITION} = {} AND deleted_at IS NOT NULL AND id IN ({})",
            tenant_placeholder, placeholders
        );
        let mut values = Vec::with_capacity(topic_ids.len() + 1);
        values.push(storage.for_adapter().into());
        values.extend(topic_ids.iter().copied().map(Into::into));

        let statement = Statement::from_sql_and_values(backend, sql, values);
        let rows = db.query_all_raw(statement).await?;
        let mut ids = HashSet::with_capacity(rows.len());
        for row in rows {
            ids.insert(row.try_get("", "id")?);
        }
        Ok(ids)
    }
    async fn load_solution_reply_ids_map(
        &self,
        storage: StorageScope,
        topic_ids: &[Uuid],
    ) -> ForumResult<HashMap<Uuid, Uuid>> {
        if topic_ids.is_empty() {
            return Ok(HashMap::new());
        }

        Ok(storage
            .rows::<forum_solution::Entity>()
            .filter(forum_solution::Column::TopicId.is_in(topic_ids.to_vec()))
            .all(&self.db)
            .await?
            .into_iter()
            .map(|solution| (solution.topic_id, solution.reply_id))
            .collect())
    }

    async fn load_channel_slugs_map(
        &self,
        storage: StorageScope,
        topic_ids: &[Uuid],
    ) -> ForumResult<HashMap<Uuid, Vec<String>>> {
        if topic_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let rows = storage
            .rows::<forum_topic_channel_access::Entity>()
            .filter(forum_topic_channel_access::Column::TopicId.is_in(topic_ids.to_vec()))
            .all(&self.db)
            .await?;
        let mut map: HashMap<Uuid, Vec<String>> = HashMap::new();
        for row in rows {
            map.entry(row.topic_id).or_default().push(row.channel_slug);
        }
        for values in map.values_mut() {
            values.sort();
        }
        Ok(map)
    }

    async fn sync_channel_access_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
        channel_slugs: Option<&[String]>,
    ) -> ForumResult<()> {
        forum_topic_channel_access::Entity::delete_many()
            .filter(storage.predicate::<forum_topic_channel_access::Entity>())
            .filter(forum_topic_channel_access::Column::TopicId.eq(topic_id))
            .exec(txn)
            .await?;

        let channel_slugs =
            crate::audience::normalize_channel_slugs(channel_slugs.unwrap_or(&[]).to_vec())?;
        for channel_slug in channel_slugs {
            storage
                .insert_legacy_on::<forum_topic_channel_access::Entity>(
                    txn,
                    forum_topic_channel_access::ActiveModel {
                        topic_id: Set(topic_id),
                        channel_slug: Set(channel_slug),
                        ..Default::default()
                    },
                )
                .await?;
        }

        Ok(())
    }

    async fn sync_topic_tags_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
        locale: &str,
        tags: &[String],
    ) -> ForumResult<()> {
        let term_ids = if tags.is_empty() {
            Vec::new()
        } else {
            self.taxonomy_port
                .ensure_tags_in_tx(txn, storage.for_adapter(), locale, tags)
                .await?
        };
        Self::replace_topic_tag_terms_in_tx(txn, storage, topic_id, term_ids).await
    }

    async fn replace_topic_tag_terms_in_tx(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
        term_ids: Vec<Uuid>,
    ) -> ForumResult<()> {
        storage
            .delete_links_on::<forum_topic_tag::Entity>(
                txn,
                forum_topic_tag::Column::TopicId,
                topic_id,
            )
            .await?;
        Self::insert_topic_tag_terms_in_tx(txn, storage, topic_id, term_ids, Utc::now().into())
            .await
    }

    pub(super) async fn insert_topic_tag_terms_in_tx(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
        term_ids: Vec<Uuid>,
        created_at: sea_orm::prelude::DateTimeWithTimeZone,
    ) -> ForumResult<()> {
        storage
            .insert_on::<forum_topic_tag::Entity>(
                txn,
                term_ids.into_iter().map(|term_id| forum_topic_tag::Model {
                    id: Uuid::new_v4(),
                    topic_id,
                    term_id,
                    created_at,
                }),
            )
            .await?;
        Ok(())
    }

    async fn hydrate_topic_list_items(
        &self,
        storage: StorageScope,
        viewer_user_id: Option<Uuid>,
        topics: Vec<forum_topic::Model>,
        locale: &str,
        fallback_locale: Option<&str>,
        publication: Option<&rustok_api::SiteLocaleAdmission>,
    ) -> ForumResult<Vec<TopicListItem>> {
        if topics.is_empty() {
            return Ok(Vec::new());
        }

        let topic_ids: Vec<Uuid> = topics.iter().map(|topic| topic.id).collect();
        let mut tag_terms_by_topic = self
            .load_topic_tag_terms_map(
                storage,
                &topic_ids,
                locale,
                fallback_locale,
                Some(TOPIC_LIST_TAG_PREVIEW_LIMIT),
                publication,
            )
            .await?;
        let translations_by_topic_id = self
            .load_translations_map_for_topics(storage, &topic_ids)
            .await?;
        let channels = self.load_channel_slugs_map(storage, &topic_ids).await?;
        let solution_reply_ids = self
            .load_solution_reply_ids_map(storage, &topic_ids)
            .await?;
        let txn = super::revision::begin_localized_quote_read(&self.db).await?;
        let deleted_topic_ids = Self::load_deleted_topic_ids(&txn, storage, &topic_ids).await?;
        let schema = load_topic_custom_fields_schema(&txn, storage).await?;
        let mut metadata_by_topic_id = std::collections::HashMap::new();
        let resolver =
            AttachedPayloadResolver::new(&schema, locale, fallback_locale.unwrap_or(locale));
        let needs_localized = schema
            .active_definitions()
            .iter()
            .any(|definition| definition.is_localized);
        for ids in topic_ids.chunks(MAX_ATTACHED_VALUES_BATCH) {
            let rows = storage
                .rows::<forum_topic::Entity>()
                .filter(forum_topic::Column::Id.is_in(ids.iter().copied()))
                .all(&txn)
                .await?;
            if rows.len() != ids.len() {
                return Err(ForumError::Internal(rustok_core::Error::Internal(
                    "Forum topic metadata snapshot changed".into(),
                )));
            }
            let localized = if needs_localized {
                let scope = FlexAttachedBatchScope {
                    tenant_id: storage.for_adapter(),
                    donor: FlexDonorId("topic".into()),
                    entity_ids: ids.to_vec(),
                };
                read_verified_localized_batch(self.flex_participant()?, &txn, &scope)
                    .await
                    .map_err(Self::flex_storage_error)?
            } else {
                Default::default()
            };
            for row in rows {
                let metadata = if let Some(policy) = publication {
                    let Some((_, exact)) = translations_by_topic_id.get(&row.id).and_then(|rows| {
                        policy.select_exact(locale, rows, |item| item.locale.as_str())
                    }) else {
                        continue;
                    };
                    AttachedPayloadResolver::new(&schema, &exact, &exact)
                        .resolve(&row.metadata, localized.get(&row.id))
                } else {
                    resolver.resolve(&row.metadata, localized.get(&row.id))
                };
                metadata_by_topic_id.insert(row.id, metadata);
            }
        }
        txn.commit().await?;
        let vote_summaries = VoteService::new(self.db.clone())
            .with_settings_providers(self.settings.clone())
            .topic_vote_summaries(storage, &topic_ids, viewer_user_id)
            .await?;
        let subscription_flags = SubscriptionService::new(self.db.clone())
            .topic_subscription_flags(storage, &topic_ids, viewer_user_id)
            .await?;

        let mut items = Vec::with_capacity(topics.len());
        for topic in topics {
            let localized = translations_by_topic_id
                .get(&topic.id)
                .cloned()
                .unwrap_or_default();
            let resolved = if let Some(policy) = publication {
                let Some((translation, effective_locale)) =
                    policy.select_exact(locale, &localized, |translation| {
                        translation.locale.as_str()
                    })
                else {
                    continue;
                };
                rustok_api::locale::ResolvedLocale {
                    item: Some(translation),
                    effective_locale,
                }
            } else {
                resolve_by_locale_with_fallback(
                    &localized,
                    locale,
                    fallback_locale,
                    |translation| translation.locale.as_str(),
                )
            };
            let mut available_locales =
                available_locales_from(&localized, |translation| translation.locale.as_str());
            if let Some(policy) = publication {
                available_locales.retain(|tag| policy.admits(tag));
            }
            let metadata = metadata_by_topic_id
                .get(&topic.id)
                .cloned()
                .flatten()
                .unwrap_or_else(|| serde_json::json!({}));

            items.push(TopicListItem {
                id: topic.id,
                sort_key: Some(TopicListCursor {
                    is_pinned: topic.is_pinned,
                    last_reply_at: topic.last_reply_at,
                    updated_at: topic.updated_at,
                    id: topic.id,
                    reply_count: topic.reply_count,
                    order: Default::default(),
                    selection_scope: None,
                }),
                requested_locale: locale.to_string(),
                locale: locale.to_string(),
                effective_locale: resolved.effective_locale,
                available_locales,
                category_id: topic.category_id,
                author_id: topic.author_id,
                title: resolved
                    .item
                    .map(|translation| translation.title.clone())
                    .unwrap_or_default(),
                slug: resolved
                    .item
                    .and_then(|translation| translation.slug.clone())
                    .unwrap_or_default(),
                metadata,
                status: topic.status.to_string(),
                is_deleted: deleted_topic_ids.contains(&topic.id),
                tag_terms: tag_terms_by_topic.remove(&topic.id).unwrap_or_default(),
                channel_slugs: channels.get(&topic.id).cloned().unwrap_or_default(),
                vote_score: vote_summaries
                    .get(&topic.id)
                    .map(|summary| summary.score)
                    .unwrap_or_default(),
                current_user_vote: vote_summaries
                    .get(&topic.id)
                    .and_then(|summary| summary.current_user_vote),
                is_subscribed: subscription_flags.get(&topic.id).copied().unwrap_or(false),
                solution_reply_id: solution_reply_ids.get(&topic.id).copied(),
                is_pinned: topic.is_pinned,
                is_locked: topic.is_locked,
                reply_count: topic.reply_count,
                created_at: topic.created_at.to_rfc3339(),
            });
        }

        Ok(items)
    }

    async fn upsert_translation_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
        locale: &str,
        input: TopicTranslationUpsertInput,
    ) -> ForumResult<()> {
        let TopicTranslationUpsertInput { title, body } = input;
        // Only caller-supplied values are checked. A seed copied from another locale is skipped.
        let content_limits =
            ForumContentLimits::resolve_in_tx(&self.settings, txn, storage.for_adapter()).await?;
        if let Some(title) = title.as_deref() {
            content_limits.validate_title(title)?;
        }
        if let Some(body) = body.as_ref() {
            content_limits.validate_body(&project_discussion(body.clone())?.plain_text)?;
        }
        let existing = storage
            .rows::<forum_topic_translation::Entity>()
            .filter(forum_topic_translation::Column::TopicId.eq(topic_id))
            .filter(forum_topic_translation::Column::Locale.eq(locale))
            .one(txn)
            .await?;
        let now = Utc::now();

        match existing {
            Some(existing) => {
                let mut active: forum_topic_translation::ActiveModel = existing.into();
                if let Some(title) = title {
                    validate_topic_title(&title)?;
                    active.title = Set(title);
                }
                if let Some(body) = body {
                    active.body = Set(serialize_discussion(body)?);
                }
                active.updated_at = Set(now.into());
                forum_topic_translation::Entity::update(active)
                    .validate()?
                    .filter(storage.predicate::<forum_topic_translation::Entity>())
                    .exec_without_returning(txn)
                    .await?;
            }
            None => {
                let seed = storage
                    .rows::<forum_topic_translation::Entity>()
                    .filter(forum_topic_translation::Column::TopicId.eq(topic_id))
                    .order_by_asc(forum_topic_translation::Column::CreatedAt)
                    .one(txn)
                    .await?;
                let title = title
                    .or_else(|| seed.as_ref().map(|translation| translation.title.clone()))
                    .ok_or_else(|| {
                        ForumError::Validation("Title is required for a new locale".to_string())
                    })?;
                validate_topic_title(&title)?;
                let stored_body = match body {
                    Some(body) => serialize_discussion(body)?,
                    None => seed
                        .as_ref()
                        .map(|translation| translation.body.clone())
                        .ok_or_else(|| {
                            ForumError::Validation("Body is required for a new locale".to_string())
                        })?,
                };

                storage
                    .insert_legacy_on::<forum_topic_translation::Entity>(
                        txn,
                        forum_topic_translation::ActiveModel {
                            id: Set(Uuid::new_v4()),
                            topic_id: Set(topic_id),
                            locale: Set(locale.to_string()),
                            title: Set(title),
                            slug: Set(seed.and_then(|translation| translation.slug)),
                            body: Set(stored_body),
                            created_at: Set(now.into()),
                            updated_at: Set(now.into()),
                            ..Default::default()
                        },
                    )
                    .await?;
            }
        }

        Ok(())
    }

    pub(crate) async fn prepare_topic_custom_fields_for_create(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        locale: &str,
        payload: Value,
    ) -> ForumResult<PreparedAttachedValuesWrite> {
        let schema = load_topic_custom_fields_schema(txn, storage).await?;
        prepare_donor_attached_values_create(schema, &payload, locale)
            .map_err(|error| ForumError::Validation(error.to_string()))
    }

    async fn prepare_topic_custom_fields_for_update(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
        locale: &str,
        existing_metadata: &Value,
        payload: Value,
    ) -> ForumResult<PreparedAttachedValuesWrite> {
        let schema = load_topic_custom_fields_schema(txn, storage).await?;
        let locale =
            canonical_locale(locale).map_err(|error| ForumError::Validation(error.to_string()))?;
        // Even a formerly localized field may have become shared; preserve its
        // exact stored value when the active schema changes scope.
        let existing_localized = if schema.active_definitions().is_empty() {
            serde_json::json!({})
        } else {
            let scope = FlexAttachedValueScope {
                tenant_id: storage.for_adapter(),
                donor: FlexDonorId("topic".into()),
                entity_id: topic_id,
            };
            let values = read_verified_exact_locale(self.flex_participant()?, txn, &scope, &locale)
                .await
                .map_err(Self::flex_storage_error)?;
            Value::Object(values)
        };
        prepare_donor_attached_values_update_from_values(
            schema,
            &locale,
            existing_metadata,
            existing_localized,
            Some(&payload),
        )
        .map_err(|error| ForumError::Validation(error.to_string()))
    }

    async fn resolve_topic_metadata_in(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        topic_id: Uuid,
        metadata: &Value,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> ForumResult<Value> {
        let schema = load_topic_custom_fields_schema(txn, storage).await?;
        let resolver =
            AttachedPayloadResolver::new(&schema, locale, fallback_locale.unwrap_or(locale));
        let localized = if schema
            .active_definitions()
            .iter()
            .any(|definition| definition.is_localized)
        {
            let scope = FlexAttachedBatchScope {
                tenant_id: storage.for_adapter(),
                donor: FlexDonorId("topic".into()),
                entity_ids: vec![topic_id],
            };
            read_verified_localized_batch(self.flex_participant()?, txn, &scope)
                .await
                .map_err(Self::flex_storage_error)?
        } else {
            Default::default()
        };
        Ok(resolver
            .resolve(metadata, localized.get(&topic_id))
            .unwrap_or_else(|| serde_json::json!({})))
    }
}

fn to_topic_response(
    topic: forum_topic::Model,
    translations: Vec<forum_topic_translation::Model>,
    parts: TopicResponseParts,
    locale: &str,
    fallback_locale: Option<&str>,
) -> ForumResult<TopicResponse> {
    let resolved =
        resolve_by_locale_with_fallback(&translations, locale, fallback_locale, |translation| {
            translation.locale.as_str()
        });
    let body = resolved
        .item
        .ok_or_else(|| ForumError::Validation("Forum topic body is unavailable".to_string()))?;
    let revision = parts
        .quote_revision_ids
        .get(&(topic.id, body.locale.clone()));
    let saved_quotes = revision
        .and_then(|id| parts.saved_quote_references.get(id))
        .cloned()
        .unwrap_or_default();
    let quote_revision_id = revision.map(ToString::to_string);
    let body = project_stored_discussion(&body.body)?;

    let mut tags = parts
        .tag_terms
        .iter()
        .map(|term| term.name.clone())
        .collect::<Vec<_>>();
    tags.dedup(); // Terms are already ordered by label and ID.
    Ok(TopicResponse {
        quote_revision_id,
        saved_quotes,
        id: topic.id,
        requested_locale: locale.to_string(),
        locale: locale.to_string(),
        effective_locale: resolved.effective_locale,
        available_locales: available_locales_from(&translations, |translation| {
            translation.locale.as_str()
        }),
        category_id: topic.category_id,
        author_id: topic.author_id,
        title: resolved
            .item
            .map(|translation| translation.title.clone())
            .unwrap_or_default(),
        slug: resolved
            .item
            .and_then(|translation| translation.slug.clone())
            .unwrap_or_default(),
        body: body.view,
        body_plain_text: body.plain_text,
        metadata: parts.metadata,
        status: topic.status.to_string(),
        tags,
        tag_terms: parts.tag_terms,
        channel_slugs: parts.channel_slugs,
        vote_score: parts.vote_summary.score,
        current_user_vote: parts.vote_summary.current_user_vote,
        is_subscribed: parts.is_subscribed,
        solution_reply_id: parts.solution_reply_id,
        is_deleted: parts.is_deleted,
        is_pinned: topic.is_pinned,
        is_locked: topic.is_locked,
        reply_count: topic.reply_count,
        created_at: topic.created_at.to_rfc3339(),
        updated_at: topic.updated_at.to_rfc3339(),
    })
}

fn validate_topic_title(title: &str) -> ForumResult<()> {
    if title.trim().is_empty() {
        return Err(ForumError::Validation(
            "Topic title cannot be empty".to_string(),
        ));
    }
    Ok(())
}

fn normalize_locale(locale: &str) -> ForumResult<String> {
    normalize_locale_code(locale)
        .ok_or_else(|| ForumError::Validation("Invalid locale".to_string()))
}

fn normalize_slug(value: &str) -> String {
    let mut normalized = String::with_capacity(value.len());
    let mut previous_dash = false;
    for ch in value.chars().flat_map(|ch| ch.to_lowercase()) {
        if ch.is_ascii_alphanumeric() {
            normalized.push(ch);
            previous_dash = false;
        } else if !previous_dash {
            normalized.push('-');
            previous_dash = true;
        }
    }
    normalized.trim_matches('-').to_string()
}

fn normalize_tags(tags: &[String]) -> Vec<String> {
    let mut normalized = tags
        .iter()
        .map(|tag| tag.trim().to_string())
        .filter(|tag| !tag.is_empty())
        .collect::<Vec<_>>();
    normalized.sort();
    normalized.dedup();
    normalized
}

async fn load_topic_custom_fields_schema(
    db: &impl ConnectionTrait,
    storage: StorageScope,
) -> ForumResult<CustomFieldsSchema> {
    let rows = storage
        .rows::<topic_field_definitions_storage::Entity>()
        .filter(topic_field_definitions_storage::Column::IsActive.eq(true))
        .order_by_asc(topic_field_definitions_storage::Column::Position)
        .all(db)
        .await?;

    let definitions = rows
        .into_iter()
        .map(topic_field_definition_from_row)
        .collect::<Result<Vec<_>, _>>()?;

    Ok(CustomFieldsSchema::new(definitions))
}

fn topic_field_definition_from_row(
    row: topic_field_definitions_storage::Model,
) -> Result<FieldDefinition, ForumError> {
    field_definition_from_source(&row).map_err(|err| ForumError::Validation(err.to_string()))
}

impl TopicService {
    async fn prepare_topic_relation_body_for_update(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
        locale: &str,
        input: &UpdateTopicInput,
    ) -> ForumResult<Option<RichTextDocument>> {
        if let Some(body) = input.body.clone() {
            return normalize_discussion(body).map(Some);
        }

        let existing = storage
            .rows::<forum_topic_translation::Entity>()
            .filter(forum_topic_translation::Column::TopicId.eq(topic_id))
            .filter(forum_topic_translation::Column::Locale.eq(locale))
            .one(&self.db)
            .await?;
        if existing.is_some() {
            return Ok(None);
        }

        let seed = storage
            .rows::<forum_topic_translation::Entity>()
            .filter(forum_topic_translation::Column::TopicId.eq(topic_id))
            .order_by_asc(forum_topic_translation::Column::CreatedAt)
            .one(&self.db)
            .await?
            .ok_or_else(|| {
                ForumError::Validation("Body is required for a new locale".to_string())
            })?;
        Ok(Some(project_stored_discussion(&seed.body)?.view.document))
    }
}

impl TopicService {
    pub const MAX_FORUM_TOPIC_LOCALE_ENUMERATION_IDS: usize = 512;

    pub(crate) async fn available_locales_for_topics(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        topic_ids: &[Uuid],
    ) -> ForumResult<Vec<(Uuid, Vec<String>)>> {
        enforce_scope(&security, Resource::ForumTopics, Action::Manage)?;

        if topic_ids.len() > Self::MAX_FORUM_TOPIC_LOCALE_ENUMERATION_IDS {
            return Err(ForumError::Validation(format!(
                "Forum topic locale enumeration is limited to {} topic IDs",
                Self::MAX_FORUM_TOPIC_LOCALE_ENUMERATION_IDS
            )));
        }
        if topic_ids.is_empty() {
            return Ok(Vec::new());
        }

        let mut seen = std::collections::BTreeSet::new();
        for topic_id in topic_ids {
            if topic_id.is_nil() {
                return Err(ForumError::Validation(
                    "Forum topic locale enumeration requires non-nil topic IDs".to_string(),
                ));
            }
            if !seen.insert(*topic_id) {
                return Err(ForumError::Validation(format!(
                    "Forum topic locale enumeration repeats topic {topic_id}"
                )));
            }
        }

        let existing = storage
            .rows::<forum_topic::Entity>()
            .filter(forum_topic::Column::Id.is_in(topic_ids.to_vec()))
            .all(&self.db)
            .await?;
        let existing_ids = existing
            .into_iter()
            .map(|topic| topic.id)
            .collect::<std::collections::BTreeSet<_>>();
        for topic_id in topic_ids {
            if !existing_ids.contains(topic_id) {
                return Err(ForumError::TopicNotFound(*topic_id));
            }
        }

        let mut translations_by_topic = self
            .load_translations_map_for_topics(storage, topic_ids)
            .await?;
        let mut result = Vec::with_capacity(topic_ids.len());
        for topic_id in topic_ids {
            let translations = translations_by_topic.remove(topic_id).unwrap_or_default();
            let locales =
                available_locales_from(&translations, |translation| translation.locale.as_str());
            if locales.is_empty() {
                return Err(ForumError::Validation(format!(
                    "Forum topic {topic_id} has no stored locale translation"
                )));
            }
            result.push((*topic_id, locales));
        }

        Ok(result)
    }
}

use super::category_audience::lock_category_tree_in_tx;
use super::edit_window::enforce_author_edit_window;
use super::topic_create_audience_authorization::ForumTopicCreateAudienceAuthorizationService;
use super::topic_engagement_guard::{TopicEngagementKind, enforce_topic_engagement};
use super::topic_tag_lock::{lock_active_topic_tag_write_in_tx, lock_topic_tag_scopes_in_tx};
use crate::dto::{CreateTopicCommandInput, UpdateTopicCommandInput};
use rustok_api::PortContext;

pub const MAX_FORUM_TOPIC_TAGS: usize = 100;
const TOPIC_LIST_TAG_PREVIEW_LIMIT: usize = 5;

impl TopicService {
    // Retained for taxonomy/quote wiring contract checks alongside the audience-authorized path.
    #[allow(dead_code)]
    #[instrument(skip_all)]
    pub(crate) async fn create_with_inline_relations(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        input: CreateTopicCommandInput,
    ) -> ForumResult<TopicResponse> {
        let create_audience =
            ForumTopicCreateAudienceAuthorizationService::without_facts_provider(self.db.clone())
                .with_taxonomy_port(self.taxonomy_port.clone());
        self.create_with_audience_authorization(storage, security, None, input, &create_audience)
            .await
    }

    #[instrument(skip_all)]
    pub(crate) async fn create_with_audience_authorization(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        context: Option<PortContext>,
        input: CreateTopicCommandInput,
        create_audience: &ForumTopicCreateAudienceAuthorizationService,
    ) -> ForumResult<TopicResponse> {
        let (input, quote_inputs) = input.into_parts();
        enforce_scope(&security, Resource::ForumTopics, Action::Create)?;
        crate::audience::validate_create_transport_context(storage, &security, context.as_ref())?;
        validate_topic_title(&input.title)?;
        let content_limits =
            ForumContentLimits::resolve(&self.settings, storage.for_adapter()).await?;
        content_limits.validate_title(&input.title)?;
        let locale = normalize_locale(&input.locale)?;
        let normalized_tags = normalize_tags(&input.tags);
        validate_normalized_topic_tags(&normalized_tags)?;
        let document = crate::richtext::normalize_discussion(input.body)?;
        let plain_text = crate::richtext::project_discussion(document.clone())?.plain_text;
        content_limits.validate_body(&plain_text)?;
        let stored_body = crate::richtext::serialize_discussion(document.clone())?;
        let topic_id = Uuid::new_v4();
        let quotes = super::relation_quote_input::normalize_quote_inputs(quote_inputs)?;
        let relation_service = super::mention_relation::MentionRelationService::new(
            self.db.clone(),
            Some(self.event_bus.clone()),
        )
        .with_mention_reader(self.mention_reader.clone());
        let prepared_relations = relation_service
            .prepare(
                storage.for_adapter(),
                crate::mentions::ForumContentTarget::topic(topic_id),
                &locale,
                &document,
                &security,
                quotes,
            )
            .await?
            .with_quote_audience(
                self.taxonomy_port.clone(),
                self.quote_facts.clone(),
                context.clone(),
            );

        // Compose posting-policy facts before the transaction so fact reads
        // never race the writer lock; the decision itself is enforced below,
        // after authorization and the flat cooldown. Inert with default rules.
        let posting_policy =
            super::posting_policy_enforcement::prepare_topic_create_posting_policy(
                self.posting_policy_facts.as_ref(),
                context.as_ref(),
                &security,
                storage.for_adapter(),
                content_limits.posting_policy_rules(),
            )
            .await?;

        let txn = begin_storage_write(&self.db).await?;
        lock_category_tree_in_tx(&txn, storage.for_adapter()).await?;
        create_audience
            .require_in_tx(&txn, storage, input.category_id, &security, context)
            .await?;
        CategoryService::ensure_exists_in_tx(&txn, storage, input.category_id).await?;
        super::category_lifecycle::ensure_category_tree_target_is_active_in_tx(
            self.taxonomy_port.as_ref(),
            &txn,
            storage,
            input.category_id,
        )
        .await?;
        let transactional_limits =
            ForumContentLimits::resolve_in_tx(&self.settings, &txn, storage.for_adapter()).await?;
        transactional_limits.validate_title(&input.title)?;
        transactional_limits.validate_body(&plain_text)?;
        super::posting_rate::enforce_new_topic_rate_in_tx(
            &txn,
            storage,
            &security,
            transactional_limits.new_topic_rate_limit_seconds(),
        )
        .await?;
        super::posting_policy_enforcement::enforce_prepared_create_posting_policy_in_tx(
            &txn,
            &posting_policy,
            &transactional_limits.posting_policy_rules(),
        )
        .await?;
        // Tenant pre-moderation holds a new topic as `Pending`. The per-category `moderated` flag
        // holds replies only, so it does not hold topics. Approval moves the topic to `Open`
        // through the moderation owner. See `DECISIONS/2026-10-09-forum-topic-pre-moderation.md`.
        let pre_moderation_enabled = self
            .settings
            .module_settings_in_tx(&txn, storage.for_adapter())
            .await?
            .pre_moderation_enabled;
        let status = if pre_moderation_enabled {
            TopicStatus::Pending
        } else {
            TopicStatus::Open
        };

        let flex_fence = FieldSchemaGeneration::observe_in_tx(&txn).await?;
        let prepared_custom_fields = self
            .prepare_topic_custom_fields_for_create(&txn, storage, &locale, input.metadata.clone())
            .await?;
        let now = Utc::now();
        storage
            .insert_legacy_on::<forum_topic::Entity>(
                &txn,
                forum_topic::ActiveModel {
                    id: Set(topic_id),
                    category_id: Set(input.category_id),
                    author_id: Set(security.user_id),
                    status: Set(status),
                    metadata: Set(prepared_custom_fields
                        .metadata
                        .clone()
                        .unwrap_or_else(|| serde_json::json!({}))),
                    is_pinned: Set(false),
                    is_locked: Set(false),
                    reply_count: Set(0),
                    created_at: Set(now.into()),
                    updated_at: Set(now.into()),
                    last_reply_at: Set(None),
                    ..Default::default()
                },
            )
            .await?;
        super::subscription::auto_subscribe::auto_subscribe_topic_author_in_tx(
            &txn,
            storage,
            topic_id,
            security.user_id,
        )
        .await?;
        lock_active_topic_tag_write_in_tx(&txn, storage, topic_id).await?;
        lock_topic_tag_scopes_in_tx(&txn, storage, &[topic_id]).await?;

        storage
            .insert_legacy_on::<forum_topic_translation::Entity>(
                &txn,
                forum_topic_translation::ActiveModel {
                    id: Set(Uuid::new_v4()),
                    topic_id: Set(topic_id),
                    locale: Set(locale.clone()),
                    title: Set(input.title),
                    slug: Set(input
                        .slug
                        .map(|value| normalize_slug(&value))
                        .filter(|value| !value.is_empty())),
                    body: Set(stored_body),
                    created_at: Set(now.into()),
                    updated_at: Set(now.into()),
                    ..Default::default()
                },
            )
            .await?;

        relation_service
            .persist_in_tx(&txn, prepared_relations)
            .await?;

        if let (Some(persist_locale), Some(values)) = (
            prepared_custom_fields.locale.as_deref(),
            prepared_custom_fields.localized_values.as_ref(),
        ) {
            self.persist_topic_localized_in_tx(&txn, storage, topic_id, persist_locale, values)
                .await?;
        }

        self.sync_channel_access_in_tx(&txn, storage, topic_id, input.channel_slugs.as_deref())
            .await?;
        self.sync_topic_tags_in_tx(&txn, storage, topic_id, &locale, &normalized_tags)
            .await?;
        CategoryService::adjust_counters_in_tx(&txn, storage, input.category_id, 1, 0).await?;
        UserStatsService::adjust_topic_count_in_tx(
            &txn,
            storage.for_adapter(),
            security.user_id,
            1,
        )
        .await?;

        // A held topic is not a publication. The moderation owner emits this
        // event exactly when Pending -> Open first makes it public.
        if status == TopicStatus::Open {
            self.event_bus
                .publish_in_tx(
                    &txn,
                    storage.for_adapter(),
                    security.user_id,
                    DomainEvent::ForumTopicCreated {
                        topic_id,
                        category_id: input.category_id,
                        author_id: security.user_id,
                        locale: locale.clone(),
                    },
                )
                .await?;
        }
        super::projection_invalidation::publish_forum_category_projection_in_tx(
            &self.event_bus,
            &txn,
            storage,
            security.user_id,
            input.category_id,
        )
        .await?;

        let persisted = Self::find_topic_in_tx(&txn, storage, topic_id).await?;
        self.resolve_topic_metadata_in(&txn, storage, topic_id, &persisted.metadata, &locale, None)
            .await?;
        flex_fence.verify_before_commit(&txn).await?;
        txn.commit().await?;
        self.get(storage, security, topic_id, &locale).await
    }

    #[instrument(skip_all)]
    pub(crate) async fn update_with_inline_relations(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
        security: SecurityContext,
        input: UpdateTopicCommandInput,
    ) -> ForumResult<TopicResponse> {
        // The request context already carried by edit/quote commands is also
        // the authority for owner audience facts; never derive it from input.
        let visibility =
            super::topic_audience_visibility::ForumTopicAudienceVisibilityService::new(
                self.db.clone(),
                self.quote_facts.clone(),
            )
            .with_taxonomy_port(self.taxonomy_port.clone());
        let author_viewer = visibility.author_edit_viewer(
            storage,
            &security,
            Resource::ForumTopics,
            self.quote_context.clone(),
        )?;
        let editor_expectation = super::relation_quote_input::InlineQuoteExpectation::from_editor(
            input.expected_source_revision_id.as_deref(),
        )?;
        let mut input = input;
        let quote_removals = input.remove_quote_revision_ids.take();
        if quote_removals.is_some() && input.quotes.is_some() {
            return Err(ForumError::Validation(
                "Quote removal and replacement cannot be combined".into(),
            ));
        }
        let (input, quote_inputs) = input.into_parts();
        let locale = normalize_locale(&input.locale)?;
        let topic = self.find_topic(storage, topic_id).await?;
        enforce_owned_scope(
            &security,
            Resource::ForumTopics,
            Action::Update,
            topic.author_id,
        )?;
        if topic.status == TopicStatus::Archived {
            // Archived (including soft-deleted) topics are immutable;
            // restore the topic before editing it.
            return Err(ForumError::TopicArchived);
        }
        let max_edit_window_minutes = self
            .settings
            .module_settings(storage.for_adapter())
            .await?
            .max_edit_window_minutes;
        enforce_author_edit_window(
            &security,
            Resource::ForumTopics,
            topic.author_id,
            topic.created_at,
            max_edit_window_minutes,
            chrono::Utc::now(),
        )?;
        let expected_updated_at = topic.updated_at;
        let normalized_tags = input.tags.as_ref().map(|tags| normalize_tags(tags));
        if let Some(tags) = normalized_tags.as_ref() {
            validate_normalized_topic_tags(tags)?;
        }
        let mut prepared_relation_body = self
            .prepare_topic_relation_body_for_update(storage, topic_id, &locale, &input)
            .await?;
        if prepared_relation_body.is_none() && (quote_inputs.is_some() || quote_removals.is_some())
        {
            let existing = storage
                .rows::<forum_topic_translation::Entity>()
                .filter(forum_topic_translation::Column::TopicId.eq(topic_id))
                .filter(forum_topic_translation::Column::Locale.eq(&locale))
                .one(&self.db)
                .await?
                .ok_or_else(ForumError::relation_revision_unavailable)?;
            prepared_relation_body = Some(
                crate::richtext::project_stored_discussion(&existing.body)?
                    .view
                    .document,
            );
        }
        let relation_service = super::mention_relation::MentionRelationService::new(
            self.db.clone(),
            Some(self.event_bus.clone()),
        )
        .with_mention_reader(self.mention_reader.clone());
        let (prepared_relations, quote_expectation) =
            if let Some(body) = prepared_relation_body.as_ref() {
                let source = crate::mentions::ForumContentTarget::topic(topic_id);
                let resolved = match quote_removals {
                    Some(removals) => {
                        super::relation_quote_input::resolve_inline_quote_removals(
                            &self.db,
                            storage.for_adapter(),
                            source,
                            &locale,
                            editor_expectation,
                            removals,
                        )
                        .await?
                    }
                    None => {
                        super::relation_quote_input::resolve_inline_update_quotes(
                            &self.db,
                            storage.for_adapter(),
                            source,
                            &locale,
                            quote_inputs,
                        )
                        .await?
                    }
                };
                let (quotes, expectation) = resolved.into_parts();
                (
                    Some(
                        relation_service
                            .prepare(
                                storage.for_adapter(),
                                crate::mentions::ForumContentTarget::topic(topic_id),
                                &locale,
                                body,
                                &security,
                                quotes,
                            )
                            .await?
                            .with_quote_audience(
                                self.taxonomy_port.clone(),
                                self.quote_facts.clone(),
                                self.quote_context.clone(),
                            ),
                    ),
                    Some(expectation),
                )
            } else {
                (None, None)
            };

        let txn = begin_storage_write(&self.db).await?;
        lock_category_tree_in_tx(&txn, storage.for_adapter()).await?;
        let locked_topic = Self::find_topic_for_update_in_tx(&txn, storage, topic_id).await?;
        enforce_topic_engagement(
            &locked_topic,
            TopicEngagementKind::UpdateTopic,
            &security,
            Resource::ForumTopics,
        )?;
        // All audience writers share the category-tree lock above. Check
        // the current topic policy while that lock and the source row are held.
        if let Some(viewer) = &author_viewer
            && !visibility
                .is_topic_owner_visible_in_tx(&txn, storage, topic_id, viewer)
                .await?
        {
            return Err(ForumError::TopicNotFound(topic_id));
        }
        let claimed_updated_at =
            Self::claim_topic_update_in_tx(&txn, storage, topic_id, expected_updated_at).await?;
        // The claim may wait behind another writer. Use the locked source and
        // the policy/time observed after that wait, never the preflight model.
        let topic = Self::find_topic_in_tx(&txn, storage, topic_id).await?;
        enforce_owned_scope(
            &security,
            Resource::ForumTopics,
            Action::Update,
            topic.author_id,
        )?;
        if topic.status == TopicStatus::Archived {
            return Err(ForumError::TopicArchived);
        }
        enforce_author_edit_window(
            &security,
            Resource::ForumTopics,
            topic.author_id,
            topic.created_at,
            self.settings
                .module_settings_in_tx(&txn, storage.for_adapter())
                .await?
                .max_edit_window_minutes,
            Utc::now(),
        )?;
        // A content edit in a pre-moderated tenant re-enters moderation only when
        // normalized title or body actually changes: otherwise no-op saves (or metadata/tag-only edits)
        // would falsely de-publish an already approved topic.
        let existing_translation = storage
            .rows::<forum_topic_translation::Entity>()
            .filter(forum_topic_translation::Column::TopicId.eq(topic_id))
            .filter(forum_topic_translation::Column::Locale.eq(&locale))
            .one(&txn)
            .await?;
        let title_changed = match (&input.title, &existing_translation) {
            (Some(new_title), Some(existing)) => new_title.trim() != existing.title.trim(),
            (Some(_), None) => true,
            (None, _) => false,
        };
        let body_changed = match (&prepared_relation_body, &existing_translation) {
            (Some(new_body), Some(existing)) => {
                let existing_doc = crate::richtext::project_stored_discussion(&existing.body)
                    .map(|p| p.view.document)
                    .ok();
                existing_doc.as_ref() != Some(new_body)
            }
            (Some(_), None) => true,
            (None, _) => false,
        };
        let content_changed = title_changed || body_changed;

        let repend_for_moderation = locked_topic.status == TopicStatus::Open
            && content_changed
            && self
                .settings
                .module_settings_in_tx(&txn, storage.for_adapter())
                .await?
                .pre_moderation_enabled;
        // A preserve operation must use the same snapshot as the editor's
        // assertion, even if a caller guessed a future revision ID.
        if let (
            Some(editor),
            Some(preserved @ super::relation_quote_input::InlineQuoteExpectation::Exact(_)),
        ) = (editor_expectation, quote_expectation)
            && editor != preserved
        {
            return Err(ForumError::RelationRevisionConflict);
        }
        if let Some(expectation) = editor_expectation.or(quote_expectation) {
            super::relation_quote_input::lock_source_and_assert_latest_in_tx(
                &txn,
                storage.for_adapter(),
                crate::mentions::ForumContentTarget::topic(topic_id),
                &locale,
                expectation,
            )
            .await?;
        }
        if normalized_tags.is_some() {
            lock_active_topic_tag_write_in_tx(&txn, storage, topic_id).await?;
            lock_topic_tag_scopes_in_tx(&txn, storage, &[topic_id]).await?;
        }
        let flex_fence = if input.metadata.is_some() {
            Some(FieldSchemaGeneration::observe_in_tx(&txn).await?)
        } else {
            None
        };
        let prepared_custom_fields = if let Some(metadata) = input.metadata.clone() {
            Some(
                self.prepare_topic_custom_fields_for_update(
                    &txn,
                    storage,
                    topic_id,
                    &locale,
                    &topic.metadata,
                    metadata,
                )
                .await?,
            )
        } else {
            None
        };
        let mut active: forum_topic::ActiveModel = locked_topic.into();
        active.updated_at = Set(claimed_updated_at.into());
        if repend_for_moderation {
            active.status = Set(TopicStatus::Pending);
        }
        if let Some(prepared_custom_fields) = prepared_custom_fields.as_ref() {
            active.metadata = Set(prepared_custom_fields
                .metadata
                .clone()
                .unwrap_or_else(|| serde_json::json!({})));
        }
        forum_topic::Entity::update(active)
            .validate()?
            .filter(storage.predicate::<forum_topic::Entity>())
            .exec_without_returning(&txn)
            .await?;

        if let Some(prepared_custom_fields) = prepared_custom_fields.as_ref()
            && let (Some(persist_locale), Some(values)) = (
                prepared_custom_fields.locale.as_deref(),
                prepared_custom_fields.localized_values.as_ref(),
            )
        {
            self.persist_topic_localized_in_tx(&txn, storage, topic_id, persist_locale, values)
                .await?;
        }

        self.upsert_translation_in_tx(
            &txn,
            storage,
            topic_id,
            &locale,
            TopicTranslationUpsertInput {
                title: input.title,
                body: input.body,
            },
        )
        .await?;

        if let Some(prepared_relations) = prepared_relations {
            relation_service
                .persist_in_tx(&txn, prepared_relations)
                .await?;
        }

        if input.channel_slugs.is_some() {
            self.sync_channel_access_in_tx(&txn, storage, topic_id, input.channel_slugs.as_deref())
                .await?;
        }
        if let Some(tags) = normalized_tags.as_ref() {
            self.sync_topic_tags_in_tx(&txn, storage, topic_id, &locale, tags)
                .await?;
        }

        if repend_for_moderation {
            // The edit, canonical journal and host event describe the same
            // transition. The editor is the actor, not a moderator decision.
            self.event_bus
                .publish_in_tx(
                    &txn,
                    storage.for_adapter(),
                    security.user_id,
                    DomainEvent::ForumTopicStatusChanged {
                        topic_id,
                        old_status: TopicStatus::Open.to_string(),
                        new_status: TopicStatus::Pending.to_string(),
                        moderator_id: None,
                    },
                )
                .await?;
        }
        super::projection_invalidation::publish_forum_topic_projection_in_tx(
            &self.event_bus,
            &txn,
            storage,
            security.user_id,
            topic_id,
        )
        .await?;
        let persisted = Self::find_topic_in_tx(&txn, storage, topic_id).await?;
        self.resolve_topic_metadata_in(&txn, storage, topic_id, &persisted.metadata, &locale, None)
            .await?;
        if let Some(fence) = flex_fence {
            fence.verify_before_commit(&txn).await?;
        }
        txn.commit().await?;
        self.get(storage, security, topic_id, &locale).await
    }
}

fn validate_normalized_topic_tags(tags: &[String]) -> ForumResult<()> {
    if tags.len() > MAX_FORUM_TOPIC_TAGS {
        return Err(ForumError::Validation(format!(
            "Forum topic tags must not exceed {MAX_FORUM_TOPIC_TAGS} entries"
        )));
    }
    Ok(())
}

use super::pending_visibility::topic_owner_read_condition;

impl TopicService {
    #[instrument(skip(self, security, filter, hidden_category_ids))]
    pub(crate) async fn list_with_locale_fallback_and_hidden_categories(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        mut filter: ListTopicsFilter,
        fallback_locale: Option<&str>,
        hidden_category_ids: &[Uuid],
    ) -> ForumResult<TopicPage<TopicListItem>> {
        enforce_scope(&security, Resource::ForumTopics, Action::List)?;
        filter.normalize_selection()?;
        let locale = filter
            .locale
            .clone()
            .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.to_string());
        let locale = normalize_locale(&locale)?;
        let fallback_locale = fallback_locale.map(normalize_locale).transpose()?;

        let mut select = storage.rows::<forum_topic::Entity>();
        if let Some(category_id) = filter.category_id {
            select = select.filter(forum_topic::Column::CategoryId.eq(category_id));
        }
        if let Some(tag_id) = filter.tag_id {
            select = select
                .filter(forum_topic::Column::Id.in_subquery(topic_tag_subquery(storage, tag_id)));
        }
        if let Some(status) = filter.status {
            select = select.filter(forum_topic::Column::Status.eq(status));
        }
        if !hidden_category_ids.is_empty() {
            select = select
                .filter(forum_topic::Column::CategoryId.is_not_in(hidden_category_ids.to_vec()));
        }
        select = select.filter(topic_owner_read_condition(&security));

        let scope = filter.cursor_scope(
            storage,
            security.user_id,
            &locale,
            fallback_locale.as_deref(),
            None,
            false,
        )?;
        self.fetch_localized_topic_page(
            select,
            &filter,
            storage,
            security.user_id,
            (&locale, fallback_locale.as_deref()),
            scope,
            None,
        )
        .await
    }

    #[instrument(skip(self, security, filter, hidden_category_ids))]
    pub(crate) async fn list_storefront_visible_with_locale_fallback_and_hidden_categories(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        mut filter: ListTopicsFilter,
        fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
        hidden_category_ids: &[Uuid],
    ) -> ForumResult<TopicPage<TopicListItem>> {
        enforce_scope(&security, Resource::ForumTopics, Action::List)?;
        filter.normalize_selection()?;
        let locale = filter
            .locale
            .clone()
            .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.to_string());
        let locale = normalize_locale(&locale)?;
        let publication = self.list_publication.as_ref();
        if publication.is_some_and(|policy| {
            !channel_slug.is_some_and(|slug| {
                policy.matches_publication(storage.for_adapter(), slug, &locale)
            })
        }) {
            return Err(ForumError::Validation(
                "Forum list publication language scope mismatch".into(),
            ));
        }
        let fallback_locale = publication
            .map(rustok_api::SiteLocaleAdmission::default_locale)
            .or(fallback_locale)
            .map(normalize_locale)
            .transpose()?;

        let mut select = storage
            .rows::<forum_topic::Entity>()
            .filter(forum_topic::Column::Status.eq(TopicStatus::Open));
        if let Some(policy) = publication {
            select = select.filter(
                forum_topic::Column::Id
                    .in_subquery(topic_publication_translations(storage, policy, &locale)),
            );
        }
        if let Some(category_id) = filter.category_id {
            select = select.filter(forum_topic::Column::CategoryId.eq(category_id));
        }
        if let Some(tag_id) = filter.tag_id {
            select = select
                .filter(forum_topic::Column::Id.in_subquery(topic_tag_subquery(storage, tag_id)));
        }
        if !hidden_category_ids.is_empty() {
            select = select
                .filter(forum_topic::Column::CategoryId.is_not_in(hidden_category_ids.to_vec()));
        }
        let cursor_channel = normalize_public_channel_slug(channel_slug);
        select = super::topic_visibility::apply_storefront_channel_filter(
            select,
            storage,
            cursor_channel.as_deref(),
        );
        let show_locked_topics_in_lists = self
            .settings
            .module_settings(storage.for_adapter())
            .await?
            .show_locked_topics_in_lists;
        if !show_locked_topics_in_lists {
            select = select.filter(forum_topic::Column::IsLocked.eq(false));
        }

        let mut scope = filter.cursor_scope(
            storage,
            security.user_id,
            &locale,
            fallback_locale.as_deref(),
            cursor_channel.as_deref(),
            true,
        )?;
        if let Some(policy) = publication {
            use sha2::{Digest, Sha256};
            let channel = policy.channel_scope().ok_or_else(|| {
                ForumError::Validation("Forum list Channel proof unavailable".into())
            })?;
            let selection = serde_json::to_vec(&(
                scope,
                channel.channel_id,
                channel.revision,
                policy.exact_candidates(&locale),
                policy.enabled_locales().collect::<Vec<_>>(),
            ))
            .map_err(|error| ForumError::Validation(error.to_string()))?;
            scope = Sha256::digest(selection).into();
        }
        self.fetch_localized_topic_page(
            select,
            &filter,
            storage,
            security.user_id,
            (&locale, fallback_locale.as_deref()),
            scope,
            publication,
        )
        .await
    }

    /// Select over hydrated owner-localized items, not a browser page or an arbitrary translation.
    async fn fetch_localized_topic_page(
        &self,
        select: Select<forum_topic::Entity>,
        filter: &ListTopicsFilter,
        storage: StorageScope,
        viewer_id: Option<Uuid>,
        locale: (&str, Option<&str>),
        scope: [u8; 32],
        publication: Option<&rustok_api::SiteLocaleAdmission>,
    ) -> ForumResult<TopicPage<TopicListItem>> {
        if publication.is_none() && filter.search.is_none() && !filter.solved_only {
            let page = self.fetch_topic_keyset_page(select, filter, scope).await?;
            let mut items = self
                .hydrate_topic_list_items(
                    storage,
                    viewer_id,
                    page.items,
                    locale.0,
                    locale.1,
                    publication,
                )
                .await?;
            for topic in &mut items {
                if let Some(key) = topic.sort_key.as_mut() {
                    key.order = filter.order;
                    key.selection_scope = Some(scope);
                }
            }
            return Ok(TopicPage {
                items,
                next_cursor: page.next_cursor,
            });
        }
        let mut candidate = filter.clone();
        candidate.per_page = crate::dto::MAX_FORUM_READ_LIMIT;
        let mut items: Vec<TopicListItem> = Vec::new();
        loop {
            let page = self
                .fetch_topic_keyset_page(select.clone(), &candidate, scope)
                .await?;
            let hydrated = self
                .hydrate_topic_list_items(
                    storage,
                    viewer_id,
                    page.items,
                    locale.0,
                    locale.1,
                    publication,
                )
                .await?;
            for mut topic in hydrated {
                if !filter.matches_selection(&topic) {
                    continue;
                }
                if items.len() as u64 == filter.per_page.max(1) {
                    let next_cursor = items
                        .last()
                        .and_then(|last| last.sort_key)
                        .map(|key| key.encode());
                    return Ok(TopicPage { items, next_cursor });
                }
                if let Some(key) = topic.sort_key.as_mut() {
                    key.order = filter.order;
                    key.selection_scope = Some(scope);
                }
                items.push(topic);
            }
            match page.next_cursor {
                Some(after) => candidate.after = Some(after),
                None => {
                    return Ok(TopicPage {
                        items,
                        next_cursor: None,
                    });
                }
            }
        }
    }

    /// Keyset page of topics ordered `is_pinned DESC, last_reply_at DESC NULLS LAST,
    /// updated_at DESC, id DESC`. Fetches one extra row to learn whether another page
    /// exists, so the list never counts rows.
    async fn fetch_topic_keyset_page(
        &self,
        mut select: Select<forum_topic::Entity>,
        filter: &ListTopicsFilter,
        scope: [u8; 32],
    ) -> ForumResult<TopicPage<forum_topic::Model>> {
        let per_page = filter.per_page.max(1);
        if let Some(raw) = filter.after.as_deref() {
            let after = TopicListCursor::decode(raw)?;
            if after.order != filter.order || after.selection_scope != Some(scope) {
                return Err(ForumError::Validation(
                    "Forum topic cursor does not match this selection".into(),
                ));
            }
            let condition = if filter.order == crate::ForumTopicListOrder::Top {
                Condition::any()
                    .add(forum_topic::Column::ReplyCount.lt(after.reply_count))
                    .add(
                        Condition::all()
                            .add(forum_topic::Column::ReplyCount.eq(after.reply_count))
                            .add(topic_list_after_condition(&after)),
                    )
            } else {
                topic_list_after_condition(&after)
            };
            select = select.filter(condition);
        }

        if filter.order == crate::ForumTopicListOrder::Top {
            select = select.order_by_desc(forum_topic::Column::ReplyCount);
        }
        let mut topics = order_topic_list(select)
            .limit(per_page + 1)
            .all(&self.db)
            .await?;

        let has_next_page = topics.len() as u64 > per_page;
        topics.truncate(per_page as usize);
        let next_cursor = if has_next_page {
            let last = topics.last().ok_or_else(|| {
                ForumError::Validation("Topic page reported a next page without rows".to_string())
            })?;
            let mut key = topic_list_cursor(last);
            key.order = filter.order;
            key.selection_scope = Some(scope);
            Some(key.encode())
        } else {
            None
        };
        Ok(TopicPage {
            items: topics,
            next_cursor,
        })
    }
}

/// The one ordering of every topic list: `is_pinned DESC, last_reply_at DESC NULLS LAST,
/// updated_at DESC, id DESC`. It is expressed as a column order with explicit NULL
/// placement, not as an `IS NULL` expression, so `idx_forum_topics_list_keyset` can
/// serve it. Read-model and unread projections order through this function too.
pub(crate) fn order_topic_list(select: Select<forum_topic::Entity>) -> Select<forum_topic::Entity> {
    select
        .order_by_desc(forum_topic::Column::IsPinned)
        .order_by_with_nulls(
            forum_topic::Column::LastReplyAt,
            Order::Desc,
            NullOrdering::Last,
        )
        .order_by_desc(forum_topic::Column::UpdatedAt)
        .order_by_desc(forum_topic::Column::Id)
}

/// Cursor that resumes the list directly after `topic` in `order_topic_list`.
pub(crate) fn topic_list_cursor(topic: &forum_topic::Model) -> TopicListCursor {
    TopicListCursor {
        is_pinned: topic.is_pinned,
        last_reply_at: topic.last_reply_at,
        updated_at: topic.updated_at,
        id: topic.id,
        reply_count: topic.reply_count,
        order: Default::default(),
        selection_scope: None,
    }
}

/// Rows strictly after `after` in `order_topic_list`, expanded lexicographically over
/// the four sort keys.
pub(crate) fn topic_list_after_condition(after: &TopicListCursor) -> Condition {
    let pinned_eq = forum_topic::Column::IsPinned.eq(after.is_pinned);
    let last_reply_eq = match after.last_reply_at {
        Some(value) => forum_topic::Column::LastReplyAt.eq(value),
        None => forum_topic::Column::LastReplyAt.is_null(),
    };

    let mut condition = Condition::any().add(forum_topic::Column::IsPinned.lt(after.is_pinned));
    if let Some(last_reply_at) = after.last_reply_at {
        // NULLs sort last, so after a non-NULL value come smaller values and every NULL.
        condition = condition.add(
            Condition::all().add(pinned_eq.clone()).add(
                Condition::any()
                    .add(forum_topic::Column::LastReplyAt.lt(last_reply_at))
                    .add(forum_topic::Column::LastReplyAt.is_null()),
            ),
        );
    }
    // After a NULL `last_reply_at` nothing follows within the same pinned group except
    // rows that are also NULL, which the two branches below already cover.
    condition = condition.add(
        Condition::all()
            .add(pinned_eq.clone())
            .add(last_reply_eq.clone())
            .add(forum_topic::Column::UpdatedAt.lt(after.updated_at)),
    );
    condition.add(
        Condition::all()
            .add(pinned_eq)
            .add(last_reply_eq)
            .add(forum_topic::Column::UpdatedAt.eq(after.updated_at))
            .add(forum_topic::Column::Id.lt(after.id)),
    )
}

fn topic_publication_translations(
    storage: StorageScope,
    policy: &rustok_api::SiteLocaleAdmission,
    locale: &str,
) -> SelectStatement {
    Query::select()
        .column(forum_topic_translation::Column::TopicId)
        .from(forum_topic_translation::Entity)
        .and_where(storage.predicate::<forum_topic_translation::Entity>())
        .and_where(forum_topic_translation::Column::Locale.is_in(policy.exact_candidates(locale)))
        .to_owned()
}

fn topic_tag_subquery(storage: StorageScope, tag_id: Uuid) -> SelectStatement {
    Query::select()
        .column(forum_topic_tag::Column::TopicId)
        .from(forum_topic_tag::Entity)
        .and_where(storage.predicate::<forum_topic_tag::Entity>())
        .and_where(forum_topic_tag::Column::TermId.eq(tag_id))
        .to_owned()
}

fn normalize_public_channel_slug(channel_slug: Option<&str>) -> Option<String> {
    channel_slug
        .map(str::trim)
        .filter(|slug| !slug.is_empty())
        .map(|slug| slug.to_ascii_lowercase())
}

/// Upper bound on candidate topics that one widget list preview may visit.
///
/// The exact `total` and the requested page both depend on the owner audience of every
/// candidate in the ordered widget query, so the scan is linear in the candidate count. A
/// request over this bound fails with a validation error instead of returning a partial total.
/// Callers narrow the preview with `category_id`.
pub(crate) const FORUM_WIDGET_TOPIC_LIST_MAX_CANDIDATES: u64 = 1_000;
const FORUM_WIDGET_TOPIC_LIST_SCAN_BATCH: u64 = 100;

/// Typed widget list query after props validation.
pub(crate) struct WidgetTopicListQuery<'a> {
    pub category_id: Option<Uuid>,
    pub page: u64,
    pub per_page: u64,
    pub include_pinned: bool,
    pub sort: &'a str,
}

impl TopicService {
    /// Ordered widget candidate query. Ordering is applied before pagination; the id tiebreaker
    /// keeps offsets stable across scan batches.
    fn widget_topic_candidates(
        storage: StorageScope,
        category_id: Option<Uuid>,
        include_pinned: bool,
        sort: &str,
    ) -> ForumResult<Select<forum_topic::Entity>> {
        let mut select = storage
            .rows::<forum_topic::Entity>()
            .filter(forum_topic::Column::Status.eq(TopicStatus::Open));
        if let Some(category_id) = category_id {
            select = select.filter(forum_topic::Column::CategoryId.eq(category_id));
        }
        if !include_pinned {
            select = select.filter(forum_topic::Column::IsPinned.eq(false));
        } else {
            select = select.order_by_desc(forum_topic::Column::IsPinned);
        }

        let select = match sort {
            "activity" => select
                .order_by_desc(forum_topic::Column::LastReplyAt)
                .order_by_desc(forum_topic::Column::UpdatedAt),
            "newest" => select.order_by_desc(forum_topic::Column::CreatedAt),
            "top" => select
                .order_by_desc({
                    use crate::entities::forum_topic_vote as vote;
                    use sea_orm::sea_query::{ExprTrait, Func};
                    let score = Query::select()
                        .expr(vote::Column::Value.sum())
                        .from(vote::Entity)
                        .and_where(rustok_api::bound_table::same_partition::<
                            vote::Entity,
                            forum_topic::Entity,
                        >())
                        .and_where(
                            Expr::col((vote::Entity, vote::Column::TopicId))
                                .eq(Expr::col((forum_topic::Entity, forum_topic::Column::Id))),
                        )
                        .to_owned();
                    Func::coalesce([Expr::from(score), Expr::val(0)])
                })
                .order_by_desc(forum_topic::Column::LastReplyAt)
                .order_by_desc(forum_topic::Column::UpdatedAt),
            other => {
                return Err(ForumError::Validation(format!(
                    "Unsupported Forum widget topic sort: {other}"
                )));
            }
        };
        Ok(select.order_by_desc(forum_topic::Column::Id))
    }

    /// Storefront-audience widget topic list.
    ///
    /// Every candidate is checked with
    /// `ForumTopicAudienceVisibilityService::is_topic_visible`, the same storefront gate the
    /// public topic feed uses (open topic, route channel, anonymous-read, inherited category
    /// floor and every richer layer). Pagination and `total` count only topics the viewer can
    /// read, so a page never has gaps and the total never counts hidden topics.
    #[instrument(skip(self, security, context, visibility, query, fallback_locale))]
    pub(crate) async fn list_widget_preview_owner_visible(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        context: rustok_api::PortContext,
        visibility: &crate::services::ForumTopicAudienceVisibilityService,
        query: WidgetTopicListQuery<'_>,
        fallback_locale: Option<&str>,
    ) -> ForumResult<(Vec<TopicListItem>, u64)> {
        enforce_scope(&security, Resource::ForumTopics, Action::List)?;
        let locale = normalize_locale(&context.locale)?;
        let publication = self.list_publication.as_ref();
        let fallback_locale = publication
            .map(rustok_api::SiteLocaleAdmission::default_locale)
            .or(fallback_locale)
            .map(normalize_locale)
            .transpose()?;
        let per_page = query.per_page.clamp(1, 100);
        let channel_slug = context.channel.clone();
        if publication.is_some_and(|policy| {
            !channel_slug.as_deref().is_some_and(|slug| {
                policy.matches_publication(storage.for_adapter(), slug, &locale)
            })
        }) {
            return Err(ForumError::Validation(
                "Forum widget publication language scope mismatch".into(),
            ));
        }
        let viewer =
            crate::services::ForumTopicAudienceViewer::authenticated(security.clone(), context)?;
        let show_locked_topics_in_lists = self
            .settings
            .module_settings(storage.for_adapter())
            .await?
            .show_locked_topics_in_lists;

        let mut candidates = Self::widget_topic_candidates(
            storage,
            query.category_id,
            query.include_pinned,
            query.sort,
        )?;
        if let Some(policy) = publication {
            candidates = candidates.filter(
                forum_topic::Column::Id
                    .in_subquery(topic_publication_translations(storage, policy, &locale)),
            );
        }
        let paginator = candidates.paginate(&self.db, FORUM_WIDGET_TOPIC_LIST_SCAN_BATCH);
        let candidate_count = paginator.num_items().await?;
        if candidate_count > FORUM_WIDGET_TOPIC_LIST_MAX_CANDIDATES {
            return Err(ForumError::Validation(format!(
                "Forum widget topic list has {candidate_count} candidate topics; narrow \
                 category_id so the preview scans at most {FORUM_WIDGET_TOPIC_LIST_MAX_CANDIDATES}"
            )));
        }

        let skip = query.page.saturating_sub(1).saturating_mul(per_page);
        let mut visible_total: u64 = 0;
        let mut selected = Vec::new();
        let mut selected_exact = Vec::new();
        let selected_scope =
            super::topic_visibility::ForumTopicVisibilityScope::storefront_for_viewer(
                channel_slug.as_deref(),
                true,
            )?;
        for page_index in 0..paginator.num_pages().await? {
            let mut admitted = Vec::new();
            let mut proofs = std::collections::HashMap::new();
            for topic in paginator.fetch_page(page_index).await? {
                if !show_locked_topics_in_lists && topic.is_locked {
                    continue;
                }
                if publication.is_some() {
                    let Some(admission) = visibility
                        .admit_exact_read(storage, topic.id, Some(&selected_scope), &viewer)
                        .await?
                    else {
                        continue;
                    };
                    if !admission.matches_model(&topic) {
                        continue;
                    }
                    proofs.insert(topic.id, admission);
                    admitted.push(topic);
                    continue;
                }
                if !visibility
                    .is_topic_visible(storage, topic.id, channel_slug.as_deref(), &viewer)
                    .await?
                {
                    continue;
                }
                if visible_total >= skip && (selected.len() as u64) < per_page {
                    selected.push(topic);
                }
                visible_total = visible_total.saturating_add(1);
            }
            if publication.is_some() {
                // Exact translations and their metadata must be hydrated before
                // offset/count; a vanished translation cannot leave a page gap.
                let hydrated = self
                    .hydrate_topic_list_items(
                        storage,
                        security.user_id,
                        admitted,
                        &locale,
                        fallback_locale.as_deref(),
                        publication,
                    )
                    .await?;
                for item in hydrated {
                    let Some(admission) = proofs.remove(&item.id) else {
                        return Err(ForumError::Validation(
                            "Forum widget localized topic admission is unavailable".into(),
                        ));
                    };
                    if !admission.matches_list_item(&item)
                        || !visibility
                            .exact_read_still_current(
                                storage,
                                &admission,
                                Some(&selected_scope),
                                &viewer,
                            )
                            .await?
                    {
                        continue;
                    }
                    if visible_total >= skip && (selected_exact.len() as u64) < per_page {
                        selected_exact.push(item);
                    }
                    visible_total = visible_total.saturating_add(1);
                }
            }
        }
        if publication.is_some() {
            return Ok((selected_exact, visible_total));
        }

        let items = self
            .hydrate_topic_list_items(
                storage,
                security.user_id,
                selected,
                &locale,
                fallback_locale.as_deref(),
                None,
            )
            .await?;
        Ok((items, visible_total))
    }
}
