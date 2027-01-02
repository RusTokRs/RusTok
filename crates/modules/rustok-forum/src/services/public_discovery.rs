use crate::ports::taxonomy::ForumTaxonomyPort;
use rustok_api::StorageScope;
use rustok_core::events::TransactionalEventBus;
use sea_orm::DatabaseConnection;
use std::sync::Arc;
use uuid::Uuid;

use crate::dto::{CategoryResponse, ReplyResponse, TopicResponse};
use crate::error::{ForumError, ForumResult};
use crate::state_machine::ReplyStatus;

use super::{
    ForumCategoryAudienceReadService, ForumReplyAudienceReadService, ForumSettingsProviders,
    ForumTopicAudienceReadService,
};

/// Canonical public discovery owner for cross-consumer surfaces such as SEO,
/// route resolution and Search projection materialization.
///
/// The owner deliberately exposes only the anonymous public decision. Content
/// requiring authentication, trust, Groups, explicit users, roles, inherited
/// category selectors, or an unavailable route channel is absent rather than
/// downgraded to a weaker public approximation.
pub struct ForumPublicDiscoveryService {
    categories: ForumCategoryAudienceReadService,
    topics: ForumTopicAudienceReadService,
    replies: ForumReplyAudienceReadService,
    settings: ForumSettingsProviders,
}

impl ForumPublicDiscoveryService {
    pub fn with_publication_locales(
        mut self,
        policy: Option<&rustok_api::SiteLocaleAdmission>,
    ) -> Self {
        self.categories = self.categories.with_publication_locales(policy);
        self.topics = self.topics.with_publication_locales(policy);
        self.replies = self.replies.with_publication_locales(policy);
        self
    }

    pub fn with_flex_runtime(mut self, runtime: Option<crate::ForumTopicFlexRuntime>) -> Self {
        self.topics = self.topics.with_flex_runtime(runtime);
        self
    }

    pub fn new(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        Self {
            categories: ForumCategoryAudienceReadService::new(db.clone()),
            topics: ForumTopicAudienceReadService::new(db.clone(), event_bus.clone()),
            replies: ForumReplyAudienceReadService::new(db, event_bus),
            settings: ForumSettingsProviders::default(),
        }
    }

    pub fn with_taxonomy_port(mut self, port: Arc<dyn ForumTaxonomyPort>) -> Self {
        self.categories = self.categories.with_taxonomy_port(port.clone());
        self.topics = self.topics.with_taxonomy_port(port.clone());
        self.replies = self.replies.with_taxonomy_port(port);
        self
    }

    pub fn with_settings_providers(mut self, settings: ForumSettingsProviders) -> Self {
        self.categories = self.categories.with_settings_providers(settings.clone());
        self.topics = self.topics.with_settings_providers(settings.clone());
        self.replies = self.replies.with_settings_providers(settings.clone());
        self.settings = settings;
        self
    }

    /// Call before public candidate enumeration (SEO bulk and Search ingestion)
    /// so a disabled tenant cannot leak raw identifiers through a cursor.
    pub async fn anonymous_reading_allowed(&self, storage: StorageScope) -> ForumResult<bool> {
        self.settings
            .anonymous_reading_allowed(storage.for_adapter())
            .await
    }

    /// Returns a category only when it is visible to an anonymous public
    /// consumer through the inherited base floor and every richer category
    /// audience layer.
    pub async fn get_public_category_with_locale_fallback(
        &self,
        storage: StorageScope,
        category_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> ForumResult<Option<CategoryResponse>> {
        match self
            .categories
            .get_public_storefront_visible_with_locale_fallback(
                storage,
                category_id,
                locale,
                fallback_locale,
            )
            .await
        {
            Ok(category) => Ok(Some(category)),
            Err(ForumError::CategoryNotFound(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Returns a topic only when the exact current public decision allows the
    /// topic for the supplied route channel. Closed, foreign, inherited-policy
    /// denied, topic-policy denied and route-channel denied targets are all
    /// represented by `None`.
    pub async fn get_public_topic_with_locale_fallback(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
    ) -> ForumResult<Option<TopicResponse>> {
        self.topics
            .get_public_storefront_visible_with_locale_fallback(
                storage,
                topic_id,
                locale,
                fallback_locale,
                channel_slug,
            )
            .await
    }

    /// Returns one reply only when its typed status is allowed and its parent
    /// topic is exactly visible to an anonymous public consumer. The reply body
    /// is loaded only after the parent decision succeeds.
    pub async fn get_public_reply_with_locale_fallback(
        &self,
        storage: StorageScope,
        reply_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
        statuses: Option<&[ReplyStatus]>,
    ) -> ForumResult<Option<ReplyResponse>> {
        self.replies
            .get_public_storefront_visible_with_locale_fallback(
                storage,
                reply_id,
                locale,
                fallback_locale,
                channel_slug,
                statuses,
            )
            .await
    }
}
