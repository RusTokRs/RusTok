mod artifact_integrity_audit;
mod artifact_repair;
#[cfg(feature = "inline-edit-assets")]
mod inline_edit_assets;

pub use artifact_integrity_audit::{__path_audit_page_artifacts, audit_page_artifacts};
pub use artifact_repair::{
    __path_activate_rebuilt_page_artifact, __path_rebuild_page_artifact,
    activate_rebuilt_page_artifact, rebuild_page_artifact,
};

// use anyhow removed
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use rustok_api::{
    Action, AuthContext, HostRuntimeContext, Permission, Resource, TenantContext,
    has_any_effective_permission,
};
use rustok_core::events::TransactionalEventBus;
use rustok_web::{HttpError, HttpResult};
use uuid::Uuid;

use crate::error::BUILDER_FEATURE_DISABLED_ERROR_CODE;
use crate::{
    PAGE_BUILDER_PUBLISH_RUNTIME_MATERIALIZATION_MISMATCH,
    PAGE_BUILDER_PUBLISH_RUNTIME_REVIEW_INVALID, PAGE_BUILDER_PUBLISH_SANITIZE_FAILED,
    PAGE_PUBLISH_IDEMPOTENCY_CONFLICT, PAGE_PUBLISH_OPERATION_INTEGRITY,
    PAGE_ROLLBACK_IDEMPOTENCY_CONFLICT, PAGE_ROLLBACK_OPERATION_INTEGRITY,
    PAGE_ROLLBACK_REQUIRES_PUBLISHED, PAGE_ROLLBACK_TARGET_UNAVAILABLE, PageService, PagesError,
    PublishPageInput, PublishPageResult, RollbackPageInput, RollbackPageResult,
};

#[derive(Clone)]
pub struct PagesPublishHttpRuntime {
    service: PageService,
}

