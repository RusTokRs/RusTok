use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, DatabaseBackend, DatabaseConnection,
    DatabaseTransaction, EntityTrait, QueryFilter, QueryOrder, QuerySelect, Statement, Value,
    sea_query::Expr,
};
use uuid::Uuid;

use rustok_api::locale::{
    available_locales_from, normalize_locale_code, resolve_by_locale_with_fallback,
};
use rustok_api::{Action, PLATFORM_FALLBACK_LOCALE, Resource};
use rustok_core::{PermissionScope, SecurityActorKind, SecurityContext};

use crate::dto::{
    CategoryCursorPage, CategoryCursorQuery, CategoryReadModel, MAX_FORUM_CATEGORY_TREE_NODES,
    MAX_FORUM_READ_LIMIT, ReplyCursorPage, ReplyCursorQuery, ReplyReadModel, TopicCursorPage,
    TopicCursorQuery, TopicListCursor, TopicReadModel, TopicUnreadCursorPage,
    TopicUnreadCursorQuery, TopicUnreadReadModel, TopicUnreadSummaryReadModel,
    bounded_forum_read_limit,
};
use crate::entities::{
    forum_category, forum_reply, forum_reply_body, forum_solution, forum_topic,
    forum_topic_translation,
};
use crate::error::{ForumError, ForumResult};
use crate::ports::taxonomy::{
    ForumTaxonomyCategorySnapshot, ForumTaxonomyPort, NoopForumTaxonomyPort,
};
use crate::richtext::project_stored_discussion;
use crate::services::category_audience_visibility::{
    ForumCategoryAudienceViewer, ForumCategoryAudienceVisibilityService,
};
use crate::services::engagement_mode::ForumSettingsProviders;
use crate::services::pending_visibility::{reply_owner_read_condition, topic_owner_read_condition};
use crate::services::rbac::enforce_scope;
use crate::services::subscription::SubscriptionService;
use crate::services::topic::{order_topic_list, topic_list_after_condition, topic_list_cursor};
use crate::services::topic_audience_visibility::{
    ForumTopicAudienceViewer, ForumTopicAudienceVisibilityService, TopicReadAdmission,
};
use crate::services::topic_visibility::{ForumTopicVisibilityScope, apply_storefront_visibility};
use crate::services::vote::VoteService;
use crate::state_machine::TopicStatus;

const CATEGORY_CURSOR_VERSION: &str = "c1";
const REPLY_CURSOR_VERSION: &str = "r1";

/// Canonical Forum read-model owner for category, topic and reply projections.
pub struct ForumReadModelService {
    db: DatabaseConnection,
    settings: ForumSettingsProviders,
    taxonomy_port: Arc<dyn ForumTaxonomyPort>,
}

