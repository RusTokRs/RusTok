use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use rustok_api::Permission;
use rustok_api::{AuthContext, RequestContext, has_any_effective_permission};
use rustok_web::{HttpError, HttpResult};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::authorization::{ensure_blog_permission, security_context};
use super::{BlogHttpRuntime, ensure_blog_module_enabled};
use crate::dto::{CommentListItem, CreateCommentInput, ListCommentsFilter, UpdateCommentInput};
use crate::{CommentResponse, ModerateCommentInput};

#[derive(Debug, Serialize, ToSchema)]
pub struct CommentListResponse {
    pub items: Vec<CommentListItem>,
    pub total: u64,
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct DeleteCommentParams {
    pub command_id: Uuid,
    pub expected_revision: i64,
}

#[utoipa::path(
    get,
    path = "/api/blog/posts/{id}/comments",
    tag = "blog",
    params(
        ("id" = Uuid, Path, description = "Post ID"),
        ListCommentsFilter
    ),
    responses(
        (status = 200, description = "Comments of the post", body = CommentListResponse),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Post not found")
    )
)]
pub async fn list_comments(
    State(runtime): State<BlogHttpRuntime>,
    binding: rustok_api::bound_table::RequestStorage,
    auth: AuthContext,
    request_context: RequestContext,
    Path(post_id): Path<Uuid>,
    Query(mut filter): Query<ListCommentsFilter>,
) -> HttpResult<Json<CommentListResponse>> {
    if post_id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_post_id",
            "Post ID must not be nil",
        ));
    }
    ensure_blog_module_enabled(&runtime, binding.scope).await?;
    ensure_blog_permission(
        &binding,
        &auth,
        &[Permission::COMMENTS_LIST],
        "Permission denied: comments:list required",
    )?;
    filter.locale = filter.locale.or(Some(request_context.locale.clone()));

    let (items, total) = runtime
        .comment_service()
        .list_for_post_with_locale_fallback(
            binding.scope,
            security_context(&auth),
            post_id,
            filter,
            Some(binding.default_locale.as_str()),
            request_context.channel_slug.as_deref(),
        )
        .await
        .map_err(crate::error::public::to_http_error)?;
    Ok(Json(CommentListResponse { items, total }))
}

#[utoipa::path(
    post,
    path = "/api/blog/posts/{id}/comments",
    tag = "blog",
    params(("id" = Uuid, Path, description = "Post ID")),
    request_body = CreateCommentInput,
    responses(
        (status = 201, description = "Comment created", body = CommentResponse),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Post not found")
    )
)]
pub async fn create_comment(
    State(runtime): State<BlogHttpRuntime>,
    binding: rustok_api::bound_table::RequestStorage,
    auth: AuthContext,
    request_context: RequestContext,
    Path(post_id): Path<Uuid>,
    Json(input): Json<CreateCommentInput>,
) -> HttpResult<(StatusCode, Json<CommentResponse>)> {
    if post_id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_post_id",
            "Post ID must not be nil",
        ));
    }
    ensure_blog_module_enabled(&runtime, binding.scope).await?;
    ensure_blog_permission(
        &binding,
        &auth,
        &[Permission::COMMENTS_CREATE],
        "Permission denied: comments:create required",
    )?;

    // Authentication alone does not give the caller permission to comment on
    // draft/archived/channel-hidden posts or bypass a disabled/read-only Blog
    // discussion. The canonical public command enforces those policies.
    // Only a Comments moderator may take the owner-only exception.
    let service = runtime.comment_service();
    let security = security_context(&auth);
    let comment =
        if has_any_effective_permission(&auth.permissions, &[Permission::COMMENTS_MODERATE]) {
            service
                .create_comment(binding.scope, security, post_id, input)
                .await
        } else {
            service
                .create_public_comment(
                    binding.scope,
                    security,
                    post_id,
                    request_context.channel_slug.as_deref(),
                    input,
                )
                .await
        }
        .map_err(crate::error::public::to_http_error)?;
    Ok((StatusCode::CREATED, Json(comment)))
}

#[utoipa::path(
    get,
    path = "/api/blog/comments/{id}",
    tag = "blog",
    params(
        ("id" = Uuid, Path, description = "Comment ID"),
        ("locale" = Option<String>, Query, description = "Requested locale")
    ),
    responses(
        (status = 200, description = "Comment", body = CommentResponse),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Comment not found")
    )
)]
pub async fn get_comment(
    State(runtime): State<BlogHttpRuntime>,
    binding: rustok_api::bound_table::RequestStorage,
    auth: AuthContext,
    request_context: RequestContext,
    Path(id): Path<Uuid>,
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> HttpResult<Json<CommentResponse>> {
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_comment_id",
            "Comment ID must not be nil",
        ));
    }
    ensure_blog_module_enabled(&runtime, binding.scope).await?;
    ensure_blog_permission(
        &binding,
        &auth,
        &[Permission::COMMENTS_READ],
        "Permission denied: comments:read required",
    )?;
    let locale = params
        .get("locale")
        .map(String::as_str)
        .unwrap_or(request_context.locale.as_str());

    let comment = runtime
        .comment_service()
        .get_comment_with_locale_fallback_on_channel(
            binding.scope,
            security_context(&auth),
            id,
            locale,
            Some(binding.default_locale.as_str()),
            request_context.channel_slug.as_deref(),
        )
        .await
        .map_err(crate::error::public::to_http_error)?;
    Ok(Json(comment))
}

