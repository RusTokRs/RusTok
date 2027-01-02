use axum::{
    Json,
    extract::{Path, Query, State},
};
use rustok_api::{
    AuthContext, Permission, RequestContext, TenantContext, has_any_effective_permission,
};
use rustok_web::{HttpError, HttpResult};
use uuid::Uuid;

use crate::{
    ForumTopicAudienceListService, ForumTopicReadOperation, ForumTopicReadState,
    ForumTopicReadTransport, ForumVisibilityScopedReadStateService, MarkForumTopicReadInput,
    MarkForumTopicsReadBatchInput, MarkForumTopicsReadBatchResult, TopicUnreadCursorPage,
    TopicUnreadCursorQuery, topic_read_audience_port_context,
};

/// The REST response retains the published identity alongside the local state.
#[derive(serde::Serialize, utoipa::ToSchema)]
#[schema(as = ForumTopicReadState)]
pub struct TopicReadStateResponse {
    tenant_id: Uuid,
    #[serde(flatten)]
    #[schema(inline)]
    state: ForumTopicReadState,
}

fn forum_security(auth: &AuthContext) -> rustok_core::SecurityContext {
    rustok_core::SecurityContext::from_permission_snapshot(Some(auth.user_id), &auth.permissions)
}

#[utoipa::path(
    get,
    path = "/api/forum/topics/unread",
    tag = "forum",
    params(
        ("cursor" = Option<String>, Query, description = "Opaque topic cursor"),
        ("limit" = Option<u64>, Query, description = "Bounded page size, maximum 100"),
        ("category_id" = Option<Uuid>, Query, description = "Optional direct category filter"),
        ("status" = Option<crate::TopicStatus>, Query, description = "Optional topic status"),
        ("locale" = Option<String>, Query, description = "Requested locale"),
        ("fallback_locale" = Option<String>, Query, description = "Fallback locale"),
        ("unread_only" = Option<bool>, Query, description = "Return only unread topics")
    ),
    responses(
        (status = 200, description = "Authenticated unread topic projection", body = TopicUnreadCursorPage),
        (status = 400, description = "Invalid cursor or query"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
pub async fn list_unread_topics(
    State(runtime): State<crate::controllers::ForumHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Query(mut query): Query<TopicUnreadCursorQuery>,
) -> HttpResult<Json<TopicUnreadCursorPage>> {
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %auth.user_id,
        category_id = ?query.category_id,
        status = ?query.status,
        unread_only = ?query.unread_only,
        "Forum list unread topics requested"
    );
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    if let Some(category_id) = query.category_id
        && category_id.is_nil()
    {
        return Err(HttpError::bad_request(
            "invalid_category_id",
            "Category ID must not be nil",
        ));
    }
    ensure_forum_permission(
        &auth,
        &[Permission::FORUM_TOPICS_LIST],
        "Permission denied: forum_topics:list required",
    )?;

    let locale = query
        .locale
        .clone()
        .unwrap_or_else(|| request_context.locale.clone());
    query.locale = Some(locale.clone());
    let fallback_locale = query
        .fallback_locale
        .clone()
        .or(Some(rustok_api::PLATFORM_FALLBACK_LOCALE.to_owned()));
    query.fallback_locale = fallback_locale.clone();
    let audience_context = topic_read_audience_port_context(
        ForumTopicReadTransport::Rest,
        ForumTopicReadOperation::TopicList,
        tenant.id,
        &auth,
        Some(&request_context),
        locale.as_str(),
    )
    .map_err(crate::controllers::map_forum_error)?;
    let storage = super::engagement_storage(&tenant, &auth)?;
    let page = topic_audience_list_service(&runtime)
        .list_authenticated_owner_visible_with_unread_audience_context(
            storage,
            forum_security(&auth),
            audience_context,
            query,
            fallback_locale.as_deref(),
        )
        .await
        .map_err(crate::controllers::map_forum_error)?;
    Ok(Json(page))
}

#[utoipa::path(
    get,
    path = "/api/forum/topics/{id}/read-state",
    tag = "forum",
    params(("id" = Uuid, Path, description = "Topic ID")),
    responses(
        (status = 200, description = "Current authenticated topic read state", body = TopicReadStateResponse),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Topic not found")
    )
)]
pub async fn get_topic_read_state(
    State(runtime): State<crate::controllers::ForumHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Path(topic_id): Path<Uuid>,
) -> HttpResult<Json<TopicReadStateResponse>> {
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %auth.user_id,
        topic_id = %topic_id,
        "Forum topic read state requested"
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
    ensure_forum_permission(
        &auth,
        &[Permission::FORUM_TOPICS_READ],
        "Permission denied: forum_topics:read required",
    )?;

    let context = topic_read_audience_port_context(
        ForumTopicReadTransport::Rest,
        ForumTopicReadOperation::SelectedTopic,
        tenant.id,
        &auth,
        Some(&request_context),
        request_context.locale.as_str(),
    )
    .map_err(crate::controllers::map_forum_error)?;
    let storage = super::engagement_storage(&tenant, &auth)?;
    let state = visibility_scoped_read_service(&runtime)
        .get_topic_read_state_with_audience_context(
            storage,
            topic_id,
            forum_security(&auth),
            context,
        )
        .await
        .map_err(crate::controllers::map_forum_error)?;
    Ok(Json(TopicReadStateResponse {
        tenant_id: storage.for_adapter(),
        state,
    }))
}

