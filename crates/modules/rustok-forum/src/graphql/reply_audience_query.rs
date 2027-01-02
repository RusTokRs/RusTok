use async_graphql::{Context, Object, Result};
use rustok_api::{
    AuthContext, Permission, RequestContext,
    graphql::{require_module_enabled, resolve_graphql_locale},
};
use rustok_core::events::TransactionalEventBus;
use rustok_core::{SecurityContext, security_context_from_access_token};
use rustok_telemetry::metrics;
use sea_orm::DatabaseConnection;
use std::time::Instant;
use uuid::Uuid;

use crate::{
    ForumReplyReadOperation, ForumReplyReadTransport, ReplyResponse, ReplyStatus, RevisionService,
    reply_read_audience_port_context,
};

use super::{ForumGraphqlRuntimeData, ForumReplyPage, GqlForumReply};

const MODULE_SLUG: &str = "forum";
const PUBLIC_REPLY_STATUSES: [ReplyStatus; 1] = [ReplyStatus::Approved];

#[derive(Default)]
pub struct ForumReplyAudienceQuery;

#[Object]
impl ForumReplyAudienceQuery {
    /// Exact authenticated owner reply list. Parent-topic category and richer
    /// audience layers are resolved before reply content is returned.
    async fn forum_audience_replies(
        &self,
        ctx: &Context<'_>,
        topic_id: Uuid,
        locale: Option<String>,
        after: Option<String>,
        per_page: Option<i32>,
    ) -> Result<ForumReplyPage> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let auth = super::require_forum_permission(
            ctx,
            &[Permission::FORUM_REPLIES_LIST],
            "Permission denied: forum_replies:list required",
        )?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let (storage, _) = rustok_api::StorageScope::graphql(ctx, None)?;
        let default_locale = rustok_api::PLATFORM_FALLBACK_LOCALE;
        let tenant_id = storage.for_adapter();
        let locale = resolve_graphql_locale(ctx, locale.as_deref());
        let requested_limit = per_page.map(|value| value.max(0) as u64);
        let context = reply_read_audience_port_context(
            ForumReplyReadTransport::Graphql,
            ForumReplyReadOperation::ReplyList,
            tenant_id,
            auth,
            ctx.data_opt::<RequestContext>(),
            locale.as_str(),
        )?;
        let runtime = super::forum_graphql_runtime(ctx);
        let per_page = match requested_limit {
            Some(value) => crate::dto::bounded_forum_read_limit(Some(value)),
            None => runtime.default_replies_per_page(tenant_id).await?,
        };
        let service = runtime.reply_audience_read_service(db.clone(), event_bus.clone());

        let started_at = Instant::now();
        let page = service
            .list_response_authenticated_owner_visible_with_audience_context(
                storage,
                forum_security(auth),
                context,
                topic_id,
                crate::ListRepliesFilter {
                    locale: Some(locale),
                    after,
                    per_page,
                },
                Some(default_locale),
                None,
            )
            .await?;
        metrics::record_read_path_query(
            "graphql",
            "forum.audience_replies",
            "exact_reply_audience_owner",
            started_at.elapsed().as_secs_f64(),
            page.items.len() as u64,
        );

        let next_cursor = page.next_cursor;
        let replies = page.items;

