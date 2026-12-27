use std::collections::HashMap;

use sea_orm::DatabaseConnection;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use rustok_api::PortContext;
use rustok_core::SecurityContext;
use rustok_core::events::TransactionalEventBus;

use crate::audience::SharedForumAudienceFactsPort;
use crate::dto::{
    ListTopicsFilter, MAX_FORUM_READ_LIMIT, TopicListItem, TopicUnreadSummaryReadModel,
};
use crate::error::{ForumError, ForumResult};
use crate::services::engagement_mode::ForumSettingsProviders;
use crate::services::read_model::ForumReadModelService;
use crate::services::read_tracking::{
    ForumTopicReadState, ForumTopicReadStateService, ForumVisibilityScopedReadStateService,
};
use crate::services::topic_audience_list::{
    AdmittedTopicAudiencePage, ForumTopicAudienceListService, topic_list_changed,
};
use crate::services::topic_audience_visibility::ForumTopicAudienceViewer;
use crate::services::topic_visibility::ForumTopicVisibilityScope;

pub type ForumTopicUnreadSummary = TopicUnreadSummaryReadModel;

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ForumStorefrontUnreadTopic {
    pub topic: TopicListItem,
    pub read_state_explicit: bool,
    pub last_read_position: i64,
    pub last_read_revision: i64,
    pub unread_count: i64,
    pub has_unread_topic_revision: bool,
    pub is_unread: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ForumStorefrontUnreadTopicPage {
    pub items: Vec<ForumStorefrontUnreadTopic>,
    pub next_cursor: Option<String>,
}

/// Visibility-safe storefront composition over canonical Forum owner services.
pub struct ForumStorefrontReadStateService {
    flex_runtime: Option<crate::ForumTopicFlexRuntime>,
    db: DatabaseConnection,
    event_bus: TransactionalEventBus,
    audience_facts: Option<SharedForumAudienceFactsPort>,
    settings: ForumSettingsProviders,
    taxonomy_port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
}

impl ForumStorefrontReadStateService {
    pub fn with_flex_runtime(mut self, runtime: Option<crate::ForumTopicFlexRuntime>) -> Self {
        self.flex_runtime = runtime;
        self
    }

    pub fn new(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        Self::with_optional_audience_facts(db, event_bus, None)
    }

    pub fn with_audience_facts(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        audience_facts: SharedForumAudienceFactsPort,
    ) -> Self {
        Self::with_optional_audience_facts(db, event_bus, Some(audience_facts))
    }

    fn with_optional_audience_facts(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        audience_facts: Option<SharedForumAudienceFactsPort>,
    ) -> Self {
        Self {
            flex_runtime: None,
            db,
            event_bus,
            audience_facts,
            settings: ForumSettingsProviders::default(),
            taxonomy_port: std::sync::Arc::new(crate::NoopForumTaxonomyPort),
        }
    }

    pub fn with_taxonomy_port(
        mut self,
        port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
    ) -> Self {
        self.taxonomy_port = port;
        self
    }

    /// Applies tenant settings to every topic read this composition performs, so
    /// public unread lists follow the same list flags as the owner list services.
    pub fn with_settings_providers(mut self, settings: ForumSettingsProviders) -> Self {
        self.settings = settings;
        self
    }

    /// Enriches only exact authenticated audience-visible storefront topics.
    /// For `unread_only`, filter *after* both audience selection and the canonical
    /// unread aggregate, then page over the resulting unread sequence. The ordinary
    /// personalized feed still includes read topics with their read-state badges.
    pub async fn list_topics_with_unread_audience_visible(
        &self,
        storage: rustok_api::StorageScope,
        security: SecurityContext,
        context: PortContext,
        filter: ListTopicsFilter,
        fallback_locale: Option<&str>,
        unread_only: bool,
    ) -> ForumResult<ForumStorefrontUnreadTopicPage> {
        if !(1..=MAX_FORUM_READ_LIMIT).contains(&filter.per_page) {
            return Err(ForumError::Validation(format!(
                "Forum storefront unread page size must be between 1 and {MAX_FORUM_READ_LIMIT}"
            )));
        }
        let service = match self.audience_facts.clone() {
            Some(facts) => ForumTopicAudienceListService::with_audience_facts(
                self.db.clone(),
                self.event_bus.clone(),
                facts,
            ),
            None => ForumTopicAudienceListService::new(self.db.clone(), self.event_bus.clone()),
        }
        .with_flex_runtime(self.flex_runtime.clone())
        .with_taxonomy_port(self.taxonomy_port.clone())
        .with_settings_providers(self.settings.clone());
        if unread_only {
            return self
                .list_unread_topics(
                    storage,
                    security,
                    context,
                    filter,
                    fallback_locale,
                    &service,
                )
                .await;
        }
        let viewer = ForumTopicAudienceViewer::authenticated(security.clone(), context.clone())?;
        let scope = ForumTopicVisibilityScope::storefront_for_viewer(
            context.channel.as_deref(),
            viewer.is_authenticated(),
        )?;
        let AdmittedTopicAudiencePage { page, admissions } = service
            .list_authenticated_storefront_admitted(
                storage.for_adapter(),
                security.clone(),
                context,
                filter,
                fallback_locale,
            )
            .await?;
        let enriched = self
            .enrich_topics_with_unread(storage, security, page.items, page.next_cursor)
            .await?;
        service
            .recheck_admissions(storage.for_adapter(), &viewer, Some(&scope), &admissions)
            .await?;
        Ok(enriched)
    }

    async fn list_unread_topics(
        &self,
        storage: rustok_api::StorageScope,
        security: SecurityContext,
        context: PortContext,
        mut filter: ListTopicsFilter,
        fallback_locale: Option<&str>,
        service: &ForumTopicAudienceListService,
    ) -> ForumResult<ForumStorefrontUnreadTopicPage> {
        let requested = filter.per_page as usize;
        let mut items = Vec::with_capacity(requested);
        let mut selected_admissions = Vec::with_capacity(requested + 1);
        let viewer = ForumTopicAudienceViewer::authenticated(security.clone(), context.clone())?;
        let scope = ForumTopicVisibilityScope::storefront_for_viewer(
            context.channel.as_deref(),
            viewer.is_authenticated(),
        )?;
        // Start with just enough visible candidates for a dense unread page;
        // widen subsequent batches for sparse unread streams. An audience page
        // can contain no unread topics, so keep scanning instead of returning a
        // false empty state or a cursor from a read topic.
        filter.per_page = filter.per_page.saturating_add(1).min(MAX_FORUM_READ_LIMIT);
        loop {
            let AdmittedTopicAudiencePage { page, admissions } = service
                .list_authenticated_storefront_admitted(
                    storage.for_adapter(),
                    security.clone(),
                    context.clone(),
                    filter.clone(),
                    fallback_locale,
                )
                .await?;
            let next_candidate = page.next_cursor;
            let enriched = self
                .enrich_topics_with_unread(storage, security.clone(), page.items, None)
                .await?;
            for (item, admission) in enriched.items.into_iter().zip(admissions) {
                if !admission.matches_list_item(&item.topic) {
                    return Err(topic_list_changed());
                }
                if !item.is_unread {
                    continue;
                }
                if items
                    .iter()
                    .any(|selected: &ForumStorefrontUnreadTopic| selected.topic.id == item.topic.id)
                {
                    return Err(topic_list_changed());
                }
                selected_admissions.push(admission);
                if items.len() == requested {
                    // The lookahead is unread and authorized; the exposed cursor
                    // belongs to the last *returned* unread topic, never a read
                    // topic or a hidden audience candidate.
                    let next_cursor = items
                        .last()
                        .and_then(|last: &ForumStorefrontUnreadTopic| last.topic.sort_key)
                        .map(|key| key.encode())
                        .ok_or_else(|| {
                            ForumError::Validation(
                                "Forum unread topic page is missing its keyset position"
                                    .to_string(),
                            )
                        })?;
                    service
                        .recheck_admissions(
                            storage.for_adapter(),
                            &viewer,
                            Some(&scope),
                            &selected_admissions,
                        )
                        .await?;
                    return Ok(ForumStorefrontUnreadTopicPage {
                        items,
                        next_cursor: Some(next_cursor),
                    });
                }
                items.push(item);
            }
            match next_candidate {
                Some(after) => {
                    filter.after = Some(after);
                    filter.per_page = MAX_FORUM_READ_LIMIT;
                }
                None => {
                    service
                        .recheck_admissions(
                            storage.for_adapter(),
                            &viewer,
                            Some(&scope),
                            &selected_admissions,
                        )
                        .await?;
                    return Ok(ForumStorefrontUnreadTopicPage {
                        items,
                        next_cursor: None,
                    });
                }
            }
        }
    }

    /// Compatibility composition for consumers that have not yet supplied an
    /// exact richer-audience context. New authenticated public transports must
    /// use `list_topics_with_unread_audience_visible`.
    pub async fn list_topics_with_unread(
        &self,
        storage: rustok_api::StorageScope,
        security: SecurityContext,
        filter: ListTopicsFilter,
        fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
    ) -> ForumResult<ForumStorefrontUnreadTopicPage> {
        if !(1..=MAX_FORUM_READ_LIMIT).contains(&filter.per_page) {
            return Err(ForumError::Validation(format!(
                "Forum storefront unread page size must be between 1 and {MAX_FORUM_READ_LIMIT}"
            )));
        }
        let viewer = ForumTopicAudienceViewer::for_owner_command(security.clone(), None)?;
        let scope = ForumTopicVisibilityScope::storefront_for_viewer(
            channel_slug,
            viewer.is_authenticated(),
        )?;
        let service = ForumTopicAudienceListService::new(self.db.clone(), self.event_bus.clone())
            .with_flex_runtime(self.flex_runtime.clone())
            .with_taxonomy_port(self.taxonomy_port.clone())
            .with_settings_providers(self.settings.clone());
        let AdmittedTopicAudiencePage { page, admissions } = service
            .list_contextless_storefront_admitted(
                storage.for_adapter(),
                security.clone(),
                filter,
                fallback_locale,
                channel_slug,
            )
            .await?;
        let enriched = self
            .enrich_topics_with_unread(storage, security, page.items, page.next_cursor)
            .await?;
        service
            .recheck_admissions(storage.for_adapter(), &viewer, Some(&scope), &admissions)
            .await?;
        Ok(enriched)
    }

    async fn enrich_topics_with_unread(
        &self,
        storage: rustok_api::StorageScope,
        security: SecurityContext,
        topics: Vec<TopicListItem>,
        next_cursor: Option<String>,
    ) -> ForumResult<ForumStorefrontUnreadTopicPage> {
        let summaries = ForumReadModelService::new(self.db.clone())
            .with_taxonomy_port(self.taxonomy_port.clone())
            .summarize_admitted_topic_ids(
                storage,
                security,
                topics.iter().map(|topic| topic.id).collect(),
            )
            .await?
            .into_iter()
            .map(|summary| (summary.topic_id, summary))
            .collect::<HashMap<_, _>>();
        let items = topics
            .into_iter()
            .map(|topic| {
                let summary = summaries.get(&topic.id).copied().ok_or_else(|| {
                    ForumError::Internal(rustok_core::Error::External(
                        "Forum storefront unread summary is unavailable".to_string(),
                    ))
                })?;
                Ok(ForumStorefrontUnreadTopic {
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

        Ok(ForumStorefrontUnreadTopicPage { items, next_cursor })
    }

    /// Rechecks the exact richer audience decision before marking the latest
    /// approved reply position and immutable topic revision observed by the owner.
    pub async fn mark_topic_read_current_audience_visible(
        &self,
        storage: rustok_api::StorageScope,
        topic_id: Uuid,
        security: SecurityContext,
        context: PortContext,
        _fallback_locale: Option<&str>,
    ) -> ForumResult<ForumTopicReadState> {
        let service = match self.audience_facts.clone() {
            Some(facts) => {
                ForumVisibilityScopedReadStateService::with_audience_facts(self.db.clone(), facts)
            }
            None => ForumVisibilityScopedReadStateService::new(self.db.clone()),
        }
        .with_taxonomy_port(self.taxonomy_port.clone());
        service
            .mark_topic_read_current_with_audience_context(storage, topic_id, security, context)
            .await
    }

    /// Compatibility path for consumers not yet migrated to richer audience
    /// composition. New public transports must use
    /// `mark_topic_read_current_audience_visible`.
    pub async fn mark_topic_read_current_visible(
        &self,
        storage: rustok_api::StorageScope,
        topic_id: Uuid,
        security: SecurityContext,
        _locale: &str,
        _fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
    ) -> ForumResult<ForumTopicReadState> {
        ForumTopicReadStateService::new(self.db.clone())
            .mark_topic_read_current_storefront_visible(storage, topic_id, security, channel_slug)
            .await
    }
}

impl ForumStorefrontReadStateService {
    /// Marks one bounded raw page from the current exact-visible category subtree.
    pub async fn mark_category_read_audience_visible(
        &self,
        storage: rustok_api::StorageScope,
        category_id: Uuid,
        security: SecurityContext,
        context: PortContext,
        input: crate::services::read_tracking::MarkForumTopicsReadBatchInput,
    ) -> ForumResult<crate::services::read_tracking::MarkForumTopicsReadBatchResult> {
        let service = match self.audience_facts.clone() {
            Some(facts) => {
                crate::services::read_tracking::ForumVisibilityScopedReadStateService::with_audience_facts(
                    self.db.clone(),
                    facts,
                )
            }
            None => crate::services::read_tracking::ForumVisibilityScopedReadStateService::new(
                self.db.clone(),
            ),
        }.with_taxonomy_port(self.taxonomy_port.clone());
        service
            .mark_category_read_with_audience_context(
                storage,
                category_id,
                security,
                context,
                input,
            )
            .await
    }

    /// Marks one bounded raw page from the current exact-visible tenant scope.
    pub async fn mark_all_read_audience_visible(
        &self,
        storage: rustok_api::StorageScope,
        security: SecurityContext,
        context: PortContext,
        input: crate::services::read_tracking::MarkForumTopicsReadBatchInput,
    ) -> ForumResult<crate::services::read_tracking::MarkForumTopicsReadBatchResult> {
        let service = match self.audience_facts.clone() {
            Some(facts) => {
                crate::services::read_tracking::ForumVisibilityScopedReadStateService::with_audience_facts(
                    self.db.clone(),
                    facts,
                )
            }
            None => crate::services::read_tracking::ForumVisibilityScopedReadStateService::new(
                self.db.clone(),
            ),
        }.with_taxonomy_port(self.taxonomy_port.clone());
        service
            .mark_all_read_with_audience_context(storage, security, context, input)
            .await
    }
}
