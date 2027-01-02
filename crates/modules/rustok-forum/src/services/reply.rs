use std::collections::HashMap;

use chrono::Utc;
use sea_orm::{
    ActiveValue::Set, ColumnTrait, Condition, ConnectionTrait, DatabaseBackend, DatabaseConnection,
    DatabaseTransaction, EntityTrait, QueryFilter, QueryOrder, QuerySelect,
};
use tracing::instrument;
use uuid::Uuid;

use rustok_api::locale::{
    available_locales_from, normalize_locale_code, resolve_by_locale_with_fallback,
};
use rustok_api::{
    Action, PLATFORM_FALLBACK_LOCALE, Resource, StorageScope, bound_table::begin_storage_write,
};
use rustok_core::SecurityContext;
use rustok_core::events::TransactionalEventBus;
use rustok_events::DomainEvent;

use crate::dto::{
    ListRepliesFilter, MAX_FORUM_READ_LIMIT, ReplyCursor, ReplyListItem, ReplyPage, ReplyResponse,
};
use crate::entities::{forum_reply, forum_reply_body, forum_solution};
use crate::error::{ForumError, ForumResult};
use crate::richtext::project_stored_discussion;
use crate::services::engagement_mode::ForumSettingsProviders;
use crate::services::pending_visibility::{can_read_non_public, reply_owner_read_condition};
use crate::services::rbac::{enforce_owned_scope, enforce_scope};
use crate::services::topic_engagement_guard::{TopicEngagementKind, enforce_topic_engagement};
use crate::services::vote::{VoteService, VoteSummary};
use crate::state_machine::ReplyStatus;

pub struct ReplyService {
    db: DatabaseConnection,
    event_bus: TransactionalEventBus,
    settings: ForumSettingsProviders,
    taxonomy_port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
    quote_facts: Option<crate::SharedForumAudienceFactsPort>,
    mention_reader: Option<crate::SharedForumMentionReader>,
    quote_context: Option<rustok_api::PortContext>,
    publication: Option<rustok_api::SiteLocaleAdmission>,
}

impl ReplyService {
    pub fn new(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        Self {
            db,
            event_bus,
            settings: ForumSettingsProviders::default(),
            taxonomy_port: std::sync::Arc::new(crate::NoopForumTaxonomyPort),
            quote_facts: None,
            mention_reader: None,
            quote_context: None,
            publication: None,
        }
    }