        let items = replies
            .into_iter()
            .map(map_reply_response)
            .collect::<Vec<_>>();
        metrics::record_read_path_budget(
            "graphql",
            "forum.audience_replies",
            requested_limit,
            per_page,
            items.len(),
        );
        Ok(ForumReplyPage { items, next_cursor })
    }

    /// Exact storefront reply list through parent-topic storefront and richer
    /// audience visibility. Missing and denied topics return an empty connection.
    async fn forum_storefront_audience_replies(
        &self,
        ctx: &Context<'_>,
        topic_id: Uuid,

        locale: Option<String>,
        after: Option<String>,
        per_page: Option<i32>,
    ) -> Result<ForumReplyPage> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        super::require_public_forum_channel_enabled(ctx).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let (storage, _) = rustok_api::StorageScope::graphql(ctx, None)?;
        let tenant_id = storage.for_adapter();
        crate::topic_read_transport::validate_forum_read_context(
            storage.for_adapter(),
            ctx.data_opt::<AuthContext>(),
            ctx.data_opt::<RequestContext>(),
        )?;
        let Some(publication) = crate::ForumPublicationLocale::admit(
            storage,
            ctx.data_opt::<RequestContext>(),
            ctx.data_opt::<rustok_api::SiteLocaleAdmission>(),
            locale.as_deref(),
        ) else {
            return Ok(ForumReplyPage {
                items: Vec::new(),
                next_cursor: None,
            });
        };
        let locale = publication.requested().to_owned();
        let default_locale = publication.default_locale();
        let requested_limit = per_page.map(|value| value.max(0) as u64);
        let runtime = super::forum_graphql_runtime(ctx);
        let per_page = match requested_limit {
            Some(value) => crate::dto::bounded_forum_read_limit(Some(value)),
            None => runtime.default_replies_per_page(tenant_id).await?,
        };
        let service = runtime
            .reply_audience_read_service(db.clone(), event_bus.clone())
            .with_publication_locales(publication.policy());
        let filter = crate::ListRepliesFilter {
            locale: Some(locale.clone()),
            after,
            per_page,
        };

        let started_at = Instant::now();
        let page = if let Some(auth) = ctx.data_opt::<AuthContext>() {
            let context = reply_read_audience_port_context(
                ForumReplyReadTransport::Graphql,
                ForumReplyReadOperation::ReplyList,
                tenant_id,
                auth,
                ctx.data_opt::<RequestContext>(),
                locale.as_str(),
            )?;
            service
                .list_authenticated_storefront_visible_with_audience_context(
                    storage,
                    forum_security(auth),
                    context,
                    topic_id,
                    filter,
                    Some(default_locale),
                    Some(&PUBLIC_REPLY_STATUSES),
                )
                .await?
        } else {
            service
                .list_public_storefront_visible_with_locale_fallback(
                    storage,
                    topic_id,
                    filter,
                    Some(default_locale),
                    public_channel_slug(ctx).as_deref(),
                    Some(&PUBLIC_REPLY_STATUSES),
                )
                .await?
        };
        metrics::record_read_path_query(
            "graphql",
            "forum.storefront_audience_replies",
            "exact_reply_audience_owner",
            started_at.elapsed().as_secs_f64(),
            page.items.len() as u64,
        );

        let next_cursor = page.next_cursor;
        let replies = page.items;

        let items = replies
            .into_iter()
            .map(map_reply_response)
            .collect::<Vec<_>>();
        metrics::record_read_path_budget(
            "graphql",
            "forum.storefront_audience_replies",
            requested_limit,
            per_page,
            items.len(),
        );
        Ok(ForumReplyPage { items, next_cursor })
    }

    /// Exact current Forum-owned reply revision for an already-visible,
    /// approved storefront target. This remains a generic Forum owner fact and
    /// does not construct any optional-consumer subject or command.
    async fn forum_storefront_reply_current_revision(
        &self,
        ctx: &Context<'_>,
        id: Uuid,

        locale: Option<String>,
    ) -> Result<Option<String>> {
        let (storage, reply) = load_visible_storefront_reply(ctx, id, locale.as_deref()).await?;
        let Some(reply) = reply else {
            return Ok(None);
        };

        let revision = RevisionService::new(ctx.data::<DatabaseConnection>()?.clone())
            .current_reply_revision(storage, reply.id)
            .await?;
        Ok(Some(revision.to_string()))
    }

    /// The persisted global relation-revision ID for a visible, approved reply
    /// and its effective locale, not the content version used by reactions.
    async fn forum_storefront_reply_quote_revision(
        &self,
        ctx: &Context<'_>,
        id: Uuid,

        locale: Option<String>,
    ) -> Result<Option<String>> {
        let (_, reply) = load_visible_storefront_reply(ctx, id, locale.as_deref()).await?;
        Ok(reply.and_then(|reply| reply.quote_revision_id))
    }
}