impl ForumReadModelService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            settings: ForumSettingsProviders::default(),
            taxonomy_port: Arc::new(NoopForumTaxonomyPort),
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

    pub async fn list_categories(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        query: CategoryCursorQuery,
    ) -> ForumResult<CategoryCursorPage> {
        enforce_scope(&security, Resource::ForumCategories, Action::List)?;
        let requested_locale = normalized_locale(query.locale.as_deref())?;
        let fallback_locale = normalized_optional_locale(query.fallback_locale.as_deref())?;
        let limit = bounded_forum_read_limit(query.limit) as usize;
        let cursor = query
            .cursor
            .as_deref()
            .map(decode_category_cursor)
            .transpose()?;
        let viewer = ForumCategoryAudienceViewer::for_contextless_read(security.clone())?;
        let visibility =
            ForumCategoryAudienceVisibilityService::without_facts_provider(self.db.clone())
                .with_taxonomy_port(self.taxonomy_port.clone())
                .with_settings_providers(self.settings.clone());
        if !viewer.is_authenticated()
            && !visibility
                .anonymous_reading_allowed(crate::services::storage_scope(tenant_id)?)
                .await?
        {
            return Ok(CategoryCursorPage {
                items: Vec::new(),
                next_cursor: None,
                has_more: false,
            });
        }

        let categories = crate::services::storage_scope(tenant_id)?
            .rows::<forum_category::Entity>()
            .order_by_asc(forum_category::Column::Id)
            .limit(MAX_FORUM_CATEGORY_TREE_NODES + 1)
            .all(&self.db)
            .await?;
        if categories.len() > MAX_FORUM_CATEGORY_TREE_NODES as usize {
            return Err(ForumError::Validation(format!(
                "Forum category read model exceeds the bounded limit of {MAX_FORUM_CATEGORY_TREE_NODES} categories"
            )));
        }
        if categories.is_empty() {
            return Ok(CategoryCursorPage {
                items: Vec::new(),
                next_cursor: None,
                has_more: false,
            });
        }

        let category_ids = categories
            .iter()
            .map(|category| category.id)
            .collect::<Vec<_>>();

        let projections = self
            .taxonomy_port
            .load_scoped_categories(
                (&self.db).into(),
                tenant_id,
                Some(&category_ids),
                &requested_locale,
                fallback_locale.as_deref(),
            )
            .await?;
        let mut projection_by_id = projections
            .into_iter()
            .map(|projection| (projection.id, projection))
            .collect::<HashMap<_, _>>();

        let mut rows = Vec::with_capacity(categories.len());
        for category in categories {
            let canonical = projection_by_id.remove(&category.id).ok_or_else(|| {
                ForumError::Validation(format!(
                    "Forum category {} Taxonomy Category projection is missing",
                    category.id
                ))
            })?;
            let parent_id = canonical.parent_id;
            rows.push(BoundCategoryReadModel {
                owner: category,
                canonical,
                parent_id,
            });
        }

        rows.sort_by_key(|row| (row.canonical.position, row.owner.id));
        if let Some(cursor) = cursor {
            rows.retain(|row| {
                row.canonical.position > cursor.position
                    || (row.canonical.position == cursor.position && row.owner.id > cursor.id)
            });
        }

        // Authorization precedes the output window, including its lookahead.
        // Keep only the bounded visible sequence, not a cursor into hidden rows.
        let mut admitted = Vec::with_capacity(limit + 1);
        for row in rows {
            if visibility
                .is_category_visible(
                    crate::services::storage_scope(tenant_id)?,
                    row.owner.id,
                    &viewer,
                )
                .await?
            {
                admitted.push(row);
                if admitted.len() > limit {
                    break;
                }
            }
        }
        let has_more = admitted.len() > limit;
        let admitted_ids = admitted.iter().map(|row| row.owner.id).collect::<Vec<_>>();
        let page_ids = admitted
            .iter()
            .take(limit)
            .map(|row| row.owner.id)
            .collect::<Vec<_>>();
        let subscriptions = SubscriptionService::new(self.db.clone())
            .category_subscription_flags(
                super::storage_scope(tenant_id)?,
                &page_ids,
                security.user_id,
            )
            .await?;
        let next_cursor = if has_more {
            admitted
                .get(limit - 1)
                .map(|row| encode_category_cursor(row.canonical.position, row.owner.id))
        } else {
            None
        };

        // A category move can change its inherited policy and parent metadata.
        // Re-read the same bounded input set: provider positions can depend on
        // the requested scope. Compare every selected row, including lookahead.
        if !admitted_ids.is_empty() {
            let current = self
                .taxonomy_port
                .load_scoped_categories(
                    (&self.db).into(),
                    tenant_id,
                    Some(&category_ids),
                    &requested_locale,
                    fallback_locale.as_deref(),
                )
                .await?;
            let current_by_id = current
                .into_iter()
                .map(|projection| (projection.id, projection))
                .collect::<HashMap<_, _>>();
            for id in &admitted_ids {
                if !visibility
                    .is_category_visible(crate::services::storage_scope(tenant_id)?, *id, &viewer)
                    .await?
                {
                    // Do not identify a category that is no longer visible.
                    return Ok(CategoryCursorPage {
                        items: Vec::new(),
                        next_cursor: None,
                        has_more: false,
                    });
                }
            }
            if current_by_id.len() != category_ids.len()
                || admitted
                    .iter()
                    .any(|row| current_by_id.get(&row.owner.id) != Some(&row.canonical))
            {
                return Err(ForumError::Validation(
                    "Forum category projection changed during read".into(),
                ));
            }
        }

        let items = admitted
            .into_iter()
            .take(limit)
            .map(|row| CategoryReadModel {
                id: row.owner.id,
                parent_id: row.parent_id,
                position: row.canonical.position,
                requested_locale: row.canonical.requested_locale,
                effective_locale: row.canonical.effective_locale,
                available_locales: row.canonical.available_locales,
                name: row.canonical.name,
                slug: row.canonical.slug,
                description: row.canonical.description,
                icon: row.canonical.icon_key,
                color: row.canonical.color,
                moderated: row.owner.moderated,
                topic_count: row.owner.topic_count,
                reply_count: row.owner.reply_count,
                is_subscribed: subscriptions.get(&row.owner.id).copied().unwrap_or(false),
            })
            .collect();

        Ok(CategoryCursorPage {
            items,
            next_cursor,
            has_more,
        })
    }

    pub async fn list_topics(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        query: TopicCursorQuery,
    ) -> ForumResult<TopicCursorPage> {
        enforce_scope(&security, Resource::ForumTopics, Action::List)?;
        let locale = normalized_locale(query.locale.as_deref())?;
        let fallback_locale = normalized_optional_locale(query.fallback_locale.as_deref())?;
        let selection = self
            .load_topic_rows(tenant_id, &security, &query, None)
            .await?;
        let AdmittedTopicRows {
            topics,
            admissions,
            next_cursor,
            has_more,
        } = selection;
        let items = self
            .materialize_topic_read_models(
                tenant_id,
                topics,
                &locale,
                fallback_locale.as_deref(),
                security.user_id,
            )
            .await?;

        self.recheck_topic_admissions(tenant_id, &security, &admissions)
            .await?;
        Ok(TopicCursorPage {
            items,
            next_cursor,
            has_more,
        })
    }

    pub async fn list_topics_with_unread(
        &self,
        storage: rustok_api::StorageScope,
        security: SecurityContext,
        query: TopicUnreadCursorQuery,
    ) -> ForumResult<TopicUnreadCursorPage> {
        enforce_scope(&security, Resource::ForumTopics, Action::List)?;
        let user_id = security.user_id.ok_or_else(|| {
            ForumError::forbidden(
                "Authenticated user context is required for the topic unread projection",
            )
        })?;
        let locale = normalized_locale(query.locale.as_deref())?;
        let fallback_locale = normalized_optional_locale(query.fallback_locale.as_deref())?;
        let topic_query = query.topic_query();
        let unread_filter = query
            .unread_only
            .then(|| unread_topic_condition(self.db.get_database_backend(), user_id))
            .transpose()?;
        let selection = self
            .load_topic_rows(
                storage.for_adapter(),
                &security,
                &topic_query,
                unread_filter,
            )
            .await?;
        let AdmittedTopicRows {
            topics,
            admissions,
            next_cursor,
            has_more,
        } = selection;
        let topic_ids = topics.iter().map(|topic| topic.id).collect::<Vec<_>>();
        let topic_models = self
            .materialize_topic_read_models(
                storage.for_adapter(),
                topics,
                &locale,
                fallback_locale.as_deref(),
                Some(user_id),
            )
            .await?;
        let unread = topic_unread_summaries(&self.db, storage, user_id, &topic_ids).await?;
        let items = topic_models
            .into_iter()
            .map(|topic| {
                let summary = unread.get(&topic.id).copied().ok_or_else(|| {
                    ForumError::Validation(
                        "Forum topic unread projection is missing a bounded summary".to_string(),
                    )
                })?;
                Ok(TopicUnreadReadModel {
                    topic,
                    read_state_explicit: summary.read_state_explicit,
                    last_read_position: summary.last_read_position,
                    last_read_revision: summary.last_read_revision,
                    unread_count: summary.unread_count,
                    has_unread_topic_revision: summary.has_unread_topic_revision,
                    is_unread: summary.is_unread,
                })
            })
            .collect::<ForumResult<Vec<_>>>()?;

        self.recheck_topic_admissions(storage.for_adapter(), &security, &admissions)
            .await?;
        Ok(TopicUnreadCursorPage {
            items,
            next_cursor,
            has_more,
        })
    }

    /// Contextless exact owner read: every supplied topic must be admitted,
    /// even when only aggregate metadata rather than a body is requested.
    pub async fn summarize_topic_ids(
        &self,
        storage: rustok_api::StorageScope,
        security: SecurityContext,
        topic_ids: Vec<Uuid>,
    ) -> ForumResult<Vec<TopicUnreadSummaryReadModel>> {
        enforce_scope(&security, Resource::ForumTopics, Action::List)?;
        require_unread_user(&security)?;
        validate_summary_limit(topic_ids.len())?;
        let (viewer, scope) = topic_read_model_viewer(&security)?;
        let visibility =
            ForumTopicAudienceVisibilityService::without_facts_provider(self.db.clone())
                .with_taxonomy_port(self.taxonomy_port.clone())
                .with_settings_providers(self.settings.clone());
        let mut seen = HashSet::with_capacity(topic_ids.len());
        let mut admissions = Vec::with_capacity(topic_ids.len());
        for id in topic_ids.iter().copied().filter(|id| seen.insert(*id)) {
            let admission = visibility
                .admit_exact_read(storage, id, scope.as_ref(), &viewer)
                .await?
                .ok_or(ForumError::TopicNotFound(id))?;
            admissions.push(admission);
        }
        let summaries = self
            .summarize_admitted_topic_ids(storage, security.clone(), topic_ids)
            .await?;
        self.recheck_topic_admissions(storage.for_adapter(), &security, &admissions)
            .await?;
        Ok(summaries)
    }

    /// Internal projection for exact IDs selected by the request-bound audience
    /// list owner. Never expose this as an arbitrary-ID transport endpoint.
    pub(super) async fn summarize_admitted_topic_ids(
        &self,
        storage: rustok_api::StorageScope,
        security: SecurityContext,
        topic_ids: Vec<Uuid>,
    ) -> ForumResult<Vec<TopicUnreadSummaryReadModel>> {
        enforce_scope(&security, Resource::ForumTopics, Action::List)?;
        let user_id = require_unread_user(&security)?;
        validate_summary_limit(topic_ids.len())?;

        let mut seen = HashSet::with_capacity(topic_ids.len());
        let topic_ids = topic_ids
            .into_iter()
            .filter(|topic_id| seen.insert(*topic_id))
            .collect::<Vec<_>>();
        let summaries = topic_unread_summaries(&self.db, storage, user_id, &topic_ids).await?;
        topic_ids
            .into_iter()
            .map(|topic_id| {
                summaries
                    .get(&topic_id)
                    .copied()
                    .ok_or(ForumError::TopicNotFound(topic_id))
            })
            .collect()
    }

    /// Materializes a caller-selected, already-authorized topic ID sequence
    /// without running a second independent visibility selection.
    pub(crate) async fn materialize_topic_ids_for_audience(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        topic_ids: &[Uuid],
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> ForumResult<Vec<TopicReadModel>> {
        enforce_scope(&security, Resource::ForumTopics, Action::List)?;
        let user_id = security.user_id.ok_or_else(|| {
            ForumError::forbidden(
                "Authenticated user context is required for topic read-model materialization",
            )
        })?;
        if topic_ids.len() > MAX_FORUM_READ_LIMIT as usize {
            return Err(ForumError::Validation(format!(
                "Forum topic read-model materialization is limited to {MAX_FORUM_READ_LIMIT} topic IDs"
            )));
        }
        let mut seen = HashSet::with_capacity(topic_ids.len());
        if topic_ids.iter().any(|topic_id| !seen.insert(*topic_id)) {
            return Err(ForumError::Validation(
                "Forum topic read-model materialization requires unique topic IDs".to_string(),
            ));
        }
        if topic_ids.is_empty() {
            return Ok(Vec::new());
        }

        let locale = normalized_locale(Some(locale))?;
        let fallback_locale = normalized_optional_locale(fallback_locale)?;
        let topics = forum_topic::Entity::find()
            .filter(forum_topic::Column::TenantId.eq(tenant_id))
            .filter(forum_topic::Column::Id.is_in(topic_ids.to_vec()))
            .filter(Expr::cust("deleted_at IS NULL"))
            .all(&self.db)
            .await?;
        let mut topics_by_id = topics
            .into_iter()
            .map(|topic| (topic.id, topic))
            .collect::<HashMap<_, _>>();
        let ordered_topics = topic_ids
            .iter()
            .map(|topic_id| {
                topics_by_id
                    .remove(topic_id)
                    .ok_or(ForumError::TopicNotFound(*topic_id))
            })
            .collect::<ForumResult<Vec<_>>>()?;
        self.materialize_topic_read_models(
            tenant_id,
            ordered_topics,
            &locale,
            fallback_locale.as_deref(),
            Some(user_id),
        )
        .await
    }

    /// Position-ordered owner projection. This contextless API can evaluate local
    /// selectors only; transport callers needing external facts must use the
    /// audience-aware reply services instead of assuming missing facts grant access.
    pub async fn list_replies(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        topic_id: Uuid,
        query: ReplyCursorQuery,
    ) -> ForumResult<ReplyCursorPage> {
        enforce_scope(&security, Resource::ForumReplies, Action::List)?;
        enforce_scope(&security, Resource::ForumTopics, Action::Read)?;
        if security.actor_kind == SecurityActorKind::User
            && security.user_id.is_none_or(|id| id.is_nil())
        {
            return Err(ForumError::forbidden(
                "Forum reply read requires an authenticated user",
            ));
        }
        let locale = normalized_locale(query.locale.as_deref())?;
        let fallback_locale = normalized_optional_locale(query.fallback_locale.as_deref())?;
        let limit = bounded_forum_read_limit(query.limit);
        let denied = || {
            if security.is_public_read() {
                Ok(ReplyCursorPage {
                    items: Vec::new(),
                    next_cursor: None,
                    has_more: false,
                })
            } else {
                Err(ForumError::TopicNotFound(topic_id))
            }
        };
        let viewer = if security.is_public_read() {
            ForumTopicAudienceViewer::public()
        } else {
            ForumTopicAudienceViewer::for_owner_command(security.clone(), None)?
        };
        // This projection carries no route channel. Anonymous reads must not
        // bypass the storefront channel or tenant-wide public-reading gate.
        let scope = if security.is_public_read() {
            Some(ForumTopicVisibilityScope::storefront(None)?)
        } else {
            None
        };
        let visibility =
            ForumTopicAudienceVisibilityService::without_facts_provider(self.db.clone())
                .with_taxonomy_port(self.taxonomy_port.clone())
                .with_settings_providers(self.settings.clone());
        let Some(admission) = visibility
            .admit_exact_read(
                crate::services::storage_scope(tenant_id)?,
                topic_id,
                scope.as_ref(),
                &viewer,
            )
            .await?
        else {
            return denied();
        };

        let mut select = forum_reply::Entity::find()
            .filter(forum_reply::Column::TenantId.eq(tenant_id))
            .filter(forum_reply::Column::TopicId.eq(topic_id))
            .filter(reply_owner_read_condition(&security));
        if let Some(cursor) = query.cursor.as_deref() {
            let cursor = decode_reply_cursor(cursor)?;
            select = select.filter(
                Condition::any()
                    .add(forum_reply::Column::Position.gt(cursor.position))
                    .add(
                        Condition::all()
                            .add(forum_reply::Column::Position.eq(cursor.position))
                            .add(forum_reply::Column::Id.gt(cursor.id)),
                    ),
            );
        }

        // Capture selected reply identities and their localized bodies in the
        // same database snapshot. Do not retain it across settings/engagement reads.
        let txn = super::revision::begin_localized_quote_read(&self.db).await?;
        let replies = select
            .order_by_asc(forum_reply::Column::Position)
            .order_by_asc(forum_reply::Column::Id)
            .limit(limit + 1)
            .all(&txn)
            .await?;
        let has_more = replies.len() > limit as usize;
        let next_cursor = if has_more {
            replies.get(limit as usize - 1).map(encode_reply_cursor)
        } else {
            None
        };

        let ids = replies
            .iter()
            .take(limit as usize)
            .map(|item| item.id)
            .collect::<Vec<_>>();
        let bodies = reply_bodies_by_id(&txn, tenant_id, &ids).await?;
        txn.commit().await?;
        let votes = VoteService::new(self.db.clone())
            .with_settings_providers(self.settings.clone())
            .reply_vote_summaries(super::storage_scope(tenant_id)?, &ids, security.user_id)
            .await?;
        let solution_reply_id = crate::services::storage_scope(tenant_id)?
            .rows::<forum_solution::Entity>()
            .filter(forum_solution::Column::TopicId.eq(topic_id))
            .one(&self.db)
            .await?
            .map(|solution| solution.reply_id);

        let items = replies
            .iter()
            .take(limit as usize)
            .map(|reply| {
                let localized = bodies.get(&reply.id).cloned().unwrap_or_default();
                let resolved = resolve_by_locale_with_fallback(
                    &localized,
                    &locale,
                    fallback_locale.as_deref(),
                    |body| body.locale.as_str(),
                );
                let body = resolved.item.ok_or_else(|| {
                    ForumError::Validation("Forum reply body is unavailable".to_string())
                })?;
                let content_preview = project_stored_discussion(&body.body)?
                    .plain_text
                    .chars()
                    .take(200)
                    .collect();
                let vote = votes.get(&reply.id).copied().unwrap_or_default();
                Ok(ReplyReadModel {
                    id: reply.id,
                    topic_id: reply.topic_id,
                    author_id: reply.author_id,
                    parent_reply_id: reply.parent_reply_id,
                    position: reply.position,
                    requested_locale: locale.clone(),
                    effective_locale: resolved.effective_locale,
                    available_locales: available_locales_from(&localized, |body| {
                        body.locale.as_str()
                    }),
                    content_preview,
                    status: reply.status.to_string(),
                    vote_score: vote.score,
                    current_user_vote: vote.current_user_vote,
                    is_solution: Some(reply.id) == solution_reply_id,
                    created_at: reply.created_at.to_rfc3339(),
                    updated_at: reply.updated_at.to_rfc3339(),
                })
            })
            .collect::<ForumResult<Vec<_>>>()?;

        // Recheck the bounded selected identities, including the lookahead that
        // justifies a next cursor. A concurrent moderation or move must not
        // release content or paging metadata from the previous admission.
        if !replies.is_empty() {
            let current = forum_reply::Entity::find()
                .filter(forum_reply::Column::TenantId.eq(tenant_id))
                .filter(forum_reply::Column::TopicId.eq(topic_id))
                .filter(
                    forum_reply::Column::Id
                        .is_in(replies.iter().map(|reply| reply.id).collect::<Vec<_>>()),
                )
                .order_by_asc(forum_reply::Column::Position)
                .order_by_asc(forum_reply::Column::Id)
                .all(&self.db)
                .await?;
            if current != replies {
                return denied();
            }
        }
        if !visibility
            .exact_read_still_current(
                crate::services::storage_scope(tenant_id)?,
                &admission,
                scope.as_ref(),
                &viewer,
            )
            .await?
        {
            return denied();
        }

        Ok(ReplyCursorPage {
            items,
            next_cursor,
            has_more,
        })
    }

    /// Contextless cursor selection is deliberately fail-closed for richer
    /// selectors that need external facts. Request-bound transports must use
    /// the audience-aware list owner.
    async fn load_topic_rows(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        query: &TopicCursorQuery,
        extra_filter: Option<Condition>,
    ) -> ForumResult<AdmittedTopicRows> {
        let requested = bounded_forum_read_limit(query.limit) as usize;
        let mut after = query
            .cursor
            .as_deref()
            .map(TopicListCursor::decode)
            .transpose()?;
        if after.as_ref().is_some_and(|cursor| {
            cursor.order != crate::ForumTopicListOrder::Latest || cursor.selection_scope.is_some()
        }) {
            return Err(ForumError::Validation(
                "Cursor does not belong to the topic read model".into(),
            ));
        }

        let (viewer, scope) = topic_read_model_viewer(security)?;
        let visibility =
            ForumTopicAudienceVisibilityService::without_facts_provider(self.db.clone())
                .with_taxonomy_port(self.taxonomy_port.clone())
                .with_settings_providers(self.settings.clone());
        if scope.is_some()
            && !visibility
                .anonymous_reading_allowed(crate::services::storage_scope(tenant_id)?)
                .await?
        {
            return Ok(AdmittedTopicRows::default());
        }
        let hidden_category_ids =
            crate::services::category_visibility::ForumCategoryVisibilityPolicyService::new(
                self.db.clone(),
            )
            .with_taxonomy_port(self.taxonomy_port.clone())
            .hidden_category_ids_for_viewer(
                super::storage_scope(tenant_id)?,
                viewer.is_authenticated(),
            )
            .await?;

        let mut base = forum_topic::Entity::find()
            .filter(forum_topic::Column::TenantId.eq(tenant_id))
            .filter(Expr::cust("deleted_at IS NULL"))
            .filter(topic_owner_read_condition(security));
        if let Some(scope) = scope.as_ref() {
            base = apply_storefront_visibility(
                base,
                super::storage_scope(tenant_id)?,
                scope,
                &hidden_category_ids,
            );
            if !self
                .settings
                .module_settings(tenant_id)
                .await?
                .show_locked_topics_in_lists
            {
                base = base.filter(forum_topic::Column::IsLocked.eq(false));
            }
        } else if !hidden_category_ids.is_empty() {
            base = base.filter(forum_topic::Column::CategoryId.is_not_in(hidden_category_ids));
        }

        // Explicit status requests are exact. Preserve the existing default
        // open + own pending owner view for non-moderators, but never confuse
        // update or unrelated case-management authority with moderation.
        if let Some(status) = query.status {
            base = base.filter(forum_topic::Column::Status.eq(status));
        } else if scope.is_none()
            && security.get_scope(Resource::ForumTopics, Action::Moderate) != PermissionScope::All
        {
            let open = Condition::any().add(forum_topic::Column::Status.eq(TopicStatus::Open));
            base = base.filter(match security.user_id {
                Some(user_id) => open.add(
                    Condition::all()
                        .add(forum_topic::Column::Status.eq(TopicStatus::Pending))
                        .add(forum_topic::Column::AuthorId.eq(user_id)),
                ),
                None => open,
            });
        }
        if let Some(category_id) = query.category_id {
            base = base.filter(forum_topic::Column::CategoryId.eq(category_id));
        }
        if let Some(extra_filter) = extra_filter {
            base = base.filter(extra_filter);
        }

        let mut selection = AdmittedTopicRows::default();
        let limit = MAX_FORUM_READ_LIMIT;
        'scan: loop {
            let mut select = base.clone();
            if let Some(after) = after {
                select = select.filter(topic_list_after_condition(&after));
            }
            let candidates = order_topic_list(select)
                .limit(limit + 1)
                .all(&self.db)
                .await?;
            let more_candidates = candidates.len() > limit as usize;
            for topic in candidates.into_iter().take(limit as usize) {
                after = Some(topic_list_cursor(&topic));
                let Some(admission) = visibility
                    .admit_exact_read(
                        crate::services::storage_scope(tenant_id)?,
                        topic.id,
                        scope.as_ref(),
                        &viewer,
                    )
                    .await?
                else {
                    continue;
                };
                if !admission.matches_model(&topic)
                    || selection
                        .topics
                        .iter()
                        .any(|selected| selected.id == topic.id)
                {
                    return Err(ForumError::TopicNotFound(topic.id));
                }
                selection.admissions.push(admission);
                if selection.topics.len() == requested {
                    // Only an admitted lookahead proves that another page exists.
                    selection.has_more = true;
                    selection.next_cursor = selection
                        .topics
                        .last()
                        .map(|topic| topic_list_cursor(topic).encode());
                    break 'scan;
                }
                selection.topics.push(topic);
            }
            if !more_candidates {
                break;
            }
        }

        Ok(selection)
    }

    async fn recheck_topic_admissions(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        admissions: &[TopicReadAdmission],
    ) -> ForumResult<()> {
        let (viewer, scope) = topic_read_model_viewer(security)?;
        let visibility =
            ForumTopicAudienceVisibilityService::without_facts_provider(self.db.clone())
                .with_taxonomy_port(self.taxonomy_port.clone())
                .with_settings_providers(self.settings.clone());
        for admission in admissions {
            if !visibility
                .exact_read_still_current(
                    crate::services::storage_scope(tenant_id)?,
                    admission,
                    scope.as_ref(),
                    &viewer,
                )
                .await?
            {
                return Err(ForumError::TopicNotFound(admission.topic_id()));
            }
        }
        Ok(())
    }

    async fn materialize_topic_read_models(
        &self,
        tenant_id: Uuid,
        topics: Vec<forum_topic::Model>,
        locale: &str,
        fallback_locale: Option<&str>,
        user_id: Option<Uuid>,
    ) -> ForumResult<Vec<TopicReadModel>> {
        let ids = topics.iter().map(|item| item.id).collect::<Vec<_>>();
        let translations = topic_translations_by_id(&self.db, tenant_id, &ids).await?;
        let votes = VoteService::new(self.db.clone())
            .with_settings_providers(self.settings.clone())
            .topic_vote_summaries(super::storage_scope(tenant_id)?, &ids, user_id)
            .await?;
        let subscriptions = SubscriptionService::new(self.db.clone())
            .topic_subscription_flags(super::storage_scope(tenant_id)?, &ids, user_id)
            .await?;
        let solutions = solution_ids_by_topic(&self.db, tenant_id, &ids).await?;

        Ok(topics
            .into_iter()
            .map(|topic| {
                let localized = translations.get(&topic.id).cloned().unwrap_or_default();
                let resolved = resolve_by_locale_with_fallback(
                    &localized,
                    locale,
                    fallback_locale,
                    |translation| translation.locale.as_str(),
                );
                let vote = votes.get(&topic.id).copied().unwrap_or_default();
                TopicReadModel {
                    id: topic.id,
                    category_id: topic.category_id,
                    author_id: topic.author_id,
                    requested_locale: locale.to_string(),
                    effective_locale: resolved.effective_locale,
                    available_locales: available_locales_from(&localized, |translation| {
                        translation.locale.as_str()
                    }),
                    title: resolved
                        .item
                        .map(|translation| translation.title.clone())
                        .unwrap_or_default(),
                    slug: resolved
                        .item
                        .and_then(|translation| translation.slug.clone())
                        .unwrap_or_default(),
                    metadata: topic.metadata,
                    status: topic.status.to_string(),
                    is_pinned: topic.is_pinned,
                    is_locked: topic.is_locked,
                    reply_count: topic.reply_count,
                    vote_score: vote.score,
                    current_user_vote: vote.current_user_vote,
                    is_subscribed: subscriptions.get(&topic.id).copied().unwrap_or(false),
                    solution_reply_id: solutions.get(&topic.id).copied(),
                    created_at: topic.created_at.to_rfc3339(),
                    updated_at: topic.updated_at.to_rfc3339(),
                }
            })
            .collect())
    }
}

