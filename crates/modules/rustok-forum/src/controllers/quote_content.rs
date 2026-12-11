use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use rustok_api::{
    AuthContext, OptionalAuthContext, Permission, RequestContext, TenantContext,
    has_any_effective_permission, normalize_locale_tag,
};
use rustok_web::{HttpError, HttpResult};
use uuid::Uuid;

use crate::topic_read_transport::{
    ForumTopicReadOperation, ForumTopicReadTransport, topic_read_audience_port_context,
    validate_quote_read_context,
};
use crate::{
    ForumContentTarget, ForumContentTargetKind, ForumQuoteContentQuery, ForumQuoteContentResponse,
};

fn parse_target(target_kind: &str, target_id: Uuid) -> HttpResult<ForumContentTarget> {
    match target_kind {
        "topic" => Ok(ForumContentTarget::topic(target_id)),
        "reply" => Ok(ForumContentTarget::reply(target_id)),
        _ => Err(HttpError::bad_request(
            "invalid_quote_target_kind",
            "Quote target kind must be topic or reply",
        )),
    }
}

fn owner_permissions(target: ForumContentTarget) -> &'static [Permission] {
    match target.kind() {
        ForumContentTargetKind::Topic => &[Permission::FORUM_TOPICS_READ],
        ForumContentTargetKind::Reply => &[
            Permission::FORUM_REPLIES_READ,
            Permission::FORUM_TOPICS_READ,
        ],
    }
}

fn forum_security(auth: &AuthContext) -> rustok_core::SecurityContext {
    rustok_core::security_context_from_access_token(
        auth.user_id,
        &auth.grant_type,
        &auth.permissions,
    )
}

fn ensure_owner_permission(auth: &AuthContext, target: ForumContentTarget) -> HttpResult<()> {
    if auth.tenant_id.is_nil() || auth.user_id.is_nil() {
        return Err(HttpError::unauthorized(
            "invalid_forum_identity",
            "Authenticated tenant and user IDs must not be nil",
        ));
    }
    if owner_permissions(target)
        .iter()
        .copied()
        .all(|permission| has_any_effective_permission(&auth.permissions, &[permission]))
    {
        Ok(())
    } else {
        Err(HttpError::forbidden(
            "forum_permission_denied",
            "Reading this quote target requires the corresponding forum read permission",
        ))
    }
}

async fn ensure_public_channel_enabled(
    runtime: &crate::controllers::ForumHttpRuntime,
    tenant_id: Uuid,
    request: &RequestContext,
) -> HttpResult<()> {
    let Some(channel_id) = request.channel_id else {
        return Ok(());
    };
    match rustok_channel::ChannelService::new(runtime.db_clone())
        .is_module_enabled_for_tenant(tenant_id, channel_id, "forum")
        .await
    {
        Ok(true) => Ok(()),
        Ok(false) | Err(rustok_channel::ChannelError::NotFound(_)) => Err(HttpError::forbidden(
            "FORBIDDEN",
            "Forum module is not enabled for this channel",
        )),
        Err(error) => {
            tracing::warn!(error = %error, "forum quote channel admission failed");
            Err(HttpError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                "The Forum operation could not be completed",
            ))
        }
    }
}

fn not_found() -> HttpError {
    HttpError::not_found(
        "forum_quote_content_not_found",
        "Quote content was not found or is not visible",
    )
}