#[utoipa::path(
    put,
    path = "/api/forum/topics/{id}/read-state",
    tag = "forum",
    params(("id" = Uuid, Path, description = "Topic ID")),
    request_body = MarkForumTopicReadInput,
    responses(
        (status = 200, description = "Monotonic topic read state", body = TopicReadStateResponse),
        (status = 400, description = "Invalid read high-water mark"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Topic not found")
    )
)]
pub async fn mark_topic_read(
    State(runtime): State<crate::controllers::ForumHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Path(topic_id): Path<Uuid>,
    Json(input): Json<MarkForumTopicReadInput>,
) -> HttpResult<Json<TopicReadStateResponse>> {
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %auth.user_id,
        topic_id = %topic_id,
        last_read_position = input.last_read_position,
        last_read_revision = input.last_read_revision,
        "Forum mark topic read requested"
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
    ensure_forum_permission(
        &auth,
        &[Permission::FORUM_TOPICS_READ],
        "Permission denied: forum_topics:read required",
    )?;

    let context = topic_read_audience_port_context(
        ForumTopicReadTransport::Rest,
        ForumTopicReadOperation::MarkRead,
        tenant.id,
        &auth,
        Some(&request_context),
        request_context.locale.as_str(),
    )
    .map_err(crate::controllers::map_forum_error)?;
    let storage = super::engagement_storage(&tenant, &auth)?;
    let state = visibility_scoped_read_service(&runtime)
        .mark_topic_read_with_audience_context(
            storage,
            topic_id,
            forum_security(&auth),
            context,
            input,
        )
        .await
        .map_err(crate::controllers::map_forum_error)?;
    Ok(Json(TopicReadStateResponse {
        tenant_id: storage.for_adapter(),
        state,
    }))
}