#[derive(Default)]
struct AdmittedTopicRows {
    topics: Vec<forum_topic::Model>,
    admissions: Vec<TopicReadAdmission>,
    next_cursor: Option<String>,
    has_more: bool,
}

fn require_unread_user(security: &SecurityContext) -> ForumResult<Uuid> {
    if security.actor_kind != SecurityActorKind::User {
        return Err(ForumError::forbidden(
            "Authenticated user context is required for topic unread summaries",
        ));
    }
    security.user_id.filter(|id| !id.is_nil()).ok_or_else(|| {
        ForumError::forbidden("Authenticated user context is required for topic unread summaries")
    })
}

fn validate_summary_limit(count: usize) -> ForumResult<()> {
    if count > MAX_FORUM_READ_LIMIT as usize {
        return Err(ForumError::Validation(format!(
            "Forum topic unread summaries are limited to {MAX_FORUM_READ_LIMIT} topic IDs"
        )));
    }
    Ok(())
}

fn topic_read_model_viewer(
    security: &SecurityContext,
) -> ForumResult<(ForumTopicAudienceViewer, Option<ForumTopicVisibilityScope>)> {
    if security.is_public_read() {
        return Ok((
            ForumTopicAudienceViewer::public(),
            Some(ForumTopicVisibilityScope::storefront(None)?),
        ));
    }
    if security.actor_kind == SecurityActorKind::User
        && security.user_id.is_none_or(|id| id.is_nil())
    {
        return Err(ForumError::forbidden(
            "Forum topic read requires an authenticated user",
        ));
    }
    Ok((
        ForumTopicAudienceViewer::for_owner_command(security.clone(), None)?,
        None,
    ))
}

