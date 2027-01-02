use rustok_api::StorageScope;
use std::collections::HashMap;

use sea_orm::DatabaseConnection;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use rustok_api::{Action, PortContext, Resource};
use rustok_core::SecurityContext;
use rustok_core::events::TransactionalEventBus;

use crate::audience::SharedForumAudienceFactsPort;
use crate::dto::{
    ListTopicsFilter, MAX_FORUM_READ_LIMIT, TopicListItem, TopicReadModel, TopicUnreadCursorPage,
    TopicUnreadCursorQuery, TopicUnreadReadModel, TopicUnreadSummaryReadModel,
    bounded_forum_read_limit,
};
use crate::error::{ForumError, ForumResult};

use super::engagement_mode::ForumSettingsProviders;
use super::rbac::enforce_scope;
use super::topic_audience_visibility::{
    ForumTopicAudienceViewer, ForumTopicAudienceVisibilityService, TopicReadAdmission,
};
use super::topic_facade::TopicService;
use super::topic_visibility::ForumTopicVisibilityScope;
use crate::ForumReadModelService;

const FORUM_TOPIC_AUDIENCE_SCAN_PAGE_SIZE: u64 = MAX_FORUM_READ_LIMIT;

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ForumTopicAudiencePage {
    pub items: Vec<TopicListItem>,
    pub next_cursor: Option<String>,
}

/// Private, request-local proof for a hydrated page. The final admission, when
/// present beyond items.len(), is the visible lookahead behind its cursor.
pub(super) struct AdmittedTopicAudiencePage {
    pub(super) page: ForumTopicAudiencePage,
    pub(super) admissions: Vec<TopicReadAdmission>,
}

/// Which read contract a topic-list scan enforces.
///
/// Both variants share one bounded keyset scan. They differ only in the base candidate
/// query and in the per-topic predicate, so the owner and storefront paths cannot drift
/// in how they page or count visible topics.
#[derive(Clone, Copy)]
enum TopicListAudience<'a> {
    /// Storefront contract: open topics, route channel, and every audience layer.
    Storefront { channel_slug: Option<&'a str> },
    /// Owner/admin contract: every status, the inherited category floor, and every
    /// audience layer. Channel visibility is not part of the owner read.
    Owner,
}

/// Exact topic-list owner over the canonical base visibility query and every persisted
/// category/topic audience layer.
///
/// The owner scans the base candidate set in bounded database pages, applies the richer
/// decision before output pagination, and derives `items` and the next cursor from the
/// same allowed sequence. This prevents hidden topics from producing sparse pages or
/// leaking through a pre-audience count.
pub struct ForumTopicAudienceListService {
    db: DatabaseConnection,
    settings: ForumSettingsProviders,
    topic_service: TopicService,
    visibility: ForumTopicAudienceVisibilityService,
}

impl ForumTopicAudienceListService {
    pub fn with_list_publication(
        mut self,
        policy: Option<&rustok_api::SiteLocaleAdmission>,
    ) -> Self {
        self.topic_service = self.topic_service.with_list_publication(policy);
        self
    }

    pub fn with_flex_runtime(mut self, runtime: Option<crate::ForumTopicFlexRuntime>) -> Self {
        self.topic_service = self.topic_service.with_flex_runtime(runtime);
        self
    }

    pub fn new(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        Self::with_optional_audience_facts(db, event_bus, None)
    }

    pub fn with_audience_facts(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        facts_port: SharedForumAudienceFactsPort,
    ) -> Self {
        Self::with_optional_audience_facts(db, event_bus, Some(facts_port))
    }

    /// Applies tenant settings (for example `show_locked_topics_in_lists`) to the
    /// base topic read path, so the audience-aware list honours the same flags as
    /// the plain list.
    pub fn with_taxonomy_port(
        mut self,
        port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
    ) -> Self {
        self.topic_service = self.topic_service.with_taxonomy_port(port.clone());
        self.visibility = self.visibility.with_taxonomy_port(port);
        self
    }

