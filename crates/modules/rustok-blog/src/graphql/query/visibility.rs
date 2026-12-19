use async_graphql::{Context, Result};
use rustok_api::{Action, AuthContext, RequestContext, Resource, TenantContext};
use rustok_core::SecurityContext;
use uuid::Uuid;

use crate::services::{can_read_non_public_posts, is_post_visible_for_channel};

pub(super) fn query_tenant_id(
    ctx: &Context<'_>,
    tenant: &TenantContext,
    requested: Option<Uuid>,
) -> Result<Uuid> {
    if tenant.id.is_nil() {
        return Err(
            <async_graphql::FieldError as rustok_api::graphql::GraphQLError>::bad_user_input(
                "Tenant ID must not be nil",
            ),
        );
    }
    if let Some(requested) = requested {
        if requested.is_nil() {
            return Err(
                <async_graphql::FieldError as rustok_api::graphql::GraphQLError>::bad_user_input(
                    "Requested tenant ID must not be nil",
                ),
            );
        }
        if requested != tenant.id {
            return Err(
                <async_graphql::FieldError as rustok_api::graphql::GraphQLError>::permission_denied(
                    "Blog queries must use the current tenant",
                ),
            );
        }
    }
    if let Some(auth) = ctx.data_opt::<AuthContext>() {
        if auth.tenant_id.is_nil() {
            return Err(
                <async_graphql::FieldError as rustok_api::graphql::GraphQLError>::bad_user_input(
                    "Authenticated tenant ID must not be nil",
                ),
            );
        }
        if auth.tenant_id != tenant.id {
            return Err(
                <async_graphql::FieldError as rustok_api::graphql::GraphQLError>::permission_denied(
                    "Authenticated actor is not bound to the current tenant",
                ),
            );
        }
    }
    Ok(tenant.id)
}

pub(super) fn request_security_context(ctx: &Context<'_>) -> SecurityContext {
    ctx.data_opt::<AuthContext>()
        .map(security_context_from_auth)
        .unwrap_or_else(SecurityContext::public_read)
}

pub(super) fn security_context_from_auth(auth: &AuthContext) -> SecurityContext {
    rustok_core::security_context_from_access_token(
        auth.user_id,
        &auth.grant_type,
        &auth.permissions,
    )
}

pub(super) fn is_public_request(ctx: &Context<'_>) -> bool {
    ctx.data_opt::<AuthContext>().is_none()
}

pub(in crate::graphql) fn public_channel_slug(ctx: &Context<'_>) -> Option<String> {
    ctx.data_opt::<RequestContext>()
        .and_then(|request_context| request_context.channel_slug.clone())
        .map(|slug| slug.trim().to_ascii_lowercase())
        .filter(|slug| !slug.is_empty())
}

/// Whether this request may read the post.
///
/// Visibility is a property of the caller's authority, not of whether a token
/// was presented: a reader without tenant-wide `blog_posts:read` sees exactly
/// the public view (published and visible in the current channel), while an
/// authorized editor sees the post regardless of status and channel. Treating
/// "authenticated" as "may read non-public posts" gave every signed-in
/// customer a different view of the same post than an anonymous reader.
pub(super) fn is_post_readable_for_request(ctx: &Context<'_>, post: &crate::PostResponse) -> bool {
    let security = request_security_context(ctx);
    let is_author = security
        .user_id
        .map(|u| u == post.author_id)
        .unwrap_or(false);
    let can_read_own = is_author
        && matches!(
            security.get_scope(Resource::BlogPosts, Action::Read),
            rustok_core::PermissionScope::Own
        );
    post_is_readable(
        &security,
        post.status,
        post.channel_slugs.as_slice(),
        public_channel_slug(ctx).as_deref(),
        can_read_own,
    )
}

/// The read policy itself, independent of the GraphQL request plumbing.
///
/// See [`is_post_readable_for_request`]: authority decides whether non-public
/// state is visible, and the channel allowlist applies to the public view
/// whether or not a token was presented.
pub(super) fn post_is_readable(
    security: &SecurityContext,
    status: crate::BlogPostStatus,
    channel_slugs: &[String],
    channel_slug: Option<&str>,
    can_read_own: bool,
) -> bool {
    if can_read_non_public_posts(security) {
        return true;
    }
    // An author with Own scope may read their own post regardless of
    // publication status; channel visibility still applies.
    if can_read_own && is_post_visible_for_channel(channel_slugs, channel_slug) {
        return true;
    }
    status == crate::BlogPostStatus::Published
        && is_post_visible_for_channel(channel_slugs, channel_slug)
}