struct BoundCategoryReadModel {
    owner: forum_category::Model,
    canonical: ForumTaxonomyCategorySnapshot,
    parent_id: Option<Uuid>,
}

#[derive(Clone, Copy)]
struct CategoryCursor {
    position: i32,
    id: Uuid,
}

fn encode_category_cursor(position: i32, id: Uuid) -> String {
    format!("{CATEGORY_CURSOR_VERSION}:{position}:{id}")
}

fn decode_category_cursor(value: &str) -> ForumResult<CategoryCursor> {
    let mut parts = value.splitn(3, ':');
    if parts.next() != Some(CATEGORY_CURSOR_VERSION) {
        return Err(invalid_category_cursor());
    }
    let position = parts
        .next()
        .and_then(|value| value.parse().ok())
        .ok_or_else(invalid_category_cursor)?;
    let id = parts
        .next()
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or_else(invalid_category_cursor)?;
    Ok(CategoryCursor { position, id })
}

fn invalid_category_cursor() -> ForumError {
    ForumError::Validation("Invalid category cursor".to_string())
}

#[derive(Clone, Copy)]
struct ReplyCursor {
    position: i64,
    id: Uuid,
}

fn encode_reply_cursor(reply: &forum_reply::Model) -> String {
    format!("{REPLY_CURSOR_VERSION}:{}:{}", reply.position, reply.id)
}

