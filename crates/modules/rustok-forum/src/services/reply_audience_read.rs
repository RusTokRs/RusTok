use rustok_api::StorageScope;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use rustok_api::{Action, PortContext, Resource};
use rustok_core::SecurityContext;
use rustok_core::events::TransactionalEventBus;

use crate::audience::SharedForumAudienceFactsPort;
use crate::dto::{ListRepliesFilter, ReplyListItem, ReplyPage, ReplyResponse};
use crate::error::{ForumError, ForumResult};
use crate::services::pending_visibility::can_read_non_public;
use crate::state_machine::ReplyStatus;

use super::engagement_mode::ForumSettingsProviders;
use super::rbac::enforce_scope;
use super::reply_facade::ReplyService;
use super::topic_audience_visibility::{
    ForumTopicAudienceViewer, ForumTopicAudienceVisibilityService, TopicReadAdmission,
};
use super::topic_visibility::ForumTopicVisibilityScope;

/// Exact reply read owner. Every reply decision is derived from the audience
/// policy of its parent topic before reply content or pagination is returned.
pub struct ForumReplyAudienceReadService {
    reply_service: ReplyService,
    visibility: ForumTopicAudienceVisibilityService,
    publication: Option<rustok_api::SiteLocaleAdmission>,
}

impl ForumReplyAudienceReadService {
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

    pub fn with_publication_locales(
        mut self,
        policy: Option<&rustok_api::SiteLocaleAdmission>,
    ) -> Self {
        self.reply_service = self.reply_service.with_publication_locales(policy);
        self.publication = policy.cloned();
        self
    }

    fn validate_publication(
        &self,
        storage: StorageScope,
        channel: Option<&str>,
        locale: &str,
    ) -> ForumResult<()> {
        if self.publication.as_ref().is_some_and(|p| {
            !channel.is_some_and(|slug| p.matches_publication(storage.for_adapter(), slug, locale))
        }) {
            return Err(ForumError::Validation(
                "Forum reply publication language scope mismatch".into(),
            ));
        }
        Ok(())
    }

