use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use rustok_api::Permission;
use rustok_api::{AuthContext, RequestContext, TenantContext, has_any_effective_permission};
use rustok_telemetry::metrics;
use rustok_web::{HttpError, HttpResult};
use serde::Deserialize;
use std::time::Instant;
use utoipa::IntoParams;
use uuid::Uuid;

use crate::{
    CategoryListItem, CategoryResponse, CreateCategoryInput, ForumCategoryAudienceReadService,
    ForumCategoryReadOperation, ForumCategoryReadTransport, UpdateCategoryInput,
    category_read_audience_port_context,
};

#[derive(Debug, Deserialize, IntoParams)]
pub struct CategoryListParams {
    pub locale: Option<String>,
    #[serde(flatten)]
    pub pagination: Option<crate::controllers::topics::PaginationParams>,
}

fn forum_security(auth: &AuthContext) -> rustok_core::SecurityContext {
    rustok_core::security_context_from_access_token(
        auth.user_id,
        &auth.grant_type,
        &auth.permissions,
    )
}

#[utoipa::path(
    get,
    path = "/api/forum/categories",
    tag = "forum",
    params(CategoryListParams),
    responses(
        (status = 200, description = "List of categories", body = Vec<CategoryListItem>),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
pub async fn list_categories(
    State(runtime): State<crate::controllers::ForumHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Query(params): Query<CategoryListParams>,
) -> HttpResult<Json<Vec<CategoryListItem>>> {
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %auth.user_id,
        locale = ?params.locale,
        "list_categories"
    );

    ensure_forum_permission(
        &auth,
        &[Permission::FORUM_CATEGORIES_LIST],
        "Permission denied: forum_categories:list required",
    )?;

    let locale = params
        .locale
        .unwrap_or_else(|| request_context.locale.clone());
    let requested_limit = params
        .pagination
        .as_ref()
        .map(|pagination| pagination.per_page);
    let pagination = params.pagination.unwrap_or_default();
    let context = category_read_audience_port_context(
        ForumCategoryReadTransport::Rest,
        ForumCategoryReadOperation::CategoryList,
        tenant.id,
        &auth,
        Some(&request_context),
        &locale,
    )
    .map_err(crate::controllers::map_forum_error)?;
    let service = category_audience_read_service(&runtime);
    let list_started_at = Instant::now();
    let page = service
        .list_authenticated_owner_visible_with_audience_context(
            super::engagement_storage(&tenant, &auth)?,
            forum_security(&auth),
            context,
            pagination.page,
            pagination.limit(),
            Some(rustok_api::PLATFORM_FALLBACK_LOCALE),
        )
        .await
        .map_err(crate::controllers::map_forum_error)?;
    metrics::record_read_path_query(
        "http",
        "forum.list_categories",
        "exact_category_audience_owner",
        list_started_at.elapsed().as_secs_f64(),
        page.total,
    );

    metrics::record_read_path_budget(
        "http",
        "forum.list_categories",
        requested_limit,
        pagination.limit(),
        page.items.len(),
    );

    Ok(Json(page.items))
}

#[utoipa::path(
    get,
    path = "/api/forum/categories/{id}",
    tag = "forum",
    params(
        ("id" = Uuid, Path, description = "Category ID"),
        ("locale" = Option<String>, Query, description = "Locale")
    ),
    responses(
        (status = 200, description = "Category details", body = CategoryResponse),
        (status = 404, description = "Category not found"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
pub async fn get_category(
    State(runtime): State<crate::controllers::ForumHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Path(id): Path<Uuid>,
    Query(params): Query<CategoryListParams>,
) -> HttpResult<Json<CategoryResponse>> {
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_category_id",
            "Category ID must not be nil",
        ));
    }
    tracing::debug!(tenant_id = %tenant.id, category_id = %id, user_id = %auth.user_id, "get_category");

    ensure_forum_permission(
        &auth,
        &[Permission::FORUM_CATEGORIES_READ],
        "Permission denied: forum_categories:read required",
    )?;

    let locale = params
        .locale
        .unwrap_or_else(|| request_context.locale.clone());
    let context = category_read_audience_port_context(
        ForumCategoryReadTransport::Rest,
        ForumCategoryReadOperation::SelectedCategory,
        tenant.id,
        &auth,
        Some(&request_context),
        &locale,
    )
    .map_err(crate::controllers::map_forum_error)?;
    let category = category_audience_read_service(&runtime)
        .get_authenticated_owner_visible_with_audience_context(
            super::engagement_storage(&tenant, &auth)?,
            forum_security(&auth),
            context,
            id,
            Some(rustok_api::PLATFORM_FALLBACK_LOCALE),
        )
        .await
        .map_err(crate::controllers::map_forum_error)?;
    Ok(Json(category))
}