fn decode_reply_cursor(value: &str) -> ForumResult<ReplyCursor> {
    let mut parts = value.splitn(3, ':');
    if parts.next() != Some(REPLY_CURSOR_VERSION) {
        return Err(invalid_cursor("reply"));
    }
    let position = parts
        .next()
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| invalid_cursor("reply"))?;
    let id = parts
        .next()
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or_else(|| invalid_cursor("reply"))?;
    Ok(ReplyCursor { position, id })
}

fn invalid_cursor(kind: &str) -> ForumError {
    ForumError::Validation(format!("Invalid {kind} cursor"))
}

fn normalized_locale(locale: Option<&str>) -> ForumResult<String> {
    normalize_locale_code(locale.unwrap_or(PLATFORM_FALLBACK_LOCALE))
        .ok_or_else(|| ForumError::Validation("Invalid locale".to_string()))
}

fn normalized_optional_locale(locale: Option<&str>) -> ForumResult<Option<String>> {
    locale
        .map(|value| {
            normalize_locale_code(value)
                .ok_or_else(|| ForumError::Validation("Invalid fallback locale".to_string()))
        })
        .transpose()
}

fn unread_parameter(backend: DatabaseBackend, index: usize) -> ForumResult<String> {
    match backend {
        DatabaseBackend::Postgres => Ok(format!("${index}")),
        DatabaseBackend::Sqlite => Ok("?".to_owned()),
        other => Err(ForumError::Validation(format!(
            "Forum unread projection does not support database backend {other:?}"
        ))),
    }
}