    pub fn with_settings_providers(mut self, settings: ForumSettingsProviders) -> Self {
        self.settings = settings.clone();
        self.topic_service = self.topic_service.with_settings_providers(settings.clone());
        self.visibility = self.visibility.with_settings_providers(settings);
        self
    }

    fn with_optional_audience_facts(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        facts_port: Option<SharedForumAudienceFactsPort>,
    ) -> Self {
        Self {
            db: db.clone(),
            settings: ForumSettingsProviders::default(),
            topic_service: TopicService::new(db.clone(), event_bus),
            visibility: ForumTopicAudienceVisibilityService::new(db, facts_port),
        }
    }

    pub async fn list_public_storefront_visible_with_locale_fallback(
        &self,
        storage: StorageScope,
        filter: ListTopicsFilter,
        fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
    ) -> ForumResult<ForumTopicAudiencePage> {
        self.list_visible(
            storage,
            SecurityContext::public_read(),
            ForumTopicAudienceViewer::public(),
            filter,
            fallback_locale,
            TopicListAudience::Storefront { channel_slug },
        )
        .await
    }

    pub async fn list_authenticated_storefront_visible_with_audience_context(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        context: PortContext,
        filter: ListTopicsFilter,
        fallback_locale: Option<&str>,
    ) -> ForumResult<ForumTopicAudiencePage> {
        Ok(self
            .list_authenticated_storefront_admitted(
                storage,
                security,
                context,
                filter,
                fallback_locale,
            )
            .await?
            .page)
    }

    pub(super) async fn list_authenticated_storefront_admitted(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        context: PortContext,
        mut filter: ListTopicsFilter,
        fallback_locale: Option<&str>,
    ) -> ForumResult<AdmittedTopicAudiencePage> {
        enforce_scope(&security, Resource::ForumTopics, Action::List)?;
        let locale = context.locale.trim().to_string();
        if locale.is_empty() {
            return Err(ForumError::Validation(
                "Forum topic audience list context locale is unavailable".to_string(),
            ));
        }
        let channel_slug = context.channel.clone();
        let viewer = ForumTopicAudienceViewer::authenticated(security.clone(), context)?;
        filter.locale = Some(locale);
        self.list_visible_admitted(
            storage,
            security,
            viewer,
            filter,
            fallback_locale,
            TopicListAudience::Storefront {
                channel_slug: channel_slug.as_deref(),
            },
        )
        .await
    }

    /// Compatibility callers without transport context still enforce the complete
    /// storefront audience using only local facts; missing owner facts deny.
    pub(super) async fn list_contextless_storefront_admitted(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        filter: ListTopicsFilter,
        fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
    ) -> ForumResult<AdmittedTopicAudiencePage> {
        let viewer = ForumTopicAudienceViewer::for_owner_command(security.clone(), None)?;
        self.list_visible_admitted(
            storage,
            security,
            viewer,
            filter,
            fallback_locale,
            TopicListAudience::Storefront { channel_slug },
        )
        .await
    }

    /// Exact authenticated owner/admin topic list. The effective locale comes from the
    /// validated caller context and overrides any locale in the filter so the page and the
    /// audience facts always describe the same request.
    pub async fn list_authenticated_owner_visible_with_audience_context(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        context: PortContext,
        mut filter: ListTopicsFilter,
        fallback_locale: Option<&str>,
    ) -> ForumResult<ForumTopicAudiencePage> {
        enforce_scope(&security, Resource::ForumTopics, Action::List)?;
        let locale = context.locale.trim().to_string();
        if locale.is_empty() {
            return Err(ForumError::Validation(
                "Forum topic audience list context locale is unavailable".to_string(),
            ));
        }
        let viewer = ForumTopicAudienceViewer::authenticated(security.clone(), context)?;
        filter.locale = Some(locale);
        self.list_visible(
            storage,
            security,
            viewer,
            filter,
            fallback_locale,
            TopicListAudience::Owner,
        )
        .await
    }