/// Reuse the exact storefront reply audience and approval gate for revision facts.
async fn load_visible_storefront_reply(
    ctx: &Context<'_>,
    id: Uuid,
    requested_locale: Option<&str>,
) -> Result<(rustok_api::StorageScope, Option<ReplyResponse>)> {
    require_module_enabled(ctx, MODULE_SLUG).await?;
    super::require_public_forum_channel_enabled(ctx).await?;
    let db = ctx.data::<DatabaseConnection>()?;
    let event_bus = ctx.data::<TransactionalEventBus>()?;
    let (storage, _) = rustok_api::StorageScope::graphql(ctx, None)?;
    let tenant_id = storage.for_adapter();
    crate::topic_read_transport::validate_forum_read_context(
        storage.for_adapter(),
        ctx.data_opt::<AuthContext>(),
        ctx.data_opt::<RequestContext>(),
    )?;
    let Some(publication) = crate::ForumPublicationLocale::admit(
        storage,
        ctx.data_opt::<RequestContext>(),
        ctx.data_opt::<rustok_api::SiteLocaleAdmission>(),
        requested_locale,
    ) else {
        return Ok((storage, None));
    };
    let locale = publication.requested().to_owned();
    let default_locale = publication.default_locale();
    let runtime = ctx
        .data_opt::<ForumGraphqlRuntimeData>()
        .cloned()
        .unwrap_or_default();
    let service = runtime
        .reply_audience_read_service(db.clone(), event_bus.clone())
        .with_publication_locales(publication.policy());

    let reply = if let Some(auth) = ctx.data_opt::<AuthContext>() {
        let context = reply_read_audience_port_context(
            ForumReplyReadTransport::Graphql,
            ForumReplyReadOperation::SelectedReply,
            tenant_id,
            auth,
            ctx.data_opt::<RequestContext>(),
            locale.as_str(),
        )?;
        service
            .get_authenticated_storefront_visible_with_audience_context(
                storage,
                forum_security(auth),
                context,
                id,
                Some(default_locale),
                Some(&PUBLIC_REPLY_STATUSES),
            )
            .await?
    } else {
        service
            .get_public_storefront_visible_with_locale_fallback(
                storage,
                id,
                locale.as_str(),
                Some(default_locale),
                public_channel_slug(ctx).as_deref(),
                Some(&PUBLIC_REPLY_STATUSES),
            )
            .await?
    };
    Ok((storage, reply))
}

fn forum_security(auth: &AuthContext) -> SecurityContext {
    security_context_from_access_token(auth.user_id, &auth.grant_type, &auth.permissions)
}

fn public_channel_slug(ctx: &Context<'_>) -> Option<String> {
    ctx.data_opt::<RequestContext>()
        .and_then(|request| request.channel_slug.clone())
}

fn map_reply_response(reply: ReplyResponse) -> GqlForumReply {
    GqlForumReply {
        id: reply.id,
        quote_revision_id: reply.quote_revision_id,
        saved_quotes: reply.saved_quotes.into_iter().map(Into::into).collect(),
        requested_locale: reply.requested_locale,
        locale: reply.locale,
        effective_locale: reply.effective_locale,
        available_locales: reply.available_locales,
        topic_id: reply.topic_id,
        author_id: reply.author_id,
        author_profile: None,
        content: reply.content,
        content_plain_text: reply.content_plain_text,
        status: reply.status,
        is_deleted: reply.is_deleted,
        vote_score: reply.vote_score,
        current_user_vote: reply.current_user_vote,
        is_solution: reply.is_solution,
        parent_reply_id: reply.parent_reply_id,
        created_at: reply.created_at,
        updated_at: reply.updated_at,
    }
}