#[derive(Debug, thiserror::Error)]
pub enum PagesHttpError {
    #[error("Pages HTTP routes require {0}")]
    MissingDependency(&'static str),
    #[error(transparent)]
    Controller(#[from] crate::controllers::PagesControllerError),
    #[error(transparent)]
    Audit(#[from] crate::http::artifact_integrity_audit::PagesAuditHttpError),
    #[error(transparent)]
    Repair(#[from] crate::http::artifact_repair::PagesRepairHttpError),
}

impl PagesPublishHttpRuntime {
    fn from_host(runtime: &HostRuntimeContext) -> Result<Self, PagesHttpError> {
        let event_bus = runtime.shared_get::<TransactionalEventBus>().ok_or(
            PagesHttpError::MissingDependency("TransactionalEventBus in HostRuntimeContext"),
        )?;
        Ok(Self {
            service: PageService::new(runtime.db_clone(), event_bus)
                .with_module_settings_host(Some(runtime))
                .with_scenario_release_host(Some(runtime))
                .with_builder_computations_host(Some(runtime)),
        })
    }
}

#[utoipa::path(
    post,
    path = "/api/admin/pages/{id}/publish",
    tag = "pages",
    params(("id" = Uuid, Path, description = "Page ID")),
    request_body = PublishPageInput,
    responses(
        (status = 200, description = "Atomic reviewed page publish receipt", body = PublishPageResult),
        (status = 400, description = "Invalid review, sanitizer rejection, or publish input"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Page not found"),
        (status = 409, description = "Revision, materialization, or idempotency conflict"),
        (status = 500, description = "Publish receipt or persistence integrity failure"),
        (status = 503, description = "Required scenario computation is unavailable")
    )
)]
pub async fn publish_page(
    State(runtime): State<PagesPublishHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
    Json(input): Json<PublishPageInput>,
) -> HttpResult<Json<PublishPageResult>> {
    ensure_publish_permission(&auth)?;
    runtime
        .service
        .publish_reviewed(tenant.id, page_security(&auth), id, input)
        .await
        .map(Json)
        .map_err(map_publication_error)
}

#[utoipa::path(
    post,
    path = "/api/admin/pages/{id}/rollback",
    tag = "pages",
    params(("id" = Uuid, Path, description = "Page ID")),
    request_body = RollbackPageInput,
    responses(
        (status = 200, description = "Atomic previous-artifact rollback receipt", body = RollbackPageResult),
        (status = 400, description = "Invalid rollback input"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Page not found"),
        (status = 409, description = "Version, target, page state, or idempotency conflict"),
        (status = 500, description = "Rollback receipt or persistence integrity failure")
    )
)]
pub async fn rollback_page(
    State(runtime): State<PagesPublishHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
    Json(input): Json<RollbackPageInput>,
) -> HttpResult<Json<RollbackPageResult>> {
    ensure_publish_permission(&auth)?;
    runtime
        .service
        .rollback_to_previous(tenant.id, page_security(&auth), id, input)
        .await
        .map(Json)
        .map_err(map_publication_error)
}

pub fn axum_router(runtime: &HostRuntimeContext) -> Result<axum::Router, PagesHttpError> {
    let publish_runtime = PagesPublishHttpRuntime::from_host(runtime)?;
    let publish_router = axum::Router::new()
        .route(
            "/api/admin/pages/{id}/publish",
            axum::routing::post(publish_page),
        )
        .route(
            "/api/admin/pages/{id}/rollback",
            axum::routing::post(rollback_page),
        )
        .with_state(publish_runtime);
    let router = crate::controllers::axum_router(runtime)?
        .merge(publish_router)
        .merge(artifact_integrity_audit::router(runtime)?)
        .merge(artifact_repair::router(runtime)?);
    #[cfg(feature = "inline-edit-assets")]
    let router = router.merge(inline_edit_assets::router());
    Ok(router)
}

fn page_security(auth: &AuthContext) -> rustok_core::SecurityContext {
    rustok_core::security_context_from_access_token(
        auth.user_id,
        &auth.grant_type,
        &auth.permissions,
    )
}

fn ensure_publish_permission(auth: &AuthContext) -> HttpResult<()> {
    let permission = Permission::new(Resource::Pages, Action::Publish);
    if has_any_effective_permission(&auth.permissions, &[permission]) {
        Ok(())
    } else {
        Err(HttpError::forbidden(
            "PAGES_PERMISSION_DENIED",
            "Permission denied: pages:publish required",
        ))
    }
}

fn map_publication_error(error: PagesError) -> HttpError {
    let message = error.to_string();
    match error {
        PagesError::PageNotFound(_) => HttpError::not_found("PAGE_NOT_FOUND", message),
        PagesError::VersionConflict { .. } => HttpError::new(
            StatusCode::CONFLICT,
            "PAGE_METADATA_VERSION_CONFLICT",
            message,
        ),
        PagesError::VersionExhausted { .. } => {
            HttpError::internal("The page version is unavailable. Contact an administrator.")
        }
        PagesError::TranslationRevisionExhausted { .. } => HttpError::internal(
            "The page translation version is unavailable. Contact an administrator.",
        ),
        PagesError::TranslationConflict(_) => HttpError::new(
            StatusCode::CONFLICT,
            "PAGE_TRANSLATION_CONFLICT",
            "The page translation changed while this operation was pending.",
        ),
        PagesError::StarterRevisionConflict => HttpError::new(
            StatusCode::CONFLICT,
            "PAGE_STARTER_REVISION_CONFLICT",
            message,
        ),
        PagesError::SiteSymbolRevisionConflict => HttpError::new(
            StatusCode::CONFLICT,
            crate::error::PAGE_SITE_SYMBOL_REVISION_CONFLICT,
            message,
        ),
        PagesError::PublishRuntimeReviewInvalid(_) => HttpError::new(
            StatusCode::BAD_REQUEST,
            PAGE_BUILDER_PUBLISH_RUNTIME_REVIEW_INVALID,
            message,
        ),
        PagesError::PublishSanitize(_) => HttpError::new(
            StatusCode::BAD_REQUEST,
            PAGE_BUILDER_PUBLISH_SANITIZE_FAILED,
            message,
        ),
        PagesError::PublishRuntimeMaterializationMismatch(_) => HttpError::new(
            StatusCode::CONFLICT,
            PAGE_BUILDER_PUBLISH_RUNTIME_MATERIALIZATION_MISMATCH,
            message,
        ),
        PagesError::PublishIdempotencyConflict(_) => HttpError::new(
            StatusCode::CONFLICT,
            PAGE_PUBLISH_IDEMPOTENCY_CONFLICT,
            message,
        ),
        PagesError::PublishOperationIntegrity(_) => HttpError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            PAGE_PUBLISH_OPERATION_INTEGRITY,
            message,
        ),
        PagesError::RollbackIdempotencyConflict(_) => HttpError::new(
            StatusCode::CONFLICT,
            PAGE_ROLLBACK_IDEMPOTENCY_CONFLICT,
            message,
        ),
        PagesError::RollbackOperationIntegrity(_) => HttpError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            PAGE_ROLLBACK_OPERATION_INTEGRITY,
            message,
        ),
        PagesError::RollbackTargetUnavailable(_) => HttpError::new(
            StatusCode::CONFLICT,
            PAGE_ROLLBACK_TARGET_UNAVAILABLE,
            message,
        ),
        PagesError::RollbackRequiresPublished => HttpError::new(
            StatusCode::CONFLICT,
            PAGE_ROLLBACK_REQUIRES_PUBLISHED,
            message,
        ),
        PagesError::FeatureDisabled { .. } => HttpError::new(
            StatusCode::CONFLICT,
            BUILDER_FEATURE_DISABLED_ERROR_CODE,
            message,
        ),
        PagesError::Forbidden(_) => HttpError::forbidden("PAGES_PERMISSION_DENIED", message),
        PagesError::Database(_)
        | PagesError::Core(_)
        | PagesError::ModuleSettings(_)
        | PagesError::ArtifactIntegrity(_) => HttpError::internal(message),
        PagesError::Rich(rich) => {
            let code = rich
                .error_code
                .clone()
                .unwrap_or_else(|| "PAGES_PUBLICATION_FAILED".to_string());
            match rich.kind {
                rustok_core::error::ErrorKind::NotFound => HttpError::not_found(code, message),
                rustok_core::error::ErrorKind::Forbidden => HttpError::forbidden(code, message),
                rustok_core::error::ErrorKind::Conflict => {
                    HttpError::new(StatusCode::CONFLICT, code, message)
                }
                rustok_core::error::ErrorKind::Database
                | rustok_core::error::ErrorKind::Internal => HttpError::internal(message),
                rustok_core::error::ErrorKind::ExternalService => {
                    HttpError::new(StatusCode::SERVICE_UNAVAILABLE, code, message)
                }
                _ => HttpError::bad_request(code, message),
            }
        }
        PagesError::Validation(_)
        | PagesError::DuplicateSlug { .. }
        | PagesError::CannotDeletePublished => {
            HttpError::bad_request("PAGES_PUBLICATION_FAILED", message)
        }
    }
}