fn unread_topic_condition(backend: DatabaseBackend, user_id: Uuid) -> ForumResult<Condition> {
    let [user_1, user_2, user_3, user_4] = [
        unread_parameter(backend, 1)?,
        unread_parameter(backend, 2)?,
        unread_parameter(backend, 3)?,
        unread_parameter(backend, 4)?,
    ];
    Ok(Condition::all().add(Expr::cust_with_values(
        format!(
            r#"
(
NOT EXISTS (
    SELECT 1
    FROM forum_topic_read_states state
    WHERE state.tenant_id = forum_topics.tenant_id
      AND state.topic_id = forum_topics.id
      AND state.user_id = {user_1}
)
OR EXISTS (
    SELECT 1
    FROM forum_replies reply
    WHERE reply.tenant_id = forum_topics.tenant_id
      AND reply.topic_id = forum_topics.id
      AND reply.status = 'approved'
      AND (
          reply.position > COALESCE((
              SELECT state.last_read_position
              FROM forum_topic_read_states state
              WHERE state.tenant_id = forum_topics.tenant_id
                AND state.topic_id = forum_topics.id
                AND state.user_id = {user_2}
          ), 0)
          OR EXISTS (
              SELECT 1
              FROM forum_topic_read_states state
              WHERE state.tenant_id = forum_topics.tenant_id
                AND state.topic_id = forum_topics.id
                AND state.user_id = {user_3}
                AND reply.updated_at > state.updated_at
          )
      )
)
OR EXISTS (
    SELECT 1
    FROM forum_topic_revisions revision
    WHERE revision.tenant_id = forum_topics.tenant_id
      AND revision.topic_id = forum_topics.id
      AND revision.id > COALESCE((
          SELECT state.last_read_revision
          FROM forum_topic_read_states state
          WHERE state.tenant_id = forum_topics.tenant_id
            AND state.topic_id = forum_topics.id
            AND state.user_id = {user_4}
      ), 0)
)
)
"#
        ),
        vec![
            sea_orm::Value::from(user_id),
            sea_orm::Value::from(user_id),
            sea_orm::Value::from(user_id),
            sea_orm::Value::from(user_id),
        ],
    )))
}