#[utoipa::path(
    post,
    path = "/api/forum/categories",
    tag = "forum",
    request_body = CreateCategoryInput,
    responses(
        (status = 201, description = "Category created", body = CategoryResponse),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
pub async fn create_category(
    State(runtime): State<crate::controllers::ForumHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Json(input): Json<CreateCategoryInput>,
) -> HttpResult<(StatusCode, Json<CategoryResponse>)> {
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if let Some(parent_id) = input.parent_id
        && parent_id.is_nil()
    {
        return Err(HttpError::bad_request(
            "invalid_parent_id",
            "Parent category ID must not be nil",
        ));
    }
    tracing::debug!(tenant_id = %tenant.id, user_id = %auth.user_id, name = %input.name, "create_category");

    ensure_forum_permission(
        &auth,
        &[Permission::FORUM_CATEGORIES_CREATE],
        "Permission denied: forum_categories:create required",
    )?;

    let service = runtime.category_service();
    let category = service
        .create(
            super::engagement_storage(&tenant, &auth)?,
            forum_security(&auth),
            input,
        )
        .await
        .map_err(crate::controllers::map_forum_error)?;
    Ok((StatusCode::CREATED, Json(category)))
}

#[utoipa::path(
    put,
    path = "/api/forum/categories/{id}",
    tag = "forum",
    params(("id" = Uuid, Path, description = "Category ID")),
    request_body = UpdateCategoryInput,
    responses(
        (status = 200, description = "Category updated", body = CategoryResponse),
        (status = 404, description = "Category not found"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
pub async fn update_category(
    State(runtime): State<crate::controllers::ForumHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
    Json(input): Json<UpdateCategoryInput>,
) -> HttpResult<Json<CategoryResponse>> {
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_category_id",
            "Category ID must not be nil",
        ));
    }
    tracing::debug!(tenant_id = %tenant.id, category_id = %id, user_id = %auth.user_id, "update_category");

    ensure_forum_permission(
        &auth,
        &[Permission::FORUM_CATEGORIES_UPDATE],
        "Permission denied: forum_categories:update required",
    )?;

    let service = runtime.category_service();
    let category = service
        .update(
            super::engagement_storage(&tenant, &auth)?,
            id,
            forum_security(&auth),
            input,
        )
        .await
        .map_err(crate::controllers::map_forum_error)?;
    Ok(Json(category))
}

