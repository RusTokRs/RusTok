use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use rustok_api::Permission;
use rustok_api::{AuthContext, RequestContext};
use rustok_web::{HttpError, HttpResult};
use serde::Serialize;
use utoipa::ToSchema;
use uuid::Uuid;

use super::authorization::{ensure_blog_permission, security_context};
use super::{BlogHttpRuntime, ensure_blog_module_enabled};
use crate::dto::{CreateTagInput, ListTagsFilter, TagListItem, TagResponse, UpdateTagInput};

#[derive(Debug, Serialize, ToSchema)]
pub struct TagListResponse {
    pub items: Vec<TagListItem>,
    pub total: u64,
}

#[utoipa::path(
    get,
    path = "/api/blog/tags",
    tag = "blog",
    params(ListTagsFilter),
    responses(
        (status = 200, description = "List of Blog tags", body = TagListResponse),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
pub async fn list_tags(
    State(runtime): State<BlogHttpRuntime>,
    binding: rustok_api::bound_table::RequestStorage,
    auth: AuthContext,
    request_context: RequestContext,
    Query(mut filter): Query<ListTagsFilter>,
) -> HttpResult<Json<TagListResponse>> {
    ensure_blog_module_enabled(&runtime, binding.scope).await?;
    ensure_blog_permission(
        &binding,
        &auth,
        &[Permission::TAGS_LIST],
        "Permission denied: tags:list required",
    )?;
    filter.locale = filter.locale.or(Some(request_context.locale.clone()));

    let (items, total) = runtime
        .tag_service()
        .list_tags(binding.scope, security_context(&auth), filter)
        .await
        .map_err(crate::error::public::to_http_error)?;
    Ok(Json(TagListResponse { items, total }))
}

#[utoipa::path(
    get,
    path = "/api/blog/tags/{id}",
    tag = "blog",
    params(
        ("id" = Uuid, Path, description = "Tag ID"),
        ("locale" = Option<String>, Query, description = "Requested locale")
    ),
    responses(
        (status = 200, description = "Blog tag", body = TagResponse),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Tag not found")
    )
)]
pub async fn get_tag(
    State(runtime): State<BlogHttpRuntime>,
    binding: rustok_api::bound_table::RequestStorage,
    auth: AuthContext,
    request_context: RequestContext,
    Path(id): Path<Uuid>,
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> HttpResult<Json<TagResponse>> {
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tag_id",
            "Tag ID must not be nil",
        ));
    }
    ensure_blog_module_enabled(&runtime, binding.scope).await?;
    ensure_blog_permission(
        &binding,
        &auth,
        &[Permission::TAGS_READ],
        "Permission denied: tags:read required",
    )?;
    let locale = params
        .get("locale")
        .map(String::as_str)
        .unwrap_or(request_context.locale.as_str());

    let tag = runtime
        .tag_service()
        .get_tag(binding.scope, security_context(&auth), id, locale)
        .await
        .map_err(crate::error::public::to_http_error)?;
    Ok(Json(tag))
}

#[utoipa::path(
    post,
    path = "/api/blog/tags",
    tag = "blog",
    request_body = CreateTagInput,
    responses(
        (status = 201, description = "Tag created", body = Uuid),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
pub async fn create_tag(
    State(runtime): State<BlogHttpRuntime>,
    binding: rustok_api::bound_table::RequestStorage,
    auth: AuthContext,
    Json(input): Json<CreateTagInput>,
) -> HttpResult<(StatusCode, Json<Uuid>)> {
    ensure_blog_module_enabled(&runtime, binding.scope).await?;
    ensure_blog_permission(
        &binding,
        &auth,
        &[Permission::TAGS_CREATE],
        "Permission denied: tags:create required",
    )?;

    let tag_id = runtime
        .tag_service()
        .create_tag(binding.scope, security_context(&auth), input)
        .await
        .map_err(crate::error::public::to_http_error)?;
    Ok((StatusCode::CREATED, Json(tag_id)))
}

#[utoipa::path(
    put,
    path = "/api/blog/tags/{id}",
    tag = "blog",
    params(("id" = Uuid, Path, description = "Tag ID")),
    request_body = UpdateTagInput,
    responses(
        (status = 200, description = "Tag updated", body = TagResponse),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Tag not found")
    )
)]
pub async fn update_tag(
    State(runtime): State<BlogHttpRuntime>,
    binding: rustok_api::bound_table::RequestStorage,
    auth: AuthContext,
    Path(id): Path<Uuid>,
    Json(input): Json<UpdateTagInput>,
) -> HttpResult<Json<TagResponse>> {
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tag_id",
            "Tag ID must not be nil",
        ));
    }
    ensure_blog_module_enabled(&runtime, binding.scope).await?;
    ensure_blog_permission(
        &binding,
        &auth,
        &[Permission::TAGS_UPDATE],
        "Permission denied: tags:update required",
    )?;

    let tag = runtime
        .tag_service()
        .update_tag(binding.scope, id, security_context(&auth), input)
        .await
        .map_err(crate::error::public::to_http_error)?;
    Ok(Json(tag))
}

#[utoipa::path(
    delete,
    path = "/api/blog/tags/{id}",
    tag = "blog",
    params(("id" = Uuid, Path, description = "Tag ID")),
    responses(
        (status = 204, description = "Tag deleted"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Tag not found")
    )
)]
pub async fn delete_tag(
    State(runtime): State<BlogHttpRuntime>,
    binding: rustok_api::bound_table::RequestStorage,
    auth: AuthContext,
    Path(id): Path<Uuid>,
) -> HttpResult<StatusCode> {
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tag_id",
            "Tag ID must not be nil",
        ));
    }
    ensure_blog_module_enabled(&runtime, binding.scope).await?;
    ensure_blog_permission(
        &binding,
        &auth,
        &[Permission::TAGS_DELETE],
        "Permission denied: tags:delete required",
    )?;

    runtime
        .tag_service()
        .delete_tag(binding.scope, id, security_context(&auth))
        .await
        .map_err(crate::error::public::to_http_error)?;
    Ok(StatusCode::NO_CONTENT)
}
