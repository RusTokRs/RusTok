use axum::{Extension, Json, extract::State, http::StatusCode};
use rustok_api::Permission;
use rustok_api::{AuthContext, RequestContext, TenantContext, has_any_effective_permission};
use rustok_web::{HttpError, HttpResult};

use crate::{
    ForumTopicReadOperation, ForumTopicReadTransport, ForumWidgetCatalogResponse,
    ForumWidgetContractService, ForumWidgetPreviewResponse, ForumWidgetPropsValidationResponse,
    PreviewForumWidgetInput, ValidateForumWidgetPropsInput, topic_read_audience_port_context,
};

#[utoipa::path(
    get,
    path = "/api/forum/widgets/catalog",
    tag = "forum",
    responses(
        (status = 200, description = "Forum widget contract catalog", body = ForumWidgetCatalogResponse),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
pub async fn get_widget_catalog(
    _runtime: State<crate::controllers::ForumHttpRuntime>,
    auth: AuthContext,
) -> HttpResult<Json<ForumWidgetCatalogResponse>> {
    tracing::debug!(
        user_id = %auth.user_id,
        "Forum get widget catalog requested"
    );
    ensure_forum_permission(
        &auth,
        &[Permission::FORUM_TOPICS_READ],
        "Permission denied: forum_topics:read required",
    )?;

    Ok(Json(ForumWidgetContractService::catalog()))
}

#[utoipa::path(
    post,
    path = "/api/forum/widgets/validate",
    tag = "forum",
    request_body = ValidateForumWidgetPropsInput,
    responses(
        (status = 200, description = "Widget props valid", body = ForumWidgetPropsValidationResponse),
        (status = 422, description = "Widget props invalid", body = ForumWidgetPropsValidationResponse),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
pub async fn validate_widget_props(
    _runtime: State<crate::controllers::ForumHttpRuntime>,
    auth: AuthContext,
    Json(input): Json<ValidateForumWidgetPropsInput>,
) -> HttpResult<(StatusCode, Json<ForumWidgetPropsValidationResponse>)> {
    tracing::debug!(
        user_id = %auth.user_id,
        widget_type = ?input.widget_type,
        "Forum validate widget props requested"
    );
    ensure_forum_permission(
        &auth,
        &[Permission::FORUM_TOPICS_READ],
        "Permission denied: forum_topics:read required",
    )?;

    let response = ForumWidgetContractService::validate_props(input);
    let status = if response.valid {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };

    Ok((status, Json(response)))
}

#[utoipa::path(
    post,
    path = "/api/forum/widgets/preview",
    tag = "forum",
    request_body = PreviewForumWidgetInput,
    responses(
        (status = 200, description = "Forum-owned widget preview", body = ForumWidgetPreviewResponse),
        (status = 422, description = "Widget props invalid", body = ForumWidgetPreviewResponse),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
pub async fn preview_widget(
    State(runtime): State<crate::controllers::ForumHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    admission: Option<Extension<rustok_api::SiteLocaleAdmission>>,
    Json(input): Json<PreviewForumWidgetInput>,
) -> HttpResult<(StatusCode, Json<ForumWidgetPreviewResponse>)> {
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %auth.user_id,
        widget_type = ?input.widget_type,
        "Forum preview widget requested"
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

    let storage = super::engagement_storage(&tenant, &auth)?;
    let publication = crate::ForumPublicationLocale::admit(
        storage,
        Some(&request_context),
        admission.as_ref().map(|proof| &proof.0),
        None,
    )
    .ok_or_else(|| {
        HttpError::forbidden(
            "forum_publication_locale_unavailable",
            "Forum publication language is unavailable",
        )
    })?;
    if !runtime
        .channel_availability
        .for_request(tenant.id, &request_context)
        .await
        .map_err(|_| {
            HttpError::forbidden("forum_channel_unavailable", "Forum channel is unavailable")
        })?
    {
        return Err(HttpError::forbidden(
            "forum_channel_unavailable",
            "Forum channel is unavailable",
        ));
    }
    let audience = topic_read_audience_port_context(
        ForumTopicReadTransport::Rest,
        ForumTopicReadOperation::WidgetPreview,
        tenant.id,
        &auth,
        Some(&request_context),
        publication.requested(),
    )
    .map_err(crate::controllers::map_forum_error)?;
    let response = runtime
        .widget_preview_service()
        .with_publication_locales(publication.policy())
        .preview(
            storage,
            rustok_core::SecurityContext::from_permission_snapshot(
                Some(auth.user_id),
                &auth.permissions,
            ),
            audience,
            Some(publication.default_locale()),
            input,
        )
        .await
        .map_err(crate::controllers::map_forum_error)?;
    let status = if response.valid {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };

    Ok((status, Json(response)))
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