#[utoipa::path(
    delete,
    path = "/api/forum/categories/{id}",
    tag = "forum",
    params(("id" = Uuid, Path, description = "Category ID")),
    responses(
        (status = 204, description = "Category deleted"),
        (status = 404, description = "Category not found"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
pub async fn delete_category(
    State(runtime): State<crate::controllers::ForumHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
) -> HttpResult<StatusCode> {
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_category_id",
            "Category ID must not be nil",
        ));
    }
    tracing::debug!(tenant_id = %tenant.id, category_id = %id, user_id = %auth.user_id, "delete_category");

    ensure_forum_permission(
        &auth,
        &[Permission::FORUM_CATEGORIES_DELETE],
        "Permission denied: forum_categories:delete required",
    )?;

    let service = runtime.category_service();
    service
        .delete(
            super::engagement_storage(&tenant, &auth)?,
            id,
            forum_security(&auth),
        )
        .await
        .map_err(crate::controllers::map_forum_error)?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/forum/categories/{id}/subscription",
    tag = "forum",
    params(("id" = Uuid, Path, description = "Category ID")),
    responses(
        (status = 200, description = "Category subscription updated", body = CategoryResponse),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
pub async fn subscribe_category(
    State(runtime): State<crate::controllers::ForumHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Path(id): Path<Uuid>,
) -> HttpResult<Json<CategoryResponse>> {
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_category_id",
            "Category ID must not be nil",
        ));
    }
    tracing::debug!(tenant_id = %tenant.id, category_id = %id, user_id = %auth.user_id, "subscribe_category");

    ensure_forum_permission(
        &auth,
        &[Permission::FORUM_CATEGORIES_READ],
        "Permission denied: forum_categories:read required",
    )?;

    let context = category_read_audience_port_context(
        ForumCategoryReadTransport::Rest,
        ForumCategoryReadOperation::Subscription,
        tenant.id,
        &auth,
        Some(&request_context),
        request_context.locale.as_str(),
    )
    .map_err(crate::controllers::map_forum_error)?;
    // Build the response only from the exact owner read before committing the
    // mutation: a post-commit read failure must not masquerade as a failed write.
    let mut category = category_audience_read_service(&runtime)
        .get_authenticated_owner_visible_with_audience_context(
            super::engagement_storage(&tenant, &auth)?,
            forum_security(&auth),
            context.clone(),
            id,
            Some(rustok_api::PLATFORM_FALLBACK_LOCALE),
        )
        .await
        .map_err(crate::controllers::map_forum_error)?;
    runtime
        .subscription_service()
        .set_category_subscription(
            super::engagement_storage(&tenant, &auth)?,
            id,
            forum_security(&auth),
            context,
        )
        .await
        .map_err(crate::controllers::map_forum_error)?;
    category.is_subscribed = true;
    Ok(Json(category))
}

#[utoipa::path(
    delete,
    path = "/api/forum/categories/{id}/subscription",
    tag = "forum",
    params(("id" = Uuid, Path, description = "Category ID")),
    responses(
        (status = 200, description = "Category subscription cleared", body = CategoryResponse),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
pub async fn unsubscribe_category(
    State(runtime): State<crate::controllers::ForumHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Path(id): Path<Uuid>,
) -> HttpResult<Json<CategoryResponse>> {
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_category_id",
            "Category ID must not be nil",
        ));
    }
    tracing::debug!(tenant_id = %tenant.id, category_id = %id, user_id = %auth.user_id, "unsubscribe_category");

    ensure_forum_permission(
        &auth,
        &[Permission::FORUM_CATEGORIES_READ],
        "Permission denied: forum_categories:read required",
    )?;

    let context = category_read_audience_port_context(
        ForumCategoryReadTransport::Rest,
        ForumCategoryReadOperation::Subscription,
        tenant.id,
        &auth,
        Some(&request_context),
        request_context.locale.as_str(),
    )
    .map_err(crate::controllers::map_forum_error)?;
    let mut category = category_audience_read_service(&runtime)
        .get_authenticated_owner_visible_with_audience_context(
            super::engagement_storage(&tenant, &auth)?,
            forum_security(&auth),
            context.clone(),
            id,
            Some(rustok_api::PLATFORM_FALLBACK_LOCALE),
        )
        .await
        .map_err(crate::controllers::map_forum_error)?;
    runtime
        .subscription_service()
        .clear_category_subscription(
            super::engagement_storage(&tenant, &auth)?,
            id,
            forum_security(&auth),
            context,
        )
        .await
        .map_err(crate::controllers::map_forum_error)?;
    category.is_subscribed = false;
    Ok(Json(category))
}

fn category_audience_read_service(
    runtime: &crate::controllers::ForumHttpRuntime,
) -> ForumCategoryAudienceReadService {
    match runtime.audience_facts.clone() {
        Some(facts) => {
            ForumCategoryAudienceReadService::with_audience_facts(runtime.db_clone(), facts)
        }
        None => ForumCategoryAudienceReadService::new(runtime.db_clone()),
    }
    .with_taxonomy_port(runtime.taxonomy_port.clone())
}

fn ensure_forum_permission(
    auth: &AuthContext,
    permissions: &[Permission],
    message: &str,
) -> HttpResult<()> {
    if auth.tenant_id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Auth tenant ID must not be nil",
        ));
    }
    if auth.user_id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_user_id",
            "Auth user ID must not be nil",
        ));
    }
    if !has_any_effective_permission(&auth.permissions, permissions) {
        return Err(HttpError::forbidden(
            "forum_permission_denied",
            message.to_string(),
        ));
    }

    Ok(())
}