    pub fn with_taxonomy_port(
        mut self,
        port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
    ) -> Self {
        self.reply_service = self.reply_service.with_taxonomy_port(port.clone());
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
            reply_service: ReplyService::new(db.clone(), event_bus),
            visibility: ForumTopicAudienceVisibilityService::new(db, facts_port),
            publication: None,
        }
    }

    /// Exact authenticated owner read for one reply. Closed topics remain
    /// readable to authorized owners, while every category/topic audience layer
    /// is enforced before the reply body is loaded.
    pub async fn get_authenticated_owner_visible_with_audience_context(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        context: PortContext,
        reply_id: Uuid,
        fallback_locale: Option<&str>,
    ) -> ForumResult<ReplyResponse> {
        enforce_scope(&security, Resource::ForumReplies, Action::Read)?;
        let locale = required_context_locale(&context)?;
        let viewer = ForumTopicAudienceViewer::authenticated(security.clone(), context)?;
        self.visibility.validate_viewer_context(storage, &viewer)?;
        let reply = self.reply_service.find_reply(storage, reply_id).await?;
        if reply.status != ReplyStatus::Approved
            && !can_read_non_public(&security, Resource::ForumReplies, reply.author_id)
        {
            return Err(ForumError::ReplyNotFound(reply_id));
        }
        let Some(admission) = self
            .visibility
            .admit_exact_read(storage, reply.topic_id, None, &viewer)
            .await?
        else {
            return Err(ForumError::ReplyNotFound(reply_id));
        };

        let response = self
            .reply_service
            .get_with_locale_fallback(storage, security, reply_id, &locale, fallback_locale)
            .await?;
        if !matches_authorized_reply(&reply, &response)
            || !self
                .visibility
                .exact_read_still_current(storage, &admission, None, &viewer)
                .await?
        {
            return Err(ForumError::ReplyNotFound(reply_id));
        }
        Ok(response)
    }

    /// Exact anonymous public read for one reply. Typed status and parent-topic
    /// visibility are resolved before the reply body is loaded. Missing, denied,
    /// non-approved and route-channel-ineligible replies are indistinguishable.
    pub async fn get_public_storefront_visible_with_locale_fallback(
        &self,
        storage: StorageScope,
        reply_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
        statuses: Option<&[ReplyStatus]>,
    ) -> ForumResult<Option<ReplyResponse>> {
        self.validate_publication(storage, channel_slug, locale)?;
        let security = SecurityContext::public_read();
        enforce_scope(&security, Resource::ForumReplies, Action::Read)?;
        if !self.visibility.anonymous_reading_allowed(storage).await? {
            return Ok(None);
        }
        let reply = match self.reply_service.find_reply(storage, reply_id).await {
            Ok(reply) => reply,
            Err(ForumError::ReplyNotFound(_)) => return Ok(None),
            Err(error) => return Err(error),
        };
        if reply.status != ReplyStatus::Approved
            && !can_read_non_public(&security, Resource::ForumReplies, reply.author_id)
        {
            return Ok(None);
        }
        if statuses.is_some_and(|allowed| !allowed.contains(&reply.status)) {
            return Ok(None);
        }
        let viewer = ForumTopicAudienceViewer::public();
        let scope = ForumTopicVisibilityScope::storefront_for_viewer(channel_slug, false)?;
        let Some(admission) = self
            .visibility
            .admit_exact_read(storage, reply.topic_id, Some(&scope), &viewer)
            .await?
        else {
            return Ok(None);
        };

        match self
            .reply_service
            .get_with_locale_fallback(storage, security, reply_id, locale, fallback_locale)
            .await
        {
            Ok(response) if matches_authorized_reply(&reply, &response) => {
                if self
                    .visibility
                    .exact_read_still_current(storage, &admission, Some(&scope), &viewer)
                    .await?
                {
                    Ok(Some(response))
                } else {
                    Ok(None)
                }
            }
            Ok(_) => Ok(None),
            Err(ForumError::ReplyNotFound(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Exact authenticated storefront read for one reply. Route channel and
    /// locale come only from the validated caller context. Missing, denied and
    /// status-ineligible replies are intentionally indistinguishable.
    pub async fn get_authenticated_storefront_visible_with_audience_context(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        context: PortContext,
        reply_id: Uuid,
        fallback_locale: Option<&str>,
        statuses: Option<&[ReplyStatus]>,
    ) -> ForumResult<Option<ReplyResponse>> {
        enforce_scope(&security, Resource::ForumReplies, Action::Read)?;
        let locale = required_context_locale(&context)?;
        let channel_slug = context.channel.clone();
        let viewer = ForumTopicAudienceViewer::authenticated(security.clone(), context)?;
        self.visibility.validate_viewer_context(storage, &viewer)?;
        self.validate_publication(storage, channel_slug.as_deref(), &locale)?;
        let reply = match self.reply_service.find_reply(storage, reply_id).await {
            Ok(reply) => reply,
            Err(ForumError::ReplyNotFound(_)) => return Ok(None),
            Err(error) => return Err(error),
        };
        if reply.status != ReplyStatus::Approved
            && !can_read_non_public(&security, Resource::ForumReplies, reply.author_id)
        {
            return Ok(None);
        }
        if statuses.is_some_and(|allowed| !allowed.contains(&reply.status)) {
            return Ok(None);
        }
        let scope =
            ForumTopicVisibilityScope::storefront_for_viewer(channel_slug.as_deref(), true)?;
        let Some(admission) = self
            .visibility
            .admit_exact_read(storage, reply.topic_id, Some(&scope), &viewer)
            .await?
        else {
            return Ok(None);
        };

        match self
            .reply_service
            .get_with_locale_fallback(storage, security, reply_id, &locale, fallback_locale)
            .await
        {
            Ok(response) if matches_authorized_reply(&reply, &response) => {
                if self
                    .visibility
                    .exact_read_still_current(storage, &admission, Some(&scope), &viewer)
                    .await?
                {
                    Ok(Some(response))
                } else {
                    Ok(None)
                }
            }
            Ok(_) => Ok(None),
            Err(ForumError::ReplyNotFound(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Exact authenticated REST-style reply list through parent-topic owner
    /// visibility. Denied and missing parent topics both resolve as absent.
    pub async fn list_authenticated_owner_visible_with_audience_context(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        context: PortContext,
        topic_id: Uuid,
        mut filter: ListRepliesFilter,
        fallback_locale: Option<&str>,
    ) -> ForumResult<ReplyPage<ReplyListItem>> {
        enforce_scope(&security, Resource::ForumReplies, Action::List)?;
        let locale = required_context_locale(&context)?;
        let viewer = ForumTopicAudienceViewer::authenticated(security.clone(), context)?;
        let admission = self
            .require_owner_topic_admission(storage, topic_id, &viewer)
            .await?;
        filter.locale = Some(locale);
        let page = self
            .reply_service
            .list_for_topic_with_locale_fallback(
                storage,
                security,
                topic_id,
                filter,
                fallback_locale,
            )
            .await?;
        if !self
            .visibility
            .exact_read_still_current(storage, &admission, None, &viewer)
            .await?
        {
            return Err(ForumError::TopicNotFound(topic_id));
        }
        Ok(page)
    }

    /// Exact authenticated GraphQL owner list returning full reply responses.
    pub async fn list_response_authenticated_owner_visible_with_audience_context(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        context: PortContext,
        topic_id: Uuid,
        mut filter: ListRepliesFilter,
        fallback_locale: Option<&str>,
        statuses: Option<&[ReplyStatus]>,
    ) -> ForumResult<ReplyPage<ReplyResponse>> {
        enforce_scope(&security, Resource::ForumReplies, Action::List)?;
        let locale = required_context_locale(&context)?;
        let viewer = ForumTopicAudienceViewer::authenticated(security.clone(), context)?;
        let admission = self
            .require_owner_topic_admission(storage, topic_id, &viewer)
            .await?;
        filter.locale = Some(locale);
        let page = self
            .reply_service
            .list_response_for_topic_by_statuses_with_locale_fallback(
                storage,
                security,
                topic_id,
                filter,
                fallback_locale,
                statuses,
            )
            .await?;
        if !self
            .visibility
            .exact_read_still_current(storage, &admission, None, &viewer)
            .await?
        {
            return Err(ForumError::TopicNotFound(topic_id));
        }
        Ok(page)
    }

    /// Exact public storefront reply list. Missing, closed, channel-denied or
    /// richer-audience-denied parent topics all return an empty connection.
    pub async fn list_public_storefront_visible_with_locale_fallback(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
        filter: ListRepliesFilter,
        fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
        statuses: Option<&[ReplyStatus]>,
    ) -> ForumResult<ReplyPage<ReplyResponse>> {
        self.validate_publication(
            storage,
            channel_slug,
            filter
                .locale
                .as_deref()
                .unwrap_or(rustok_api::PLATFORM_FALLBACK_LOCALE),
        )?;
        let security = SecurityContext::public_read();
        enforce_scope(&security, Resource::ForumReplies, Action::List)?;
        let viewer = ForumTopicAudienceViewer::public();
        let scope = ForumTopicVisibilityScope::storefront_for_viewer(channel_slug, false)?;
        let Some(admission) = self
            .visibility
            .admit_exact_read(storage, topic_id, Some(&scope), &viewer)
            .await?
        else {
            return Ok(empty_reply_page());
        };

        let page = match self
            .reply_service
            .list_response_for_topic_by_statuses_with_locale_fallback(
                storage,
                security,
                topic_id,
                filter,
                fallback_locale,
                statuses,
            )
            .await
        {
            Ok(page) => page,
            Err(ForumError::TopicNotFound(_)) => return Ok(empty_reply_page()),
            Err(error) => return Err(error),
        };
        if !self
            .visibility
            .exact_read_still_current(storage, &admission, Some(&scope), &viewer)
            .await?
        {
            return Ok(empty_reply_page());
        }
        Ok(page)
    }

    /// Exact authenticated storefront reply list. The route channel and locale
    /// come only from the validated caller context. Denied topics return an empty
    /// connection without exposing the rejecting policy layer.
    pub async fn list_authenticated_storefront_visible_with_audience_context(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        context: PortContext,
        topic_id: Uuid,
        mut filter: ListRepliesFilter,
        fallback_locale: Option<&str>,
        statuses: Option<&[ReplyStatus]>,
    ) -> ForumResult<ReplyPage<ReplyResponse>> {
        enforce_scope(&security, Resource::ForumReplies, Action::List)?;
        let locale = required_context_locale(&context)?;
        let channel_slug = context.channel.clone();
        let viewer = ForumTopicAudienceViewer::authenticated(security.clone(), context)?;
        self.validate_publication(storage, channel_slug.as_deref(), &locale)?;
        let scope =
            ForumTopicVisibilityScope::storefront_for_viewer(channel_slug.as_deref(), true)?;
        let Some(admission) = self
            .visibility
            .admit_exact_read(storage, topic_id, Some(&scope), &viewer)
            .await?
        else {
            return Ok(empty_reply_page());
        };
        filter.locale = Some(locale);

        let page = match self
            .reply_service
            .list_response_for_topic_by_statuses_with_locale_fallback(
                storage,
                security,
                topic_id,
                filter,
                fallback_locale,
                statuses,
            )
            .await
        {
            Ok(page) => page,
            Err(ForumError::TopicNotFound(_)) => return Ok(empty_reply_page()),
            Err(error) => return Err(error),
        };
        if !self
            .visibility
            .exact_read_still_current(storage, &admission, Some(&scope), &viewer)
            .await?
        {
            return Ok(empty_reply_page());
        }
        Ok(page)
    }

    async fn require_owner_topic_admission(
        &self,
        storage: StorageScope,
        topic_id: Uuid,
        viewer: &ForumTopicAudienceViewer,
    ) -> ForumResult<TopicReadAdmission> {
        self.visibility
            .admit_exact_read(storage, topic_id, None, viewer)
            .await?
            .ok_or(ForumError::TopicNotFound(topic_id))
    }
}

fn empty_reply_page<T>() -> ReplyPage<T> {
    ReplyPage {
        items: Vec::new(),
        next_cursor: None,
    }
}

// The facade reloads the row while hydrating the response. A concurrent move
// or moderation transition must not reuse admission for the previous row.
fn matches_authorized_reply(
    authorized: &crate::entities::forum_reply::Model,
    response: &ReplyResponse,
) -> bool {
    response.id == authorized.id
        && response.topic_id == authorized.topic_id
        && response.author_id == authorized.author_id
        && response.status == authorized.status.to_string()
}

fn required_context_locale(context: &PortContext) -> ForumResult<String> {
    let locale = context.locale.trim();
    if locale.is_empty() {
        return Err(ForumError::Validation(
            "Forum reply audience read context locale is unavailable".to_string(),
        ));
    }
    Ok(locale.to_string())
}