// Statement::from_sql_and_values preserves raw SQL verbatim. Bind the
// selected backend's syntax instead of relying on SQLite's question marks
// to be rewritten by the PostgreSQL driver.
fn unread_summary_statement(
    backend: DatabaseBackend,
    storage: rustok_api::StorageScope,
    user_id: Uuid,
    topic_ids: &[Uuid],
) -> ForumResult<Statement> {
    let user_parameter = unread_parameter(backend, 1)?;
    let binding_parameter = unread_parameter(backend, 2)?;
    let placeholders = (3..topic_ids.len() + 3)
        .map(|index| unread_parameter(backend, index))
        .collect::<ForumResult<Vec<_>>>()?
        .join(", ");
    let sql = format!(
        r#"
SELECT
    topic.id AS topic_id,
    state.user_id AS state_user_id,
    COALESCE(state.last_read_position, 0) AS last_read_position,
    COALESCE(state.last_read_revision, 0) AS last_read_revision,
    COUNT(DISTINCT unread_reply.id) AS unread_count,
    COUNT(DISTINCT unread_revision.id) AS unread_revision_count
FROM forum_topics topic
LEFT JOIN forum_topic_read_states state
  ON state.tenant_id = topic.tenant_id
 AND state.topic_id = topic.id
 AND state.user_id = {user_parameter}
LEFT JOIN forum_replies unread_reply
  ON unread_reply.tenant_id = topic.tenant_id
 AND unread_reply.topic_id = topic.id
 AND unread_reply.status = 'approved'
 AND (
      unread_reply.position > COALESCE(state.last_read_position, 0)
      OR unread_reply.updated_at > state.updated_at
 )
LEFT JOIN forum_topic_revisions unread_revision
  ON unread_revision.tenant_id = topic.tenant_id
 AND unread_revision.topic_id = topic.id
 AND unread_revision.id > COALESCE(state.last_read_revision, 0)
WHERE topic.tenant_id = {binding_parameter}
  AND topic.deleted_at IS NULL
  AND topic.id IN ({placeholders})
GROUP BY
    topic.id,
    state.user_id,
    state.last_read_position,
    state.last_read_revision
"#,
    );
    let mut values = Vec::<Value>::with_capacity(topic_ids.len() + 2);
    values.push(user_id.into());
    values.push(storage.for_adapter().into());
    for topic_id in topic_ids {
        values.push((*topic_id).into());
    }

    Ok(Statement::from_sql_and_values(backend, sql, values))
}

