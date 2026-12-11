use crate::topic_read_transport::{
    ForumTopicReadOperation, ForumTopicReadTransport, topic_read_audience_port_context,
};
use axum::{
    Json,
    extract::{Path, State},
};
use rustok_api::{
    AuthContext, Permission, RequestContext, TenantContext, has_any_effective_permission,
};

use rustok_web::{HttpError, HttpResult};
use uuid::Uuid;

use crate::{ForumError, ForumRelationSnapshotResponse, SetForumQuotesInput};

fn forum_security(auth: &AuthContext) -> rustok_core::SecurityContext {
    rustok_core::security_context_from_access_token(
        auth.user_id,
        &auth.grant_type,
        &auth.permissions,
    )
}

fn ensure_permission(
    auth: &AuthContext,
    permission: Permission,
    message: &'static str,
) -> HttpResult<()> {
    if auth.tenant_id.is_nil() {
        return Err(HttpError::unauthorized(
            "invalid_auth_tenant_id",
            "Authenticated tenant ID must not be nil",
        ));
    }
    if auth.user_id.is_nil() {
        return Err(HttpError::unauthorized(
            "invalid_auth_user_id",
            "Authenticated user ID must not be nil",
        ));
    }
    if has_any_effective_permission(&auth.permissions, &[permission]) {
        Ok(())
    } else {
        Err(HttpError::forbidden("forum_permission_denied", message))
    }
}

fn quote_command_error(error: ForumError) -> HttpError {
    crate::controllers::map_forum_error(error)
}

#[utoipa::path(
    put,
    path = "/api/forum/topics/{id}/quotes",
    tag = "forum",
    params(("id" = Uuid, Path, description = "Topic ID")),
    request_body = SetForumQuotesInput,
    responses(
        (status = 200, description = "Topic quote relations replaced", body = ForumRelationSnapshotResponse),
        (status = 400, description = "Invalid quote relation"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Topic not found")
    )
)]
pub async fn set_topic_quotes(
    State(runtime): State<crate::controllers::ForumHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Path(topic_id): Path<Uuid>,
    Json(input): Json<SetForumQuotesInput>,
) -> HttpResult<Json<ForumRelationSnapshotResponse>> {
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %auth.user_id,
        topic_id = %topic_id,
        quote_count = input.quotes.len(),
        "Forum topic quotes update requested"
    );
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if topic_id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_topic_id",
            "Topic ID must not be nil",
        ));
    }
    if input.quotes.iter().any(|q| q.target_id.is_nil()) {
        return Err(HttpError::bad_request(
            "invalid_target_id",
            "Quoted target ID must not be nil",
        ));
    }
    ensure_permission(
        &auth,
        Permission::FORUM_TOPICS_UPDATE,
        "Permission denied: forum_topics:update required",
    )?;
    let quote_context = topic_read_audience_port_context(
        ForumTopicReadTransport::Rest,
        ForumTopicReadOperation::QuoteTarget,
        tenant.id,
        &auth,
        Some(&request_context),
        if request_context.locale.trim().is_empty() {
            tenant.default_locale.as_str()
        } else {
            request_context.locale.as_str()
        },
    )
    .map_err(quote_command_error)?;
    let response = runtime
        .quote_command_service()
        .with_quote_audience_context(quote_context)
        .set_topic_quotes(tenant.id, topic_id, forum_security(&auth), input)
        .await
        .map_err(quote_command_error)?;
    Ok(Json(response))
}

#[utoipa::path(
    put,
    path = "/api/forum/replies/{id}/quotes",
    tag = "forum",
    params(("id" = Uuid, Path, description = "Reply ID")),
    request_body = SetForumQuotesInput,
    responses(
        (status = 200, description = "Reply quote relations replaced", body = ForumRelationSnapshotResponse),
        (status = 400, description = "Invalid quote relation"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Reply not found")
    )
)]
pub async fn set_reply_quotes(
    State(runtime): State<crate::controllers::ForumHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Path(reply_id): Path<Uuid>,
    Json(input): Json<SetForumQuotesInput>,
) -> HttpResult<Json<ForumRelationSnapshotResponse>> {
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %auth.user_id,
        reply_id = %reply_id,
        quote_count = input.quotes.len(),
        "Forum reply quotes update requested"
    );
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if reply_id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_reply_id",
            "Reply ID must not be nil",
        ));
    }
    if input.quotes.iter().any(|q| q.target_id.is_nil()) {
        return Err(HttpError::bad_request(
            "invalid_target_id",
            "Quoted target ID must not be nil",
        ));
    }
    ensure_permission(
        &auth,
        Permission::FORUM_REPLIES_UPDATE,
        "Permission denied: forum_replies:update required",
    )?;
    let quote_context = topic_read_audience_port_context(
        ForumTopicReadTransport::Rest,
        ForumTopicReadOperation::QuoteTarget,
        tenant.id,
        &auth,
        Some(&request_context),
        if request_context.locale.trim().is_empty() {
            tenant.default_locale.as_str()
        } else {
            request_context.locale.as_str()
        },
    )
    .map_err(quote_command_error)?;
    let response = runtime
        .quote_command_service()
        .with_quote_audience_context(quote_context)
        .set_reply_quotes(tenant.id, reply_id, forum_security(&auth), input)
        .await
        .map_err(quote_command_error)?;
    Ok(Json(response))
}