    /// Owner-visible unread projection. The audience list selects the exact
    /// authorized topic sequence first; unread summaries are attached afterward.
    /// When unread_only is enabled, bounded visible batches are scanned until a
    /// full unread page plus one authorized unread lookahead is found.
    pub async fn list_authenticated_owner_visible_with_unread_audience_context(
        &self,
        storage: rustok_api::StorageScope,
        security: SecurityContext,
        context: PortContext,
        query: TopicUnreadCursorQuery,
        fallback_locale: Option<&str>,
    ) -> ForumResult<TopicUnreadCursorPage> {
        enforce_scope(&security, Resource::ForumTopics, Action::List)?;
        if security.user_id.is_none() {
            return Err(ForumError::forbidden(
                "Authenticated user context is required for the topic unread projection",
            ));
        }
        let locale = context.locale.trim().to_string();
        if locale.is_empty() {
            return Err(ForumError::Validation(
                "Forum topic unread list context locale is unavailable".to_string(),
            ));
        }
        let fallback_locale = fallback_locale
            .map(str::to_string)
            .or_else(|| query.fallback_locale.clone());
        let requested = bounded_forum_read_limit(query.limit);
        let mut filter = ListTopicsFilter {
            search: None,
            order: crate::ForumTopicListOrder::Latest,
            solved_only: false,
            tag_id: None,
            category_id: query.category_id,
            status: query.status,
            locale: Some(locale.clone()),
            after: query.cursor.clone(),
            per_page: requested,
        };
        let viewer = ForumTopicAudienceViewer::authenticated(security.clone(), context)?;
        self.visibility.validate_viewer_context(storage, &viewer)?;
        let read_model = ForumReadModelService::new(self.db.clone())
            .with_settings_providers(self.settings.clone());

        if !query.unread_only {
            let AdmittedTopicAudiencePage { page, admissions } = self
                .list_visible_admitted(
                    storage,
                    security.clone(),
                    viewer.clone(),
                    filter,
                    fallback_locale.as_deref(),
                    TopicListAudience::Owner,
                )
                .await?;
            let topic_ids = page.items.iter().map(|topic| topic.id).collect::<Vec<_>>();
            let summaries = read_model
                .summarize_admitted_topic_ids(storage, security.clone(), topic_ids.clone())
                .await?;
            let topics = read_model
                .materialize_topic_ids_for_audience(
                    storage.for_adapter(),
                    security,
                    &topic_ids,
                    &locale,
                    fallback_locale.as_deref(),
                )
                .await?;
            self.recheck_read_models(&topics, &admissions)?;
            self.recheck_admissions(storage, &viewer, None, &admissions)
                .await?;
            return Ok(TopicUnreadCursorPage {
                items: combine_unread_topic_models(topics, summaries)?,
                has_more: page.next_cursor.is_some(),
                next_cursor: page.next_cursor,
            });
        }

        filter.per_page = MAX_FORUM_READ_LIMIT;
        let mut candidate_after = filter.after.clone();
        let mut selected: Vec<(Uuid, TopicUnreadSummaryReadModel, String)> =
            Vec::with_capacity(requested as usize);
        let mut next_cursor = None;
        let mut has_more = false;
        let mut selected_admissions = Vec::with_capacity(requested as usize + 1);

        'scan: loop {
            let mut candidate_filter = filter.clone();
            candidate_filter.after = candidate_after.clone();
            let AdmittedTopicAudiencePage { page, admissions } = self
                .list_visible_admitted(
                    storage,
                    security.clone(),
                    viewer.clone(),
                    candidate_filter,
                    fallback_locale.as_deref(),
                    TopicListAudience::Owner,
                )
                .await?;
            if page.items.is_empty() {
                break;
            }

            let topic_ids = page.items.iter().map(|topic| topic.id).collect::<Vec<_>>();
            let summaries = read_model
                .summarize_admitted_topic_ids(storage, security.clone(), topic_ids)
                .await?;
            let mut summaries_by_id = summaries
                .into_iter()
                .map(|summary| (summary.topic_id, summary))
                .collect::<HashMap<_, _>>();

            for (topic, admission) in page.items.into_iter().zip(admissions) {
                let summary = summaries_by_id.remove(&topic.id).ok_or_else(|| {
                    ForumError::Validation(
                        "Forum topic unread summary is missing for an authorized topic".to_string(),
                    )
                })?;
                if !summary.is_unread {
                    continue;
                }
                if selected.iter().any(|(id, _, _)| *id == topic.id) {
                    return Err(topic_list_changed());
                }
                selected_admissions.push(admission);
                if selected.len() == requested as usize {
                    next_cursor = selected.last().map(|(_, _, cursor)| cursor.clone());
                    if next_cursor.is_none() {
                        return Err(ForumError::Validation(
                            "Forum unread topic page is missing its keyset position".to_string(),
                        ));
                    }
                    has_more = true;
                    break 'scan;
                }
                let cursor = topic.sort_key.map(|key| key.encode()).ok_or_else(|| {
                    ForumError::Validation(
                        "Forum unread topic page is missing its keyset position".to_string(),
                    )
                })?;
                selected.push((topic.id, summary, cursor));
            }

            match page.next_cursor {
                Some(cursor) => candidate_after = Some(cursor),
                None => break,
            }
        }

