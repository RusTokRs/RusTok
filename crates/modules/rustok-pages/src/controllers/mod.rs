// use anyhow removed
use axum::{
    Extension, Json,
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::Response,
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use rustok_api::HostRuntimeContext;
use rustok_api::{Action, Permission, Resource};
use rustok_api::{AuthContext, RequestContext, TenantContext, has_any_effective_permission};
use rustok_core::events::TransactionalEventBus;
use rustok_web::{HttpError, HttpResult};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::services::rbac::can_read_non_public_pages;
use crate::{
    CANNOT_DELETE_PUBLISHED_ERROR_CODE, CreatePageInput, PAGE_BODY_REVISION_NOT_FOUND,
    PAGE_DOCUMENT_REVISION_CONFLICT, PAGE_PUBLISH_SCHEDULE_NOT_FOUND, PageBodyRevisionResponse,
    PageBuilderArtifactService, PagePublishScheduleResponse, PageResponse, PageService,
    PagesCacheReadRuntime, PagesError, PatchPageMetadataInput, RestorePageBodyRevisionInput,
    SavePageDocumentInput, SchedulePagePublishInput,
};

const ARTIFACT_VARY: &str = "X-Tenant-ID, X-Tenant-Slug, X-Channel-Slug, X-Channel-ID";
const ARTIFACT_CACHE_CONTROL: &str = "public, no-cache";

#[derive(Debug, Deserialize, IntoParams, ToSchema)]
pub struct GetPageParams {
    pub slug: Option<String>,
    pub locale: Option<String>,
}

#[derive(Debug, Deserialize, IntoParams, ToSchema)]
pub struct GetPageArtifactParams {
    pub locale: String,
}

#[derive(Clone)]
pub struct PagesHttpRuntime {
    service: PageService,
    cache: Option<PagesCacheReadRuntime>,
    channel_availability: crate::PagesChannelAvailability,
}

#[derive(Debug, thiserror::Error)]
pub enum PagesControllerError {
    #[error("pages HTTP routes require {0} in HostRuntimeContext")]
    MissingHostDependency(&'static str),
}

impl PagesHttpRuntime {
    fn cache(&self) -> Option<&PagesCacheReadRuntime> {
        self.cache.as_ref()
    }

    fn from_host(runtime: &HostRuntimeContext) -> Result<Self, PagesControllerError> {
        let event_bus = runtime.shared_get::<TransactionalEventBus>().ok_or(
            PagesControllerError::MissingHostDependency("TransactionalEventBus"),
        )?;
        Ok(Self {
            service: PageService::new(runtime.db_clone(), event_bus)
                .with_module_settings_host(Some(runtime)),
            cache: runtime.shared_get::<PagesCacheReadRuntime>(),
            channel_availability: crate::PagesChannelAvailability::from_host(runtime),
        })
    }
}

fn page_security(auth: &AuthContext) -> rustok_core::SecurityContext {
    rustok_core::security_context_from_access_token(
        auth.user_id,
        &auth.grant_type,
        &auth.permissions,
    )
}

#[utoipa::path(
    get,
    path = "/api/pages",
    tag = "pages",
    params(GetPageParams),
    responses(
        (status = 200, description = "Page content", body = PageResponse),
        (status = 404, description = "Page not found"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
pub async fn get_page(
    State(runtime): State<PagesHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    request_context: RequestContext,
    publication: Option<Extension<rustok_channel_ports::ChannelLocaleProjection>>,
    Query(params): Query<GetPageParams>,
) -> HttpResult<Json<PageResponse>> {
    ensure_pages_permission(&auth, Permission::PAGES_READ)?;
    let page_not_found = || HttpError::not_found("page_not_found", "Page not found");

    // A token without a page authoring permission reads as a visitor of the request channel,
    // exactly like the GraphQL read: the channel module binding and the page channel list
    // apply. A page author resolves the page on any channel.
    let security = page_security(&auth);
    let is_author = can_read_non_public_pages(&security);
    if !is_author
        && !pages_module_enabled_for_channel(&runtime, tenant.id, &request_context).await?
    {
        return Err(page_not_found());
    }

    let slug = params.slug.unwrap_or_else(|| "home".to_string());
    let locale = params
        .locale
        .unwrap_or_else(|| request_context.locale.clone());

    let service = &runtime.service;
    let fallback = None;
    let page = if is_author {
        service
            .get_by_slug_with_locale_fallback(tenant.id, security, &locale, &slug, fallback)
            .await
    } else {
        let locales = crate::PagePublicationLocales::from_request(
            tenant.id,
            Some(&request_context),
            None,
            publication.as_ref().map(|p| &p.0),
            Some(&locale),
        )
        .map_err(map_pages_error)?;
        service
            .clone()
            .with_publication_locales(&locales)
            .get_public_by_slug_with_locale_fallback(
                tenant.id,
                security,
                locales.requested(),
                &slug,
                Some(locales.default_locale()),
                request_context.channel_slug.as_deref(),
            )
            .await
    }
    .map_err(map_pages_error)?;

    page.map(Json).ok_or_else(page_not_found)
}

#[utoipa::path(
    get,
    path = "/api/pages/{id}/artifact",
    tag = "pages",
    params(
        ("id" = Uuid, Path, description = "Page ID"),
        GetPageArtifactParams
    ),
    responses(
        (status = 200, description = "Published static landing artifact", content_type = "text/html"),
        (status = 304, description = "Artifact has not changed"),
        (status = 404, description = "Published artifact not found")
    )
)]
pub async fn get_page_artifact(
    State(runtime): State<PagesHttpRuntime>,
    tenant: TenantContext,
    request_context: RequestContext,
    publication: Option<Extension<rustok_channel_ports::ChannelLocaleProjection>>,
    Path(id): Path<Uuid>,
    Query(params): Query<GetPageArtifactParams>,
    headers: HeaderMap,
) -> HttpResult<Response> {
    ensure_pages_module_enabled_for_channel(&runtime, tenant.id, &request_context).await?;

    let locale = rustok_api::normalize_locale_tag(&params.locale).ok_or_else(|| {
        HttpError::bad_request(
            "invalid_page_artifact_locale",
            "Artifact locale must be a valid normalized locale tag",
        )
    })?;
    let locales = crate::PagePublicationLocales::from_request(
        tenant.id,
        Some(&request_context),
        None,
        publication.as_ref().map(|p| &p.0),
        Some(&locale),
    )
    .map_err(map_pages_error)?;
    let artifact = PageBuilderArtifactService::new(runtime.service.database().clone())
        .with_publication_locales(Some(&locales))
        .with_cache(runtime.cache().cloned())
        .load_public_bound_artifact_with_fallback(
            tenant.id,
            id,
            locales.requested(),
            Some(locales.default_locale()),
            request_context.channel_slug.as_deref(),
        )
        .await
        .map_err(map_pages_error)?
        .ok_or_else(|| {
            HttpError::not_found(
                "page_artifact_not_found",
                "Published page artifact was not found",
            )
        })?;

    let etag = format!("\"{}\"", artifact.artifact_hash);
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| etag_matches(value, &etag))
    {
        // INVARIANT: All static HTTP headers and status code passed to builder are well-formed.
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, etag)
            .header(header::CONTENT_LANGUAGE, artifact.locale.as_str())
            .header(header::VARY, ARTIFACT_VARY)
            .header(header::CACHE_CONTROL, ARTIFACT_CACHE_CONTROL)
            .body(Body::empty())
            .map_err(|error| {
                HttpError::internal(format!(
                    "failed to construct artifact 304 response: {error}"
                ))
            });
    }

    let csp = artifact_content_security_policy(&artifact.css);
    // INVARIANT: All static HTTP headers and status code passed to builder are well-formed.
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CONTENT_LANGUAGE, artifact.locale.as_str())
        .header(header::ETAG, etag)
        .header(header::VARY, ARTIFACT_VARY)
        .header(header::CACHE_CONTROL, ARTIFACT_CACHE_CONTROL)
        .header("content-security-policy", csp)
        .header("referrer-policy", "strict-origin-when-cross-origin")
        .header("x-content-type-options", "nosniff")
        .header("cross-origin-resource-policy", "same-origin")
        .body(Body::from(artifact.document_html))
        .map_err(|error| {
            HttpError::internal(format!("failed to construct artifact response: {error}"))
        })
}

