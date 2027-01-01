use axum::{
    Json,
    extract::{Path, State},
};
use rustok_api::Permission;
use rustok_api::{AuthContext, TenantContext, has_any_effective_permission};
use rustok_web::{HttpError, HttpResult};
use uuid::Uuid;

use crate::{
    ForumError, MoveCategoryInput, MoveCategoryResponse, ReorderCategorySiblingsInput,
    ReorderCategorySiblingsResponse,
};

#[utoipa::path(
    put,
    path = "/api/forum/categories/{id}/move",
    tag = "forum",
    params(("id" = Uuid, Path, description = "Category ID")),
    request_body = MoveCategoryInput,
    responses(
        (status = 200, description = "Category moved and sibling positions normalized", body = MoveCategoryResponse),
        (status = 400, description = "Invalid move or hierarchy"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Category not found")
    )
)]
pub async fn move_category(
    State(runtime): State<crate::controllers::ForumHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(category_id): Path<Uuid>,
    Json(input): Json<MoveCategoryInput>,
) -> HttpResult<Json<MoveCategoryResponse>> {
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %auth.user_id,
        category_id = %category_id,
        new_parent_id = ?input.parent_id,
        position = input.position,
        "Forum category move requested"
    );
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if category_id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_category_id",
            "Category ID must not be nil",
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
    ensure_manage_permission(&auth)?;
    let response = runtime
        .category_service()
        .move_category(
            super::engagement_storage(&tenant, &auth)?,
            category_id,
            forum_security(&auth),
            input,
        )
        .await
        .map_err(category_command_error)?;
    Ok(Json(response))
}

#[utoipa::path(
    put,
    path = "/api/forum/categories/reorder",
    tag = "forum",
    request_body = ReorderCategorySiblingsInput,
    responses(
        (status = 200, description = "Complete sibling order replaced atomically", body = ReorderCategorySiblingsResponse),
        (status = 400, description = "Invalid or incomplete sibling order"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
pub async fn reorder_category_siblings(
    State(runtime): State<crate::controllers::ForumHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Json(input): Json<ReorderCategorySiblingsInput>,
) -> HttpResult<Json<ReorderCategorySiblingsResponse>> {
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %auth.user_id,
        parent_id = ?input.parent_id,
        count = input.ordered_category_ids.len(),
        "Forum category siblings reorder requested"
    );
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
    if input.ordered_category_ids.iter().any(|id| id.is_nil()) {
        return Err(HttpError::bad_request(
            "invalid_category_id",
            "Ordered category IDs must not contain nil UUIDs",
        ));
    }
    ensure_manage_permission(&auth)?;
    let response = runtime
        .category_service()
        .reorder_siblings(
            super::engagement_storage(&tenant, &auth)?,
            forum_security(&auth),
            input,
        )
        .await
        .map_err(category_command_error)?;
    Ok(Json(response))
}

fn category_command_error(error: ForumError) -> HttpError {
    crate::controllers::map_forum_error(error)
}

fn forum_security(auth: &AuthContext) -> rustok_core::SecurityContext {
    rustok_core::security_context_from_access_token(
        auth.user_id,
        &auth.grant_type,
        &auth.permissions,
    )
}

fn ensure_manage_permission(auth: &AuthContext) -> HttpResult<()> {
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
    if !has_any_effective_permission(&auth.permissions, &[Permission::FORUM_CATEGORIES_MANAGE]) {
        return Err(HttpError::forbidden(
            "forum_permission_denied",
            "Permission denied: forum_categories:manage required".to_string(),
        ));
    }
    Ok(())
}
