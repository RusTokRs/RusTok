use rustok_api::StorageScope;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use rustok_api::{Action, PortContext, Resource};
use rustok_core::SecurityContext;
use rustok_core::events::TransactionalEventBus;

use crate::audience::SharedForumAudienceFactsPort;
use crate::dto::TopicResponse;
use crate::error::{ForumError, ForumResult};

use super::engagement_mode::ForumSettingsProviders;
use super::rbac::enforce_scope;
use super::topic_audience_visibility::{
    ForumTopicAudienceViewer, ForumTopicAudienceVisibilityService,
};
use super::topic_facade::TopicService;
use super::topic_visibility::ForumTopicVisibilityScope;

/// Exact storefront topic read composition over the canonical topic owner and
/// every persisted category/topic audience layer.
///
/// Public reads require no optional owner facts. Authenticated reads accept one
/// exact read-only `PortContext`; tenant, actor, locale, route channel, deadline,
/// and claims are therefore supplied by the caller rather than reconstructed
/// from request DTOs inside the Forum owner.
pub struct ForumTopicAudienceReadService {
    topic_service: TopicService,
    visibility: ForumTopicAudienceVisibilityService,
    publication: Option<rustok_api::SiteLocaleAdmission>,
}

impl ForumTopicAudienceReadService {
    /// Selected public delivery only; independent owner and authoring reads
    /// keep their full saved translation inventory.
    pub fn with_publication_locales(
        mut self,
        policy: Option<&rustok_api::SiteLocaleAdmission>,
    ) -> Self {
        self.publication = policy.cloned();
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

    pub fn with_taxonomy_port(
        mut self,
        port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
    ) -> Self {
        self.topic_service = self.topic_service.with_taxonomy_port(port.clone());
        self.visibility = self.visibility.with_taxonomy_port(port);
        self
    }

    pub fn with_settings_providers(mut self, settings: ForumSettingsProviders) -> Self {
        self.visibility = self.visibility.with_settings_providers(settings);
        self
    }

    fn with_optional_audience_facts(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        facts_port: Option<SharedForumAudienceFactsPort>,
    ) -> Self {
        Self {
            topic_service: TopicService::new(db.clone(), event_bus),
            visibility: ForumTopicAudienceVisibilityService::new(db, facts_port),
            publication: None,
        }
    }

    /// Exact public storefront read. Missing, closed, route-channel denied,
    /// category-denied, and richer-audience-denied topics all resolve as absent.
    pub async fn get_public_storefront_visible_with_locale_fallback(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
    ) -> ForumResult<Option<TopicResponse>> {
        let security = SecurityContext::public_read();
        let viewer = ForumTopicAudienceViewer::public();
        self.get_visible(
            storage,
            security,
            &viewer,
            topic_id,
            locale,
            fallback_locale,
            channel_slug,
        )
        .await
    }

    /// Exact authenticated storefront read. The effective locale and route
    /// channel come only from the validated caller context. A context whose
    /// tenant or actor differs from `security` fails before topic lookup or an
    /// optional facts-provider call.
    pub async fn get_authenticated_storefront_visible_with_audience_context(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        context: PortContext,
        topic_id: Uuid,
        fallback_locale: Option<&str>,
    ) -> ForumResult<Option<TopicResponse>> {
        enforce_scope(&security, Resource::ForumTopics, Action::Read)?;
        let locale = context.locale.trim().to_string();
        if locale.is_empty() {
            return Err(ForumError::Validation(
                "Forum topic audience read context locale is unavailable".to_string(),
            ));
        }
        let channel_slug = context.channel.clone();
        let viewer = ForumTopicAudienceViewer::authenticated(security.clone(), context)?;
        self.get_visible(
            storage,
            security,
            &viewer,
            topic_id,
            &locale,
            fallback_locale,
            channel_slug.as_deref(),
        )
        .await
    }

    /// Exact authenticated owner read for one selected topic.
    ///
    /// Owner reads keep closed and archived topics readable to authorized callers
    /// (no open-status or route-channel requirement), but the inherited category
    /// floor and every richer category/topic audience layer are enforced against the
    /// canonical topic whose content is returned. Missing and denied topics both
    /// resolve as `TopicNotFound` so the denial reason is not observable.
    pub async fn get_authenticated_owner_visible_with_audience_context(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        context: PortContext,
        topic_id: Uuid,
        fallback_locale: Option<&str>,
    ) -> ForumResult<TopicResponse> {
        enforce_scope(&security, Resource::ForumTopics, Action::Read)?;
        let locale = context.locale.trim().to_string();
        if locale.is_empty() {
            return Err(ForumError::Validation(
                "Forum topic audience read context locale is unavailable".to_string(),
            ));
        }
        let viewer = ForumTopicAudienceViewer::authenticated(security.clone(), context)?;
        self.visibility.validate_viewer_context(storage, &viewer)?;
        let resolution = self
            .topic_service
            .resolve_canonical_topic(storage, security.clone(), topic_id)
            .await?;
        let Some(admission) = self
            .visibility
            .admit_exact_read(storage, resolution.canonical_topic_id, None, &viewer)
            .await?
        else {
            return Err(ForumError::TopicNotFound(topic_id));
        };

        let (hydrated_resolution, topic) = self
            .topic_service
            .get_with_canonical_resolution_and_locale_fallback(
                storage,
                security,
                topic_id,
                &locale,
                fallback_locale,
            )
            .await?;
        if hydrated_resolution != resolution
            || !admission.matches_response(&topic)
            || !self
                .visibility
                .exact_read_still_current(storage, &admission, None, &viewer)
                .await?
        {
            return Err(ForumError::TopicNotFound(topic_id));
        }
        Ok(topic)
    }

    async fn get_visible(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        viewer: &ForumTopicAudienceViewer,
        topic_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
    ) -> ForumResult<Option<TopicResponse>> {
        enforce_scope(&security, Resource::ForumTopics, Action::Read)?;
        self.visibility.validate_viewer_context(storage, viewer)?;
        let policy = self.publication.as_ref();
        if policy.is_some_and(|p| {
            !channel_slug
                .is_some_and(|slug| p.matches_publication(storage.for_adapter(), slug, locale))
        }) {
            return Ok(None);
        }
        let fallback_locale = policy
            .map(rustok_api::SiteLocaleAdmission::default_locale)
            .or(fallback_locale);
        let scope = ForumTopicVisibilityScope::storefront_for_viewer(
            channel_slug,
            viewer.is_authenticated(),
        )?;
        let Some(source_admission) = self
            .visibility
            .admit_exact_read(storage, topic_id, Some(&scope), viewer)
            .await?
        else {
            return Ok(None);
        };

        // The returned content may come from a canonical topic after a merge redirect.
        // The storefront audience must hold for that topic too, not only for the request id.
        let resolution = match self
            .topic_service
            .resolve_canonical_topic(storage, security.clone(), topic_id)
            .await
        {
            Ok(resolution) => resolution,
            Err(ForumError::TopicNotFound(_)) => return Ok(None),
            Err(error) => return Err(error),
        };
        let canonical_admission = if resolution.canonical_topic_id == topic_id {
            None
        } else {
            let Some(admission) = self
                .visibility
                .admit_exact_read(storage, resolution.canonical_topic_id, Some(&scope), viewer)
                .await?
            else {
                return Ok(None);
            };
            Some(admission)
        };

        let (mut hydrated_resolution, mut topic) = match self
            .topic_service
            .get_with_canonical_resolution_and_locale_fallback(
                storage,
                security.clone(),
                topic_id,
                locale,
                fallback_locale,
            )
            .await
        {
            Ok(result) => result,
            Err(ForumError::TopicNotFound(_)) => return Ok(None),
            Err(error) => return Err(error),
        };
        if let Some(policy) = policy {
            let Some((_, effective)) =
                policy.select_exact(locale, &topic.available_locales, String::as_str)
            else {
                return Ok(None);
            };
            if topic.effective_locale != effective {
                let (exact_resolution, exact) = match self
                    .topic_service
                    .get_with_canonical_resolution_and_locale_fallback(
                        storage, security, topic_id, &effective, None,
                    )
                    .await
                {
                    Ok(result) => result,
                    Err(ForumError::TopicNotFound(_)) => return Ok(None),
                    Err(error) => return Err(error),
                };
                if exact_resolution != hydrated_resolution
                    || exact.id != topic.id
                    || exact.effective_locale != effective
                    || !policy
                        .select_exact(locale, &exact.available_locales, String::as_str)
                        .is_some_and(|(_, selected)| selected == effective)
                {
                    return Ok(None);
                }
                topic = exact;
                hydrated_resolution = exact_resolution;
            }
            topic.requested_locale = locale.to_owned();
            topic.locale = locale.to_owned();
            topic.available_locales.retain(|tag| policy.admits(tag));
        }
        let admission = canonical_admission.as_ref().unwrap_or(&source_admission);
        if hydrated_resolution != resolution
            || !admission.matches_response(&topic)
            || !self
                .visibility
                .exact_read_still_current(storage, admission, Some(&scope), viewer)
                .await?
        {
            return Ok(None);
        }
        if canonical_admission.is_some()
            && !self
                .visibility
                .exact_read_still_current(storage, &source_admission, Some(&scope), viewer)
                .await?
        {
            return Ok(None);
        }
        Ok(Some(topic))
    }
}
