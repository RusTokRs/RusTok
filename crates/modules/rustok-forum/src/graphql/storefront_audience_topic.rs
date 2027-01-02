use async_graphql::{Context, Object, Result};
use rustok_api::graphql::require_module_enabled;
use rustok_api::{AuthContext, RequestContext};
use rustok_core::events::TransactionalEventBus;
use rustok_core::security_context_from_access_token;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::{
    ForumTopicReadOperation, ForumTopicReadTransport, RevisionService, TopicResponse,
    topic_read_audience_port_context,
};

use super::{ForumGraphqlRuntimeData, GqlForumTopic};

const MODULE_SLUG: &str = "forum";

#[derive(Default)]
pub struct ForumStorefrontAudienceTopicQuery;

#[Object]
impl ForumStorefrontAudienceTopicQuery {
    /// Exact module-owned storefront topic read through the canonical richer
    /// category/topic audience owner. Missing and denied targets are both null.
    async fn forum_storefront_audience_topic(
        &self,
        ctx: &Context<'_>,
        id: Uuid,

        locale: Option<String>,
    ) -> Result<Option<GqlForumTopic>> {
        let (storage, topic) = load_storefront_audience_topic(ctx, id, locale.as_deref()).await?;
        let tenant_id = storage.for_adapter();
        let Some(topic) = topic else {
            return Ok(None);
        };
        let db = ctx.data::<DatabaseConnection>()?;
        let channel = public_channel_slug(ctx);
        let mut covers = crate::topic_covers::resolve_topic_covers(
            db,
            super::forum_graphql_runtime(ctx).public_image_provider(),
            tenant_id,
            &topic.effective_locale,
            channel.as_deref(),
            vec![(topic.id, topic.effective_locale.clone())],
        )
        .await;
        let cover_url = covers.remove(&topic.id);
        let can_manage_solution = crate::ModerationService::can_manage_solution_as_author(
            storage,
            &topic,
            ctx.data_opt::<AuthContext>(),
        );
        let can_manage_cover = crate::ForumAttachmentRelationService::can_manage_cover_as_author(
            tenant_id,
            &topic,
            ctx.data_opt::<AuthContext>(),
        );
        let mut result = map_topic_response(topic, can_manage_solution, can_manage_cover);
        result.cover_url = cover_url;
        Ok(Some(result))
    }

    /// Exact current Forum-owned topic revision for an already-visible
    /// storefront target. This is a generic Forum owner fact: it does not
    /// construct reaction subjects or depend on any optional consumer module.
    async fn forum_storefront_topic_current_revision(
        &self,
        ctx: &Context<'_>,
        id: Uuid,

        locale: Option<String>,
    ) -> Result<Option<String>> {
        let (storage, topic) = load_storefront_audience_topic(ctx, id, locale.as_deref()).await?;
        let Some(topic) = topic else {
            return Ok(None);
        };

        let db = ctx.data::<DatabaseConnection>()?;
        let revision = RevisionService::new(db.clone())
            .current_topic_revision(storage, topic.id)
            .await?;
        Ok(Some(revision.to_string()))
    }

    /// Global relation-revision primary key for a visible topic's effective
    /// locale, suitable for `GqlForumQuoteReferenceInput.revisionId`. Missing
    /// and audience-denied topics are indistinguishable and expose no ID.
    async fn forum_storefront_topic_quote_revision(
        &self,
        ctx: &Context<'_>,
        id: Uuid,

        locale: Option<String>,
    ) -> Result<Option<String>> {
        let (_, topic) = load_storefront_audience_topic(ctx, id, locale.as_deref()).await?;
        Ok(topic.and_then(|topic| topic.quote_revision_id))
    }
}

async fn load_storefront_audience_topic(
    ctx: &Context<'_>,
    id: Uuid,
    requested_locale: Option<&str>,
) -> Result<(rustok_api::StorageScope, Option<TopicResponse>)> {
    require_module_enabled(ctx, MODULE_SLUG).await?;
    super::require_public_forum_channel_enabled(ctx).await?;

    let db = ctx.data::<DatabaseConnection>()?;
    let event_bus = ctx.data::<TransactionalEventBus>()?;
    let (storage, _) = rustok_api::StorageScope::graphql(ctx, None)?;
    let Some(publication) = crate::ForumPublicationLocale::admit(
        storage,
        ctx.data_opt::<RequestContext>(),
        ctx.data_opt::<rustok_api::SiteLocaleAdmission>(),
        requested_locale,
    ) else {
        return Ok((storage, None));
    };
    let default_locale = publication.default_locale();
    let tenant_id = storage.for_adapter();
    let locale = publication.requested();
    let runtime = ctx
        .data_opt::<ForumGraphqlRuntimeData>()
        .cloned()
        .unwrap_or_default();
    let service = runtime
        .topic_audience_read_service(db.clone(), event_bus.clone())
        .with_publication_locales(publication.policy());

    let topic = if let Some(auth) = ctx.data_opt::<AuthContext>() {
        let security =
            security_context_from_access_token(auth.user_id, &auth.grant_type, &auth.permissions);
        let audience_context = topic_read_audience_port_context(
            ForumTopicReadTransport::Graphql,
            ForumTopicReadOperation::SelectedTopic,
            tenant_id,
            auth,
            ctx.data_opt::<RequestContext>(),
            locale,
        )?;
        service
            .get_authenticated_storefront_visible_with_audience_context(
                storage,
                security,
                audience_context,
                id,
                Some(default_locale),
            )
            .await?
    } else {
        service
            .get_public_storefront_visible_with_locale_fallback(
                storage,
                id,
                locale,
                Some(default_locale),
                public_channel_slug(ctx).as_deref(),
            )
            .await?
    };

    Ok((storage, topic))
}

fn public_channel_slug(ctx: &Context<'_>) -> Option<String> {
    ctx.data_opt::<RequestContext>()
        .and_then(|request| request.channel_slug.clone())
}

fn map_topic_response(
    topic: TopicResponse,
    can_manage_solution: bool,
    can_manage_cover: bool,
) -> GqlForumTopic {
    GqlForumTopic {
        id: topic.id,
        cover_url: None,
        quote_revision_id: topic.quote_revision_id,
        saved_quotes: topic.saved_quotes.into_iter().map(Into::into).collect(),
        requested_locale: topic.requested_locale,
        locale: topic.locale,
        effective_locale: topic.effective_locale,
        available_locales: topic.available_locales,
        category_id: topic.category_id,
        author_id: topic.author_id,
        author_profile: None,
        title: topic.title,
        slug: topic.slug,
        body: topic.body,
        body_plain_text: topic.body_plain_text,
        metadata: topic.metadata,
        status: topic.status,
        is_deleted: topic.is_deleted,
        tags: topic.tags,
        tag_terms: topic.tag_terms.into_iter().map(Into::into).collect(),
        channel_slugs: topic.channel_slugs,
        vote_score: topic.vote_score,
        current_user_vote: topic.current_user_vote,
        is_subscribed: topic.is_subscribed,
        solution_reply_id: topic.solution_reply_id,
        can_manage_solution,
        can_manage_cover,
        is_pinned: topic.is_pinned,
        is_locked: topic.is_locked,
        reply_count: topic.reply_count,
        created_at: topic.created_at,
        updated_at: topic.updated_at,
    }
}