#[utoipa::path(
    put,
    path = "/api/blog/comments/{id}",
    tag = "blog",
    params(("id" = Uuid, Path, description = "Comment ID")),
    request_body = UpdateCommentInput,
    responses(
        (status = 200, description = "Comment updated", body = CommentResponse),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Comment not found"),
        (status = 409, description = "Comment revision or command identity conflict")
    )
)]
pub async fn update_comment(
    State(runtime): State<BlogHttpRuntime>,
    binding: rustok_api::bound_table::RequestStorage,
    auth: AuthContext,
    Path(id): Path<Uuid>,
    Json(input): Json<UpdateCommentInput>,
) -> HttpResult<Json<CommentResponse>> {
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_comment_id",
            "Comment ID must not be nil",
        ));
    }
    ensure_blog_module_enabled(&runtime, binding.scope).await?;
    ensure_blog_permission(
        &binding,
        &auth,
        &[Permission::COMMENTS_UPDATE],
        "Permission denied: comments:update required",
    )?;

    let comment = runtime
        .comment_service()
        .update_comment(binding.scope, id, security_context(&auth), input)
        .await
        .map_err(crate::error::public::to_http_error)?;
    Ok(Json(comment))
}

#[utoipa::path(
    delete,
    path = "/api/blog/comments/{id}",
    tag = "blog",
    params(
        ("id" = Uuid, Path, description = "Comment ID"),
        DeleteCommentParams
    ),
    responses(
        (status = 204, description = "Comment deleted"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Comment not found"),
        (status = 409, description = "Comment revision or command identity conflict")
    )
)]
pub async fn delete_comment(
    State(runtime): State<BlogHttpRuntime>,
    binding: rustok_api::bound_table::RequestStorage,
    auth: AuthContext,
    Path(id): Path<Uuid>,
    Query(params): Query<DeleteCommentParams>,
) -> HttpResult<StatusCode> {
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_comment_id",
            "Comment ID must not be nil",
        ));
    }
    ensure_blog_module_enabled(&runtime, binding.scope).await?;
    ensure_blog_permission(
        &binding,
        &auth,
        &[Permission::COMMENTS_DELETE],
        "Permission denied: comments:delete required",
    )?;

    runtime
        .comment_service()
        .delete_comment(
            binding.scope,
            id,
            security_context(&auth),
            params.command_id,
            params.expected_revision,
        )
        .await
        .map_err(crate::error::public::to_http_error)?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/blog/comments/{id}/moderate",
    tag = "blog",
    params(
        ("id" = Uuid, Path, description = "Comment ID")
    ),
    request_body = ModerateCommentInput,
    responses(
        (status = 200, description = "Comment moderated", body = CommentResponse),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Comment not found")
    )
)]
pub async fn moderate_comment(
    State(runtime): State<BlogHttpRuntime>,
    binding: rustok_api::bound_table::RequestStorage,
    auth: AuthContext,
    request_context: RequestContext,
    Path(id): Path<Uuid>,
    Json(mut input): Json<ModerateCommentInput>,
) -> HttpResult<Json<CommentResponse>> {
    tracing::debug!(
        storage = ?binding.scope,
        comment_id = %id,
        "Handling moderate_comment HTTP request"
    );
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_comment_id",
            "Comment ID must not be nil",
        ));
    }
    if input.command_id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_command_id",
            "Command ID must not be nil",
        ));
    }
    ensure_blog_module_enabled(&runtime, binding.scope).await?;
    ensure_blog_permission(
        &binding,
        &auth,
        &[Permission::COMMENTS_MODERATE],
        "Permission denied: comments:moderate required",
    )?;

    let locale = input
        .locale
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| request_context.locale.clone());
    input.locale = Some(locale);

    let service = runtime.comment_service();
    let comment = service
        .moderate_comment(
            binding.scope,
            id,
            rustok_core::security_context_from_access_token(
                auth.user_id,
                &auth.grant_type,
                &auth.permissions,
            ),
            input,
            Some(binding.default_locale.as_str()),
        )
        .await
        .map_err(crate::error::public::to_http_error)?;

    Ok(Json(comment))
}