#[utoipa::path(
    post,
    path = "/api/forum/categories/{id}/mark-read",
    tag = "forum",
    params(("id" = Uuid, Path, description = "Root category ID")),
    request_body = MarkForumTopicsReadBatchInput,
    responses(
        (status = 200, description = "Bounded exact-visible category-subtree read batch", body = MarkForumTopicsReadBatchResult),
        (status = 400, description = "Invalid batch cursor, scope or limit"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Category unavailable")
    )
)]
pub async fn mark_category_read(
    State(runtime): State<crate::controllers::ForumHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Path(category_id): Path<Uuid>,
    Json(input): Json<MarkForumTopicsReadBatchInput>,
) -> HttpResult<Json<MarkForumTopicsReadBatchResult>> {
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %auth.user_id,
        category_id = %category_id,
        limit = ?input.limit,
        "Forum mark category read requested"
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
    ensure_forum_permission(
        &auth,
        &[Permission::FORUM_TOPICS_READ],
        "Permission denied: forum_topics:read required",
    )?;

    let context = topic_read_audience_port_context(
        ForumTopicReadTransport::Rest,
        ForumTopicReadOperation::MarkCategoryRead,
        tenant.id,
        &auth,
        Some(&request_context),
        request_context.locale.as_str(),
    )
    .map_err(crate::controllers::map_forum_error)?;
    let storage = super::engagement_storage(&tenant, &auth)?;
    let result = visibility_scoped_read_service(&runtime)
        .mark_category_read_with_audience_context(
            storage,
            category_id,
            forum_security(&auth),
            context,
            input,
        )
        .await
        .map_err(crate::controllers::map_forum_error)?;
    Ok(Json(result))
}

#[utoipa::path(
    post,
    path = "/api/forum/topics/mark-all-read",
    tag = "forum",
    request_body = MarkForumTopicsReadBatchInput,
    responses(
        (status = 200, description = "Bounded exact-visible tenant-wide read batch", body = MarkForumTopicsReadBatchResult),
        (status = 400, description = "Invalid batch cursor, scope or limit"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
pub async fn mark_all_topics_read(
    State(runtime): State<crate::controllers::ForumHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    Json(input): Json<MarkForumTopicsReadBatchInput>,
) -> HttpResult<Json<MarkForumTopicsReadBatchResult>> {
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %auth.user_id,
        limit = ?input.limit,
        "Forum mark all topics read requested"
    );
    if tenant.id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_tenant_id",
            "Tenant ID must not be nil",
        ));
    }
    ensure_forum_permission(
        &auth,
        &[Permission::FORUM_TOPICS_READ],
        "Permission denied: forum_topics:read required",
    )?;

    let context = topic_read_audience_port_context(
        ForumTopicReadTransport::Rest,
        ForumTopicReadOperation::MarkAllRead,
        tenant.id,
        &auth,
        Some(&request_context),
        request_context.locale.as_str(),
    )
    .map_err(crate::controllers::map_forum_error)?;
    let storage = super::engagement_storage(&tenant, &auth)?;
    let result = visibility_scoped_read_service(&runtime)
        .mark_all_read_with_audience_context(storage, forum_security(&auth), context, input)
        .await
        .map_err(crate::controllers::map_forum_error)?;
    Ok(Json(result))
}

fn visibility_scoped_read_service(
    runtime: &crate::controllers::ForumHttpRuntime,
) -> ForumVisibilityScopedReadStateService {
    match runtime.audience_facts.clone() {
        Some(facts) => {
            ForumVisibilityScopedReadStateService::with_audience_facts(runtime.db_clone(), facts)
        }
        None => ForumVisibilityScopedReadStateService::new(runtime.db_clone()),
    }
    .with_taxonomy_port(runtime.taxonomy_port.clone())
}

fn topic_audience_list_service(
    runtime: &crate::controllers::ForumHttpRuntime,
) -> ForumTopicAudienceListService {
    let service = match runtime.audience_facts.clone() {
        Some(facts) => ForumTopicAudienceListService::with_audience_facts(
            runtime.db_clone(),
            runtime.event_bus(),
            facts,
        ),
        None => ForumTopicAudienceListService::new(runtime.db_clone(), runtime.event_bus()),
    };
    service
        .with_flex_runtime(runtime.flex_runtime.clone())
        .with_taxonomy_port(runtime.taxonomy_port.clone())
        .with_settings_providers(runtime.settings_providers.clone())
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