/// Resolve a quote snapshot through current storefront visibility for anonymous or authenticated readers.
#[utoipa::path(
    get,
    path = "/api/forum/quotes/{target_kind}/{target_id}/{revision_id}",
    tag = "forum",
    params(
        ("target_kind" = String, Path, description = "topic or reply"),
        ("target_id" = Uuid, Path, description = "Quoted topic/reply ID"),
        ("revision_id" = i64, Path, description = "Exact relation revision ID"),
        ("locale" = String, Query, description = "Exact snapshot locale")
    ),
    responses(
        (status = 200, description = "Published quote content", body = ForumQuoteContentResponse),
        (status = 400, description = "Invalid quote target or locale"),
        (status = 403, description = "Forum module or channel is disabled"),
        (status = 404, description = "Quote target is not currently visible"),
        (status = 500, description = "Forum operation could not be completed")
    )
)]
pub async fn get_public_quote_content(
    State(runtime): State<crate::controllers::ForumHttpRuntime>,
    tenant: TenantContext,
    auth: OptionalAuthContext,
    request: RequestContext,
    Path((target_kind, target_id, revision_id)): Path<(String, Uuid, i64)>,
    Query(query): Query<ForumQuoteContentQuery>,
) -> HttpResult<Json<ForumQuoteContentResponse>> {
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    let target = parse_target(&target_kind, target_id)?;
    let locale = normalize_locale_tag(&query.locale).ok_or_else(|| {
        HttpError::bad_request("invalid_locale", "Quote content locale is invalid")
    })?;
    validate_quote_read_context(tenant.id, auth.0.as_ref(), Some(&request))
        .map_err(crate::controllers::map_forum_error)?;
    ensure_public_channel_enabled(&runtime, tenant.id, &request).await?;
    let service = runtime.quote_content_read_service();
    let response = if let Some(auth) = auth.0.as_ref() {
        let context = topic_read_audience_port_context(
            ForumTopicReadTransport::Rest,
            ForumTopicReadOperation::QuoteTarget,
            tenant.id,
            auth,
            Some(&request),
            &locale,
        )
        .map_err(crate::controllers::map_forum_error)?;
        service
            .resolve_authenticated_storefront_visible(
                tenant.id,
                forum_security(auth),
                context,
                target,
                revision_id,
                &locale,
            )
            .await
    } else {
        service
            .resolve_public_storefront_visible(
                tenant.id,
                target,
                revision_id,
                &locale,
                request.channel_slug.as_deref(),
            )
            .await
    }
    .map_err(crate::controllers::map_forum_error)?
    .ok_or_else(not_found)?;
    Ok(Json(response))
}

/// Resolve a quote snapshot through current owner visibility (author/moderator).
#[utoipa::path(
    get,
    path = "/api/forum/quotes/{target_kind}/{target_id}/{revision_id}/owner",
    tag = "forum",
    params(
        ("target_kind" = String, Path, description = "topic or reply"),
        ("target_id" = Uuid, Path, description = "Quoted topic/reply ID"),
        ("revision_id" = i64, Path, description = "Exact relation revision ID"),
        ("locale" = String, Query, description = "Exact snapshot locale")
    ),
    responses(
        (status = 200, description = "Visible quote content", body = ForumQuoteContentResponse),
        (status = 400, description = "Invalid quote target"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Quote target is not visible"),
        (status = 500, description = "Forum operation could not be completed")
    )
)]
pub async fn get_owner_quote_content(
    State(runtime): State<crate::controllers::ForumHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request: RequestContext,
    Path((target_kind, target_id, revision_id)): Path<(String, Uuid, i64)>,
    Query(query): Query<ForumQuoteContentQuery>,
) -> HttpResult<Json<ForumQuoteContentResponse>> {
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    let target = parse_target(&target_kind, target_id)?;
    validate_quote_read_context(tenant.id, Some(&auth), Some(&request))
        .map_err(crate::controllers::map_forum_error)?;
    ensure_owner_permission(&auth, target)?;
    let locale = normalize_locale_tag(&query.locale).ok_or_else(|| {
        HttpError::bad_request("invalid_locale", "Quote content locale is invalid")
    })?;
    let context = topic_read_audience_port_context(
        ForumTopicReadTransport::Rest,
        ForumTopicReadOperation::QuoteTarget,
        tenant.id,
        &auth,
        Some(&request),
        &locale,
    )
    .map_err(crate::controllers::map_forum_error)?;
    let response = runtime
        .quote_content_read_service()
        .resolve_authenticated_owner_visible(
            tenant.id,
            forum_security(&auth),
            context,
            target,
            revision_id,
            &locale,
        )
        .await
        .map_err(crate::controllers::map_forum_error)?
        .ok_or_else(not_found)?;
    Ok(Json(response))
}