#[utoipa::path(
    post,
    path = "/api/admin/pages",
    tag = "pages",
    request_body = CreatePageInput,
    responses(
        (status = 201, description = "Page created", body = PageResponse),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
pub async fn create_page(
    State(runtime): State<PagesHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Json(input): Json<CreatePageInput>,
) -> HttpResult<(StatusCode, Json<PageResponse>)> {
    ensure_pages_permission(&auth, Permission::PAGES_CREATE)?;
    if input.publish {
        ensure_pages_permission(&auth, Permission::new(Resource::Pages, Action::Publish))?;
    }

    let page = runtime
        .service
        .create(tenant.id, page_security(&auth), input)
        .await
        .map_err(map_pages_error)?;
    Ok((StatusCode::CREATED, Json(page)))
}

#[utoipa::path(
    patch,
    path = "/api/admin/pages/{id}/metadata",
    tag = "pages",
    params(("id" = Uuid, Path, description = "Page ID")),
    request_body = PatchPageMetadataInput,
    responses(
        (status = 200, description = "Page metadata updated", body = PageResponse),
        (status = 409, description = "Metadata version conflict"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
pub async fn patch_page_metadata(
    State(runtime): State<PagesHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
    Json(input): Json<PatchPageMetadataInput>,
) -> HttpResult<Json<PageResponse>> {
    ensure_pages_permission(&auth, Permission::PAGES_UPDATE)?;
    runtime
        .service
        .patch_metadata(tenant.id, page_security(&auth), id, input)
        .await
        .map(Json)
        .map_err(map_pages_error)
}

#[utoipa::path(
    put,
    path = "/api/admin/pages/{id}/document",
    tag = "pages",
    params(("id" = Uuid, Path, description = "Page ID")),
    request_body = SavePageDocumentInput,
    responses(
        (status = 200, description = "Page document saved", body = PageResponse),
        (status = 409, description = "Document revision conflict"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
pub async fn save_page_document(
    State(runtime): State<PagesHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
    Json(input): Json<SavePageDocumentInput>,
) -> HttpResult<Json<PageResponse>> {
    ensure_pages_permission(&auth, Permission::PAGES_UPDATE)?;
    runtime
        .service
        .save_document(tenant.id, page_security(&auth), id, input)
        .await
        .map(Json)
        .map_err(map_pages_error)
}

#[utoipa::path(
    get,
    path = "/api/admin/pages/{id}/document/history",
    tag = "pages",
    params(
        ("id" = Uuid, Path, description = "Page ID"),
        PageBodyHistoryQuery,
    ),
    responses(
        (status = 200, description = "Body revision journal metadata, newest first", body = [PageBodyRevisionResponse]),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
pub async fn page_body_revision_history(
    State(runtime): State<PagesHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
    axum::extract::Query(locale): axum::extract::Query<PageBodyHistoryQuery>,
) -> HttpResult<Json<Vec<PageBodyRevisionResponse>>> {
    // The journal follows the document read rule: save or publish authority. The service
    // applies it to the page author; this is the permission preflight only.
    ensure_any_pages_permission(
        &auth,
        &[
            Permission::PAGES_UPDATE,
            Permission::new(Resource::Pages, Action::Publish),
        ],
    )?;
    runtime
        .service
        .body_revision_history(tenant.id, page_security(&auth), id, &locale.locale)
        .await
        .map(Json)
        .map_err(map_pages_error)
}

#[derive(Debug, serde::Deserialize, utoipa::IntoParams, utoipa::ToSchema)]
pub struct PageBodyHistoryQuery {
    pub locale: String,
}

#[utoipa::path(
    post,
    path = "/api/admin/pages/{id}/document/restore",
    tag = "pages",
    params(("id" = Uuid, Path, description = "Page ID")),
    request_body = RestorePageBodyRevisionInput,
    responses(
        (status = 200, description = "Body revision restored", body = PageResponse),
        (status = 404, description = "Body revision not found"),
        (status = 409, description = "Document revision conflict"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
pub async fn restore_page_body_revision(
    State(runtime): State<PagesHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
    Json(input): Json<RestorePageBodyRevisionInput>,
) -> HttpResult<Json<PageResponse>> {
    ensure_pages_permission(&auth, Permission::PAGES_UPDATE)?;
    runtime
        .service
        .restore_body_revision(tenant.id, page_security(&auth), id, input)
        .await
        .map(Json)
        .map_err(map_pages_error)
}

#[utoipa::path(
    post,
    path = "/api/admin/pages/{id}/duplicate",
    tag = "pages",
    params(("id" = Uuid, Path, description = "Page ID")),
    responses(
        (status = 201, description = "Page duplicated into a new draft", body = PageResponse),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
pub async fn duplicate_page(
    State(runtime): State<PagesHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
) -> HttpResult<(StatusCode, Json<PageResponse>)> {
    ensure_pages_permission(&auth, Permission::PAGES_CREATE)?;
    let page = runtime
        .service
        .duplicate_page(tenant.id, page_security(&auth), id)
        .await
        .map_err(map_pages_error)?;
    Ok((StatusCode::CREATED, Json(page)))
}

#[utoipa::path(
    get,
    path = "/api/admin/pages/{id}/publish-schedule",
    tag = "pages",
    params(("id" = Uuid, Path, description = "Page ID")),
    responses(
        (status = 200, description = "Most recent scheduled publication job", body = PagePublishScheduleResponse),
        (status = 404, description = "The page has no publish schedule"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
pub async fn page_publish_schedule(
    State(runtime): State<PagesHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
) -> HttpResult<Json<PagePublishScheduleResponse>> {
    ensure_pages_permission(&auth, Permission::PAGES_READ)?;
    runtime
        .service
        .page_publish_schedule(tenant.id, page_security(&auth), id)
        .await
        .map_err(map_pages_error)?
        .map(Json)
        .ok_or_else(|| {
            HttpError::not_found(
                PAGE_PUBLISH_SCHEDULE_NOT_FOUND,
                format!("Page `{id}` has no publish schedule"),
            )
        })
}

#[utoipa::path(
    post,
    path = "/api/admin/pages/{id}/publish-schedule",
    tag = "pages",
    params(("id" = Uuid, Path, description = "Page ID")),
    request_body = SchedulePagePublishInput,
    responses(
        (status = 200, description = "Publication scheduled (a pending schedule is rewritten in place)", body = PagePublishScheduleResponse),
        (status = 400, description = "Invalid schedule time or publish command"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
pub async fn schedule_page_publish(
    State(runtime): State<PagesHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
    Json(input): Json<SchedulePagePublishInput>,
) -> HttpResult<Json<PagePublishScheduleResponse>> {
    ensure_pages_permission(&auth, Permission::new(Resource::Pages, Action::Publish))?;
    runtime
        .service
        .schedule_publish(tenant.id, page_security(&auth), id, input)
        .await
        .map(Json)
        .map_err(map_pages_error)
}

#[utoipa::path(
    delete,
    path = "/api/admin/pages/{id}/publish-schedule",
    tag = "pages",
    params(("id" = Uuid, Path, description = "Page ID")),
    responses(
        (status = 200, description = "Pending scheduled publication canceled", body = PagePublishScheduleResponse),
        (status = 404, description = "The page has no publish schedule"),
        (status = 409, description = "The schedule is not pending and cannot be canceled"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
pub async fn cancel_page_publish(
    State(runtime): State<PagesHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
) -> HttpResult<Json<PagePublishScheduleResponse>> {
    ensure_pages_permission(&auth, Permission::new(Resource::Pages, Action::Publish))?;
    runtime
        .service
        .cancel_scheduled_publish(tenant.id, page_security(&auth), id)
        .await
        .map(Json)
        .map_err(map_pages_error)
}

#[utoipa::path(
    delete,
    path = "/api/admin/pages/{id}",
    tag = "pages",
    params(("id" = Uuid, Path, description = "Page ID")),
    responses(
        (status = 204, description = "Page deleted"),
        (status = 409, description = "Published page must be unpublished before deletion"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
pub async fn delete_page(
    State(runtime): State<PagesHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
) -> HttpResult<StatusCode> {
    ensure_pages_permission(&auth, Permission::PAGES_DELETE)?;
    runtime
        .service
        .delete(tenant.id, page_security(&auth), id)
        .await
        .map_err(map_pages_error)?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn axum_router(runtime: &HostRuntimeContext) -> Result<axum::Router, PagesControllerError> {
    let state = PagesHttpRuntime::from_host(runtime)?;
    Ok(axum::Router::new()
        .route("/api/pages", axum::routing::get(get_page))
        .route(
            "/api/pages/{id}/artifact",
            axum::routing::get(get_page_artifact),
        )
        .route("/api/admin/pages", axum::routing::post(create_page))
        .route("/api/admin/pages/{id}", axum::routing::delete(delete_page))
        .route(
            "/api/admin/pages/{id}/metadata",
            axum::routing::patch(patch_page_metadata),
        )
        .route(
            "/api/admin/pages/{id}/document",
            axum::routing::put(save_page_document),
        )
        .route(
            "/api/admin/pages/{id}/document/history",
            axum::routing::get(page_body_revision_history),
        )
        .route(
            "/api/admin/pages/{id}/document/restore",
            axum::routing::post(restore_page_body_revision),
        )
        .route(
            "/api/admin/pages/{id}/duplicate",
            axum::routing::post(duplicate_page),
        )
        .with_state(state))
}

/// Whether the Pages module is bound to the request channel. A request without a resolved
/// channel id is not restricted by a binding.
async fn pages_module_enabled_for_channel(
    runtime: &PagesHttpRuntime,
    tenant_id: Uuid,
    request_context: &RequestContext,
) -> HttpResult<bool> {
    runtime
        .channel_availability
        .for_request(tenant_id, Some(request_context))
        .await
        .map_err(|error| {
            tracing::error!(
                channel_id = ?request_context.channel_id,
                code = %error.code,
                "failed to evaluate Pages module availability for the request channel"
            );
            HttpError::internal("Unable to evaluate channel availability")
        })
}

async fn ensure_pages_module_enabled_for_channel(
    runtime: &PagesHttpRuntime,
    tenant_id: Uuid,
    request_context: &RequestContext,
) -> HttpResult<()> {
    if pages_module_enabled_for_channel(runtime, tenant_id, request_context).await? {
        Ok(())
    } else {
        Err(HttpError::not_found(
            "page_artifact_not_found",
            "Published page artifact was not found",
        ))
    }
}

fn etag_matches(if_none_match: &str, etag: &str) -> bool {
    if_none_match
        .split(',')
        .map(str::trim)
        .any(|candidate| candidate == "*" || candidate == etag)
}

fn artifact_content_security_policy(css: &str) -> String {
    let style_hash = BASE64.encode(Sha256::digest(css.as_bytes()));
    format!(
        "default-src 'none'; style-src 'sha256-{style_hash}'; img-src 'self' https: data:; media-src 'self' https:; font-src 'self' https: data:; connect-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'self'"
    )
}

fn map_pages_error(error: PagesError) -> HttpError {
    let message = error.to_string();
    match error {
        PagesError::VersionConflict { .. } => HttpError::new(
            StatusCode::CONFLICT,
            "page_metadata_version_conflict",
            message,
        ),
        PagesError::CannotDeletePublished => HttpError::new(
            StatusCode::CONFLICT,
            CANNOT_DELETE_PUBLISHED_ERROR_CODE.to_ascii_lowercase(),
            message,
        ),
        PagesError::Rich(rich)
            if rich.error_code.as_deref() == Some(PAGE_DOCUMENT_REVISION_CONFLICT) =>
        {
            HttpError::new(
                StatusCode::CONFLICT,
                "page_document_revision_conflict",
                message,
            )
        }
        PagesError::Rich(rich)
            if rich.error_code.as_deref() == Some(crate::error::PAGE_MODULE_SETTINGS_BUSY) =>
        {
            HttpError::new(
                StatusCode::CONFLICT,
                crate::error::PAGE_MODULE_SETTINGS_BUSY,
                message,
            )
        }
        PagesError::Rich(rich)
            if rich.error_code.as_deref() == Some(PAGE_BODY_REVISION_NOT_FOUND) =>
        {
            HttpError::not_found("page_body_revision_not_found", message)
        }
        PagesError::PageNotFound(_) => HttpError::not_found("page_not_found", message),
        PagesError::Forbidden(_) => HttpError::forbidden("pages_permission_denied", message),
        PagesError::Database(_)
        | PagesError::ModuleSettings(_)
        | PagesError::ArtifactIntegrity(_) => HttpError::internal(message),
        _ => HttpError::bad_request("pages_operation_failed", message),
    }
}

fn ensure_pages_permission(auth: &AuthContext, permission: Permission) -> HttpResult<()> {
    ensure_any_pages_permission(auth, &[permission])
}

fn ensure_any_pages_permission(auth: &AuthContext, permissions: &[Permission]) -> HttpResult<()> {
    if !has_any_effective_permission(&auth.permissions, permissions) {
        return Err(HttpError::forbidden(
            "pages_permission_denied",
            "Permission denied: pages:* required",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{ARTIFACT_VARY, artifact_content_security_policy, etag_matches};

    #[test]
    fn artifact_csp_hashes_exact_css() {
        let first = artifact_content_security_policy("body{margin:0}");
        let second = artifact_content_security_policy("body{margin:1px}");
        assert!(first.contains("style-src 'sha256-"));
        assert_ne!(first, second);
        assert!(!first.contains("unsafe-inline"));
    }

    #[test]
    fn artifact_csp_allows_renderer_media_sources() {
        let csp = artifact_content_security_policy("");
        assert!(csp.contains("media-src 'self' https:"));
    }

    #[test]
    fn artifact_cache_varies_by_tenant_and_channel_context() {
        assert!(ARTIFACT_VARY.contains("X-Tenant-ID"));
        assert!(ARTIFACT_VARY.contains("X-Tenant-Slug"));
        assert!(ARTIFACT_VARY.contains("X-Channel-Slug"));
        assert!(ARTIFACT_VARY.contains("X-Channel-ID"));
    }

    #[test]
    fn etag_matching_accepts_lists_and_wildcard() {
        assert!(etag_matches(r#""a", "b""#, r#""b""#));
        assert!(etag_matches("*", r#""b""#));
        assert!(!etag_matches(r#""a""#, r#""b""#));
    }
}