    pub(crate) fn with_publication_locales(
        mut self,
        policy: Option<&rustok_api::SiteLocaleAdmission>,
    ) -> Self {
        self.publication = policy.cloned();
        self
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

    pub(crate) fn with_taxonomy_port(
        mut self,
        port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
    ) -> Self {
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

    #[instrument(skip(self, security))]
    pub async fn get(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        reply_id: Uuid,
        locale: &str,
    ) -> ForumResult<ReplyResponse> {
        self.get_with_locale_fallback(storage, security, reply_id, locale, None)
            .await
    }

    #[instrument(skip(self, security))]
    pub async fn get_with_locale_fallback(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        reply_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> ForumResult<ReplyResponse> {
        enforce_scope(&security, Resource::ForumReplies, Action::Read)?;
        let locale = normalize_locale(locale)?;
        let fallback_locale = fallback_locale.map(normalize_locale).transpose()?;
        let reply = self.find_reply(storage, reply_id).await?;
        ensure_reply_readable(&reply, &security)?;
        let txn = super::revision::begin_localized_quote_read(&self.db).await?;
        let bodies = self.load_bodies(&txn, storage, reply_id).await?;
        let quote_revision_ids = super::revision::localized_quote_revision_ids_in(
            &txn,
            storage,
            crate::mentions::ForumContentTargetKind::Reply,
            &[reply_id],
        )
        .await?;
        let saved_quote_references = super::revision::saved_quote_references_in(
            &txn,
            storage,
            crate::mentions::ForumContentTargetKind::Reply,
            &quote_revision_ids,
        )
        .await?;
        txn.commit().await?;
        let solution_reply_id = self
            .load_solution_reply_id_for_topic(storage, reply.topic_id)
            .await?;
        let vote_summary = VoteService::new(self.db.clone())
            .with_settings_providers(self.settings.clone())
            .reply_vote_summary(storage, reply_id, security.user_id)
            .await?;
        to_reply_response(
            reply,
            bodies,
            &quote_revision_ids,
            &saved_quote_references,
            vote_summary,
            solution_reply_id,
            &locale,
            fallback_locale.as_deref(),
            &security,
            self.publication.as_ref(),
        )
    }

    #[instrument(skip(self, security))]
    pub async fn list_for_topic_with_locale_fallback(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        topic_id: Uuid,
        filter: ListRepliesFilter,
        fallback_locale: Option<&str>,
    ) -> ForumResult<ReplyPage<ReplyListItem>> {
        enforce_scope(&security, Resource::ForumReplies, Action::List)?;
        let locale = filter
            .locale
            .clone()
            .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.to_string());
        let locale = normalize_locale(&locale)?;
        let fallback_locale = fallback_locale.map(normalize_locale).transpose()?;

        let ReplyPage {
            items: replies,
            next_cursor,
        } = self
            .fetch_reply_page(
                &self.db, storage, topic_id, &filter, None, &security, &locale,
            )
            .await?;
        let solution_reply_id = self
            .load_solution_reply_id_for_topic(storage, topic_id)
            .await?;
        let reply_ids: Vec<Uuid> = replies.iter().map(|reply| reply.id).collect();
        let bodies_map = self.load_bodies_map(storage, &reply_ids).await?;
        let vote_summaries = VoteService::new(self.db.clone())
            .with_settings_providers(self.settings.clone())
            .reply_vote_summaries(storage, &reply_ids, security.user_id)
            .await?;

        let items = replies
            .into_iter()
            .map(|reply| {
                ensure_reply_readable(&reply, &security)?;
                let bodies = bodies_map.get(&reply.id).cloned().unwrap_or_default();
                let resolved = resolve_reply_body(&bodies, &locale, fallback_locale.as_deref());
                let body = resolved.item.ok_or_else(|| {
                    ForumError::Validation("Forum reply body is unavailable".to_string())
                })?;
                let preview: String = project_stored_discussion(&body.body)?
                    .plain_text
                    .chars()
                    .take(200)
                    .collect();
                Ok(ReplyListItem {
                    id: reply.id,
                    locale: locale.clone(),
                    effective_locale: resolved.effective_locale,
                    available_locales: available_locales_from(&bodies, |body| body.locale.as_str()),
                    topic_id: reply.topic_id,
                    author_id: reply.author_id,
                    content_preview: preview,
                    status: reply.status.to_string(),
                    is_deleted: reply.status == ReplyStatus::Deleted,
                    vote_score: vote_summaries
                        .get(&reply.id)
                        .map(|summary| summary.score)
                        .unwrap_or_default(),
                    current_user_vote: vote_summaries
                        .get(&reply.id)
                        .and_then(|summary| summary.current_user_vote),
                    is_solution: Some(reply.id) == solution_reply_id,
                    parent_reply_id: reply.parent_reply_id,
                    created_at: reply.created_at.to_rfc3339(),
                })
            })
            .collect::<ForumResult<Vec<_>>>()?;

        Ok(ReplyPage { items, next_cursor })
    }

    #[instrument(skip(self, security))]
    pub async fn list_response_for_topic_by_statuses_with_locale_fallback(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        topic_id: Uuid,
        filter: ListRepliesFilter,
        fallback_locale: Option<&str>,
        statuses: Option<&[ReplyStatus]>,
    ) -> ForumResult<ReplyPage<ReplyResponse>> {
        enforce_scope(&security, Resource::ForumReplies, Action::List)?;
        let locale = filter
            .locale
            .clone()
            .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.to_string());
        let locale = normalize_locale(&locale)?;
        let fallback_locale = fallback_locale.map(normalize_locale).transpose()?;
        let txn = super::revision::begin_localized_quote_read(&self.db).await?;
        let ReplyPage {
            items: replies,
            next_cursor,
        } = self
            .fetch_reply_page(
                &txn, storage, topic_id, &filter, statuses, &security, &locale,
            )
            .await?;
        let reply_ids: Vec<Uuid> = replies.iter().map(|reply| reply.id).collect();
        let bodies_map = Self::load_bodies_map_in(&txn, storage, &reply_ids).await?;
        let quote_revision_ids = super::revision::localized_quote_revision_ids_in(
            &txn,
            storage,
            crate::mentions::ForumContentTargetKind::Reply,
            &reply_ids,
        )
        .await?;
        let saved_quote_references = super::revision::saved_quote_references_in(
            &txn,
            storage,
            crate::mentions::ForumContentTargetKind::Reply,
            &quote_revision_ids,
        )
        .await?;
        txn.commit().await?;
        let solution_reply_id = self
            .load_solution_reply_id_for_topic(storage, topic_id)
            .await?;
        let vote_summaries = VoteService::new(self.db.clone())
            .with_settings_providers(self.settings.clone())
            .reply_vote_summaries(storage, &reply_ids, security.user_id)
            .await?;

        let items = replies
            .into_iter()
            .map(|reply| {
                let reply_id = reply.id;
                to_reply_response(
                    reply,
                    bodies_map.get(&reply_id).cloned().unwrap_or_default(),
                    &quote_revision_ids,
                    &saved_quote_references,
                    vote_summaries.get(&reply_id).copied().unwrap_or_default(),
                    solution_reply_id,
                    &locale,
                    fallback_locale.as_deref(),
                    &security,
                    self.publication.as_ref(),
                )
            })
            .collect::<ForumResult<Vec<_>>>()?;

        Ok(ReplyPage { items, next_cursor })
    }

    pub(crate) async fn find_reply(
        &self,
        storage: StorageScope,
        reply_id: Uuid,
    ) -> ForumResult<forum_reply::Model> {
        Self::find_reply_in_conn(&self.db, storage, reply_id).await
    }

    pub(crate) async fn find_reply_in_tx(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        reply_id: Uuid,
    ) -> ForumResult<forum_reply::Model> {
        Self::find_reply_in_conn(txn, storage, reply_id).await
    }

    pub(crate) async fn find_reply_for_update_in_tx(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        reply_id: Uuid,
    ) -> ForumResult<forum_reply::Model> {
        let query = forum_reply::Entity::find_by_id(reply_id)
            .filter(storage.predicate::<forum_reply::Entity>());
        let reply = match txn.get_database_backend() {
            DatabaseBackend::Postgres => query.lock_exclusive().one(txn).await?,
            DatabaseBackend::Sqlite => query.one(txn).await?,
            backend => {
                return Err(ForumError::Validation(format!(
                    "Forum reply row locking does not support database backend {backend:?}"
                )));
            }
        };
        reply.ok_or(ForumError::ReplyNotFound(reply_id))
    }

    async fn find_reply_in_conn(
        conn: &impl sea_orm::ConnectionTrait,
        storage: StorageScope,
        reply_id: Uuid,
    ) -> ForumResult<forum_reply::Model> {
        forum_reply::Entity::find_by_id(reply_id)
            .filter(storage.predicate::<forum_reply::Entity>())
            .one(conn)
            .await?
            .ok_or(ForumError::ReplyNotFound(reply_id))
    }

    #[instrument(skip_all)]
    pub(crate) async fn set_status_in_tx(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        reply_id: Uuid,
        status: ReplyStatus,
    ) -> ForumResult<forum_reply::Model> {
        let reply = Self::find_reply_in_tx(txn, storage, reply_id).await?;
        let mut active: forum_reply::ActiveModel = reply.clone().into();
        active.status = Set(status);
        active.updated_at = Set(Utc::now().into());
        forum_reply::Entity::update(active)
            .validate()?
            .filter(storage.predicate::<forum_reply::Entity>())
            .exec_without_returning(txn)
            .await?;
        Ok(reply)
    }

    async fn load_bodies(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        reply_id: Uuid,
    ) -> ForumResult<Vec<forum_reply_body::Model>> {
        Ok(storage
            .rows::<forum_reply_body::Entity>()
            .filter(forum_reply_body::Column::ReplyId.eq(reply_id))
            .all(txn)
            .await?)
    }

    async fn load_solution_reply_id_for_topic(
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

    /// Keyset page of replies ordered `(created_at ASC, id ASC)`. Fetches one extra row
    /// to learn whether another page exists, so the list never counts rows.
    ///
    /// Pending replies of other authors are excluded for every caller that is not a moderator,
    /// including callers that request explicit statuses.
    async fn fetch_reply_page(
        &self,
        conn: &impl ConnectionTrait,
        storage: StorageScope,
        topic_id: Uuid,
        filter: &ListRepliesFilter,
        statuses: Option<&[ReplyStatus]>,
        security: &SecurityContext,
        locale: &str,
    ) -> ForumResult<ReplyPage<forum_reply::Model>> {
        // The 100-item cap must hold at the owner boundary, not only at DTO
        // deserialization: Rust callers can construct the filter directly.
        let per_page = filter.per_page.clamp(1, MAX_FORUM_READ_LIMIT);
        let mut query = storage
            .rows::<forum_reply::Entity>()
            .filter(forum_reply::Column::TopicId.eq(topic_id))
            .filter(reply_owner_read_condition(security));

        if let Some(statuses) = statuses
            && !statuses.is_empty()
        {
            let mut condition = Condition::any();
            for status in statuses {
                condition = condition.add(forum_reply::Column::Status.eq(*status));
            }
            query = query.filter(condition);
        }

        let scope = if let Some(policy) = self.publication.as_ref() {
            use sea_orm::sea_query::Query;
            use sha2::{Digest, Sha256};
            let channel = policy.channel_scope().ok_or_else(|| {
                ForumError::Validation("Forum reply Channel proof unavailable".into())
            })?;
            let candidates = policy.exact_candidates(locale);
            let translated = Query::select()
                .column(forum_reply_body::Column::ReplyId)
                .from(forum_reply_body::Entity)
                .and_where(storage.predicate::<forum_reply_body::Entity>())
                .and_where(forum_reply_body::Column::Locale.is_in(candidates.clone()))
                .to_owned();
            query = query.filter(forum_reply::Column::Id.in_subquery(translated));
            let status_keys =
                statuses.map(|values| values.iter().map(ToString::to_string).collect::<Vec<_>>());
            let scope = serde_json::to_vec(&(
                storage.for_adapter(),
                topic_id,
                security.user_id,
                status_keys,
                locale,
                channel.channel_id,
                channel.revision,
                candidates,
                policy.enabled_locales().collect::<Vec<_>>(),
            ))
            .map_err(|error| ForumError::Validation(error.to_string()))?;
            Some(hex::encode(Sha256::digest(scope)))
        } else {
            None
        };

        if let Some(raw) = filter.after.as_deref() {
            let raw = match scope.as_deref() {
                Some(scope) if raw.len() <= ReplyCursor::MAX_TOKEN_LEN => raw
                    .strip_prefix(scope)
                    .and_then(|raw| raw.strip_prefix('.'))
                    .ok_or_else(|| {
                        ForumError::Validation("Forum reply list cursor scope mismatch".into())
                    })?,
                Some(_) => {
                    return Err(ForumError::Validation(
                        "Forum reply list cursor is invalid".into(),
                    ));
                }
                None => raw,
            };
            let after = ReplyCursor::decode(raw)?;
            query = query.filter(
                Condition::any()
                    .add(forum_reply::Column::CreatedAt.gt(after.created_at))
                    .add(
                        Condition::all()
                            .add(forum_reply::Column::CreatedAt.eq(after.created_at))
                            .add(forum_reply::Column::Id.gt(after.id)),
                    ),
            );
        }

        let mut replies = query
            .order_by_asc(forum_reply::Column::CreatedAt)
            .order_by_asc(forum_reply::Column::Id)
            .limit(per_page + 1)
            .all(conn)
            .await?;

        let has_next_page = replies.len() as u64 > per_page;
        replies.truncate(per_page as usize);
        let next_cursor = if has_next_page {
            let last = replies.last().ok_or_else(|| {
                ForumError::Validation("Reply page reported a next page without rows".to_string())
            })?;
            let token = ReplyCursor {
                created_at: last.created_at,
                id: last.id,
            }
            .encode();
            Some(match scope {
                Some(scope) => format!("{scope}.{token}"),
                None => token,
            })
        } else {
            None
        };
        Ok(ReplyPage {
            items: replies,
            next_cursor,
        })
    }

    async fn load_bodies_map(
        &self,
        storage: StorageScope,
        reply_ids: &[Uuid],
    ) -> ForumResult<HashMap<Uuid, Vec<forum_reply_body::Model>>> {
        Self::load_bodies_map_in(&self.db, storage, reply_ids).await
    }

    async fn load_bodies_map_in(
        conn: &impl ConnectionTrait,
        storage: StorageScope,
        reply_ids: &[Uuid],
    ) -> ForumResult<HashMap<Uuid, Vec<forum_reply_body::Model>>> {
        if reply_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let rows = storage
            .rows::<forum_reply_body::Entity>()
            .filter(forum_reply_body::Column::ReplyId.is_in(reply_ids.to_vec()))
            .all(conn)
            .await?;
        let mut map: HashMap<Uuid, Vec<forum_reply_body::Model>> = HashMap::new();
        for row in rows {
            map.entry(row.reply_id).or_default().push(row);
        }
        Ok(map)
    }

    async fn upsert_body_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        reply_id: Uuid,
        locale: &str,
        body: String,
    ) -> ForumResult<()> {
        let existing = storage
            .rows::<forum_reply_body::Entity>()
            .filter(forum_reply_body::Column::ReplyId.eq(reply_id))
            .filter(forum_reply_body::Column::Locale.eq(locale))
            .one(txn)
            .await?;
        let now = Utc::now();

        match existing {
            Some(existing) => {
                let mut active: forum_reply_body::ActiveModel = existing.into();
                active.body = Set(body);
                active.updated_at = Set(now.into());
                forum_reply_body::Entity::update(active)
                    .validate()?
                    .filter(storage.predicate::<forum_reply_body::Entity>())
                    .exec_without_returning(txn)
                    .await?;
            }
            None => {
                storage
                    .insert_legacy_on::<forum_reply_body::Entity>(
                        txn,
                        forum_reply_body::ActiveModel {
                            id: Set(Uuid::new_v4()),
                            reply_id: Set(reply_id),
                            locale: Set(locale.to_string()),
                            body: Set(body),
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
}

fn to_reply_response(
    reply: forum_reply::Model,
    bodies: Vec<forum_reply_body::Model>,
    quote_revision_ids: &super::revision::LocalizedQuoteRevisionIds,
    saved_quote_references: &super::revision::SavedQuoteReferences,
    vote_summary: VoteSummary,
    solution_reply_id: Option<Uuid>,
    locale: &str,
    fallback_locale: Option<&str>,
    security: &SecurityContext,
    publication: Option<&rustok_api::SiteLocaleAdmission>,
) -> ForumResult<ReplyResponse> {
    ensure_reply_readable(&reply, security)?;
    let (body, effective_locale) = if let Some(policy) = publication {
        policy
            .select_exact(locale, &bodies, |body| body.locale.as_str())
            .ok_or(ForumError::ReplyNotFound(reply.id))?
    } else {
        let resolved = resolve_reply_body(&bodies, locale, fallback_locale);
        (
            resolved.item.ok_or_else(|| {
                ForumError::Validation("Forum reply body is unavailable".to_string())
            })?,
            resolved.effective_locale,
        )
    };
    let mut available_locales = available_locales_from(&bodies, |body| body.locale.as_str());
    if let Some(policy) = publication {
        available_locales.retain(|locale| policy.admits(locale));
    }
    let revision = quote_revision_ids.get(&(reply.id, body.locale.clone()));
    let saved_quotes = revision
        .and_then(|id| saved_quote_references.get(id))
        .cloned()
        .unwrap_or_default();
    let quote_revision_id = revision.map(ToString::to_string);
    let content = project_stored_discussion(&body.body)?;

    Ok(ReplyResponse {
        quote_revision_id,
        saved_quotes,
        id: reply.id,
        requested_locale: locale.to_string(),
        locale: locale.to_string(),
        effective_locale,
        available_locales,
        topic_id: reply.topic_id,
        author_id: reply.author_id,
        content: content.view,
        content_plain_text: content.plain_text,
        status: reply.status.to_string(),
        is_deleted: reply.status == ReplyStatus::Deleted,
        vote_score: vote_summary.score,
        current_user_vote: vote_summary.current_user_vote,
        is_solution: Some(reply.id) == solution_reply_id,
        parent_reply_id: reply.parent_reply_id,
        created_at: reply.created_at.to_rfc3339(),
        updated_at: reply.updated_at.to_rfc3339(),
    })
}

fn normalize_locale(locale: &str) -> ForumResult<String> {
    normalize_locale_code(locale)
        .ok_or_else(|| ForumError::Validation("Invalid locale".to_string()))
}

/// Authorize the exact owner row rather than manufacturing an empty body for
/// non-public content. Authorized authors and moderators need its real text;
/// other readers must not receive the row or any of its localized content.
fn ensure_reply_readable(
    reply: &forum_reply::Model,
    security: &SecurityContext,
) -> ForumResult<()> {
    if reply.status != ReplyStatus::Approved
        && !can_read_non_public(security, Resource::ForumReplies, reply.author_id)
    {
        return Err(ForumError::ReplyNotFound(reply.id));
    }
    Ok(())
}

fn resolve_reply_body<'a>(
    bodies: &'a [forum_reply_body::Model],
    locale: &str,
    fallback_locale: Option<&str>,
) -> rustok_api::locale::ResolvedLocale<'a, forum_reply_body::Model> {
    resolve_by_locale_with_fallback(bodies, locale, fallback_locale, |body| body.locale.as_str())
}

use std::collections::BTreeSet;

use super::edit_window::enforce_author_edit_window;
use crate::dto::UpdateReplyCommandInput;
use crate::services::content_limits::ForumContentLimits;

impl ReplyService {
    pub(crate) const MAX_FORUM_REPLY_LOCALE_ENUMERATION_IDS: usize = 512;

    pub(crate) async fn available_locales_for_replies(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        reply_ids: &[Uuid],
    ) -> ForumResult<Vec<(Uuid, Vec<String>)>> {
        enforce_scope(&security, Resource::ForumReplies, Action::Manage)?;

        if reply_ids.len() > Self::MAX_FORUM_REPLY_LOCALE_ENUMERATION_IDS {
            return Err(ForumError::Validation(format!(
                "Forum reply locale enumeration exceeds {} reply ids: {}",
                Self::MAX_FORUM_REPLY_LOCALE_ENUMERATION_IDS,
                reply_ids.len()
            )));
        }
        if reply_ids.is_empty() {
            return Ok(Vec::new());
        }

        let mut seen = BTreeSet::new();
        for reply_id in reply_ids {
            if reply_id.is_nil() {
                return Err(ForumError::Validation(
                    "Forum reply locale enumeration requires non-nil reply ids".to_string(),
                ));
            }
            if !seen.insert(*reply_id) {
                return Err(ForumError::Validation(format!(
                    "Forum reply locale enumeration contains duplicate reply id {reply_id}"
                )));
            }
        }

        let existing = storage
            .rows::<forum_reply::Entity>()
            .filter(forum_reply::Column::Id.is_in(reply_ids.to_vec()))
            .all(&self.db)
            .await?;
        let existing_ids = existing
            .into_iter()
            .map(|reply| reply.id)
            .collect::<BTreeSet<_>>();
        for reply_id in reply_ids {
            if !existing_ids.contains(reply_id) {
                return Err(ForumError::ReplyNotFound(*reply_id));
            }
        }

        let mut bodies_by_reply = self.load_bodies_map(storage, reply_ids).await?;
        let mut result = Vec::with_capacity(reply_ids.len());
        for reply_id in reply_ids {
            let bodies = bodies_by_reply.remove(reply_id).unwrap_or_default();
            let locales = available_locales_from(&bodies, |body| body.locale.as_str());
            if locales.is_empty() {
                return Err(ForumError::Validation(format!(
                    "Forum reply {reply_id} has no stored locale body"
                )));
            }
            result.push((*reply_id, locales));
        }

        Ok(result)
    }

    #[instrument(skip_all)]
    pub(crate) async fn update_with_inline_relations(
        &self,
        storage: StorageScope,
        reply_id: Uuid,
        security: SecurityContext,
        input: UpdateReplyCommandInput,
    ) -> ForumResult<ReplyResponse> {
        let visibility =
            super::topic_audience_visibility::ForumTopicAudienceVisibilityService::new(
                self.db.clone(),
                self.quote_facts.clone(),
            )
            .with_taxonomy_port(self.taxonomy_port.clone());
        let author_viewer = visibility.author_edit_viewer(
            storage,
            &security,
            Resource::ForumReplies,
            self.quote_context.clone(),
        )?;
        let (input, quote_inputs) = input.into_parts();
        let locale = normalize_locale(&input.locale)?;
        let existing = self.find_reply(storage, reply_id).await?;
        // Optimistic-concurrency fence: the in-transaction re-read below
        // must still carry this `updated_at`, otherwise a concurrent edit
        // (or status transition) committed in between would be silently
        // overwritten by this update.
        let expected_updated_at = existing.updated_at;
        enforce_owned_scope(
            &security,
            Resource::ForumReplies,
            Action::Update,
            existing.author_id,
        )?;
        if existing.status == crate::state_machine::ReplyStatus::Deleted {
            // A deleted reply is immutable for its author: edits would
            // silently mutate content covered by the delete snapshot and
            // revive on restore with changes made after the tombstone.
            return Err(ForumError::ReplyNotFound(reply_id));
        }

        let max_edit_window_minutes = self
            .settings
            .module_settings(storage.for_adapter())
            .await?
            .max_edit_window_minutes;
        enforce_author_edit_window(
            &security,
            Resource::ForumReplies,
            existing.author_id,
            existing.created_at,
            max_edit_window_minutes,
            chrono::Utc::now(),
        )?;
        let has_content_change = input.content.is_some();
        if !has_content_change && quote_inputs.is_none() {
            // An empty update still returns the reply body. It is not a
            // bypass of the selected read boundary for an author.
            let admission = if let Some(viewer) = &author_viewer {
                Some(
                    visibility
                        .admit_exact_read(storage, existing.topic_id, None, viewer)
                        .await?
                        .ok_or(ForumError::ReplyNotFound(reply_id))?,
                )
            } else {
                None
            };
            let response = self.get(storage, security, reply_id, &locale).await?;
            if let (Some(viewer), Some(admission)) = (&author_viewer, &admission)
                && (response.id != existing.id
                    || response.topic_id != existing.topic_id
                    || response.author_id != existing.author_id
                    || response.status != existing.status.to_string()
                    || response.is_deleted
                    || !visibility
                        .exact_read_still_current(storage, admission, None, viewer)
                        .await?)
            {
                return Err(ForumError::ReplyNotFound(reply_id));
            }
            return Ok(response);
        }

        let (document, stored_body) = if let Some(content) = input.content {
            let document = crate::richtext::normalize_discussion(content)?;
            ForumContentLimits::resolve(&self.settings, storage.for_adapter())
                .await?
                .validate_body(
                    &crate::richtext::project_discussion(document.clone())?.plain_text,
                )?;
            let stored_body = crate::richtext::serialize_discussion(document.clone())?;
            (document, Some(stored_body))
        } else {
            let body = storage
                .rows::<forum_reply_body::Entity>()
                .filter(forum_reply_body::Column::ReplyId.eq(reply_id))
                .filter(forum_reply_body::Column::Locale.eq(&locale))
                .one(&self.db)
                .await?
                .ok_or_else(ForumError::relation_revision_unavailable)?;
            (
                crate::richtext::project_stored_discussion(&body.body)?
                    .view
                    .document,
                None,
            )
        };
        let resolved = super::relation_quote_input::resolve_inline_update_quotes(
            &self.db,
            storage.for_adapter(),
            crate::mentions::ForumContentTarget::reply(reply_id),
            &locale,
            quote_inputs,
        )
        .await?;
        let (quotes, quote_expectation) = resolved.into_parts();
        let relation_service = super::mention_relation::MentionRelationService::new(
            self.db.clone(),
            Some(self.event_bus.clone()),
        )
        .with_mention_reader(self.mention_reader.clone());
        let prepared_relations = relation_service
            .prepare(
                storage.for_adapter(),
                crate::mentions::ForumContentTarget::reply(reply_id),
                &locale,
                &document,
                &security,
                quotes,
            )
            .await?
            .with_quote_audience(
                self.taxonomy_port.clone(),
                self.quote_facts.clone(),
                self.quote_context.clone(),
            );

        let initial_topic_id = existing.topic_id;
        let txn = begin_storage_write(&self.db).await?;
        super::category_audience::lock_category_tree_in_tx(&txn, storage.for_adapter()).await?;
        let locked_topic = super::topic_facade::TopicService::find_topic_for_update_in_tx(
            &txn,
            storage,
            initial_topic_id,
        )
        .await?;
        enforce_topic_engagement(
            &locked_topic,
            TopicEngagementKind::UpdateReply,
            &security,
            Resource::ForumReplies,
        )?;
        super::topic_solution_lock::lock_topic_solution_scopes_in_tx(
            &txn,
            storage,
            &[initial_topic_id],
        )
        .await?;
        super::relation_quote_input::lock_source_and_assert_latest_in_tx(
            &txn,
            storage.for_adapter(),
            crate::mentions::ForumContentTarget::reply(reply_id),
            &locale,
            quote_expectation,
        )
        .await?;
        let existing = Self::find_reply_for_update_in_tx(&txn, storage, reply_id).await?;
        if existing.topic_id != initial_topic_id {
            return Err(ForumError::TopicUpdateConflict(initial_topic_id));
        }
        if existing.updated_at != expected_updated_at {
            return Err(ForumError::TopicUpdateConflict(existing.topic_id));
        }
        if existing.status == ReplyStatus::Deleted {
            return Err(ForumError::ReplyNotFound(reply_id));
        }
        enforce_owned_scope(
            &security,
            Resource::ForumReplies,
            Action::Update,
            existing.author_id,
        )?;
        enforce_author_edit_window(
            &security,
            Resource::ForumReplies,
            existing.author_id,
            existing.created_at,
            self.settings
                .module_settings_in_tx(&txn, storage.for_adapter())
                .await?
                .max_edit_window_minutes,
            Utc::now(),
        )?;
        if let Some(viewer) = &author_viewer
            && !visibility
                .is_topic_owner_visible_in_tx(&txn, storage, existing.topic_id, viewer)
                .await?
        {
            return Err(ForumError::ReplyNotFound(reply_id));
        }
        if has_content_change {
            ForumContentLimits::resolve_in_tx(&self.settings, &txn, storage.for_adapter())
                .await?
                .validate_body(
                    &crate::richtext::project_discussion(document.clone())?.plain_text,
                )?;
        }
        let topic_id = existing.topic_id;

        let existing_body_row = storage
            .rows::<forum_reply_body::Entity>()
            .filter(forum_reply_body::Column::ReplyId.eq(reply_id))
            .filter(forum_reply_body::Column::Locale.eq(&locale))
            .one(&txn)
            .await?;
        let body_changed = if stored_body.is_some() {
            match &existing_body_row {
                Some(existing_row) => {
                    let existing_doc =
                        crate::richtext::project_stored_discussion(&existing_row.body)
                            .map(|p| p.view.document)
                            .ok();
                    existing_doc.as_ref() != Some(&document)
                }
                None => true,
            }
        } else {
            false
        };

        let mut repended_for_moderation = false;
        if body_changed && existing.status == ReplyStatus::Approved {
            // A content edit of a public reply in a moderated category (or
            // a pre-moderated tenant) re-enters moderation, mirroring the
            // reply status owner's counter and solution effects: otherwise
            // an author could publish a benign reply and rewrite it into
            // unreviewed content that stays `Approved`.
            let category = super::category::CategoryService::find_category_for_update_in_tx(
                &txn,
                storage,
                locked_topic.category_id,
            )
            .await?;
            let pre_moderation_enabled = self
                .settings
                .module_settings_in_tx(&txn, storage.for_adapter())
                .await?
                .pre_moderation_enabled;
            repended_for_moderation = category.moderated || pre_moderation_enabled;
        }

        // Persist the new lifecycle before the localized body. Content capture
        // and relation observers must never see an unreviewed edit as Approved.
        // The source lock and enclosing transaction also roll this transition
        // back if body persistence or relation admission fails.
        let mut active: forum_reply::ActiveModel = existing.clone().into();
        active.updated_at = Set(Utc::now().into());
        if repended_for_moderation {
            active.status = Set(ReplyStatus::Pending);
        }
        forum_reply::Entity::update(active)
            .validate()?
            .filter(storage.predicate::<forum_reply::Entity>())
            .exec_without_returning(&txn)
            .await?;

        if body_changed && let Some(stored_body) = stored_body {
            self.upsert_body_in_tx(&txn, storage, reply_id, &locale, stored_body)
                .await?;
        }
        relation_service
            .persist_in_tx(&txn, prepared_relations)
            .await?;
        if repended_for_moderation {
            // Counter guards query canonical rows: persist Pending before applying
            // the same public-state effects as an explicit moderation transition.
            let category_id = super::reply_publication::apply_publication_change_in_tx(
                &txn, storage, &existing, false,
            )
            .await?;
            // Publish the actual transition alongside the content, journal,
            // counter and solution changes. An edit is not a moderator action.
            self.event_bus
                .publish_in_tx(
                    &txn,
                    storage.for_adapter(),
                    security.user_id,
                    DomainEvent::ForumReplyStatusChanged {
                        reply_id,
                        topic_id,
                        old_status: ReplyStatus::Approved.to_string(),
                        new_status: ReplyStatus::Pending.to_string(),
                        moderator_id: None,
                    },
                )
                .await?;
            super::projection_invalidation::publish_forum_category_projection_in_tx(
                &self.event_bus,
                &txn,
                storage,
                security.user_id,
                category_id,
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
        txn.commit().await?;
        self.get(storage, security, reply_id, &locale).await
    }
}

#[cfg(test)]
#[path = "reply_tests.rs"]
mod reply_tests;
