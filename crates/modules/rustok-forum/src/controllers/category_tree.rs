use axum::{
    Json,
    extract::{Query, State},
};
use rustok_api::Permission;
use rustok_api::{AuthContext, RequestContext, TenantContext, has_any_effective_permission};
use rustok_telemetry::metrics;
use rustok_web::{HttpError, HttpResult};
use serde::Deserialize;
use std::time::Instant;
use utoipa::IntoParams;

use crate::{
    CategoryTreeQuery, CategoryTreeResponse, ForumCategoryAudienceReadService,
    ForumCategoryReadOperation, ForumCategoryReadTransport, ForumError,
    MAX_FORUM_CATEGORY_TREE_NODES, category_read_audience_port_context,
};

#[derive(Debug, Deserialize, IntoParams)]
pub struct CategoryTreeParams {
    pub locale: Option<String>,
    pub fallback_locale: Option<String>,
}

#[utoipa::path(
    get,
    path = "/api/forum/categories/tree",
    tag = "forum",
    params(CategoryTreeParams),
    responses(
        (status = 200, description = "Canonical nested category tree", body = CategoryTreeResponse),
        (status = 400, description = "Invalid locale or corrupted tree"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Category not found"),
        (status = 500, description = "Internal forum read failure")
    )
)]
pub async fn get_category_tree(
    State(runtime): State<crate::controllers::ForumHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Query(params): Query<CategoryTreeParams>,
) -> HttpResult<Json<CategoryTreeResponse>> {
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %auth.user_id,
        locale = ?params.locale,
        fallback_locale = ?params.fallback_locale,
        "Forum category tree requested"
    );
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    ensure_forum_permission(
        &auth,
        &[Permission::FORUM_CATEGORIES_LIST],
        "Permission denied: forum_categories:list required",
    )?;

    let locale = params
        .locale
        .unwrap_or_else(|| request_context.locale.clone());
    let query = CategoryTreeQuery {
        locale: Some(locale.clone()),
        fallback_locale: Some(
            params
                .fallback_locale
                .unwrap_or_else(|| rustok_api::PLATFORM_FALLBACK_LOCALE.to_owned()),
        ),
    };
    let context = category_read_audience_port_context(
        ForumCategoryReadTransport::Rest,
        ForumCategoryReadOperation::CategoryTree,
        tenant.id,
        &auth,
        Some(&request_context),
        &locale,
    )
    .map_err(category_tree_error)?;
    let service = match runtime.audience_facts.clone() {
        Some(facts) => {
            ForumCategoryAudienceReadService::with_audience_facts(runtime.db_clone(), facts)
        }
        None => ForumCategoryAudienceReadService::new(runtime.db_clone()),
    }
    .with_taxonomy_port(runtime.taxonomy_port.clone());

    let started_at = Instant::now();
    let tree = service
        .tree_authenticated_owner_visible_with_audience_context(
            super::engagement_storage(&tenant, &auth)?,
            forum_security(&auth),
            context,
            query,
        )
        .await
        .map_err(category_tree_error)?;

    metrics::record_read_path_query(
        "http",
        "forum.category_tree",
        "exact_category_audience_owner",
        started_at.elapsed().as_secs_f64(),
        tree.total_nodes as u64,
    );
    metrics::record_read_path_budget(
        "http",
        "forum.category_tree",
        None,
        MAX_FORUM_CATEGORY_TREE_NODES,
        tree.total_nodes as usize,
    );

    Ok(Json(tree))
}

fn category_tree_error(error: ForumError) -> HttpError {
    crate::controllers::map_forum_error(error)
}

fn forum_security(auth: &AuthContext) -> rustok_core::SecurityContext {
    rustok_core::security_context_from_access_token(
        auth.user_id,
        &auth.grant_type,
        &auth.permissions,
    )
}

fn ensure_forum_permission(
    auth: &AuthContext,
    permissions: &[Permission],
    message: &str,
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
    if !has_any_effective_permission(&auth.permissions, permissions) {
        return Err(HttpError::forbidden(
            "forum_permission_denied",
            message.to_string(),
        ));
    }

    Ok(())
}