async fn topic_unread_summaries(
    db: &DatabaseConnection,
    storage: rustok_api::StorageScope,
    user_id: Uuid,
    topic_ids: &[Uuid],
) -> ForumResult<HashMap<Uuid, TopicUnreadSummaryReadModel>> {
    if topic_ids.is_empty() {
        return Ok(HashMap::new());
    }

    let rows = db
        .query_all_raw(unread_summary_statement(
            db.get_database_backend(),
            storage,
            user_id,
            topic_ids,
        )?)
        .await?;
    let mut summaries = HashMap::with_capacity(rows.len());
    for row in rows {
        let topic_id = row.try_get::<Uuid>("", "topic_id")?;
        let read_state_explicit = row.try_get::<Option<Uuid>>("", "state_user_id")?.is_some();
        let last_read_position = row.try_get::<i64>("", "last_read_position")?;
        let last_read_revision = row.try_get::<i64>("", "last_read_revision")?;
        let unread_count = row.try_get::<i64>("", "unread_count")?;
        let unread_revision_count = row.try_get::<i64>("", "unread_revision_count")?;
        let has_unread_topic_revision = unread_revision_count > 0;
        summaries.insert(
            topic_id,
            TopicUnreadSummaryReadModel {
                topic_id,
                read_state_explicit,
                last_read_position,
                last_read_revision,
                unread_count,
                has_unread_topic_revision,
                is_unread: !read_state_explicit || unread_count > 0 || has_unread_topic_revision,
            },
        );
    }
    Ok(summaries)
}

async fn topic_translations_by_id(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    ids: &[Uuid],
) -> ForumResult<HashMap<Uuid, Vec<forum_topic_translation::Model>>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = forum_topic_translation::Entity::find()
        .filter(forum_topic_translation::Column::TenantId.eq(tenant_id))
        .filter(forum_topic_translation::Column::TopicId.is_in(ids.to_vec()))
        .all(db)
        .await?;
    Ok(group_by(rows, |row| row.topic_id))
}

async fn reply_bodies_by_id(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    ids: &[Uuid],
) -> ForumResult<HashMap<Uuid, Vec<forum_reply_body::Model>>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = forum_reply_body::Entity::find()
        .filter(forum_reply_body::Column::TenantId.eq(tenant_id))
        .filter(forum_reply_body::Column::ReplyId.is_in(ids.to_vec()))
        .all(txn)
        .await?;
    Ok(group_by(rows, |row| row.reply_id))
}

async fn solution_ids_by_topic(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    ids: &[Uuid],
) -> ForumResult<HashMap<Uuid, Uuid>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    Ok(crate::services::storage_scope(tenant_id)?
        .rows::<forum_solution::Entity>()
        .filter(forum_solution::Column::TopicId.is_in(ids.to_vec()))
        .all(db)
        .await?
        .into_iter()
        .map(|solution| (solution.topic_id, solution.reply_id))
        .collect())
}

fn group_by<T, K>(rows: Vec<T>, key: impl Fn(&T) -> K) -> HashMap<K, Vec<T>>
where
    K: std::hash::Hash + Eq,
{
    let mut grouped = HashMap::new();
    for row in rows {
        grouped.entry(key(&row)).or_insert_with(Vec::new).push(row);
    }
    grouped
}

#[cfg(test)]
mod unread_sql_tests {
    use super::*;
    use sea_orm::QueryTrait;

    #[test]
    fn unread_summary_uses_backend_placeholders_and_exact_bound_order() {
        let tenant = Uuid::new_v4();
        let user = Uuid::new_v4();
        let topics = [Uuid::new_v4(), Uuid::new_v4()];
        let expected = vec![
            Value::from(user),
            Value::from(tenant),
            Value::from(topics[0]),
            Value::from(topics[1]),
        ];
        let pg = unread_summary_statement(
            DatabaseBackend::Postgres,
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            user,
            &topics,
        )
        .unwrap();
        assert!(pg.sql.contains("state.user_id = $1"));
        assert!(pg.sql.contains("topic.tenant_id = $2"));
        assert!(pg.sql.contains("topic.id IN ($3, $4)"));
        assert!(!pg.sql.contains('?'));
        assert_eq!(pg.values.unwrap().0, expected);
        let sqlite = unread_summary_statement(
            DatabaseBackend::Sqlite,
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            user,
            &topics,
        )
        .unwrap();
        assert!(sqlite.sql.contains("state.user_id = ?"));
        assert!(sqlite.sql.contains("topic.tenant_id = ?"));
        assert!(sqlite.sql.contains("topic.id IN (?, ?)"));
        assert_eq!(sqlite.values.unwrap().0, expected);
    }

    #[test]
    fn unread_filter_renumbers_bindings_after_the_tenant_predicate() {
        let tenant = Uuid::new_v4();
        let user = Uuid::new_v4();
        for backend in [DatabaseBackend::Postgres, DatabaseBackend::Sqlite] {
            let statement = forum_topic::Entity::find()
                .filter(forum_topic::Column::TenantId.eq(tenant))
                .filter(unread_topic_condition(backend, user).unwrap())
                .build(backend);
            if backend == DatabaseBackend::Postgres {
                assert!(!statement.sql.contains('?'));
                for index in 2..=5 {
                    assert!(statement.sql.contains(&format!("state.user_id = ${index}")));
                }
            } else {
                assert_eq!(statement.sql.matches("state.user_id = ?").count(), 4);
            }
            assert_eq!(
                statement.values.unwrap().0,
                vec![
                    Value::from(tenant),
                    Value::from(user),
                    Value::from(user),
                    Value::from(user),
                    Value::from(user)
                ]
            );
        }
    }
}