        let topic_ids = selected
            .iter()
            .map(|(topic_id, _, _)| *topic_id)
            .collect::<Vec<_>>();
        let summaries = selected
            .iter()
            .map(|(_, summary, _)| *summary)
            .collect::<Vec<_>>();
        let topics = read_model
            .materialize_topic_ids_for_audience(
                storage.for_adapter(),
                security,
                &topic_ids,
                &locale,
                fallback_locale.as_deref(),
            )
            .await?;

        self.recheck_read_models(&topics, &selected_admissions)?;
        self.recheck_admissions(storage, &viewer, None, &selected_admissions)
            .await?;
        Ok(TopicUnreadCursorPage {
            items: combine_unread_topic_models(topics, summaries)?,
            next_cursor,
            has_more,
        })
    }

    fn recheck_read_models(
        &self,
        topics: &[TopicReadModel],
        admissions: &[TopicReadAdmission],
    ) -> ForumResult<()> {
        if topics.len() > admissions.len()
            || topics
                .iter()
                .zip(admissions)
                .any(|(topic, admission)| !admission.matches_read_model(topic))
        {
            return Err(topic_list_changed());
        }
        Ok(())
    }

    pub(super) async fn recheck_admissions(
        &self,
        storage: StorageScope,
        viewer: &ForumTopicAudienceViewer,
        scope: Option<&ForumTopicVisibilityScope>,
        admissions: &[TopicReadAdmission],
    ) -> ForumResult<()> {
        for admission in admissions {
            if !self
                .visibility
                .exact_read_still_current(storage, admission, scope, viewer)
                .await?
            {
                return Err(topic_list_changed());
            }
        }
        Ok(())
    }

    async fn list_visible(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        viewer: ForumTopicAudienceViewer,
        filter: ListTopicsFilter,
        fallback_locale: Option<&str>,
        audience: TopicListAudience<'_>,
    ) -> ForumResult<ForumTopicAudiencePage> {
        Ok(self
            .list_visible_admitted(storage, security, viewer, filter, fallback_locale, audience)
            .await?
            .page)
    }

    async fn list_visible_admitted(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        viewer: ForumTopicAudienceViewer,
        filter: ListTopicsFilter,
        fallback_locale: Option<&str>,
        audience: TopicListAudience<'_>,
    ) -> ForumResult<AdmittedTopicAudiencePage> {
        enforce_scope(&security, Resource::ForumTopics, Action::List)?;
        self.visibility.validate_viewer_context(storage, &viewer)?;
        if !(1..=MAX_FORUM_READ_LIMIT).contains(&filter.per_page) {
            return Err(ForumError::Validation(format!(
                "Forum topic audience page size must be between 1 and {MAX_FORUM_READ_LIMIT}"
            )));
        }
        let per_page = filter.per_page as usize;
        if matches!(audience, TopicListAudience::Storefront { .. })
            && !viewer.is_authenticated()
            && !self.visibility.anonymous_reading_allowed(storage).await?
        {
            return Ok(AdmittedTopicAudiencePage {
                page: ForumTopicAudiencePage {
                    items: Vec::new(),
                    next_cursor: None,
                },
                admissions: Vec::new(),
            });
        }
        let scope = match audience {
            TopicListAudience::Storefront { channel_slug } => {
                Some(ForumTopicVisibilityScope::storefront_for_viewer(
                    channel_slug,
                    viewer.is_authenticated(),
                )?)
            }
            TopicListAudience::Owner => None,
        };

        // Walk owner keyset batches from the cursor, keeping only topics the audience can
        // see. The cursor advances over scanned candidates; a page is closed only when one
        // more visible topic exists, so the last page never comes back empty.
        let mut items: Vec<TopicListItem> = Vec::with_capacity(per_page);
        let mut admissions = Vec::with_capacity(per_page + 1);
        let mut candidate_after = filter.after.clone();
        let mut has_more = false;
        'scan: loop {
            let mut candidate_filter = filter.clone();
            candidate_filter.after = candidate_after.clone();
            candidate_filter.per_page = FORUM_TOPIC_AUDIENCE_SCAN_PAGE_SIZE;

            let candidates = match audience {
                TopicListAudience::Storefront { channel_slug } => {
                    self.topic_service
                        .list_storefront_visible_with_locale_fallback(
                            storage,
                            security.clone(),
                            candidate_filter,
                            fallback_locale,
                            channel_slug,
                        )
                        .await?
                }
                TopicListAudience::Owner => {
                    self.topic_service
                        .list_with_locale_fallback(
                            storage,
                            security.clone(),
                            candidate_filter,
                            fallback_locale,
                        )
                        .await?
                }
            };

            if candidates.items.is_empty() {
                break;
            }

            for topic in candidates.items {
                let Some(admission) = self
                    .visibility
                    .admit_exact_read(storage, topic.id, scope.as_ref(), &viewer)
                    .await?
                else {
                    continue;
                };
                if !admission.matches_list_item(&topic)
                    || items.iter().any(|item| item.id == topic.id)
                {
                    return Err(topic_list_changed());
                }
                admissions.push(admission);
                if items.len() == per_page {
                    has_more = true;
                    break 'scan;
                }
                items.push(topic);
            }

            match candidates.next_cursor {
                Some(cursor) => candidate_after = Some(cursor),
                None => break,
            }
        }

        let next_cursor = if has_more {
            items
                .last()
                .and_then(|topic| topic.sort_key)
                .map(|key| key.encode())
        } else {
            None
        };

        self.recheck_admissions(storage, &viewer, scope.as_ref(), &admissions)
            .await?;
        Ok(AdmittedTopicAudiencePage {
            page: ForumTopicAudiencePage { items, next_cursor },
            admissions,
        })
    }
}

pub(super) fn topic_list_changed() -> ForumError {
    ForumError::Validation("Forum topic audience changed during list read; retry the page".into())
}

fn combine_unread_topic_models(
    topics: Vec<TopicReadModel>,
    summaries: Vec<TopicUnreadSummaryReadModel>,
) -> ForumResult<Vec<TopicUnreadReadModel>> {
    if topics.len() != summaries.len() {
        return Err(ForumError::Validation(
            "Forum topic and unread summary pages have different lengths".to_string(),
        ));
    }
    topics
        .into_iter()
        .zip(summaries)
        .map(|(topic, summary)| {
            if topic.id != summary.topic_id {
                return Err(ForumError::Validation(
                    "Forum topic and unread summary ordering does not match".to_string(),
                ));
            }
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
        .collect()
}
