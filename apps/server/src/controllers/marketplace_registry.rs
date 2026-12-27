use axum::{
    Extension, Json,
    body::Body,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{
        HeaderMap, HeaderName, HeaderValue, Response, StatusCode,
        header::{CACHE_CONTROL, CONTENT_TYPE, ETAG, IF_MATCH, IF_NONE_MATCH, VARY},
    },
    response::IntoResponse,
    routing::{get, post, put},
};

/// Maximum allowed size for a registry publish-bundle upload (2 MiB).
///
/// Publish bundles contain only contract metadata and bounded manifest text;
/// executable payloads belong to the immutable artifact/CAS pipeline. The
/// Axum limit rejects oversized requests before they are read into memory.
const REGISTRY_ARTIFACT_MAX_BYTES: usize =
    crate::services::registry_governance::MODULE_PUBLISH_ARTIFACT_MAX_BYTES;
const LEGACY_REGISTRY_ACTOR_HEADER: &str = concat!("x-rustok-", "actor");
const LEGACY_REGISTRY_PUBLISHER_HEADER: &str = concat!("x-rustok-", "publisher");
const REGISTRY_CATALOG_DEFAULT_PAGE_SIZE: usize = 100;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::common::http_entity_tags::{entity_tag_condition_matches, entity_tag_field};
use crate::error::{Error, http_error};
use crate::middleware::registry_artifact_access::VerifiedRegistryRunnerAccess;
use crate::modules::{CatalogManifestModule, ManifestManager};
use crate::services::marketplace_catalog::{
    MarketplaceCatalogQuery, RegistryArtifactUploadResponse,
    RegistryAuthorSignatureEvidenceRequest, RegistryAuthorSignatureEvidenceResponse,
    RegistryCatalogModule, RegistryCatalogResponse, RegistryExternalPrebuiltStageRequest,
    RegistryExternalPrebuiltStageResponse, RegistryMutationResponse, RegistryOwnerTransferRequest,
    RegistryPlatformBuildStageRequest, RegistryPlatformBuildStageResponse,
    RegistryPublishDecisionRequest, RegistryPublishRequest, RegistryPublishStatusResponse,
    RegistryPublishValidationRequest, RegistryRunnerClaimPayload, RegistryRunnerClaimRequest,
    RegistryRunnerClaimResponse, RegistryRunnerCompletionRequest, RegistryRunnerHeartbeatRequest,
    RegistryRunnerMutationResponse, RegistryUnyankRequest, RegistryValidationStageReportRequest,
    RegistryYankRequest, filter_catalog_modules, registry_catalog_from_modules,
    registry_catalog_module_path, registry_catalog_path, registry_owner_transfer_path,
    registry_publish_approve_path, registry_publish_artifact_path,
    registry_publish_author_signature_path, registry_publish_external_stage_path,
    registry_publish_hold_path, registry_publish_path, registry_publish_platform_build_stage_path,
    registry_publish_reject_path, registry_publish_request_changes_path,
    registry_publish_resume_path, registry_publish_stage_report_path, registry_publish_status_path,
    registry_publish_validate_path, registry_runner_claim_path, registry_runner_complete_path,
    registry_runner_fail_path, registry_runner_heartbeat_path, registry_unyank_path,
    registry_yank_path, validate_registry_mutation_schema_version,
};
use crate::services::marketplace_catalog_adapter::{
    map_registry_follow_up_gate, map_registry_governance_action, map_registry_validation_stage,
};
use crate::services::platform_composition::PlatformCompositionService;
use crate::services::registry_governance::{
    REGISTRY_APPROVE_OVERRIDE_REASON_CODES, REGISTRY_HOLD_REASON_CODES,
    REGISTRY_OWNER_TRANSFER_REASON_CODES, REGISTRY_REJECT_REASON_CODES,
    REGISTRY_REQUEST_CHANGES_REASON_CODES, REGISTRY_RESUME_REASON_CODES,
    REGISTRY_UNYANK_REASON_CODES, REGISTRY_VALIDATION_STAGE_REASON_CODES,
    REGISTRY_YANK_REASON_CODES, RegistryArtifactUpload, RegistryAuthorSignatureEvidenceInput,
    RegistryExternalPrebuiltStageInput, RegistryGovernanceError, RegistryGovernanceService,
    RegistryPlatformBuildStageInput, RegistryPublishRequestPermission,
};
use crate::services::registry_principal::RegistryAuthority;
use crate::services::registry_remote_runner::claim_remote_validation_stage_atomic;
use crate::services::registry_remote_transitions::{
    RegistryRemoteTransitionError, RemoteTerminalOutcome, finish_remote_validation_stage_atomic,
    heartbeat_remote_validation_stage_atomic,
};
use crate::services::server_runtime_context::ServerRuntimeContext;
use rustok_api::context::AuthContextExtension;
use rustok_api::request::{ResolvedRequestLocale, SiteLocaleAdmission};
use rustok_modules::{
    ModuleCommandContext, ModuleExternalSourceEvidence, ModuleGovernanceError,
    ModuleGovernanceErrorCategory, ModuleGovernanceValidationStageSnapshot,
};
use rustok_web::HttpError;
use subtle::ConstantTimeEq;

#[derive(Debug, Default, Deserialize, ToSchema, utoipa::IntoParams)]
struct RegistryCatalogListParams {
    search: Option<String>,
    category: Option<String>,
    tag: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
}

/// GET /catalog - Reference read-only marketplace registry catalog
#[utoipa::path(
    get,
    path = "/catalog",
    tag = "marketplace",
    params(
        RegistryCatalogListParams,
        ("If-Match" = Option<String>, Header, description = "Strong precondition; only * matches the weak catalog validator"),
        ("If-None-Match" = Option<String>, Header, description = "Conditional request ETag")
    ),
    responses(
        (
            status = 200,
            description = "Schema-versioned reference catalog of first-party modules with optional filtering and paging",
            body = RegistryCatalogResponse,
            headers(
                ("etag" = String, description = "Current entity tag for conditional GET"),
                ("cache-control" = String, description = "Shared cache policy for the reference registry"),
                ("vary" = String, description = "Presentation and tenant-selector dimensions varied by shared caches"),
                ("x-total-count" = i64, description = "Total number of modules in the filtered collection before limit/offset")
            )
        ),
        (
            status = 304,
            description = "Catalog has not changed since the provided ETag",
            headers(
                ("etag" = String, description = "Current entity tag for conditional GET"),
                ("cache-control" = String, description = "Shared cache policy for the reference registry"),
                ("vary" = String, description = "Presentation and tenant-selector dimensions varied by shared caches"),
                ("x-total-count" = i64, description = "Total number of modules in the filtered collection before limit/offset")
            )
        ),
        (status = 412, description = "If-Match precondition failed"),
        (status = 500, description = "Authoritative catalog projection unavailable")
    )
)]
async fn catalog(
    State(ctx): State<ServerRuntimeContext>,
    Extension(resolved_locale): Extension<ResolvedRequestLocale>,
    site_locales: Option<Extension<SiteLocaleAdmission>>,
    headers: HeaderMap,
    Query(params): Query<RegistryCatalogListParams>,
) -> Result<Response<Body>, Error> {
    tracing::debug!(locale = %resolved_locale.effective_locale, "Handling marketplace catalog list request");
    let query = MarketplaceCatalogQuery {
        search: params.search.clone(),
        category: params.category.clone(),
        tag: params.tag.clone(),
        ..Default::default()
    };
    let first_party_modules = sort_catalog_modules(filter_catalog_modules(
        first_party_catalog_modules(
            &ctx,
            &resolved_locale.effective_locale,
            site_locales.as_deref(),
        )
        .await?,
        &query,
    ));
    let (first_party_modules, total_count) = paginate_catalog_modules(first_party_modules, &params);
    let payload = registry_catalog_from_modules(first_party_modules);

    build_registry_response(&headers, &payload, Some(total_count))
}

/// GET /catalog/{slug} - Reference read-only marketplace registry module detail
#[utoipa::path(
    get,
    path = "/catalog/{slug}",
    tag = "marketplace",
    params(
        ("slug" = String, Path, description = "Module slug"),
        ("If-Match" = Option<String>, Header, description = "Strong precondition; only * matches the weak catalog validator"),
        ("If-None-Match" = Option<String>, Header, description = "Conditional request ETag")
    ),
    responses(
        (
            status = 200,
            description = "Normalized first-party module detail from the reference registry catalog",
            body = RegistryCatalogModule,
            headers(
                ("etag" = String, description = "Current entity tag for conditional GET"),
                ("cache-control" = String, description = "Shared cache policy for the reference registry")
            )
        ),
        (
            status = 304,
            description = "Module detail has not changed since the provided ETag",
            headers(
                ("etag" = String, description = "Current entity tag for conditional GET"),
                ("cache-control" = String, description = "Shared cache policy for the reference registry")
            )
        ),
        (
            status = 404,
            description = "Module is not present in the reference registry catalog"
        ),
        (status = 412, description = "If-Match precondition failed"),
        (status = 500, description = "Authoritative catalog projection unavailable")
    )
)]
async fn catalog_module(
    State(ctx): State<ServerRuntimeContext>,
    Extension(resolved_locale): Extension<ResolvedRequestLocale>,
    site_locales: Option<Extension<SiteLocaleAdmission>>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<Response<Body>, Error> {
    tracing::debug!(
        slug_len = slug.len(),
        locale = %resolved_locale.effective_locale,
        "Handling marketplace catalog module detail request"
    );
    let module = first_party_catalog_modules(
        &ctx,
        &resolved_locale.effective_locale,
        site_locales.as_deref(),
    )
    .await?
    .into_iter()
    .find(|module| module.slug == slug)
    .map(RegistryCatalogModule::from_catalog_module)
    .ok_or(Error::NotFound)?;

    build_registry_response(&headers, &module, None)
}

/// POST /v2/catalog/publish - Registry publish request entrypoint
#[utoipa::path(
    post,
    path = "/v2/catalog/publish",
    tag = "marketplace",
    security((), ("bearer_auth" = [])),
    request_body = RegistryPublishRequest,
    responses(
        (
            status = 401,
            description = "Authentication is required for this registry operation"
        ),
        (
            status = 403,
            description = "Authenticated principal is not authorized for this registry operation"
        ),
        (
            status = 409,
            description = "Registry operation conflicts with current lifecycle, revision, or idempotency state"
        ),
        (
            status = 200,
            description = "Input-only dry-run accepted; no namespace permission or availability checked",
            body = RegistryMutationResponse
        ),
        (
            status = 202,
            description = "Live registry publish request created and awaiting artifact upload",
            body = RegistryMutationResponse
        ),
        (
            status = 400,
            description = "Publish request failed local contract validation"
        )
    )
)]
async fn publish(
    State(ctx): State<ServerRuntimeContext>,
    headers: HeaderMap,
    auth_ext: Option<axum::Extension<AuthContextExtension>>,
    Json(request): Json<RegistryPublishRequest>,
) -> Result<impl IntoResponse, Error> {
    tracing::debug!(
        slug_len = request.module.slug.len(),
        version_len = request.module.version.len(),
        dry_run = request.dry_run,
        "Handling marketplace registry publish request"
    );
    reject_legacy_registry_headers(&headers)?;
    validate_registry_mutation_schema_version(request.schema_version)
        .map_err(|error| Error::BadRequest(error.to_string()))?;

    let warnings = RegistryGovernanceService::publish_request_warnings(&request)
        .map_err(map_registry_governance_error)?;

    if !request.dry_run {
        let auth = auth_ext.as_ref().map(|axum::Extension(a)| a);
        let idempotency_key = required_non_nil_idempotency_key(&headers)?;
        let command_context = auth
            .map(|auth| registry_platform_command_context(auth, idempotency_key))
            .ok_or_else(|| {
                Error::Unauthorized("Registry publish operations require authentication".into())
            })?;
        let authority =
            live_authority_from_auth(&ctx, &headers, auth, "Registry publish operations").await?;
        if !request.module.ownership.eq_ignore_ascii_case("first_party")
            && !authority.can_manage_modules()
        {
            return Err(http_error(HttpError::forbidden(
                "forbidden",
                "Live third-party registry publish requires modules.manage authority",
            )));
        }
        if matches!(
            request.module.artifact_origin,
            crate::services::marketplace_catalog::RegistryPublishArtifactOrigin::ExternalPrebuilt
                | crate::services::marketplace_catalog::RegistryPublishArtifactOrigin::AlloyAuthored
        ) && !authority.can_manage_modules()
        {
            return Err(http_error(HttpError::forbidden(
                "forbidden",
                "External prebuilt and Alloy-authored publish requests require modules.manage authority",
            )));
        }
        let request_id = RegistryGovernanceService::new(ctx.db_clone())
            .create_publish_request(&request, &authority, command_context)
            .await
            .map_err(map_registry_governance_error)?;

        return Ok((
            StatusCode::ACCEPTED,
            Json(RegistryMutationResponse {
                resulting_request_revision: None,
                action: "publish".to_string(),
                dry_run: false,
                accepted: true,
                request_id: Some(request_id.clone()),
                status: Some("draft".to_string()),
                slug: request.module.slug,
                version: request.module.version,
                warnings,
                errors: Vec::new(),
                next_step: Some(format!(
                    "Inspect {} for the current status and reviewed revision before uploading an artifact.",
                    registry_publish_status_path().replace("{request_id}", &request_id)
                )),
            }),
        ));
    }

    Ok((
        StatusCode::OK,
        Json(RegistryMutationResponse {
            resulting_request_revision: None,
            action: "publish".to_string(),
            dry_run: true,
            accepted: true,
            request_id: None,
            status: Some("dry_run".to_string()),
            slug: request.module.slug.clone(),
            version: request.module.version.clone(),
            warnings,
            errors: Vec::new(),
            next_step: Some(
                "Input-contract preview only: no namespace authority, availability, or live command was checked. Live publication requires a direct user session and owner authorization."
                    .to_string(),
            ),
        }),
    ))
}

/// GET /v2/catalog/publish/{request_id} - Registry publish request lifecycle status
#[utoipa::path(
    get,
    path = "/v2/catalog/publish/{request_id}",
    tag = "marketplace",
    params(
        ("request_id" = String, Path, description = "Registry publish request identifier")
    ),
    security(("bearer_auth" = [])),
    responses(
        (
            status = 200,
            description = "Current lifecycle state of a registry publish request",
            body = RegistryPublishStatusResponse
        ),
        (status = 400, description = "Invalid registry request"),
        (status = 401, description = "Direct user authentication required"),
        (status = 403, description = "Current request management authority required"),
        (
            status = 404,
            description = "Registry publish request was not found"
        )
    )
)]
async fn publish_status(
    State(ctx): State<ServerRuntimeContext>,
    Path(request_id): Path<String>,
    headers: HeaderMap,
    auth_ext: Option<axum::Extension<AuthContextExtension>>,
) -> Result<Response<Body>, Error> {
    tracing::debug!(%request_id, "Handling marketplace registry publish status request");
    let governance = RegistryGovernanceService::new(ctx.db_clone());
    let auth = auth_ext.as_ref().map(|axum::Extension(a)| a);
    let authority = authority_from_auth(&headers, auth, "Registry publish status")?;
    let auth = auth.ok_or_else(|| {
        Error::Unauthorized("Registry publish status requires authentication".into())
    })?;
    require_registry_read_scope(&ctx, auth, "Registry publish status").await?;
    let snapshot = governance
        .authorized_publish_request_status_snapshot(
            &request_id,
            &authority,
            RegistryPublishRequestPermission::Manage,
            "read status",
        )
        .await
        .map_err(map_registry_governance_error)?;
    if crate::services::rbac_request_scope::current_direct_user_identity()
        != Some((auth.0.tenant_id, auth.0.user_id))
    {
        return Err(http_error(HttpError::forbidden(
            "forbidden",
            "Registry publish status requires live direct user authority",
        )));
    }
    let next_step = publish_status_next_step(&snapshot.request.id, snapshot.next_action.as_ref());
    let mut warnings = snapshot.request.warnings;
    if let Some(warning) = snapshot.approval_override_warning {
        warnings.push(warning);
    }

    let status = rustok_api::RegistryPublishStatus {
        request_id: snapshot.request.id,
        revision: snapshot.request.revision,
        attachment_revision: snapshot.attachment_revision,
        slug: snapshot.request.slug,
        version: snapshot.request.version,
        status: snapshot.request.status,
        artifact_origin: snapshot.request.artifact_origin,
        accepted: snapshot.accepted,
        warnings,
        errors: snapshot.request.errors,
        follow_up_gates: snapshot
            .follow_up_gates
            .into_iter()
            .map(map_registry_follow_up_gate)
            .collect(),
        validation_stages: snapshot
            .validation_stages
            .into_iter()
            .map(map_registry_validation_stage)
            .collect(),
        approval_override_required: snapshot.approval_override_required,
        approval_publisher_id: snapshot.approval_publisher_id,
        approval_override_reason_codes: snapshot.approval_override_reason_codes,
        governance_actions: snapshot
            .governance_actions
            .into_iter()
            .map(map_registry_governance_action)
            .collect(),
        next_step,
    };

    Ok((
        [(CACHE_CONTROL, "private, no-store")],
        Json(RegistryPublishStatusResponse::from(status)),
    )
        .into_response())
}

/// PUT /v2/catalog/publish/{request_id}/artifact - Upload a registry publish artifact
#[utoipa::path(
    put,
    path = "/v2/catalog/publish/{request_id}/artifact",
    tag = "marketplace",
    security(("bearer_auth" = [])),
    params(
        ("request_id" = String, Path, description = "Registry publish request identifier"),
        ("X-RusTok-Expected-Request-Revision" = i64, Header, description = "Positive revision observed by the caller before upload"),
        ("Idempotency-Key" = String, Header, description = "Non-nil UUID for exact current attachment replay")
    ),
    request_body(
        content = String,
        content_type = "application/octet-stream",
        description = "Opaque module publish artifact bytes"
    ),
    responses(
        (
            status = 401,
            description = "Authentication is required for this registry operation"
        ),
        (
            status = 403,
            description = "Authenticated principal is not authorized for this registry operation"
        ),
        (
            status = 409,
            description = "Registry operation conflicts with current lifecycle, revision, or idempotency state"
        ),
        (
            status = 202,
            description = "Exact attachment confirmed; validation is a separate operation",
            body = RegistryArtifactUploadResponse
        ),
        (
            status = 400,
            description = "Artifact upload failed local validation"
        ),
        (
            status = 404,
            description = "Registry publish request was not found"
        )
    )
)]
async fn upload_publish_artifact(
    State(ctx): State<ServerRuntimeContext>,
    Path(request_id): Path<String>,
    headers: HeaderMap,
    auth_ext: Option<axum::Extension<AuthContextExtension>>,
    body: Bytes,
) -> Result<impl IntoResponse, Error> {
    tracing::debug!(%request_id, byte_len = body.len(), "Handling marketplace registry artifact upload request");
    if body.is_empty() {
        return Err(Error::BadRequest(
            "Registry publish artifact upload requires a non-empty request body".to_string(),
        ));
    }

    let content_type = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("application/octet-stream")
        .to_string();
    let auth = auth_ext.as_ref().map(|axum::Extension(a)| a);
    let idempotency_key = required_non_nil_idempotency_key(&headers)?;
    let expected_revision = required_upload_revision_header(&headers)?;
    let command_context = auth
        .map(|auth| registry_platform_command_context(auth, idempotency_key))
        .ok_or_else(|| {
            Error::Unauthorized("Registry artifact upload requires authentication".into())
        })?;
    let authority =
        live_authority_from_auth(&ctx, &headers, auth, "Registry artifact upload").await?;
    let storage = ctx
        .shared_get::<rustok_storage::StorageRuntime>()
        .ok_or_else(|| Error::Message("StorageRuntime not initialized".to_string()))?;

    let receipt = RegistryGovernanceService::new(ctx.db_clone())
        .with_storage(storage)
        .upload_publish_artifact(
            &request_id,
            &authority,
            command_context,
            RegistryArtifactUpload {
                content_type,
                bytes: body,
            },
            expected_revision,
        )
        .await
        .map_err(map_registry_governance_error)?;

    Ok((StatusCode::ACCEPTED, Json(receipt)))
}

/// POST /v2/catalog/publish/{request_id}/external-prebuilt-stage - Record an operator-approved external prebuilt stage
#[utoipa::path(
    post,
    path = "/v2/catalog/publish/{request_id}/external-prebuilt-stage",
    tag = "marketplace",
    security(("bearer_auth" = [])),
    params(
        ("request_id" = String, Path, description = "Registry publish request identifier")
    ),
    request_body = RegistryExternalPrebuiltStageRequest,
    responses(
        (
            status = 401,
            description = "Authentication is required for this registry operation"
        ),
        (
            status = 409,
            description = "Registry operation conflicts with current lifecycle, revision, or idempotency state"
        ),
        (
            status = 200,
            description = "External prebuilt stage accepted or idempotently replayed",
            body = RegistryExternalPrebuiltStageResponse
        ),
        (
            status = 400,
            description = "External source, provenance, quarantine, or artifact evidence is invalid"
        ),
        (
            status = 403,
            description = "External prebuilt staging requires modules.manage authority"
        ),
        (
            status = 404,
            description = "Registry publish request was not found"
        )
    )
)]
async fn stage_external_prebuilt(
    State(ctx): State<ServerRuntimeContext>,
    Path(request_id): Path<String>,
    headers: HeaderMap,
    auth_ext: Option<axum::Extension<AuthContextExtension>>,
    Json(request): Json<RegistryExternalPrebuiltStageRequest>,
) -> Result<Json<RegistryExternalPrebuiltStageResponse>, Error> {
    tracing::debug!(%request_id, "Handling marketplace registry external prebuilt stage request");
    validate_registry_mutation_schema_version(request.schema_version)
        .map_err(|error| Error::BadRequest(error.to_string()))?;
    let source_evidence = external_prebuilt_source_evidence(&request)?;
    let external_artifact = rustok_modules::ModuleExternalArtifactIdentity {
        reference: rustok_modules::OciArtifactReference {
            registry: request.artifact_registry.clone(),
            repository: request.artifact_repository.clone(),
            digest: request.artifact_manifest_digest.clone(),
        },
        payload_digest: request.payload_digest.clone(),
        descriptor_digest: request.descriptor_digest.clone(),
    };
    external_artifact
        .validate()
        .map_err(|error| map_module_governance_error(&error))?;
    let auth = auth_ext.as_ref().map(|axum::Extension(a)| a);
    let authority =
        live_authority_from_auth(&ctx, &headers, auth, "External prebuilt staging").await?;
    if !authority.can_manage_modules() {
        return Err(http_error(HttpError::forbidden(
            "forbidden",
            "External prebuilt staging requires modules.manage authority",
        )));
    }
    let command_context = auth
        .map(|auth| registry_platform_command_context(auth, request.idempotency_key))
        .ok_or_else(|| {
            Error::Unauthorized("External prebuilt staging requires authentication".into())
        })?;
    let governance = RegistryGovernanceService::new(ctx.db_clone());
    let snapshot = governance
        .authorized_publish_request_status_snapshot(
            &request_id,
            &authority,
            RegistryPublishRequestPermission::Manage,
            "stage an artifact for",
        )
        .await
        .map_err(map_registry_governance_error)?;
    if request.dry_run {
        ensure_registry_preview_scope_still_live(&authority)?;
        validate_registry_preview_revision(
            request.expected_request_revision,
            snapshot.request.revision,
        )?;
        validate_registry_stage_preview(&snapshot, "external_prebuilt")?;
        rustok_modules::ModuleExternalPrebuiltStageCommand {
            request_id: request_id.clone(),
            expected_revision: snapshot.request.revision,
            context: command_context.clone(),
            actor_principal: authority.principal().to_json_value(),
            actor_can_manage_modules: authority.can_manage_modules(),
            artifact_digest: request.artifact_digest.clone(),
            external_artifact: external_artifact.clone(),
            source_evidence: source_evidence.clone(),
            provenance_reference: request.provenance_reference.clone(),
            provenance_digest: request.provenance_digest.clone(),
            provenance_policy_revision: request.provenance_policy_revision.clone(),
            quarantine_review_reference: request.quarantine_review_reference.clone(),
            quarantine_policy_revision: request.quarantine_policy_revision.clone(),
            quarantine_approved_by_principal: authority.principal().to_json_value(),
        }
        .validate()
        .map_err(|error| map_module_governance_error(&error))?;
        return Ok(Json(RegistryExternalPrebuiltStageResponse {
            attachment_revision: snapshot.attachment_revision,
            stage_revision: None,
            request_revision: snapshot.request.revision,
            schema_version: crate::services::marketplace_catalog::REGISTRY_MUTATION_SCHEMA_VERSION,
            request_id,
            slug: snapshot.request.slug,
            version: snapshot.request.version,
            status: "dry_run".to_string(),
            staging_id: None,
            created: false,
            dry_run: true,
            next_step: Some(
                "Contract and current request preview only; external evidence and build execution are not verified here. Re-run with dry_run=false and expectedRequestRevision from this preview to persist the external provenance and quarantine stage."
                    .to_string(),
            ),
        }));
    }

    let staged = governance
        .stage_external_prebuilt(
            &request_id,
            &authority,
            RegistryExternalPrebuiltStageInput {
                expected_revision: required_registry_expected_revision(
                    request.expected_request_revision,
                )?,
                context: command_context,
                artifact_digest: request.artifact_digest,
                external_artifact,
                source_evidence,
                provenance_reference: request.provenance_reference,
                provenance_digest: request.provenance_digest,
                provenance_policy_revision: request.provenance_policy_revision,
                quarantine_review_reference: request.quarantine_review_reference,
                quarantine_policy_revision: request.quarantine_policy_revision,
            },
        )
        .await
        .map_err(map_registry_governance_error)?;
    Ok(Json(RegistryExternalPrebuiltStageResponse {
        attachment_revision: Some(staged.attachment_revision),
        stage_revision: Some(staged.stage_revision),
        request_revision: staged.request_revision,
        schema_version: crate::services::marketplace_catalog::REGISTRY_MUTATION_SCHEMA_VERSION,
        request_id,
        slug: snapshot.request.slug,
        version: snapshot.request.version,
        status: "staged".to_string(),
        staging_id: Some(staged.staging_id),
        created: staged.created,
        dry_run: false,
        next_step: Some(
            "Continue registry validation and final approval through the owner workflow."
                .to_string(),
        ),
    }))
}

/// POST /v2/catalog/publish/{request_id}/platform-build-stage - Bind one completed tenant-scoped platform build to the uploaded artifact
#[utoipa::path(
    post,
    path = "/v2/catalog/publish/{request_id}/platform-build-stage",
    tag = "marketplace",
    security(("bearer_auth" = [])),
    params(
        ("request_id" = String, Path, description = "Registry publish request identifier")
    ),
    request_body = RegistryPlatformBuildStageRequest,
    responses(
        (
            status = 401,
            description = "Authentication is required for this registry operation"
        ),
        (
            status = 200,
            description = "Platform build stage accepted or idempotently replayed",
            body = RegistryPlatformBuildStageResponse
        ),
        (
            status = 400,
            description = "The completed tenant-scoped build does not match the uploaded artifact"
        ),
        (
            status = 403,
            description = "Platform build staging requires modules.manage authority"
        ),
        (
            status = 404,
            description = "Registry publish request was not found"
        ),
        (
            status = 409,
            description = "Idempotency key was reused with different immutable build input"
        )
    )
)]
async fn stage_platform_build(
    State(ctx): State<ServerRuntimeContext>,
    Path(request_id): Path<String>,
    headers: HeaderMap,
    auth_ext: Option<axum::Extension<AuthContextExtension>>,
    Json(request): Json<RegistryPlatformBuildStageRequest>,
) -> Result<Json<RegistryPlatformBuildStageResponse>, Error> {
    tracing::debug!(%request_id, "Handling marketplace registry platform build stage request");
    validate_registry_mutation_schema_version(request.schema_version)
        .map_err(|error| Error::BadRequest(error.to_string()))?;
    let auth = auth_ext.as_ref().map(|axum::Extension(a)| a);
    let authority =
        live_authority_from_auth(&ctx, &headers, auth, "Platform build staging").await?;
    if !authority.can_manage_modules() {
        return Err(http_error(HttpError::forbidden(
            "forbidden",
            "Platform build staging requires modules.manage authority",
        )));
    }
    let command_context = auth
        .map(|auth| registry_tenant_command_context(auth, request.idempotency_key))
        .ok_or_else(|| {
            Error::Unauthorized("Platform build staging requires authentication".into())
        })?;
    let governance = RegistryGovernanceService::new(ctx.db_clone());
    let snapshot = governance
        .authorized_publish_request_status_snapshot(
            &request_id,
            &authority,
            RegistryPublishRequestPermission::Manage,
            "stage an artifact for",
        )
        .await
        .map_err(map_registry_governance_error)?;
    if request.dry_run {
        ensure_registry_preview_scope_still_live(&authority)?;
        validate_registry_preview_revision(
            request.expected_request_revision,
            snapshot.request.revision,
        )?;
        validate_registry_stage_preview(&snapshot, "platform_built")?;
        rustok_modules::ModulePublishPlatformBuildStageCommand {
            request_id: request_id.clone(),
            expected_revision: snapshot.request.revision,
            context: command_context.clone(),
            actor_principal: authority.principal().to_json_value(),
            build_request_id: request.build_request_id,
            actor_can_manage_modules: authority.can_manage_modules(),
        }
        .validate()
        .map_err(|error| map_module_governance_error(&error))?;
        return Ok(Json(RegistryPlatformBuildStageResponse {
            attachment_revision: snapshot.attachment_revision,
            stage_revision: None,
            request_revision: snapshot.request.revision,
            schema_version: crate::services::marketplace_catalog::REGISTRY_MUTATION_SCHEMA_VERSION,
            request_id,
            slug: snapshot.request.slug,
            version: snapshot.request.version,
            status: "dry_run".to_string(),
            staging_id: None,
            created: false,
            dry_run: true,
            next_step: Some(
                "Contract and current request preview only; external evidence and build execution are not verified here. Re-run with dry_run=false and expectedRequestRevision from this preview to bind the completed tenant-scoped platform build."
                    .to_string(),
            ),
        }));
    }

    let staged = governance
        .stage_platform_build(
            &request_id,
            &authority,
            RegistryPlatformBuildStageInput {
                expected_revision: required_registry_expected_revision(
                    request.expected_request_revision,
                )?,
                context: command_context,
                build_request_id: request.build_request_id,
            },
        )
        .await
        .map_err(map_registry_governance_error)?;
    Ok(Json(RegistryPlatformBuildStageResponse {
        attachment_revision: Some(staged.attachment_revision),
        stage_revision: Some(staged.stage_revision),
        request_revision: staged.request_revision,
        schema_version: crate::services::marketplace_catalog::REGISTRY_MUTATION_SCHEMA_VERSION,
        request_id,
        slug: snapshot.request.slug,
        version: snapshot.request.version,
        status: "staged".to_string(),
        staging_id: Some(staged.staging_id),
        created: staged.created,
        dry_run: false,
        next_step: Some(
            "Continue registry validation and final approval through the owner workflow."
                .to_string(),
        ),
    }))
}

/// POST /v2/catalog/publish/{request_id}/author-signature - Record a context-bound author signature for the current artifact
#[utoipa::path(
    post,
    path = "/v2/catalog/publish/{request_id}/author-signature",
    tag = "marketplace",
    security(("bearer_auth" = [])),
    params(
        ("request_id" = String, Path, description = "Registry publish request identifier")
    ),
    request_body = RegistryAuthorSignatureEvidenceRequest,
    responses(
        (
            status = 401,
            description = "Authentication is required for this registry operation"
        ),
        (
            status = 200,
            description = "Author signature evidence recorded or idempotently replayed for the current staged artifact",
            body = RegistryAuthorSignatureEvidenceResponse
        ),
        (
            status = 400,
            description = "Author signature facts or command context are invalid"
        ),
        (
            status = 403,
            description = "Caller cannot manage this registry publish request"
        ),
        (
            status = 404,
            description = "Registry publish request was not found"
        ),
        (
            status = 409,
            description = "Idempotency key was reused with different signature facts"
        )
    )
)]
async fn record_author_signature_evidence(
    State(ctx): State<ServerRuntimeContext>,
    Path(request_id): Path<String>,
    headers: HeaderMap,
    auth_ext: Option<axum::Extension<AuthContextExtension>>,
    Json(request): Json<RegistryAuthorSignatureEvidenceRequest>,
) -> Result<Json<RegistryAuthorSignatureEvidenceResponse>, Error> {
    tracing::debug!(%request_id, "Handling marketplace registry author signature evidence request");
    validate_registry_mutation_schema_version(request.schema_version)
        .map_err(|error| Error::BadRequest(error.to_string()))?;
    if request.idempotency_key.is_nil() {
        return Err(Error::BadRequest(
            "Author signature evidence requires a non-nil idempotencyKey".to_string(),
        ));
    }
    let auth = auth_ext.as_ref().map(|axum::Extension(a)| a);
    let authority =
        live_authority_from_auth(&ctx, &headers, auth, "Author signature evidence").await?;
    let command_context = auth
        .map(|auth| registry_platform_command_context(auth, request.idempotency_key))
        .ok_or_else(|| {
            Error::Unauthorized("Author signature evidence requires authentication".into())
        })?;
    let governance = RegistryGovernanceService::new(ctx.db_clone());
    if request.dry_run {
        let snapshot = governance
            .preview_author_signature_evidence(&request_id, &authority)
            .await
            .map_err(map_registry_governance_error)?;
        ensure_registry_preview_scope_still_live(&authority)?;
        validate_registry_preview_revision(
            request.expected_request_revision,
            snapshot.request.revision,
        )?;
        rustok_modules::ModuleAuthorSignatureEvidenceCommand {
            request_id: request_id.clone(),
            expected_revision: snapshot.request.revision,
            context: command_context.clone(),
            actor_principal: authority.principal().to_json_value(),
            actor_can_manage_modules: authority.can_manage_modules(),
            evidence_reference: request.evidence_reference.clone(),
            signature_digest_sha256: request.signature_digest_sha256.clone(),
            signer_identity: request.signer_identity.clone(),
            policy_revision: request.policy_revision.clone(),
        }
        .validate()
        .map_err(|error| map_module_governance_error(&error))?;
        if snapshot.attachment_revision.is_none()
            || !matches!(
                snapshot.request.status.as_str(),
                "submitted" | "validating" | "approved"
            )
        {
            return Err(Error::BadRequest(
                "Author signature requires a current proven attachment in a signable request"
                    .into(),
            ));
        }
        return Ok(Json(RegistryAuthorSignatureEvidenceResponse {
            request_id,
            attachment_revision: snapshot.attachment_revision,
            request_revision: snapshot.request.revision,
            evidence_id: None,
            recorded: false,
            dry_run: true,
        }));
    }
    let evidence = governance
        .record_author_signature_evidence(
            &request_id,
            &authority,
            RegistryAuthorSignatureEvidenceInput {
                expected_revision: required_registry_expected_revision(
                    request.expected_request_revision,
                )?,
                context: command_context,
                evidence_reference: request.evidence_reference,
                signature_digest_sha256: request.signature_digest_sha256,
                signer_identity: request.signer_identity,
                policy_revision: request.policy_revision,
            },
        )
        .await
        .map_err(map_registry_governance_error)?;
    Ok(Json(RegistryAuthorSignatureEvidenceResponse {
        request_id,
        attachment_revision: evidence.attachment_revision,
        request_revision: evidence.request_revision,
        evidence_id: Some(evidence.evidence_id),
        recorded: evidence.recorded,
        dry_run: false,
    }))
}

fn external_prebuilt_source_evidence(
    request: &RegistryExternalPrebuiltStageRequest,
) -> Result<ModuleExternalSourceEvidence, Error> {
    match (
        request.source_reference.as_ref(),
        request.source_digest.as_ref(),
        request.source_absence_reason.as_ref(),
    ) {
        (Some(reference), Some(digest), None) => Ok(ModuleExternalSourceEvidence::Reproducible {
            reference: reference.clone(),
            digest: digest.clone(),
        }),
        (None, None, Some(reason_code)) => Ok(ModuleExternalSourceEvidence::Unavailable {
            reason_code: reason_code.clone(),
        }),
        _ => Err(Error::BadRequest(
            "External prebuilt staging requires either sourceReference plus sourceDigest or sourceAbsenceReason, but not both."
                .to_string(),
        )),
    }
}

#[utoipa::path(
    get,
    path = "/v2/catalog/publish/{request_id}/artifact/download",
    tag = "marketplace",
    security(("bearer_auth" = [])),
    params(
        ("request_id" = String, Path, description = "Registry publish request identifier")
    ),
    responses(
        (
            status = 200,
            description = "Verified registry artifact bytes returned as a private attachment",
            content_type = "application/octet-stream",
            headers(
                ("cache-control" = String, description = "Private, non-cacheable response policy"),
                ("content-disposition" = String, description = "Force attachment download"),
                ("x-content-type-options" = String, description = "Disable content sniffing")
            )
        ),
        (status = 400, description = "Registry artifact download request failed local validation"),
        (status = 401, description = "Direct user bearer authentication is required"),
        (status = 403, description = "Registry user is not authorized to download this artifact"),
        (status = 404, description = "Registry artifact is unavailable"),
        (status = 409, description = "Attachment changed while the download was being verified")
    )
)]
async fn download_publish_artifact(
    State(ctx): State<ServerRuntimeContext>,
    Path(request_id): Path<String>,
    headers: HeaderMap,
    auth_ext: Option<axum::Extension<AuthContextExtension>>,
) -> Result<Response<Body>, Error> {
    let auth = auth_ext.as_ref().map(|axum::Extension(a)| a);
    let authority = authority_from_auth(&headers, auth, "Registry artifact download")?;
    let auth = auth.ok_or_else(|| {
        Error::Unauthorized("Registry artifact download requires authentication".to_string())
    })?;
    let governance = RegistryGovernanceService::new(ctx.db_clone());
    require_registry_read_scope(&ctx, auth, "Registry artifact download").await?;
    let artifact = governance
        .publish_artifact_download_snapshot(&request_id, &authority)
        .await
        .map_err(map_registry_governance_error)?
        .ok_or(Error::NotFound)?;
    let storage = ctx
        .shared_get::<rustok_storage::StorageRuntime>()
        .ok_or_else(|| Error::Message("StorageRuntime not initialized".to_string()))?;

    // Publish bundles are bounded at 2 MiB. Do not mint a transferable
    // storage bearer URL for private source material, or trust a size-only HEAD.
    let bytes = rustok_modules::read_verified_publish_artifact(
        &storage,
        &artifact.storage_key,
        artifact.size_bytes,
        &artifact.checksum_sha256,
    )
    .await
    .map_err(|_| {
        tracing::error!("Registry artifact failed bounded read or integrity validation");
        Error::InternalServerError
    })?;
    // Storage IO may outlive a credential, owner binding or exact attachment.
    // Reauthorize and compare the same owner delivery witness before disclosure.
    require_registry_read_scope(&ctx, auth, "Registry artifact download").await?;
    let current = governance
        .publish_artifact_download_snapshot(&request_id, &authority)
        .await
        .map_err(map_registry_governance_error)?
        .ok_or(Error::NotFound)?;
    if current != artifact {
        return Err(map_registry_governance_error(anyhow::Error::new(
            rustok_modules::ModuleGovernanceError::PublishRequestArtifactDownloadChanged,
        )));
    }
    if crate::services::rbac_request_scope::current_direct_user_identity()
        != Some((auth.0.tenant_id, auth.0.user_id))
    {
        return Err(http_error(HttpError::forbidden(
            "forbidden",
            "Registry artifact download requires live direct user authority",
        )));
    }
    verified_registry_artifact_response(bytes)
}

async fn require_registry_read_scope(
    ctx: &ServerRuntimeContext,
    auth: &AuthContextExtension,
    action: &str,
) -> Result<(), Error> {
    let viewer = rustok_modules::ModuleMarketplaceViewer::from_authenticated_facts(
        auth.0.tenant_id,
        auth.0.user_id,
        auth.0.session_id,
        &auth.0.grant_type,
        auth.0.client_id,
        &auth.0.permissions,
    );
    let authority = match viewer.as_ref() {
        Some(viewer) => {
            crate::services::registry_principal::live_registry_read_authority(
                &ctx.db_clone(),
                viewer,
            )
            .await
        }
        None => None,
    };
    if authority.is_none() {
        return Err(http_error(HttpError::forbidden(
            "forbidden",
            format!("{action} requires live direct user authority"),
        )));
    }
    Ok(())
}

fn verified_registry_artifact_response(bytes: Vec<u8>) -> Result<Response<Body>, Error> {
    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "application/octet-stream")
        .header(
            axum::http::header::CONTENT_DISPOSITION,
            "attachment; filename=registry-artifact.bin",
        )
        .header(CACHE_CONTROL, "private, no-store")
        .header("x-content-type-options", "nosniff")
        .header("referrer-policy", "no-referrer")
        .body(Body::from(bytes))
        .map_err(|_| {
            tracing::error!("Failed to build registry artifact download response");
            Error::InternalServerError
        })
}

/// POST /v2/catalog/publish/{request_id}/validate - Run publish artifact validation outside the upload path
#[utoipa::path(
    post,
    path = "/v2/catalog/publish/{request_id}/validate",
    tag = "marketplace",
    security(("bearer_auth" = [])),
    params(
        ("request_id" = String, Path, description = "Registry publish request identifier")
    ),
    request_body = RegistryPublishValidationRequest,
    responses(
        (
            status = 401,
            description = "Authentication is required for this registry operation"
        ),
        (
            status = 403,
            description = "Authenticated principal is not authorized for this registry operation"
        ),
        (
            status = 409,
            description = "Registry operation conflicts with current lifecycle, revision, or idempotency state"
        ),
        (
            status = 200,
            description = "Authorized dry-run or original validation enqueue/replay receipt",
            body = RegistryMutationResponse
        ),
        (
            status = 202,
            description = "Original validation enqueue/replay receipt in validating state",
            body = RegistryMutationResponse
        ),
        (
            status = 400,
            description = "Validation request failed lifecycle or governance checks"
        ),
        (
            status = 404,
            description = "Registry publish request was not found"
        )
    )
)]
async fn validate_publish_request_step(
    State(ctx): State<ServerRuntimeContext>,
    Path(request_id): Path<String>,
    headers: HeaderMap,
    auth_ext: Option<axum::Extension<AuthContextExtension>>,
    Json(request): Json<RegistryPublishValidationRequest>,
) -> Result<impl IntoResponse, Error> {
    tracing::debug!(%request_id, dry_run = request.dry_run, "Handling marketplace registry validate step request");
    validate_registry_mutation_schema_version(request.schema_version)
        .map_err(|error| Error::BadRequest(error.to_string()))?;
    let auth = auth_ext.as_ref().map(|axum::Extension(a)| a);
    let authority =
        live_authority_from_auth(&ctx, &headers, auth, "Registry validation operations").await?;

    if request.dry_run {
        let snapshot = authorized_registry_preview(
            &RegistryGovernanceService::new(ctx.db_clone()),
            &request_id,
            &authority,
            RegistryPublishRequestPermission::Manage,
            Some("validate"),
            request.expected_request_revision,
        )
        .await?;
        if request.retry_rejected != (snapshot.request.status == "rejected") {
            return Err(Error::Conflict(
                "Retry intent must match the reviewed rejected validation state".into(),
            ));
        }
        return Ok((
        StatusCode::OK,
        Json(RegistryMutationResponse {
                resulting_request_revision: None,
                action: "validate".to_string(),
                dry_run: true,
                accepted: true,
                request_id: Some(request_id),
                status: Some("dry_run".to_string()),
                slug: snapshot.request.slug,
                version: snapshot.request.version,
                warnings: vec!["Authorized current-state preview only; no write or replay was performed. Re-run with dry_run=false to execute publish validation outside the upload path.".to_string()],
                errors: Vec::new(),
                next_step: Some("Use the same endpoint with dry_run=false and expectedRequestRevision from the reviewed status after artifact upload completes.".to_string()),
            }),
        ));
    }

    let expected_revision = required_registry_expected_revision(request.expected_request_revision)?;
    let idempotency_key = required_non_nil_idempotency_key(&headers)?;
    let command_context = auth
        .map(|auth| registry_platform_command_context(auth, idempotency_key))
        .ok_or_else(|| {
            Error::Unauthorized("Registry validation operations require authentication".into())
        })?;
    let governance = RegistryGovernanceService::new(ctx.db_clone());
    let validation = governance
        .validate_publish_request(
            &request_id,
            &authority,
            command_context,
            expected_revision,
            request.retry_rejected,
        )
        .await
        .map_err(map_registry_governance_error)?;
    let status_code = if validation.request_status == "validating" {
        StatusCode::ACCEPTED
    } else {
        StatusCode::OK
    };
    let warnings = if !validation.queued && validation.validation_job_id.is_some() {
        vec!["An existing validation job was observed at settlement; inspect current status before retrying.".to_string()]
    } else {
        Vec::new()
    };

    Ok((
        status_code,
        Json(RegistryMutationResponse {
            resulting_request_revision: validation.resulting_request_revision,
            action: "validate".to_string(),
            dry_run: false,
            accepted: validation.request_status != "rejected",
            request_id: Some(validation.request_id.clone()),
            status: Some(validation.request_status),
            slug: validation.slug,
            version: validation.version,
            warnings,
            errors: Vec::new(),
            next_step: Some(format!(
                "Inspect {} for the current validation lifecycle.",
                registry_publish_status_path().replace("{request_id}", &validation.request_id)
            )),
        }),
    ))
}

/// POST /v2/catalog/publish/{request_id}/stages - Record or requeue an external validation stage
#[utoipa::path(
    post,
    path = "/v2/catalog/publish/{request_id}/stages",
    tag = "marketplace",
    security(("bearer_auth" = [])),
    params(
        ("request_id" = String, Path, description = "Registry publish request identifier"),
        ("Idempotency-Key" = String, Header, description = "Required non-nil UUID for live validation-stage reports; not required for dry-run previews")
    ),
    request_body = RegistryValidationStageReportRequest,
    responses(
        (
            status = 401,
            description = "Authentication is required for this registry operation"
        ),
        (
            status = 403,
            description = "Authenticated principal is not authorized for this registry operation"
        ),
        (
            status = 409,
            description = "Registry operation conflicts with current lifecycle, revision, or idempotency state"
        ),
        (
            status = 200,
            description = "Dry-run preview or live validation stage update accepted",
            body = RegistryMutationResponse
        ),
        (
            status = 400,
            description = "Validation stage update failed lifecycle or governance checks"
        ),
        (
            status = 404,
            description = "Registry publish request was not found"
        )
    )
)]
async fn report_validation_stage(
    State(ctx): State<ServerRuntimeContext>,
    Path(request_id): Path<String>,
    headers: HeaderMap,
    auth_ext: Option<axum::Extension<AuthContextExtension>>,
    Json(request): Json<RegistryValidationStageReportRequest>,
) -> Result<impl IntoResponse, Error> {
    tracing::debug!(
        %request_id,
        stage_len = request.stage.len(),
        "Handling marketplace registry stage report request"
    );
    validate_registry_mutation_schema_version(request.schema_version)
        .map_err(|error| Error::BadRequest(error.to_string()))?;
    validate_validation_stage_report_request(&request)?;
    let auth = auth_ext.as_ref().map(|axum::Extension(a)| a);
    let authority =
        live_authority_from_auth(&ctx, &headers, auth, "Registry validation stage reporting")
            .await?;

    if request.dry_run {
        let snapshot = authorized_registry_preview(
            &RegistryGovernanceService::new(ctx.db_clone()),
            &request_id,
            &authority,
            RegistryPublishRequestPermission::Review,
            None,
            request.expected_request_revision,
        )
        .await?;
        let stage = snapshot
            .validation_stages
            .iter()
            .find(|stage| stage.key.eq_ignore_ascii_case(request.stage.trim()))
            .ok_or_else(|| {
                Error::BadRequest("Unknown validation stage for this publish request".into())
            })?;
        if !stage.runnable {
            return Err(Error::BadRequest("Validation stage requires origin-specific owner evidence; manual reports are not supported".into()));
        }
        let mut warnings = Vec::new();
        let normalized_status = request.status.trim().to_ascii_lowercase();
        if matches!(normalized_status.as_str(), "passed" | "failed" | "blocked")
            && request
                .reason_code
                .as_deref()
                .map(str::trim)
                .is_none_or(|value| value.is_empty())
        {
            warnings.push(format!(
                "Live validation stage status '{}' should include reason_code ({}).",
                normalized_status,
                REGISTRY_VALIDATION_STAGE_REASON_CODES.join(", ")
            ));
        }
        return Ok((
        StatusCode::OK,
        Json(RegistryMutationResponse {
                resulting_request_revision: None,
                action: "validation_stage".to_string(),
                dry_run: true,
                accepted: true,
                request_id: Some(request_id),
                status: Some(normalized_status),
                slug: snapshot.request.slug,
                version: snapshot.request.version,
                warnings,
                errors: Vec::new(),
                next_step: Some(
                    "Authorized current-state preview only; no write or replay was performed. Re-run with dry_run=false to persist the validation stage update."
                        .to_string(),
                ),
            }),
        ));
    }

    let idempotency_key = required_non_nil_idempotency_key(&headers)?;
    let command_context = auth
        .map(|auth| registry_platform_command_context(auth, idempotency_key))
        .ok_or_else(|| {
            Error::Unauthorized(
                "Registry validation stage reporting requires authentication".into(),
            )
        })?;
    let expected_revision = required_registry_expected_revision(request.expected_request_revision)?;
    let result = RegistryGovernanceService::new(ctx.db_clone())
        .report_validation_stage(
            &request_id,
            &authority,
            request,
            command_context,
            expected_revision,
        )
        .await
        .map_err(map_registry_governance_error)?;

    Ok((
        StatusCode::OK,
        Json(RegistryMutationResponse {
            resulting_request_revision: Some(result.resulting_request_revision),
            action: "validation_stage".to_string(),
            dry_run: false,
            accepted: true,
            request_id: Some(result.request_id),
            status: Some(result.status),
            slug: result.slug,
            version: result.version,
            warnings: Vec::new(),
            errors: Vec::new(),
            next_step: Some(format!(
                "Inspect {} for the updated publish lifecycle and follow-up validation stages.",
                registry_publish_status_path().replace("{request_id}", &request_id)
            )),
        }),
    ))
}

/// POST /v2/catalog/publish/{request_id}/approve - Finalize a validated publish request
#[utoipa::path(
    post,
    path = "/v2/catalog/publish/{request_id}/approve",
    tag = "marketplace",
    security(("bearer_auth" = [])),
    params(
        ("request_id" = String, Path, description = "Registry publish request identifier"),
        ("Idempotency-Key" = String, Header, description = "Required non-nil UUID for final approval; not required for dry-run previews")
    ),
    request_body = RegistryPublishDecisionRequest,
    responses(
        (
            status = 401,
            description = "Authentication is required for this registry operation"
        ),
        (
            status = 403,
            description = "Authenticated principal is not authorized for this registry operation"
        ),
        (
            status = 409,
            description = "Registry operation conflicts with current lifecycle, revision, or idempotency state"
        ),
        (
            status = 200,
            description = "Validated publish request approved and projected into the published registry release trail",
            body = RegistryMutationResponse
        ),
        (
            status = 400,
            description = "Approve request failed governance validation"
        ),
        (
            status = 404,
            description = "Registry publish request was not found"
        )
    )
)]
async fn approve_publish_request(
    State(ctx): State<ServerRuntimeContext>,
    Path(request_id): Path<String>,
    headers: HeaderMap,
    auth_ext: Option<axum::Extension<AuthContextExtension>>,
    Json(request): Json<RegistryPublishDecisionRequest>,
) -> Result<impl IntoResponse, Error> {
    tracing::debug!(%request_id, "Handling marketplace registry publish approval request");
    validate_registry_mutation_schema_version(request.schema_version)
        .map_err(|error| Error::BadRequest(error.to_string()))?;
    validate_publish_approve_request(&request)?;
    let auth = auth_ext.as_ref().map(|axum::Extension(a)| a);
    let authority =
        live_authority_from_auth(&ctx, &headers, auth, "Registry publish approval").await?;

    if request.dry_run {
        if !authority.can_manage_modules() {
            return Err(Error::Forbidden(
                "Final approval requires independent MODULES_MANAGE authority".into(),
            ));
        }
        let snapshot = authorized_registry_preview(
            &RegistryGovernanceService::new(ctx.db_clone()),
            &request_id,
            &authority,
            RegistryPublishRequestPermission::Review,
            Some("approve"),
            request.expected_request_revision,
        )
        .await?;
        if request
            .expected_publisher_id
            .as_deref()
            .is_some_and(|publisher| {
                snapshot.approval_publisher_id.as_deref() != Some(publisher.trim())
            })
        {
            return Err(Error::Conflict(
                "The reviewed publisher changed; refresh the request status".into(),
            ));
        }
        let mut warnings = vec![String::from(
            "Authorized current-state preview only; no write or replay was performed. Re-run with dry_run=false to finalize the publish request.",
        )];
        let next_step = if snapshot.approval_override_required {
            if let Some(warning) = snapshot.approval_override_warning {
                warnings.push(warning);
            }
            Some(approval_override_next_step(
                &snapshot.request.id,
                &snapshot.validation_stages,
            ))
        } else {
            Some(
                "Use the same endpoint with dry_run=false and expectedRequestRevision from the reviewed status after artifact validation succeeds."
                    .to_string(),
            )
        };
        return Ok((
            StatusCode::OK,
            Json(RegistryMutationResponse {
                resulting_request_revision: None,
                action: "approve".to_string(),
                dry_run: true,
                accepted: true,
                request_id: Some(request_id),
                status: Some("dry_run".to_string()),
                slug: snapshot.request.slug,
                version: snapshot.request.version,
                warnings,
                errors: Vec::new(),
                next_step,
            }),
        ));
    }

    let expected_revision = required_registry_expected_revision(request.expected_request_revision)?;
    let expected_publisher_id = request
        .expected_publisher_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| {
            Error::BadRequest(
                "Live approval requires expectedPublisherId from the reviewed status".into(),
            )
        })?;
    let idempotency_key = required_non_nil_idempotency_key(&headers)?;
    let command_context = auth
        .map(|auth| registry_platform_command_context(auth, idempotency_key))
        .ok_or_else(|| {
            Error::Unauthorized("Registry publish approval requires authentication".into())
        })?;
    let approved = RegistryGovernanceService::new(ctx.db_clone())
        .approve_publish_request(
            &request_id,
            &authority,
            command_context,
            expected_revision,
            expected_publisher_id,
            (request.reason.as_deref(), request.reason_code.as_deref()),
        )
        .await
        .map_err(map_registry_governance_error)?;

    Ok((
        StatusCode::OK,
        Json(registry_decision_mutation_response(
            "approve",
            approved,
            Vec::new(),
        )),
    ))
}

/// POST /v2/catalog/publish/{request_id}/reject - Reject a publish request with a governance reason
#[utoipa::path(
    post,
    path = "/v2/catalog/publish/{request_id}/reject",
    tag = "marketplace",
    security(("bearer_auth" = [])),
    params(
        ("request_id" = String, Path, description = "Registry publish request identifier")
    ),
    request_body = RegistryPublishDecisionRequest,
    responses(
        (
            status = 401,
            description = "Authentication is required for this registry operation"
        ),
        (
            status = 403,
            description = "Authenticated principal is not authorized for this registry operation"
        ),
        (
            status = 409,
            description = "Registry operation conflicts with current lifecycle, revision, or idempotency state"
        ),
        (
            status = 200,
            description = "Publish request rejected with surfaced governance reason",
            body = RegistryMutationResponse
        ),
        (
            status = 400,
            description = "Reject request failed governance validation"
        ),
        (
            status = 404,
            description = "Registry publish request was not found"
        )
    )
)]
async fn reject_publish_request(
    State(ctx): State<ServerRuntimeContext>,
    Path(request_id): Path<String>,
    headers: HeaderMap,
    auth_ext: Option<axum::Extension<AuthContextExtension>>,
    Json(request): Json<RegistryPublishDecisionRequest>,
) -> Result<impl IntoResponse, Error> {
    tracing::debug!(%request_id, "Handling marketplace registry publish rejection request");
    validate_registry_mutation_schema_version(request.schema_version)
        .map_err(|error| Error::BadRequest(error.to_string()))?;
    let warnings = validate_publish_reject_request(&request)?;
    let auth = auth_ext.as_ref().map(|axum::Extension(a)| a);
    let authority =
        live_authority_from_auth(&ctx, &headers, auth, "Registry publish rejection").await?;

    if request.dry_run {
        let snapshot = authorized_registry_preview(
            &RegistryGovernanceService::new(ctx.db_clone()),
            &request_id,
            &authority,
            RegistryPublishRequestPermission::Review,
            Some("reject"),
            request.expected_request_revision,
        )
        .await?;
        return Ok((
        StatusCode::OK,
        Json(RegistryMutationResponse {
                resulting_request_revision: None,
                action: "reject".to_string(),
                dry_run: true,
                accepted: true,
                request_id: Some(request_id),
                status: Some("dry_run".to_string()),
                slug: snapshot.request.slug,
                version: snapshot.request.version,
                warnings: warnings
                    .into_iter()
                    .chain(std::iter::once(
                        "Authorized current-state preview only; no write or replay was performed. Re-run with dry_run=false to persist the governance rejection."
                            .to_string(),
                    ))
                    .collect(),
                errors: Vec::new(),
                next_step: Some(format!(
                    "Use the same endpoint with dry_run=false, expectedRequestRevision from the reviewed status, a non-empty reason, and a supported reason_code ({}) to reject the publish request.",
                    REGISTRY_REJECT_REASON_CODES.join(", ")
                )),
            }),
        ));
    }
    let reason = request
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            Error::BadRequest(
                "Live registry publish reject requires a non-empty reason for the governance audit trail"
                    .to_string(),
            )
        })?;
    let reason_code = request
        .reason_code
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            Error::BadRequest(
                "Live registry publish reject requires a non-empty reason_code for the policy audit trail"
                    .to_string(),
            )
        })?;

    let expected_revision = required_registry_expected_revision(request.expected_request_revision)?;
    let idempotency_key = required_non_nil_idempotency_key(&headers)?;
    let command_context = auth
        .map(|auth| registry_platform_command_context(auth, idempotency_key))
        .ok_or_else(|| {
            Error::Unauthorized("Registry publish rejection requires authentication".into())
        })?;
    let rejected = RegistryGovernanceService::new(ctx.db_clone())
        .reject_publish_request(
            &request_id,
            &authority,
            command_context,
            expected_revision,
            reason,
            reason_code,
        )
        .await
        .map_err(map_registry_governance_error)?;

    Ok((
        StatusCode::OK,
        Json(registry_decision_mutation_response(
            "reject", rejected, warnings,
        )),
    ))
}

/// POST /v2/catalog/publish/{request_id}/request-changes - Request a fresh artifact revision
#[utoipa::path(
    post,
    path = "/v2/catalog/publish/{request_id}/request-changes",
    tag = "marketplace",
    security(("bearer_auth" = [])),
    params(
        ("request_id" = String, Path, description = "Registry publish request identifier")
    ),
    request_body = RegistryPublishDecisionRequest,
    responses(
        (
            status = 401,
            description = "Authentication is required for this registry operation"
        ),
        (
            status = 403,
            description = "Authenticated principal is not authorized for this registry operation"
        ),
        (
            status = 409,
            description = "Registry operation conflicts with current lifecycle, revision, or idempotency state"
        ),
        (
            status = 200,
            description = "Publish request moved into changes_requested",
            body = RegistryMutationResponse
        ),
        (
            status = 400,
            description = "Request-changes failed governance validation"
        ),
        (
            status = 404,
            description = "Registry publish request was not found"
        )
    )
)]
async fn request_changes_publish_request(
    State(ctx): State<ServerRuntimeContext>,
    Path(request_id): Path<String>,
    headers: HeaderMap,
    auth_ext: Option<axum::Extension<AuthContextExtension>>,
    Json(request): Json<RegistryPublishDecisionRequest>,
) -> Result<impl IntoResponse, Error> {
    tracing::debug!(%request_id, "Handling marketplace registry request changes request");
    validate_registry_mutation_schema_version(request.schema_version)
        .map_err(|error| Error::BadRequest(error.to_string()))?;
    let warnings = validate_publish_request_changes_request(&request)?;
    let auth = auth_ext.as_ref().map(|axum::Extension(a)| a);
    let authority =
        live_authority_from_auth(&ctx, &headers, auth, "Registry request-changes operations")
            .await?;

    if request.dry_run {
        let snapshot = authorized_registry_preview(
            &RegistryGovernanceService::new(ctx.db_clone()),
            &request_id,
            &authority,
            RegistryPublishRequestPermission::Review,
            Some("request_changes"),
            request.expected_request_revision,
        )
        .await?;
        return Ok((
        StatusCode::OK,
        Json(RegistryMutationResponse {
                resulting_request_revision: None,
                action: "request_changes".to_string(),
                dry_run: true,
                accepted: true,
                request_id: Some(request_id),
                status: Some("dry_run".to_string()),
                slug: snapshot.request.slug,
                version: snapshot.request.version,
                warnings: warnings
                    .into_iter()
                    .chain(std::iter::once(
                        "Authorized current-state preview only; no write or replay was performed. Re-run with dry_run=false to request a fresh artifact revision."
                            .to_string(),
                    ))
                    .collect(),
                errors: Vec::new(),
                next_step: Some(format!(
                    "Use the same endpoint with dry_run=false, expectedRequestRevision from the reviewed status, a non-empty reason, and a supported reason_code ({}) to move the request into changes_requested.",
                    REGISTRY_REQUEST_CHANGES_REASON_CODES.join(", ")
                )),
            }),
        ));
    }

    let reason = request
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            Error::BadRequest(
                "Live request-changes requires a non-empty reason for the governance audit trail"
                    .to_string(),
            )
        })?;
    let reason_code = request
        .reason_code
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            Error::BadRequest(
                "Live request-changes requires a non-empty reason_code for the policy audit trail"
                    .to_string(),
            )
        })?;

    let expected_revision = required_registry_expected_revision(request.expected_request_revision)?;
    let idempotency_key = required_non_nil_idempotency_key(&headers)?;
    let command_context = auth
        .map(|auth| registry_platform_command_context(auth, idempotency_key))
        .ok_or_else(|| {
            Error::Unauthorized("Registry request-changes operations require authentication".into())
        })?;
    let updated = RegistryGovernanceService::new(ctx.db_clone())
        .request_changes_publish_request(
            &request_id,
            &authority,
            command_context,
            expected_revision,
            reason,
            reason_code,
        )
        .await
        .map_err(map_registry_governance_error)?;

    Ok((
        StatusCode::OK,
        Json(registry_decision_mutation_response(
            "request_changes",
            updated,
            warnings,
        )),
    ))
}

/// POST /v2/catalog/publish/{request_id}/hold - Temporarily pause a publish request
#[utoipa::path(
    post,
    path = "/v2/catalog/publish/{request_id}/hold",
    tag = "marketplace",
    security(("bearer_auth" = [])),
    params(
        ("request_id" = String, Path, description = "Registry publish request identifier")
    ),
    request_body = RegistryPublishDecisionRequest,
    responses(
        (
            status = 401,
            description = "Authentication is required for this registry operation"
        ),
        (
            status = 403,
            description = "Authenticated principal is not authorized for this registry operation"
        ),
        (
            status = 409,
            description = "Registry operation conflicts with current lifecycle, revision, or idempotency state"
        ),
        (
            status = 200,
            description = "Publish request moved into on_hold",
            body = RegistryMutationResponse
        ),
        (
            status = 400,
            description = "Hold request failed governance validation"
        ),
        (
            status = 404,
            description = "Registry publish request was not found"
        )
    )
)]
async fn hold_publish_request(
    State(ctx): State<ServerRuntimeContext>,
    Path(request_id): Path<String>,
    headers: HeaderMap,
    auth_ext: Option<axum::Extension<AuthContextExtension>>,
    Json(request): Json<RegistryPublishDecisionRequest>,
) -> Result<impl IntoResponse, Error> {
    tracing::debug!(%request_id, "Handling marketplace registry hold request");
    validate_registry_mutation_schema_version(request.schema_version)
        .map_err(|error| Error::BadRequest(error.to_string()))?;
    let warnings = validate_publish_hold_request(&request)?;
    let auth = auth_ext.as_ref().map(|axum::Extension(a)| a);
    let authority =
        live_authority_from_auth(&ctx, &headers, auth, "Registry hold operations").await?;

    if request.dry_run {
        let snapshot = authorized_registry_preview(
            &RegistryGovernanceService::new(ctx.db_clone()),
            &request_id,
            &authority,
            RegistryPublishRequestPermission::Review,
            Some("hold"),
            request.expected_request_revision,
        )
        .await?;
        return Ok((
        StatusCode::OK,
        Json(RegistryMutationResponse {
                resulting_request_revision: None,
                action: "hold".to_string(),
                dry_run: true,
                accepted: true,
                request_id: Some(request_id),
                status: Some("dry_run".to_string()),
                slug: snapshot.request.slug,
                version: snapshot.request.version,
                warnings: warnings
                    .into_iter()
                    .chain(std::iter::once(
                        "Authorized current-state preview only; no write or replay was performed. Re-run with dry_run=false to place the request on hold."
                            .to_string(),
                    ))
                    .collect(),
                errors: Vec::new(),
                next_step: Some(format!(
                    "Use the same endpoint with dry_run=false, expectedRequestRevision from the reviewed status, a non-empty reason, and a supported reason_code ({}) to move the request into on_hold.",
                    REGISTRY_HOLD_REASON_CODES.join(", ")
                )),
            }),
        ));
    }

    let reason = request
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            Error::BadRequest(
                "Live hold requires a non-empty reason for the governance audit trail".to_string(),
            )
        })?;
    let reason_code = request
        .reason_code
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            Error::BadRequest(
                "Live hold requires a non-empty reason_code for the policy audit trail".to_string(),
            )
        })?;

    let expected_revision = required_registry_expected_revision(request.expected_request_revision)?;
    let idempotency_key = required_non_nil_idempotency_key(&headers)?;
    let command_context = auth
        .map(|auth| registry_platform_command_context(auth, idempotency_key))
        .ok_or_else(|| {
            Error::Unauthorized("Registry hold operations require authentication".into())
        })?;
    let updated = RegistryGovernanceService::new(ctx.db_clone())
        .hold_publish_request(
            &request_id,
            &authority,
            command_context,
            expected_revision,
            reason,
            reason_code,
        )
        .await
        .map_err(map_registry_governance_error)?;

    Ok((
        StatusCode::OK,
        Json(registry_decision_mutation_response(
            "hold", updated, warnings,
        )),
    ))
}

/// POST /v2/catalog/publish/{request_id}/resume - Resume a held publish request
#[utoipa::path(
    post,
    path = "/v2/catalog/publish/{request_id}/resume",
    tag = "marketplace",
    security(("bearer_auth" = [])),
    params(
        ("request_id" = String, Path, description = "Registry publish request identifier")
    ),
    request_body = RegistryPublishDecisionRequest,
    responses(
        (
            status = 401,
            description = "Authentication is required for this registry operation"
        ),
        (
            status = 403,
            description = "Authenticated principal is not authorized for this registry operation"
        ),
        (
            status = 409,
            description = "Registry operation conflicts with current lifecycle, revision, or idempotency state"
        ),
        (
            status = 200,
            description = "Held publish request resumed back into its previous status",
            body = RegistryMutationResponse
        ),
        (
            status = 400,
            description = "Resume request failed governance validation"
        ),
        (
            status = 404,
            description = "Registry publish request was not found"
        )
    )
)]
async fn resume_publish_request(
    State(ctx): State<ServerRuntimeContext>,
    Path(request_id): Path<String>,
    headers: HeaderMap,
    auth_ext: Option<axum::Extension<AuthContextExtension>>,
    Json(request): Json<RegistryPublishDecisionRequest>,
) -> Result<impl IntoResponse, Error> {
    tracing::debug!(%request_id, "Handling marketplace registry resume request");
    validate_registry_mutation_schema_version(request.schema_version)
        .map_err(|error| Error::BadRequest(error.to_string()))?;
    let warnings = validate_publish_resume_request(&request)?;
    let auth = auth_ext.as_ref().map(|axum::Extension(a)| a);
    let authority =
        live_authority_from_auth(&ctx, &headers, auth, "Registry resume operations").await?;

    if request.dry_run {
        let snapshot = authorized_registry_preview(
            &RegistryGovernanceService::new(ctx.db_clone()),
            &request_id,
            &authority,
            RegistryPublishRequestPermission::Review,
            Some("resume"),
            request.expected_request_revision,
        )
        .await?;
        return Ok((
        StatusCode::OK,
        Json(RegistryMutationResponse {
                resulting_request_revision: None,
                action: "resume".to_string(),
                dry_run: true,
                accepted: true,
                request_id: Some(request_id),
                status: Some("dry_run".to_string()),
                slug: snapshot.request.slug,
                version: snapshot.request.version,
                warnings: warnings
                    .into_iter()
                    .chain(std::iter::once(
                        "Authorized current-state preview only; no write or replay was performed. Re-run with dry_run=false to resume the held request."
                            .to_string(),
                    ))
                    .collect(),
                errors: Vec::new(),
                next_step: Some(format!(
                    "Use the same endpoint with dry_run=false, expectedRequestRevision from the reviewed status, a non-empty reason, and a supported reason_code ({}) to resume the held request.",
                    REGISTRY_RESUME_REASON_CODES.join(", ")
                )),
            }),
        ));
    }

    let reason = request
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            Error::BadRequest(
                "Live resume requires a non-empty reason for the governance audit trail"
                    .to_string(),
            )
        })?;
    let reason_code = request
        .reason_code
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            Error::BadRequest(
                "Live resume requires a non-empty reason_code for the policy audit trail"
                    .to_string(),
            )
        })?;

    let expected_revision = required_registry_expected_revision(request.expected_request_revision)?;
    let idempotency_key = required_non_nil_idempotency_key(&headers)?;
    let command_context = auth
        .map(|auth| registry_platform_command_context(auth, idempotency_key))
        .ok_or_else(|| {
            Error::Unauthorized("Registry resume operations require authentication".into())
        })?;
    let updated = RegistryGovernanceService::new(ctx.db_clone())
        .resume_publish_request(
            &request_id,
            &authority,
            command_context,
            expected_revision,
            reason,
            reason_code,
        )
        .await
        .map_err(map_registry_governance_error)?;

    Ok((
        StatusCode::OK,
        Json(registry_decision_mutation_response(
            "resume", updated, warnings,
        )),
    ))
}

/// POST /v2/catalog/runner/claim - Claim the next runnable remote validation stage
#[utoipa::path(
    post,
    path = "/v2/catalog/runner/claim",
    tag = "marketplace",
    request_body = RegistryRunnerClaimRequest,
    responses(
        (
            status = 200,
            description = "Remote validation claim response",
            body = RegistryRunnerClaimResponse
        ),
        (
            status = 401,
            description = "Missing or invalid runner token"
        ),
        (
            status = 400,
            description = "Runner claim failed validation"
        )
    )
)]
async fn claim_remote_validation_stage(
    State(ctx): State<ServerRuntimeContext>,
    headers: HeaderMap,
    verified_runner: Option<Extension<VerifiedRegistryRunnerAccess>>,
    Json(request): Json<RegistryRunnerClaimRequest>,
) -> Result<impl IntoResponse, Error> {
    tracing::debug!(
        runner_id_len = request.runner_id.len(),
        "Handling remote runner stage claim request"
    );
    validate_registry_mutation_schema_version(request.schema_version)
        .map_err(|error| Error::BadRequest(error.to_string()))?;
    let runner_id = validate_runner_id(&request.runner_id)?;
    validate_supported_runner_stages(&request.supported_stages)?;
    let remote_executor = require_remote_executor_access(&ctx, &headers, verified_runner.as_ref())?;
    let claim = claim_remote_validation_stage_atomic(
        ctx.db(),
        &runner_id,
        &request.supported_stages,
        remote_executor.lease_ttl_ms,
    )
    .await
    .map_err(|error| map_module_governance_error(&error))?;

    Ok((
        StatusCode::OK,
        Json(RegistryRunnerClaimResponse {
            accepted: true,
            claim: claim.map(runner_claim_payload),
        }),
    ))
}

/// POST /v2/catalog/runner/{claim_id}/heartbeat - Refresh a remote validation lease
#[utoipa::path(
    post,
    path = "/v2/catalog/runner/{claim_id}/heartbeat",
    tag = "marketplace",
    params(
        ("claim_id" = String, Path, description = "Remote validation claim identifier")
    ),
    request_body = RegistryRunnerHeartbeatRequest,
    responses(
        (
            status = 403,
            description = "Runner is not authorized to mutate this remote validation claim"
        ),
        (
            status = 409,
            description = "Remote validation claim conflicts with its current lease, state, or request revision"
        ),
        (
            status = 200,
            description = "Remote validation heartbeat accepted",
            body = RegistryRunnerMutationResponse
        ),
        (
            status = 401,
            description = "Missing or invalid runner token"
        ),
        (
            status = 400,
            description = "Heartbeat failed validation"
        )
    )
)]
async fn heartbeat_remote_validation_stage(
    State(ctx): State<ServerRuntimeContext>,
    Path(claim_id): Path<String>,
    headers: HeaderMap,
    verified_runner: Option<Extension<VerifiedRegistryRunnerAccess>>,
    Json(request): Json<RegistryRunnerHeartbeatRequest>,
) -> Result<impl IntoResponse, Error> {
    tracing::debug!(
        claim_id_len = claim_id.len(),
        "Handling remote runner lease heartbeat request"
    );
    let claim_id = validate_remote_claim_id(&claim_id)?;
    validate_registry_mutation_schema_version(request.schema_version)
        .map_err(|error| Error::BadRequest(error.to_string()))?;
    let runner_id = validate_runner_id(&request.runner_id)?;
    let remote_executor = require_remote_executor_access(&ctx, &headers, verified_runner.as_ref())?;
    let stage = heartbeat_remote_validation_stage_atomic(
        ctx.db(),
        &claim_id,
        &runner_id,
        remote_executor.lease_ttl_ms,
    )
    .await
    .map_err(map_remote_validation_transition_error)?;

    Ok((
        StatusCode::OK,
        Json(RegistryRunnerMutationResponse {
            accepted: true,
            claim_id,
            status: stage.status,
            warnings: Vec::new(),
        }),
    ))
}

/// POST /v2/catalog/runner/{claim_id}/complete - Mark a remote validation stage as passed
#[utoipa::path(
    post,
    path = "/v2/catalog/runner/{claim_id}/complete",
    tag = "marketplace",
    params(
        ("claim_id" = String, Path, description = "Remote validation claim identifier")
    ),
    request_body = RegistryRunnerCompletionRequest,
    responses(
        (
            status = 403,
            description = "Runner is not authorized to mutate this remote validation claim"
        ),
        (
            status = 409,
            description = "Remote validation claim conflicts with its current lease, state, or request revision"
        ),
        (
            status = 200,
            description = "Remote validation completion accepted",
            body = RegistryRunnerMutationResponse
        ),
        (
            status = 401,
            description = "Missing or invalid runner token"
        ),
        (
            status = 400,
            description = "Completion failed validation"
        )
    )
)]
async fn complete_remote_validation_stage(
    State(ctx): State<ServerRuntimeContext>,
    Path(claim_id): Path<String>,
    headers: HeaderMap,
    verified_runner: Option<Extension<VerifiedRegistryRunnerAccess>>,
    Json(request): Json<RegistryRunnerCompletionRequest>,
) -> Result<impl IntoResponse, Error> {
    tracing::debug!(
        claim_id_len = claim_id.len(),
        "Handling remote runner stage completion request"
    );
    let claim_id = validate_remote_claim_id(&claim_id)?;
    validate_registry_mutation_schema_version(request.schema_version)
        .map_err(|error| Error::BadRequest(error.to_string()))?;
    let runner_id = validate_runner_id(&request.runner_id)?;
    require_remote_executor_access(&ctx, &headers, verified_runner.as_ref())?;
    let stage = finish_remote_validation_stage_atomic(
        ctx.db(),
        &claim_id,
        &runner_id,
        request.expected_request_revision,
        RemoteTerminalOutcome::Passed,
        request.detail.as_deref(),
        request.reason_code.as_deref(),
    )
    .await
    .map_err(map_remote_validation_transition_error)?;

    Ok((
        StatusCode::OK,
        Json(RegistryRunnerMutationResponse {
            accepted: true,
            claim_id,
            status: stage.status,
            warnings: Vec::new(),
        }),
    ))
}

/// POST /v2/catalog/runner/{claim_id}/fail - Mark a remote validation stage as failed
#[utoipa::path(
    post,
    path = "/v2/catalog/runner/{claim_id}/fail",
    tag = "marketplace",
    params(
        ("claim_id" = String, Path, description = "Remote validation claim identifier")
    ),
    request_body = RegistryRunnerCompletionRequest,
    responses(
        (
            status = 403,
            description = "Runner is not authorized to mutate this remote validation claim"
        ),
        (
            status = 409,
            description = "Remote validation claim conflicts with its current lease, state, or request revision"
        ),
        (
            status = 200,
            description = "Remote validation failure accepted",
            body = RegistryRunnerMutationResponse
        ),
        (
            status = 401,
            description = "Missing or invalid runner token"
        ),
        (
            status = 400,
            description = "Failure report failed validation"
        )
    )
)]
async fn fail_remote_validation_stage(
    State(ctx): State<ServerRuntimeContext>,
    Path(claim_id): Path<String>,
    headers: HeaderMap,
    verified_runner: Option<Extension<VerifiedRegistryRunnerAccess>>,
    Json(request): Json<RegistryRunnerCompletionRequest>,
) -> Result<impl IntoResponse, Error> {
    tracing::debug!(
        claim_id_len = claim_id.len(),
        "Handling remote runner stage failure request"
    );
    let claim_id = validate_remote_claim_id(&claim_id)?;
    validate_registry_mutation_schema_version(request.schema_version)
        .map_err(|error| Error::BadRequest(error.to_string()))?;
    let runner_id = validate_runner_id(&request.runner_id)?;
    require_remote_executor_access(&ctx, &headers, verified_runner.as_ref())?;
    let stage = finish_remote_validation_stage_atomic(
        ctx.db(),
        &claim_id,
        &runner_id,
        request.expected_request_revision,
        RemoteTerminalOutcome::Failed,
        request.detail.as_deref(),
        request.reason_code.as_deref(),
    )
    .await
    .map_err(map_remote_validation_transition_error)?;

    Ok((
        StatusCode::OK,
        Json(RegistryRunnerMutationResponse {
            accepted: true,
            claim_id,
            status: stage.status,
            warnings: Vec::new(),
        }),
    ))
}

/// POST /v2/catalog/yank - Registry release lifecycle yank contract
#[utoipa::path(
    post,
    path = "/v2/catalog/yank",
    tag = "marketplace",
    security((), ("bearer_auth" = [])),
    request_body = RegistryYankRequest,
    responses(
        (
            status = 401,
            description = "Authentication is required for this registry operation"
        ),
        (
            status = 403,
            description = "Authenticated principal is not authorized for this registry operation"
        ),
        (
            status = 409,
            description = "Registry operation conflicts with current lifecycle, revision, or idempotency state"
        ),
        (
            status = 200,
            description = "Registry yank request accepted and normalized",
            body = RegistryMutationResponse
        ),
        (
            status = 400,
            description = "Yank request failed local contract validation"
        ),
        (
            status = 404,
            description = "Published release was not found"
        )
    )
)]
async fn yank(
    State(ctx): State<ServerRuntimeContext>,
    headers: HeaderMap,
    auth_ext: Option<axum::Extension<AuthContextExtension>>,
    Json(request): Json<RegistryYankRequest>,
) -> Result<impl IntoResponse, Error> {
    tracing::debug!(
        slug_len = request.slug.len(),
        version_len = request.version.len(),
        "Handling marketplace registry yank request"
    );
    reject_legacy_registry_headers(&headers)?;
    validate_registry_mutation_schema_version(request.schema_version)
        .map_err(|error| Error::BadRequest(error.to_string()))?;
    let warnings = validate_yank_request(&request)?;

    if !request.dry_run {
        let reason = request
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                Error::BadRequest(
                    "Live registry yank requires a non-empty reason for the audit trail"
                        .to_string(),
                )
            })?;
        let reason_code = request
            .reason_code
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                Error::BadRequest(
                    "Live registry yank requires a non-empty reason_code for the policy audit trail"
                        .to_string(),
                )
            })?;
        let auth = auth_ext.as_ref().map(|axum::Extension(a)| a);
        let expected_revision = request.expected_revision.filter(|revision| (1..i64::MAX).contains(revision)).ok_or_else(|| Error::BadRequest("Live registry action requires positive expectedRevision from the reviewed lifecycle".into()))?;
        let idempotency_key = required_non_nil_idempotency_key(&headers)?;
        let command_context = auth
            .map(|auth| registry_platform_command_context(auth, idempotency_key))
            .ok_or_else(|| {
                Error::Unauthorized("Registry yank operations require authentication".into())
            })?;
        let authority =
            live_authority_from_auth(&ctx, &headers, auth, "Registry yank operations").await?;
        let release = RegistryGovernanceService::new(ctx.db_clone())
            .yank_release(
                &request.slug,
                &request.version,
                expected_revision,
                (reason, reason_code),
                &authority,
                command_context,
            )
            .await
            .map_err(map_registry_governance_error)?;

        return Ok((
            StatusCode::OK,
            Json(RegistryMutationResponse {
                resulting_request_revision: None,
                action: "yank".to_string(),
                dry_run: false,
                accepted: true,
                request_id: release.request_id,
                status: Some(release.status),
                slug: request.slug,
                version: request.version,
                warnings,
                errors: Vec::new(),
                next_step: None,
            }),
        ));
    }

    Ok((
        StatusCode::OK,
        Json(RegistryMutationResponse {
            resulting_request_revision: None,
            action: "yank".to_string(),
            dry_run: true,
            accepted: true,
            request_id: None,
            status: Some("dry_run".to_string()),
            slug: request.slug.clone(),
            version: request.version.clone(),
                warnings,
                errors: Vec::new(),
                next_step: Some(
                "Input-contract preview only: no release existence, revision, or authority was checked. Live yank requires a direct user session, reviewed expectedRevision, idempotency key, reason, and supported reason_code."
                    .to_string(),
            ),
        }),
    ))
}

/// POST /v2/catalog/unyank - Registry release lifecycle un-yank contract
#[utoipa::path(
    post,
    path = "/v2/catalog/unyank",
    tag = "marketplace",
    security((), ("bearer_auth" = [])),
    request_body = RegistryUnyankRequest,
    responses(
        (
            status = 401,
            description = "Authentication is required for this registry operation"
        ),
        (
            status = 403,
            description = "Authenticated principal is not authorized for this registry operation"
        ),
        (
            status = 409,
            description = "Registry operation conflicts with current lifecycle, revision, or idempotency state"
        ),
        (
            status = 200,
            description = "Registry un-yank request accepted and normalized",
            body = RegistryMutationResponse
        ),
        (
            status = 400,
            description = "Un-yank request failed local contract validation"
        ),
        (
            status = 404,
            description = "Published release was not found"
        )
    )
)]
async fn unyank(
    State(ctx): State<ServerRuntimeContext>,
    headers: HeaderMap,
    auth_ext: Option<axum::Extension<AuthContextExtension>>,
    Json(request): Json<RegistryUnyankRequest>,
) -> Result<impl IntoResponse, Error> {
    tracing::debug!(
        slug_len = request.slug.len(),
        version_len = request.version.len(),
        "Handling marketplace registry un-yank request"
    );
    reject_legacy_registry_headers(&headers)?;
    validate_registry_mutation_schema_version(request.schema_version)
        .map_err(|error| Error::BadRequest(error.to_string()))?;
    let warnings = validate_unyank_request(&request)?;

    if !request.dry_run {
        let reason = request
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                Error::BadRequest(
                    "Live registry un-yank requires a non-empty reason for the audit trail"
                        .to_string(),
                )
            })?;
        let reason_code = request
            .reason_code
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                Error::BadRequest(
                    "Live registry un-yank requires a non-empty reason_code for the policy audit trail"
                        .to_string(),
                )
            })?;
        let auth = auth_ext.as_ref().map(|axum::Extension(a)| a);
        let expected_revision = request.expected_revision.filter(|revision| (1..i64::MAX).contains(revision)).ok_or_else(|| Error::BadRequest("Live registry action requires positive expectedRevision from the reviewed lifecycle".into()))?;
        let idempotency_key = required_non_nil_idempotency_key(&headers)?;
        let command_context = auth
            .map(|auth| registry_platform_command_context(auth, idempotency_key))
            .ok_or_else(|| {
                Error::Unauthorized("Registry un-yank operations require authentication".into())
            })?;
        let authority =
            live_authority_from_auth(&ctx, &headers, auth, "Registry un-yank operations").await?;
        let release = RegistryGovernanceService::new(ctx.db_clone())
            .unyank_release(
                &request.slug,
                &request.version,
                expected_revision,
                (reason, reason_code),
                &authority,
                command_context,
            )
            .await
            .map_err(map_registry_governance_error)?;

        return Ok((
            StatusCode::OK,
            Json(RegistryMutationResponse {
                resulting_request_revision: None,
                action: "unyank".to_string(),
                dry_run: false,
                accepted: true,
                request_id: release.request_id,
                status: Some(release.status),
                slug: request.slug,
                version: request.version,
                warnings,
                errors: Vec::new(),
                next_step: None,
            }),
        ));
    }

    Ok((
        StatusCode::OK,
        Json(RegistryMutationResponse {
            resulting_request_revision: None,
            action: "unyank".to_string(),
            dry_run: true,
            accepted: true,
            request_id: None,
            status: Some("dry_run".to_string()),
            slug: request.slug.clone(),
            version: request.version.clone(),
            warnings,
            errors: Vec::new(),
            next_step: Some(
                "Input-contract preview only: no release existence, revision, or authority was checked. Live un-yank requires a direct user session, reviewed expectedRevision, idempotency key, reason, and supported reason_code."
                    .to_string(),
            ),
        }),
    ))
}

/// POST /v2/catalog/owner-transfer - Registry owner transfer governance contract
#[utoipa::path(
    post,
    path = "/v2/catalog/owner-transfer",
    tag = "marketplace",
    security(("bearer_auth" = [])),
    request_body = RegistryOwnerTransferRequest,
    responses(
        (
            status = 401,
            description = "Authentication is required for this registry operation"
        ),
        (
            status = 403,
            description = "Authenticated principal is not authorized for this registry operation"
        ),
        (
            status = 409,
            description = "Registry operation conflicts with current lifecycle, revision, or idempotency state"
        ),
        (
            status = 200,
            description = "Registry owner transfer request accepted and normalized",
            body = RegistryMutationResponse
        ),
        (
            status = 400,
            description = "Owner transfer request failed local contract or governance validation"
        ),
        (
            status = 404,
            description = "Registry owner binding was not found"
        )
    )
)]
async fn transfer_owner(
    State(ctx): State<ServerRuntimeContext>,
    headers: HeaderMap,
    auth_ext: Option<axum::Extension<AuthContextExtension>>,
    Json(request): Json<RegistryOwnerTransferRequest>,
) -> Result<impl IntoResponse, Error> {
    tracing::debug!(
        slug_len = request.slug.len(),
        "Handling marketplace registry owner transfer request"
    );
    validate_registry_mutation_schema_version(request.schema_version)
        .map_err(|error| Error::BadRequest(error.to_string()))?;
    let warnings = validate_owner_transfer_request(&request)?;

    let auth = auth_ext.as_ref().map(|axum::Extension(a)| a);
    let authority =
        live_authority_from_auth(&ctx, &headers, auth, "Registry owner transfer operations")
            .await?;
    let auth = auth.ok_or_else(|| {
        Error::Unauthorized("Registry owner transfer requires authentication".into())
    })?;
    let new_owner =
        crate::services::registry_principal::RegistryPrincipalRef::user(request.new_owner_user_id)
            .ok_or_else(|| {
                Error::BadRequest(
                    "Registry owner transfer requires a non-nil new_owner_user_id".into(),
                )
            })?;
    let governance = RegistryGovernanceService::new(ctx.db_clone());
    if !request.dry_run {
        let reason = request
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                Error::BadRequest(
                    "Live registry owner transfer requires a non-empty reason for the governance audit trail"
                        .to_string(),
                )
            })?;
        let reason_code = request
            .reason_code
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                Error::BadRequest(
                    "Live registry owner transfer requires a non-empty reason_code for the policy audit trail"
                        .to_string(),
                )
        })?;
        let expected_revision = request.expected_revision.filter(|revision| (1..i64::MAX).contains(revision)).ok_or_else(|| Error::BadRequest("Live registry action requires positive expectedRevision from the reviewed lifecycle".into()))?;
        let idempotency_key = required_non_nil_idempotency_key(&headers)?;
        let command_context = registry_platform_command_context(auth, idempotency_key);
        governance
            .transfer_registry_slug_owner(
                &request.slug,
                auth.0.tenant_id,
                &new_owner,
                expected_revision,
                (reason, reason_code),
                &authority,
                command_context,
            )
            .await
            .map_err(map_registry_governance_error)?;

        return Ok((
            StatusCode::OK,
            Json(RegistryMutationResponse {
                resulting_request_revision: None,
                action: "owner_transfer".to_string(),
                dry_run: false,
                accepted: true,
                request_id: None,
                status: Some("owner_transferred".to_string()),
                slug: request.slug,
                version: String::new(),
                warnings,
                errors: Vec::new(),
                next_step: None,
            }),
        ));
    }

    governance
        .preview_registry_slug_owner_transfer(
            &request.slug,
            auth.0.tenant_id,
            &new_owner,
            request.expected_revision,
            &authority,
        )
        .await
        .map_err(map_registry_governance_error)?;
    ensure_registry_preview_scope_still_live(&authority)?;

    Ok((
        StatusCode::OK,
        Json(RegistryMutationResponse {
            resulting_request_revision: None,
            action: "owner_transfer".to_string(),
            dry_run: true,
            accepted: true,
            request_id: None,
            status: Some("dry_run".to_string()),
            slug: request.slug.clone(),
            version: String::new(),
            warnings,
            errors: Vec::new(),
            next_step: Some(format!(
                "Owner-binding and target preview only; no transfer was reserved. Re-run with dry_run=false, the reviewed expectedRevision, idempotency key, reason, and reason_code ({}).",
                REGISTRY_OWNER_TRANSFER_REASON_CODES.join(", ")
            )),
        }),
    ))
}

pub fn router() -> crate::routes::ServerRouter {
    read_only_router()
        .route(registry_publish_path(), post(publish))
        .route(registry_publish_status_path(), get(publish_status))
        .route(
            registry_publish_artifact_path(),
            put(upload_publish_artifact).layer(DefaultBodyLimit::max(REGISTRY_ARTIFACT_MAX_BYTES)),
        )
        .route(
            registry_publish_external_stage_path(),
            post(stage_external_prebuilt),
        )
        .route(
            registry_publish_platform_build_stage_path(),
            post(stage_platform_build),
        )
        .route(
            registry_publish_author_signature_path(),
            post(record_author_signature_evidence),
        )
        .route(
            registry_publish_artifact_download_path(),
            get(download_publish_artifact),
        )
        .route(
            registry_publish_validate_path(),
            post(validate_publish_request_step),
        )
        .route(
            registry_publish_stage_report_path(),
            post(report_validation_stage),
        )
        .route(
            registry_publish_approve_path(),
            post(approve_publish_request),
        )
        .route(registry_publish_reject_path(), post(reject_publish_request))
        .route(
            registry_publish_request_changes_path(),
            post(request_changes_publish_request),
        )
        .route(registry_publish_hold_path(), post(hold_publish_request))
        .route(registry_publish_resume_path(), post(resume_publish_request))
        .route(
            registry_runner_claim_path(),
            post(claim_remote_validation_stage),
        )
        .route(
            registry_runner_heartbeat_path(),
            post(heartbeat_remote_validation_stage),
        )
        .route(
            registry_runner_complete_path(),
            post(complete_remote_validation_stage),
        )
        .route(
            registry_runner_fail_path(),
            post(fail_remote_validation_stage),
        )
        .route(
            registry_owner_transfer_path(),
            post(transfer_owner).layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route(registry_yank_path(), post(yank))
        .route(registry_unyank_path(), post(unyank))
}

fn registry_publish_artifact_download_path() -> &'static str {
    "/v2/catalog/publish/{request_id}/artifact/download"
}

pub fn read_only_router() -> crate::routes::ServerRouter {
    axum::Router::new()
        .route(registry_catalog_path(), get(catalog))
        .route(registry_catalog_module_path(), get(catalog_module))
}

async fn first_party_catalog_modules(
    ctx: &ServerRuntimeContext,
    preferred_locale: &str,
    site_locales: Option<&SiteLocaleAdmission>,
) -> Result<Vec<CatalogManifestModule>, Error> {
    let manifest = if ctx.settings().runtime.is_registry_only() {
        ManifestManager::load().map_err(|_error| {
            tracing::error!(
                error_code = "registry_catalog_manifest_load_failed",
                "Failed to load modules.toml manifest for registry catalog"
            );
            Error::InternalServerError
        })?
    } else {
        PlatformCompositionService::active_manifest(ctx.db())
            .await
            .map_err(|_error| {
                tracing::error!(
                    error_code = "registry_catalog_platform_composition_load_failed",
                    "Failed to load authoritative platform composition for registry catalog"
                );
                Error::InternalServerError
            })?
    };
    let modules = tokio::task::spawn_blocking(move || ManifestManager::catalog_modules(&manifest))
        .await
        .map_err(|_error| {
            tracing::error!(
                failure_code = "marketplace_catalog_worker_join_failed",
                "Marketplace catalog worker join error"
            );
            Error::InternalServerError
        })?
        .map_err(|_error| {
            tracing::error!(
                error_code = "marketplace_catalog_build_failed",
                "Failed to build marketplace catalog"
            );
            Error::InternalServerError
        })?;

    let first_party_modules = modules
        .into_iter()
        .filter(|module| module.ownership == "first_party")
        .collect::<Vec<_>>();

    // Both values come from the same middleware snapshot. Repeating the
    // negotiated locale as the fallback skips the site's default translation.
    let fallback = site_locales.and_then(SiteLocaleAdmission::default_tenant_locale);
    // The static manifest cannot establish current release status or artifact
    // eligibility. A failed owner read must not become a cacheable catalog.
    RegistryGovernanceService::new(ctx.db_clone())
        .apply_catalog_projection(
            first_party_modules,
            Some(preferred_locale),
            fallback.as_ref().map(|locale| locale.as_str()),
        )
        .await
        .map_err(|_error| {
            tracing::error!(
                error_code = "registry_release_catalog_projection_failed",
                "Failed to project authoritative registry releases into catalog"
            );
            Error::InternalServerError
        })
}

fn sort_catalog_modules(mut modules: Vec<CatalogManifestModule>) -> Vec<CatalogManifestModule> {
    modules.sort_by(|left, right| {
        left.slug
            .cmp(&right.slug)
            .then_with(|| left.crate_name.cmp(&right.crate_name))
    });
    modules
}

fn paginate_catalog_modules(
    modules: Vec<CatalogManifestModule>,
    params: &RegistryCatalogListParams,
) -> (Vec<CatalogManifestModule>, usize) {
    let total_count = modules.len();
    let offset = params.offset.unwrap_or(0).min(total_count);
    let limit = params
        .limit
        .unwrap_or(REGISTRY_CATALOG_DEFAULT_PAGE_SIZE)
        .min(REGISTRY_CATALOG_DEFAULT_PAGE_SIZE);

    let modules = modules
        .into_iter()
        .skip(offset)
        .take(limit)
        .collect::<Vec<_>>();

    (modules, total_count)
}

fn build_registry_response<T>(
    headers: &HeaderMap,
    payload: &T,
    total_count: Option<usize>,
) -> Result<Response<Body>, Error>
where
    T: serde::Serialize,
{
    let body = serde_json::to_vec(payload).map_err(|_| {
        tracing::error!("Failed to serialize registry payload for ETag");
        Error::InternalServerError
    })?;
    let opaque_tag = format!("\"{}\"", hex::encode(Sha256::digest(&body)));
    // The edge can gzip these same bytes. Identity and gzip can share a weak
    // validator, but not a strong validator.
    let etag = HeaderValue::from_str(&format!("W/{opaque_tag}")).map_err(|_| {
        tracing::error!("Failed to build registry ETag header");
        Error::InternalServerError
    })?;

    // If-Match takes precedence over If-None-Match. The representation exists,
    // but its weak validator cannot satisfy a strong comparison.
    if entity_tag_field(headers, IF_MATCH)
        .and_then(|field| entity_tag_condition_matches(&field, None))
        == Some(false)
    {
        return Ok((
            StatusCode::PRECONDITION_FAILED,
            [(CACHE_CONTROL, "no-store")],
        )
            .into_response());
    }

    let mut response = if request_matches_etag(headers, &opaque_tag) {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        let mut response = Response::new(Body::from(body));
        response
            .headers_mut()
            .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        response
    };
    let response_headers = response.headers_mut();
    response_headers.insert(CACHE_CONTROL, registry_cache_control());
    response_headers.insert(VARY, registry_cache_vary());
    response_headers.insert(ETAG, etag);
    if let Some(total_count) = total_count {
        response_headers.insert(
            registry_total_count_header_name(),
            registry_total_count_header(total_count)?,
        );
    }

    Ok(response)
}

fn registry_cache_control() -> HeaderValue {
    HeaderValue::from_static("public, max-age=60")
}

fn registry_cache_vary() -> HeaderValue {
    HeaderValue::from_static(
        "Accept-Encoding, Accept-Language, Cookie, X-Medusa-Locale, X-Tenant-ID, X-Tenant-Slug",
    )
}

fn registry_total_count_header_name() -> HeaderName {
    HeaderName::from_static("x-total-count")
}

fn registry_total_count_header(total_count: usize) -> Result<HeaderValue, Error> {
    HeaderValue::from_str(&total_count.to_string()).map_err(|_| {
        tracing::error!("Failed to build registry total-count header");
        Error::InternalServerError
    })
}

fn request_matches_etag(headers: &HeaderMap, opaque_tag: &str) -> bool {
    entity_tag_field(headers, IF_NONE_MATCH)
        .and_then(|field| entity_tag_condition_matches(&field, Some(opaque_tag.as_bytes())))
        .unwrap_or(false)
}

fn validate_unyank_request(request: &RegistryUnyankRequest) -> Result<Vec<String>, Error> {
    validate_registry_slug(&request.slug)?;
    validate_registry_version(&request.version)?;

    let mut warnings = Vec::new();
    if request
        .reason
        .as_deref()
        .map(str::trim)
        .is_none_or(|reason| reason.is_empty())
    {
        warnings.push(
            "No un-yank reason supplied; live un-yank requires a non-empty reason for the governance audit trail."
                .to_string(),
        );
    }
    if request
        .reason_code
        .as_deref()
        .map(str::trim)
        .is_none_or(|value| value.is_empty())
    {
        warnings.push(format!(
            "No un-yank reason_code supplied; live un-yank requires one of {} for the policy audit trail.",
            REGISTRY_UNYANK_REASON_CODES.join(", ")
        ));
    } else if let Some(reason_code) = request.reason_code.as_deref().map(str::trim)
        && !REGISTRY_UNYANK_REASON_CODES
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(reason_code))
    {
        return Err(Error::BadRequest(format!(
            "Registry un-yank reason_code '{}' is not supported; expected one of {}",
            reason_code,
            REGISTRY_UNYANK_REASON_CODES.join(", ")
        )));
    }

    Ok(warnings)
}

fn validate_yank_request(request: &RegistryYankRequest) -> Result<Vec<String>, Error> {
    validate_registry_slug(&request.slug)?;
    validate_registry_version(&request.version)?;

    let mut warnings = Vec::new();
    if request
        .reason
        .as_deref()
        .map(str::trim)
        .is_none_or(|reason| reason.is_empty())
    {
        warnings.push(
            "No yank reason supplied; live yank requires a non-empty reason for the governance audit trail."
                .to_string(),
        );
    }
    if request
        .reason_code
        .as_deref()
        .map(str::trim)
        .is_none_or(|value| value.is_empty())
    {
        warnings.push(
            format!(
                "No yank reason_code supplied; live yank requires one of {} for the policy audit trail.",
                REGISTRY_YANK_REASON_CODES.join(", ")
            ),
        );
    } else if let Some(reason_code) = request.reason_code.as_deref().map(str::trim)
        && !REGISTRY_YANK_REASON_CODES
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(reason_code))
    {
        return Err(Error::BadRequest(format!(
            "Registry yank reason_code '{}' is not supported; expected one of {}",
            reason_code,
            REGISTRY_YANK_REASON_CODES.join(", ")
        )));
    }

    Ok(warnings)
}

fn validate_registry_preview_revision(expected: Option<i64>, current: i64) -> Result<(), Error> {
    if let Some(expected) = expected {
        let expected = required_registry_expected_revision(Some(expected))?;
        if expected != current {
            return Err(map_module_governance_error(
                &ModuleGovernanceError::PublishRequestRevisionConflict { expected, current },
            ));
        }
    }
    Ok(())
}

/// Preview is a read-point policy decision, never a write or receipt replay.
/// Do not synthesize capability from request status alone.
fn require_registry_preview_action(
    snapshot: &rustok_modules::ModuleGovernancePublishRequestStatusSnapshot,
    action: &str,
) -> Result<(), Error> {
    if snapshot
        .governance_actions
        .iter()
        .any(|candidate| candidate.key == action)
    {
        return Ok(());
    }
    if action == "approve" && snapshot.request.status == "approved" {
        return Err(Error::Forbidden(
            "Final approval requires independent MODULES_MANAGE authority".into(),
        ));
    }
    Err(Error::Conflict(format!(
        "Registry action '{action}' is not currently available for this request; refresh its status"
    )))
}

fn ensure_registry_preview_scope_still_live(authority: &RegistryAuthority) -> Result<(), Error> {
    let current_user =
        crate::services::rbac_request_scope::current_direct_user_identity().map(|(_, user)| user);
    if current_user.is_none() || current_user != authority.principal().user_id() {
        return Err(Error::Forbidden(
            "Registry preview requires live direct user authority".into(),
        ));
    }
    Ok(())
}

async fn authorized_registry_preview(
    governance: &RegistryGovernanceService,
    request_id: &str,
    authority: &RegistryAuthority,
    permission: RegistryPublishRequestPermission,
    action: Option<&str>,
    expected_revision: Option<i64>,
) -> Result<rustok_modules::ModuleGovernancePublishRequestStatusSnapshot, Error> {
    let snapshot = governance
        .authorized_publish_request_status_snapshot(
            request_id,
            authority,
            permission,
            action.unwrap_or("preview"),
        )
        .await
        .map_err(map_registry_governance_error)?;
    ensure_registry_preview_scope_still_live(authority)?;
    validate_registry_preview_revision(expected_revision, snapshot.request.revision)?;
    if let Some(action) = action {
        require_registry_preview_action(&snapshot, action)?;
    }
    Ok(snapshot)
}

/// Review decisions must be bound to the revision supplied by the reviewer.
/// The owner performs the actual CAS under lock, after replay lookup.
fn validate_registry_stage_preview(
    snapshot: &rustok_modules::ModuleGovernancePublishRequestStatusSnapshot,
    expected_origin: &str,
) -> Result<(), Error> {
    if snapshot.request.artifact_origin != expected_origin
        || snapshot.attachment_revision.is_none()
        || !(matches!(
            snapshot.request.status.as_str(),
            "submitted" | "validating" | "approved"
        ) || (expected_origin == "external_prebuilt"
            && snapshot.request.status == "rejected"
            && snapshot.rejected_retry_allowed))
    {
        return Err(Error::BadRequest(
            "Registry staging requires a current proven attachment in a stageable request".into(),
        ));
    }
    Ok(())
}

fn required_upload_revision_header(headers: &HeaderMap) -> Result<i64, Error> {
    let all = headers.get_all("x-rustok-expected-request-revision");
    let mut values = all.iter();
    let revision = values
        .next()
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<i64>().ok());
    if values.next().is_some() {
        return Err(Error::BadRequest(
            "Exactly one X-RusTok-Expected-Request-Revision header is required".into(),
        ));
    }
    required_registry_expected_revision(revision)
}

fn required_registry_expected_revision(expected_revision: Option<i64>) -> Result<i64, Error> {
    expected_revision
        .filter(|revision| (1..i64::MAX).contains(revision))
        .ok_or_else(|| Error::BadRequest(
            "Live registry command requires a positive expectedRequestRevision from the reviewed status".to_string()
        ))
}

fn validate_publish_reject_request(
    request: &RegistryPublishDecisionRequest,
) -> Result<Vec<String>, Error> {
    let mut warnings = Vec::new();
    if request
        .reason
        .as_deref()
        .map(str::trim)
        .is_none_or(|reason| reason.is_empty())
    {
        warnings.push(
            "No reject reason supplied; live reject requires a non-empty reason for the governance audit trail."
                .to_string(),
        );
    }
    if request
        .reason_code
        .as_deref()
        .map(str::trim)
        .is_none_or(|value| value.is_empty())
    {
        warnings.push(format!(
            "No reject reason_code supplied; live reject requires one of {} for the policy audit trail.",
            REGISTRY_REJECT_REASON_CODES.join(", ")
        ));
    } else if let Some(reason_code) = request.reason_code.as_deref().map(str::trim)
        && !REGISTRY_REJECT_REASON_CODES
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(reason_code))
    {
        return Err(Error::BadRequest(format!(
            "Registry publish reject reason_code '{}' is not supported; expected one of {}",
            reason_code,
            REGISTRY_REJECT_REASON_CODES.join(", ")
        )));
    }

    Ok(warnings)
}

fn validate_publish_request_changes_request(
    request: &RegistryPublishDecisionRequest,
) -> Result<Vec<String>, Error> {
    validate_registry_publish_reason_code_request(
        request,
        "request-changes",
        REGISTRY_REQUEST_CHANGES_REASON_CODES,
    )
}

fn validate_publish_hold_request(
    request: &RegistryPublishDecisionRequest,
) -> Result<Vec<String>, Error> {
    validate_registry_publish_reason_code_request(request, "hold", REGISTRY_HOLD_REASON_CODES)
}

fn validate_publish_resume_request(
    request: &RegistryPublishDecisionRequest,
) -> Result<Vec<String>, Error> {
    validate_registry_publish_reason_code_request(request, "resume", REGISTRY_RESUME_REASON_CODES)
}

fn validate_publish_approve_request(request: &RegistryPublishDecisionRequest) -> Result<(), Error> {
    if let Some(reason_code) = request.reason_code.as_deref().map(str::trim)
        && !reason_code.is_empty()
        && !REGISTRY_APPROVE_OVERRIDE_REASON_CODES
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(reason_code))
    {
        return Err(Error::BadRequest(format!(
            "Registry publish approval override reason_code '{}' is not supported; expected one of {}",
            reason_code,
            REGISTRY_APPROVE_OVERRIDE_REASON_CODES.join(", ")
        )));
    }

    Ok(())
}

fn validate_registry_publish_reason_code_request(
    request: &RegistryPublishDecisionRequest,
    action: &str,
    allowed_reason_codes: &[&str],
) -> Result<Vec<String>, Error> {
    let mut warnings = Vec::new();
    if request
        .reason
        .as_deref()
        .map(str::trim)
        .is_none_or(|reason| reason.is_empty())
    {
        warnings.push(format!(
            "No {action} reason supplied; live {action} requires a non-empty reason for the governance audit trail."
        ));
    }
    if request
        .reason_code
        .as_deref()
        .map(str::trim)
        .is_none_or(|value| value.is_empty())
    {
        warnings.push(format!(
            "No {action} reason_code supplied; live {action} requires one of {} for the policy audit trail.",
            allowed_reason_codes.join(", ")
        ));
    } else if let Some(reason_code) = request.reason_code.as_deref().map(str::trim)
        && !allowed_reason_codes
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(reason_code))
    {
        return Err(Error::BadRequest(format!(
            "Registry publish {action} reason_code '{}' is not supported; expected one of {}",
            reason_code,
            allowed_reason_codes.join(", ")
        )));
    }

    Ok(warnings)
}

fn validate_validation_stage_report_request(
    request: &RegistryValidationStageReportRequest,
) -> Result<(), Error> {
    let stage = request.stage.trim();
    if stage.is_empty() {
        return Err(Error::BadRequest(
            "Registry validation stage report must include a non-empty stage".to_string(),
        ));
    }

    let status = request.status.trim().to_ascii_lowercase();
    let allowed = ["queued", "running", "passed", "failed", "blocked"];
    if !allowed.iter().any(|candidate| *candidate == status) {
        return Err(Error::BadRequest(format!(
            "Registry validation stage report status '{}' is not supported; expected one of {}",
            request.status.trim(),
            allowed.join(", ")
        )));
    }

    if request.requeue != (status == "queued") {
        return Err(Error::BadRequest(
            "Registry validation stage requeue requires status='queued'".to_string(),
        ));
    }
    if !request.dry_run
        && matches!(status.as_str(), "passed" | "failed" | "blocked")
        && request
            .reason_code
            .as_deref()
            .map(str::trim)
            .is_none_or(|value| value.is_empty())
    {
        return Err(Error::BadRequest(format!(
            "Live registry validation stage status '{}' requires reason_code; expected one of {}",
            status,
            REGISTRY_VALIDATION_STAGE_REASON_CODES.join(", ")
        )));
    }
    if let Some(reason_code) = request.reason_code.as_deref().map(str::trim)
        && !reason_code.is_empty()
        && !REGISTRY_VALIDATION_STAGE_REASON_CODES
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(reason_code))
    {
        return Err(Error::BadRequest(format!(
            "Registry validation stage reason_code '{}' is not supported; expected one of {}",
            reason_code,
            REGISTRY_VALIDATION_STAGE_REASON_CODES.join(", ")
        )));
    }

    Ok(())
}

fn validate_owner_transfer_request(
    request: &RegistryOwnerTransferRequest,
) -> Result<Vec<String>, Error> {
    validate_registry_slug(&request.slug)?;
    if request.new_owner_user_id.is_nil() {
        return Err(Error::BadRequest(
            "Registry owner transfer requires a non-nil new_owner_user_id".to_string(),
        ));
    }

    let mut warnings = Vec::new();
    if request
        .reason
        .as_deref()
        .map(str::trim)
        .is_none_or(|reason| reason.is_empty())
    {
        warnings.push(
            "No transfer reason supplied; live owner transfer requires a non-empty reason for the governance audit trail."
                .to_string(),
        );
    }
    if request
        .reason_code
        .as_deref()
        .map(str::trim)
        .is_none_or(|value| value.is_empty())
    {
        warnings.push(format!(
            "No transfer reason_code supplied; live owner transfer requires one of {} for the policy audit trail.",
            REGISTRY_OWNER_TRANSFER_REASON_CODES.join(", ")
        ));
    } else if let Some(reason_code) = request.reason_code.as_deref().map(str::trim)
        && !REGISTRY_OWNER_TRANSFER_REASON_CODES
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(reason_code))
    {
        return Err(Error::BadRequest(format!(
            "Registry owner transfer reason_code '{}' is not supported; expected one of {}",
            reason_code,
            REGISTRY_OWNER_TRANSFER_REASON_CODES.join(", ")
        )));
    }

    Ok(warnings)
}

fn reject_legacy_registry_headers(headers: &HeaderMap) -> Result<(), Error> {
    if headers.contains_key(LEGACY_REGISTRY_ACTOR_HEADER)
        || headers.contains_key(LEGACY_REGISTRY_PUBLISHER_HEADER)
    {
        return Err(Error::BadRequest(
            "Registry endpoints no longer accept legacy actor/publisher headers; use Authorization: Bearer with a real user session.".to_string(),
        ));
    }
    Ok(())
}

/// Derive registry authority for a private registry operation from verified
/// authentication context.
///
/// Missing auth maps to HTTP 401. Non-direct or invalid grants map to HTTP
/// 403 because registry write-paths require a session-backed user principal.
///
/// Legacy actor/publisher headers are intentionally ignored: they are untrusted
/// client input and cannot be used as authorization signals.
fn authority_from_auth(
    headers: &HeaderMap,
    auth: Option<&AuthContextExtension>,
    action_label: &str,
) -> Result<RegistryAuthority, Error> {
    // Canonical contract: missing auth -> 401, OAuth service token -> 403,
    // session-backed user bearer -> typed RegistryAuthority.
    reject_legacy_registry_headers(headers)?;
    match auth {
        None => Err(Error::Unauthorized(format!(
            "{action_label} requires authentication"
        ))),
        Some(AuthContextExtension(ctx)) => RegistryAuthority::from_session(ctx).ok_or_else(|| {
            http_error(HttpError::forbidden(
                "forbidden",
                format!("{action_label} requires a direct user session"),
            ))
        }),
    }
}

/// Every private preview and user mutation must be bound to the same
/// live admitted direct-user scope as status/download. Owner writes still
/// authorize and CAS under their own locks; this is not write authority.
async fn live_authority_from_auth(
    ctx: &ServerRuntimeContext,
    headers: &HeaderMap,
    auth: Option<&AuthContextExtension>,
    action_label: &str,
) -> Result<RegistryAuthority, Error> {
    let authority = authority_from_auth(headers, auth, action_label)?;
    let auth =
        auth.ok_or_else(|| Error::Unauthorized(format!("{action_label} requires authentication")))?;
    require_registry_read_scope(ctx, auth, action_label).await?;
    Ok(authority)
}

/// Builds the sole command-evidence representation accepted by tenant-scoped
/// registry staging. Every field originates from the authenticated request or
/// server telemetry; none is accepted from the registry payload.
fn registry_tenant_command_context(
    auth: &AuthContextExtension,
    idempotency_key: Uuid,
) -> ModuleCommandContext {
    let trace_id = rustok_telemetry::current_trace_id()
        .filter(|trace_id| !trace_id.trim().is_empty())
        .unwrap_or_else(|| format!("registry:{idempotency_key}"));
    ModuleCommandContext {
        actor_id: auth.0.user_id,
        tenant_id: Some(auth.0.tenant_id),
        trace_id,
        correlation_id: idempotency_key,
        idempotency_key,
    }
}

/// Builds platform-scoped evidence for a mutation of the global registry
/// aggregate. The authenticated tenant authorizes the session but never
/// becomes registry ownership or command scope.
fn registry_platform_command_context(
    auth: &AuthContextExtension,
    idempotency_key: Uuid,
) -> ModuleCommandContext {
    let trace_id = rustok_telemetry::current_trace_id()
        .filter(|trace_id| !trace_id.trim().is_empty())
        .unwrap_or_else(|| format!("registry:{idempotency_key}"));
    ModuleCommandContext {
        actor_id: auth.0.user_id,
        tenant_id: None,
        trace_id,
        correlation_id: idempotency_key,
        idempotency_key,
    }
}

fn require_remote_executor_access(
    ctx: &ServerRuntimeContext,
    headers: &HeaderMap,
    verified_runner: Option<&Extension<VerifiedRegistryRunnerAccess>>,
) -> Result<crate::common::settings::RegistryRemoteExecutorSettings, Error> {
    let executor = ctx.settings().registry.remote_executor.clone();
    if !executor.enabled {
        return Err(Error::NotFound);
    }
    executor
        .validate_timing()
        .map_err(|_| Error::InternalServerError)?;
    let expected_trimmed = executor.configured_runner_token().ok_or_else(|| {
        Error::Unauthorized(
            "Remote executor is enabled but shared_token is missing or empty".to_string(),
        )
    })?;

    // The registry middleware validates the secret and strips it before
    // dispatch. Its private extension is the only proof accepted in that path.
    if verified_runner.is_some() {
        return Ok(executor);
    }

    let mut values = headers.get_all("x-rustok-runner-token").iter();
    let first = values
        .next()
        .ok_or_else(|| Error::Unauthorized("Missing x-rustok-runner-token header".to_string()))?;
    if values.next().is_some() {
        tracing::warn!("Duplicate x-rustok-runner-token headers rejected");
        return Err(Error::Unauthorized(
            "Duplicate x-rustok-runner-token headers".to_string(),
        ));
    }
    let provided_token = first
        .to_str()
        .map_err(|_| {
            Error::Unauthorized("Invalid x-rustok-runner-token header encoding".to_string())
        })?
        .trim();
    if !bool::from(provided_token.as_bytes().ct_eq(expected_trimmed.as_bytes())) {
        return Err(Error::Unauthorized(
            "Invalid x-rustok-runner-token header".to_string(),
        ));
    }
    Ok(executor)
}

fn validate_runner_id(runner_id: &str) -> Result<String, Error> {
    let runner_id = runner_id.trim();
    if runner_id.is_empty()
        || runner_id.len() > 128
        || !runner_id.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err(Error::BadRequest(
            "Registry remote runner ID must contain 1-128 printable ASCII characters".to_string(),
        ));
    }
    Ok(runner_id.to_string())
}

fn validate_remote_claim_id(claim_id: &str) -> Result<String, Error> {
    if claim_id.is_empty()
        || claim_id.len() > 64
        || claim_id.trim() != claim_id
        || !claim_id.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err(Error::BadRequest(
            "Registry remote claim ID must contain 1-64 printable ASCII characters".to_string(),
        ));
    }
    Ok(claim_id.to_string())
}

fn validate_supported_runner_stages(stages: &[String]) -> Result<(), Error> {
    if stages.is_empty() {
        return Err(Error::BadRequest(
            "Registry remote runner claim must include at least one supported stage".to_string(),
        ));
    }
    for stage in stages {
        let normalized = stage.trim();
        if !matches!(
            normalized,
            "compile_smoke" | "targeted_tests" | "security_policy_review"
        ) {
            return Err(Error::BadRequest(format!(
                "Unsupported remote runner stage '{}'; expected compile_smoke, targeted_tests, or security_policy_review",
                stage
            )));
        }
    }
    Ok(())
}

fn runner_claim_payload(
    claim: crate::services::registry_governance::RegistryRemoteValidationClaim,
) -> RegistryRunnerClaimPayload {
    RegistryRunnerClaimPayload {
        claim_id: claim.claim_id,
        request_id: claim.request_id,
        request_revision: claim.request_revision,
        slug: claim.slug,
        version: claim.version,
        stage_key: claim.stage_key,
        execution_mode: claim.execution_mode,
        runnable: claim.runnable,
        requires_manual_confirmation: claim.requires_manual_confirmation,
        allowed_terminal_reason_codes: claim.allowed_terminal_reason_codes,
        suggested_pass_reason_code: claim.suggested_pass_reason_code,
        suggested_failure_reason_code: claim.suggested_failure_reason_code,
        suggested_blocked_reason_code: claim.suggested_blocked_reason_code,
        artifact_checksum_sha256: claim.artifact_checksum_sha256,
        crate_name: claim.crate_name,
    }
}

/// A completed review is a successful command, even if it rejects the
/// publication request. Current status/errors/gates belong to a separate GET.
fn registry_decision_mutation_response(
    action: &str,
    receipt: rustok_modules::ModulePublishRequestDecisionResult,
    warnings: Vec<String>,
) -> RegistryMutationResponse {
    let next_step = format!(
        "Inspect {} for current lifecycle before issuing another command.",
        registry_publish_status_path().replace("{request_id}", &receipt.request_id)
    );
    RegistryMutationResponse {
        action: action.to_owned(),
        dry_run: false,
        accepted: true,
        request_id: Some(receipt.request_id),
        status: Some(receipt.resulting_status),
        resulting_request_revision: Some(receipt.resulting_revision),
        slug: receipt.slug,
        version: receipt.version,
        warnings,
        errors: Vec::new(),
        next_step: Some(next_step),
    }
}

fn publish_status_next_step(
    request_id: &str,
    next_action: Option<&rustok_modules::ModuleGovernancePublishRequestNextAction>,
) -> Option<String> {
    match next_action? {
        rustok_modules::ModuleGovernancePublishRequestNextAction::UploadArtifact => {
            Some(registry_publish_artifact_path().replace("{request_id}", request_id))
        }
        rustok_modules::ModuleGovernancePublishRequestNextAction::UploadArtifactRevision => {
            Some(format!(
                "Upload a fresh artifact revision via PUT {} before re-running validation.",
                registry_publish_artifact_path().replace("{request_id}", request_id)
            ))
        }
        rustok_modules::ModuleGovernancePublishRequestNextAction::TriggerValidation => Some(format!(
            "Trigger artifact validation via POST {}",
            registry_publish_validate_path().replace("{request_id}", request_id)
        )),
        rustok_modules::ModuleGovernancePublishRequestNextAction::PollStatus => Some(format!(
            "Poll {} for the latest publish lifecycle status.",
            registry_publish_status_path().replace("{request_id}", request_id)
        )),
        rustok_modules::ModuleGovernancePublishRequestNextAction::StageExternalPrebuilt => {
            Some(format!(
                "Stage the exact OCI identity, reviewed provenance and quarantine evidence via POST {} before triggering validation. For legacy approved requests, request changes and upload the corrected metadata before revalidation.",
                registry_publish_external_stage_path().replace("{request_id}", request_id)
            ))
        }
        rustok_modules::ModuleGovernancePublishRequestNextAction::StagePlatformBuild => Some(format!(
            "Bind the completed tenant-scoped platform build via POST {} before final publication.",
            registry_publish_platform_build_stage_path().replace("{request_id}", request_id)
        )),
        rustok_modules::ModuleGovernancePublishRequestNextAction::StageAlloyRelease => Some(
            "Stage the reviewed Alloy source through POST /api/alloy/scripts/{id}/releases/stage before final publication."
                .to_string(),
        ),
        rustok_modules::ModuleGovernancePublishRequestNextAction::FinalizePublication => {
            Some(format!(
                "Finalize the validated publish request via POST {}",
                registry_publish_approve_path().replace("{request_id}", request_id)
            ))
        }
        rustok_modules::ModuleGovernancePublishRequestNextAction::Resume => Some(format!(
            "Resume the held publish request via POST {} when the blocking condition is cleared.",
            registry_publish_resume_path().replace("{request_id}", request_id)
        )),
        rustok_modules::ModuleGovernancePublishRequestNextAction::RetryRejected => Some(format!(
            "If the request was rejected by automated validation, fix the artifact and retry via POST {}; otherwise create a new publish request after governance review resolves the rejection.",
            registry_publish_validate_path().replace("{request_id}", request_id)
        )),
    }
}

fn approval_override_next_step(
    request_id: &str,
    validation_stages: &[ModuleGovernanceValidationStageSnapshot],
) -> String {
    format!(
        "Mark the remaining follow-up stages as passed via POST {} or approve with an explicit override reason plus reason_code ({}). Pending stages: {}.",
        registry_publish_stage_report_path().replace("{request_id}", request_id),
        REGISTRY_APPROVE_OVERRIDE_REASON_CODES.join(", "),
        approval_override_stage_labels(validation_stages).join(", ")
    )
}

fn approval_override_stage_labels(
    validation_stages: &[ModuleGovernanceValidationStageSnapshot],
) -> Vec<String> {
    validation_stages
        .iter()
        .filter(|stage| !stage.status.eq_ignore_ascii_case("passed"))
        .map(|stage| format!("{} ({})", stage.key, stage.status.to_ascii_lowercase()))
        .collect()
}

fn map_registry_governance_error(error: anyhow::Error) -> Error {
    if let Some(owner_error) = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<ModuleGovernanceError>())
    {
        return map_module_governance_error(owner_error);
    }

    let typed = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<RegistryGovernanceError>());

    match typed {
        Some(RegistryGovernanceError::Malformed(message)) => Error::BadRequest(message.clone()),
        Some(RegistryGovernanceError::Unauthorized(_)) => {
            tracing::warn!("Registry governance authentication rejected");
            Error::Unauthorized("Registry operation requires valid authentication".to_string())
        }
        Some(RegistryGovernanceError::Forbidden(_)) => {
            tracing::warn!("Registry governance authorization denied");
            http_error(HttpError::forbidden(
                "forbidden",
                "You do not have permission to perform this registry operation",
            ))
        }
        Some(RegistryGovernanceError::NotFound(_)) => Error::NotFound,
        Some(RegistryGovernanceError::Conflict(_)) => http_error(HttpError::new(
            StatusCode::CONFLICT,
            "conflict",
            "Registry operation conflicts with the current state",
        )),
        Some(RegistryGovernanceError::Internal(_)) | None => {
            tracing::error!("Registry governance operation failed");
            Error::InternalServerError
        }
    }
}

/// Maps the stable owner error contract at the HTTP edge. The registry adapter
/// must not reclassify owner failures into server-local error types.
fn map_module_governance_error(error: &ModuleGovernanceError) -> Error {
    match error.category() {
        ModuleGovernanceErrorCategory::InvalidInput => {
            http_error(HttpError::bad_request(error.code(), error.to_string()))
        }
        ModuleGovernanceErrorCategory::PermissionDenied => http_error(HttpError::forbidden(
            error.code(),
            "You do not have permission to perform this registry operation",
        )),
        ModuleGovernanceErrorCategory::NotFound => {
            http_error(HttpError::not_found(error.code(), "Not found"))
        }
        ModuleGovernanceErrorCategory::Conflict => http_error(HttpError::new(
            StatusCode::CONFLICT,
            error.code(),
            error.to_string(),
        )),
        ModuleGovernanceErrorCategory::Internal => {
            tracing::error!("Registry governance owner operation failed");
            Error::InternalServerError
        }
    }
}

fn map_remote_validation_transition_error(error: RegistryRemoteTransitionError) -> Error {
    let RegistryRemoteTransitionError {
        category,
        code,
        detail,
    } = error;
    match category {
        ModuleGovernanceErrorCategory::InvalidInput => {
            http_error(HttpError::bad_request(code, detail))
        }
        ModuleGovernanceErrorCategory::PermissionDenied => http_error(HttpError::forbidden(
            code,
            "You do not have permission to perform this registry runner operation",
        )),
        ModuleGovernanceErrorCategory::NotFound => {
            http_error(HttpError::not_found(code, "Not found"))
        }
        ModuleGovernanceErrorCategory::Conflict => {
            http_error(HttpError::new(StatusCode::CONFLICT, code, detail))
        }
        ModuleGovernanceErrorCategory::Internal => {
            tracing::error!("Remote validation transition failed");
            Error::InternalServerError
        }
    }
}

fn required_non_nil_idempotency_key(headers: &HeaderMap) -> Result<Uuid, Error> {
    crate::common::idempotency::optional_uuid_header(headers)?
        .ok_or_else(|| Error::BadRequest("Idempotency-Key header is required".to_string()))
}

fn validate_registry_slug(slug: &str) -> Result<(), Error> {
    if slug.is_empty() || slug.trim() != slug || slug.len() > 128 {
        return Err(Error::BadRequest(
            "Registry mutation slug must be non-empty, unpadded, and at most 128 bytes".to_string(),
        ));
    }
    if !slug
        .chars()
        .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
    {
        return Err(Error::BadRequest(format!(
            "Registry mutation slug '{slug}' may contain only lowercase ASCII letters, digits, and hyphen"
        )));
    }
    Ok(())
}

fn validate_registry_version(version: &str) -> Result<(), Error> {
    Version::parse(version).map_err(|error| {
        Error::BadRequest(format!(
            "Registry mutation version '{version}' is not valid semver: {error}"
        ))
    })?;
    Ok(())
}

#[cfg(test)]
mod marketplace_registry_tests {
    use super::{
        MarketplaceCatalogQuery, RegistryCatalogListParams, VerifiedRegistryRunnerAccess,
        build_registry_response, map_module_governance_error, paginate_catalog_modules,
        request_matches_etag, require_remote_executor_access,
    };
    use crate::modules::CatalogManifestModule;
    use axum::body::to_bytes;
    use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header::IF_NONE_MATCH};
    use rustok_modules::{ModuleGovernanceError, ModuleGovernanceErrorCategory};

    #[tokio::test]
    async fn registry_artifact_response_is_never_inline_or_redirected() {
        let response =
            super::verified_registry_artifact_response(b"<html>private</html>".to_vec()).unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()["content-type"],
            "application/octet-stream"
        );
        assert_eq!(
            response.headers()["content-disposition"],
            "attachment; filename=registry-artifact.bin"
        );
        assert_eq!(response.headers()["x-content-type-options"], "nosniff");
        assert_eq!(response.headers()["cache-control"], "private, no-store");
        assert!(!response.headers().contains_key("location"));
        let body = to_bytes(response.into_body(), 1024).await.unwrap();
        assert_eq!(body.as_ref(), b"<html>private</html>");
    }

    #[tokio::test]
    async fn direct_artifact_handler_does_not_fall_back_to_runner_token() {
        let mut settings = crate::common::settings::RustokSettings::default();
        settings.registry.remote_executor.enabled = true;
        settings.registry.remote_executor.shared_token = Some("runner-secret".to_string());
        let ctx = crate::services::server_runtime_context::ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            settings,
        );
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-rustok-runner-token",
            HeaderValue::from_static("runner-secret"),
        );
        let result = super::download_publish_artifact(
            axum::extract::State(ctx),
            axum::extract::Path("rpr_1".to_string()),
            headers,
            None,
        )
        .await;
        assert!(matches!(result, Err(crate::error::Error::Unauthorized(_))));
    }

    #[test]
    fn review_response_confirms_original_rejected_decision_and_settled_revision() {
        let receipt = rustok_modules::ModulePublishRequestDecisionResult {
            request_id: "rpr_1".into(),
            slug: "sample-module".into(),
            version: "1.0.0".into(),
            resulting_status: "rejected".into(),
            resulting_revision: 8,
        };
        let response = super::registry_decision_mutation_response("reject", receipt, Vec::new());
        let wire = serde_json::to_value(response).expect("decision wire");
        assert_eq!(
            wire["accepted"], true,
            "reject is a successfully settled command"
        );
        assert_eq!(wire["status"], "rejected");
        assert_eq!(wire["resultingRequestRevision"], 8);
        assert_eq!(wire["request_id"], "rpr_1");
        assert_eq!(wire["errors"], serde_json::json!([]));
    }

    fn preview_fixture(
        status: &str,
        actions: &[&str],
    ) -> rustok_modules::ModuleGovernancePublishRequestStatusSnapshot {
        serde_json::from_value(serde_json::json!({
            "request": {
                "id": "rpr_1", "revision": 4, "slug": "sample-module", "version": "1.0.0",
                "status": status, "artifact_origin": "platform_built",
                "requested_by_principal": {}, "warnings": [], "errors": [],
                "created_at": "2026-12-24T00:00:00Z", "updated_at": "2026-12-24T00:00:00Z"
            },
            "attachment_revision": 2,
            "authorization": {"can_manage": true, "can_review": true},
            "rejected_retry_allowed": false, "follow_up_gates": [], "validation_stages": [],
            "approval_override_required": false, "approval_override_reason_codes": [],
            "governance_actions": actions.iter().map(|key| serde_json::json!({
                "key": key, "reason_required": false, "reason_code_required": false,
                "reason_codes": [], "destructive": false
            })).collect::<Vec<_>>(),
            "accepted": true
        }))
        .expect("registry preview fixture")
    }

    #[test]
    fn registry_preview_checks_reviewed_revision_origin_and_actor_visible_action() {
        use crate::error::Error;
        assert!(super::validate_registry_preview_revision(None, 4).is_ok());
        assert!(super::validate_registry_preview_revision(Some(4), 4).is_ok());
        assert!(super::validate_registry_preview_revision(Some(2), 4).is_err());
        assert!(super::validate_registry_preview_revision(Some(0), 4).is_err());
        let mut snapshot = preview_fixture("approved", &["hold", "reject"]);
        assert!(super::require_registry_preview_action(&snapshot, "hold").is_ok());
        assert!(matches!(
            super::require_registry_preview_action(&snapshot, "approve"),
            Err(Error::Forbidden(_))
        ));
        assert!(matches!(
            super::require_registry_preview_action(&snapshot, "resume"),
            Err(Error::Conflict(_))
        ));
        assert!(super::validate_registry_stage_preview(&snapshot, "platform_built").is_ok());
        assert!(super::validate_registry_stage_preview(&snapshot, "external_prebuilt").is_err());
        snapshot.attachment_revision = None;
        assert!(super::validate_registry_stage_preview(&snapshot, "platform_built").is_err());
    }

    #[tokio::test]
    async fn private_validation_preview_and_live_command_reject_unbound_session_before_database_io()
    {
        use axum::response::IntoResponse;
        use rustok_api::context::{AuthContext, AuthContextExtension};
        let auth = AuthContextExtension(AuthContext {
            tenant_id: uuid::Uuid::new_v4(),
            user_id: uuid::Uuid::new_v4(),
            session_id: uuid::Uuid::new_v4(),
            client_id: None,
            permissions: vec![rustok_api::Permission::MODULES_MANAGE],
            scopes: Vec::new(),
            grant_type: "direct".to_string(),
        });
        let ctx = crate::services::server_runtime_context::ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            crate::common::settings::RustokSettings::default(),
        );
        for dry_run in [true, false] {
            let result = super::validate_publish_request_step(
                axum::extract::State(ctx.clone()),
                axum::extract::Path("rpr_1".into()),
                HeaderMap::new(),
                Some(axum::Extension(auth.clone())),
                axum::Json(super::RegistryPublishValidationRequest {
                    schema_version: 1,
                    dry_run,
                    expected_request_revision: Some(4),
                    retry_rejected: false,
                }),
            )
            .await;
            let Err(error) = result else {
                panic!("unbound direct session must not dispatch private request");
            };
            assert_eq!(error.into_response().status(), StatusCode::FORBIDDEN);
        }
    }

    #[tokio::test]
    async fn publish_status_requires_live_direct_user_even_without_middleware() {
        use axum::response::IntoResponse;
        use rustok_api::context::{AuthContext, AuthContextExtension};
        let ctx = crate::services::server_runtime_context::ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            crate::common::settings::RustokSettings::default(),
        );
        let auth = AuthContextExtension(AuthContext {
            tenant_id: uuid::Uuid::new_v4(),
            user_id: uuid::Uuid::new_v4(),
            session_id: uuid::Uuid::new_v4(),
            client_id: None,
            permissions: vec![rustok_api::Permission::MODULES_MANAGE],
            scopes: Vec::new(),
            grant_type: "direct".to_string(),
        });
        for (credential, expected) in [
            (None, StatusCode::UNAUTHORIZED),
            (Some(axum::Extension(auth)), StatusCode::FORBIDDEN),
        ] {
            let result = super::publish_status(
                axum::extract::State(ctx.clone()),
                axum::extract::Path("rpr_1".to_string()),
                HeaderMap::new(),
                credential,
            )
            .await;
            assert_eq!(result.unwrap_err().into_response().status(), expected);
        }
    }

    #[tokio::test]
    async fn artifact_download_rejects_unbound_direct_user_context() {
        use axum::response::IntoResponse;
        use rustok_api::context::{AuthContext, AuthContextExtension};
        let auth = AuthContextExtension(AuthContext {
            tenant_id: uuid::Uuid::new_v4(),
            user_id: uuid::Uuid::new_v4(),
            session_id: uuid::Uuid::new_v4(),
            client_id: None,
            permissions: vec![rustok_api::Permission::MODULES_MANAGE],
            scopes: Vec::new(),
            grant_type: "direct".to_string(),
        });
        let ctx = crate::services::server_runtime_context::ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            crate::common::settings::RustokSettings::default(),
        );
        let result = super::download_publish_artifact(
            axum::extract::State(ctx),
            axum::extract::Path("rpr_1".to_string()),
            HeaderMap::new(),
            Some(axum::Extension(auth)),
        )
        .await;
        assert_eq!(
            result.unwrap_err().into_response().status(),
            StatusCode::FORBIDDEN
        );
    }

    #[test]
    fn platform_stage_live_request_requires_reviewed_revision() {
        let key = uuid::Uuid::new_v4();
        let build_id = uuid::Uuid::new_v4();
        for invalid in [
            serde_json::Value::Null,
            serde_json::json!(0),
            serde_json::json!(i64::MAX),
        ] {
            let request: super::RegistryPlatformBuildStageRequest = serde_json::from_value(serde_json::json!({
                "buildRequestId": build_id, "idempotencyKey": key, "expectedRequestRevision": invalid
            })).unwrap();
            assert!(
                super::required_registry_expected_revision(request.expected_request_revision)
                    .is_err()
            );
        }
        let request: super::RegistryPlatformBuildStageRequest =
            serde_json::from_value(serde_json::json!({
                "buildRequestId": build_id, "idempotencyKey": key, "expectedRequestRevision": 5
            }))
            .unwrap();
        assert_eq!(
            super::required_registry_expected_revision(request.expected_request_revision).unwrap(),
            5
        );
    }

    #[test]
    fn raw_artifact_upload_requires_one_reviewed_revision_header() {
        let mut headers = HeaderMap::new();
        assert!(super::required_upload_revision_header(&headers).is_err());
        for value in ["0", "-1", "bogus", "9223372036854775807"] {
            headers.insert(
                "x-rustok-expected-request-revision",
                HeaderValue::from_str(value).unwrap(),
            );
            assert!(super::required_upload_revision_header(&headers).is_err());
        }
        headers.insert(
            "x-rustok-expected-request-revision",
            HeaderValue::from_static("7"),
        );
        assert_eq!(super::required_upload_revision_header(&headers).unwrap(), 7);
        headers.append(
            "x-rustok-expected-request-revision",
            HeaderValue::from_static("8"),
        );
        assert!(super::required_upload_revision_header(&headers).is_err());
    }

    #[test]
    fn live_review_requires_the_explicit_reviewed_revision() {
        for value in [
            serde_json::json!({}),
            serde_json::json!({"expectedRequestRevision": null}),
            serde_json::json!({"expectedRequestRevision": 0}),
            serde_json::json!({"expectedRequestRevision": -1}),
            serde_json::json!({"expectedRequestRevision": i64::MAX}),
        ] {
            let request: super::RegistryPublishDecisionRequest =
                serde_json::from_value(value).expect("review payload");
            assert!(
                super::required_registry_expected_revision(request.expected_request_revision)
                    .is_err()
            );
        }
        let request: super::RegistryPublishDecisionRequest =
            serde_json::from_value(serde_json::json!({
                "expectedRequestRevision": 7, "reason": "reviewed", "reason_code": "release_window"
            }))
            .expect("review payload");
        assert_eq!(
            super::required_registry_expected_revision(request.expected_request_revision)
                .expect("reviewed revision"),
            7
        );
    }

    #[test]
    fn manual_stage_report_decodes_reviewed_revision_and_rejects_ambiguous_queue() {
        for invalid in [
            serde_json::Value::Null,
            serde_json::json!(0),
            serde_json::json!(i64::MAX),
        ] {
            let request: super::RegistryValidationStageReportRequest = serde_json::from_value(serde_json::json!({
                "stage": "compile_smoke", "status": "running", "expectedRequestRevision": invalid
            })).expect("report payload");
            assert!(
                super::required_registry_expected_revision(request.expected_request_revision)
                    .is_err()
            );
        }
        let request: super::RegistryValidationStageReportRequest =
            serde_json::from_value(serde_json::json!({
                "stage": "compile_smoke", "status": "queued", "expectedRequestRevision": 7
            }))
            .expect("report payload");
        assert!(super::validate_validation_stage_report_request(&request).is_err());
        assert_eq!(
            super::required_registry_expected_revision(request.expected_request_revision).unwrap(),
            7
        );
    }

    #[test]
    fn validation_admission_decodes_explicit_retry_and_reviewed_revision() {
        let request: super::RegistryPublishValidationRequest = serde_json::from_value(
            serde_json::json!({"expectedRequestRevision": 9, "retryRejected": true}),
        )
        .expect("validation payload");
        assert!(request.retry_rejected);
        assert_eq!(
            super::required_registry_expected_revision(request.expected_request_revision)
                .expect("reviewed revision"),
            9
        );
        let omitted: super::RegistryPublishValidationRequest =
            serde_json::from_value(serde_json::json!({})).expect("validation payload");
        assert!(!omitted.retry_rejected);
        assert!(
            super::required_registry_expected_revision(omitted.expected_request_revision).is_err()
        );
    }

    fn module(slug: &str) -> CatalogManifestModule {
        CatalogManifestModule {
            slug: slug.to_string(),
            source: "registry".to_string(),
            crate_name: format!("rustok-{slug}"),
            name: Some(slug.to_string()),
            category: None,
            tags: Vec::new(),
            icon_url: None,
            banner_url: None,
            screenshots: Vec::new(),
            version: Some("1.0.0".to_string()),
            description: None,
            git: None,
            rev: None,
            path: None,
            required: false,
            depends_on: Vec::new(),
            ownership: "first_party".to_string(),
            trust_level: "verified".to_string(),
            rustok_min_version: None,
            rustok_max_version: None,
            publisher: None,
            checksum_sha256: None,
            signature: None,
            versions: Vec::new(),
            has_admin_ui: false,
            has_storefront_ui: false,
            ui_classification: "no-ui".to_string(),
            recommended_admin_surfaces: Vec::new(),
            showcase_admin_surfaces: Vec::new(),
            settings_schema: std::collections::HashMap::new(),
        }
    }

    #[test]
    fn owner_transfer_rejects_nil_new_owner_before_dry_run_or_live_mutation() {
        let request = super::RegistryOwnerTransferRequest {
            expected_revision: None,
            schema_version: 1,
            dry_run: true,
            slug: "valid-module".to_string(),
            new_owner_user_id: uuid::Uuid::nil(),
            reason: None,
            reason_code: None,
        };
        assert!(super::validate_owner_transfer_request(&request).is_err());
    }

    #[test]
    fn registry_authority_requires_direct_session() {
        use axum::response::IntoResponse;
        use rustok_api::context::{AuthContext, AuthContextExtension};
        use uuid::Uuid;

        let headers = HeaderMap::new();
        assert_eq!(
            super::authority_from_auth(&headers, None, "Publish")
                .unwrap_err()
                .into_response()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let mut auth = AuthContextExtension(AuthContext {
            user_id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            client_id: None,
            permissions: vec![rustok_api::Permission::MODULES_MANAGE],
            scopes: Vec::new(),
            grant_type: "direct".to_string(),
        });
        assert!(super::authority_from_auth(&headers, Some(&auth), "Publish").is_ok());
        auth.0.session_id = Uuid::nil();
        assert_eq!(
            super::authority_from_auth(&headers, Some(&auth), "Publish")
                .unwrap_err()
                .into_response()
                .status(),
            StatusCode::FORBIDDEN
        );
    }

    #[test]
    fn catalog_pagination_is_bounded_when_limit_is_omitted() {
        let modules = (0..125)
            .map(|index| module(&format!("module-{index:03}")))
            .collect();
        let (page, total) =
            paginate_catalog_modules(modules, &RegistryCatalogListParams::default());

        assert_eq!(total, 125);
        assert_eq!(page.len(), 100);
    }

    #[test]
    fn catalog_filter_searches_localized_text_and_ascii_slug() {
        let mut localized = module("marketplace");
        localized.name = Some("Рынок модулей".into());
        localized.description = Some("Управление заказами и возвратами".into());
        let modules = vec![module("unrelated"), localized];
        for query in ["  рЫНОК  ", "ВОЗВРАТАМИ", "MarketPLACE"] {
            let results = super::filter_catalog_modules(
                modules.clone(),
                &MarketplaceCatalogQuery {
                    search: Some(query.into()),
                    ..Default::default()
                },
            );
            assert_eq!(results.len(), 1, "{query}");
            assert_eq!(results[0].slug, "marketplace");
        }
        let no_filter = super::filter_catalog_modules(
            modules,
            &MarketplaceCatalogQuery {
                search: Some("　 ".into()),
                ..Default::default()
            },
        );
        assert_eq!(no_filter.len(), 2);
    }

    #[test]
    fn catalog_filter_normalizes_categories_and_matches_whole_tags() {
        let mut matching = module("matching");
        matching.category = Some("Café".into());
        matching.tags = vec!["Straße".into()];
        let mut other = module("other");
        other.category = matching.category.clone();
        other.tags = vec!["Hauptstraße".into()];
        let mut without_accent = matching.clone();
        without_accent.slug = "without-accent".into();
        without_accent.category = Some("Cafe".into());

        let results = super::filter_catalog_modules(
            vec![other, matching, without_accent],
            &MarketplaceCatalogQuery {
                category: Some("  CAFE\u{0301}  ".into()),
                tag: Some("STRASSE".into()),
                ..Default::default()
            },
        );
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].slug, "matching");
    }

    #[tokio::test]
    async fn catalog_filter_searches_owner_projected_release_text_in_admin_catalog() {
        crate::services::marketplace_catalog_adapter::assert_release_localized_marketplace_search()
            .await;
    }

    #[tokio::test]
    async fn catalog_filter_uses_site_default_for_reference_list_and_detail() {
        use super::{RegistryCatalogModule, RegistryCatalogResponse, ServerRuntimeContext};
        use crate::common::settings::{RuntimeHostMode, RustokSettings};
        use crate::services::marketplace_catalog_adapter::localized_release_fixture;
        use crate::services::server_runtime_context::ServerAuthRuntime;
        use axum::{body::Body, http::Request};
        use rustok_api::{ResolvedRequestLocale, SiteLocaleAdmission};
        use tower::ServiceExt;

        const LOCALIZED_NAME: &str = "Журнал редактора";
        const ENGLISH_NAME: &str = "Editorial console";
        let db = localized_release_fixture("blog").await;
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = RuntimeHostMode::RegistryOnly;
        let runtime = ServerRuntimeContext::new(db, settings);
        let config = crate::auth::test_auth_config("registry-catalog-test-secret-key".to_owned());
        let router =
            super::read_only_router().with_state::<()>(ServerAuthRuntime::new(runtime, config));

        let get = |path, effective: &str, site_default: Option<&str>| {
            let mut request = Request::builder().uri(path).body(Body::empty()).unwrap();
            request.extensions_mut().insert(ResolvedRequestLocale {
                requested_locale: Some(effective.to_owned()),
                effective_locale: effective.to_owned(),
            });
            if let Some(site_default) = site_default {
                request.extensions_mut().insert(SiteLocaleAdmission::new(
                    ["en", "ru", "fr"],
                    site_default.to_owned(),
                ));
            }
            router.clone().oneshot(request)
        };

        // French is admitted by the site but no French release text exists.
        // List filtering must use the Russian text returned by the projection.
        let response = get(
            "/catalog?search=%D0%96%D1%83%D1%80%D0%BD%D0%B0%D0%BB",
            "fr",
            Some("ru"),
        )
        .await
        .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["x-total-count"], "1");
        let body = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
        let list: RegistryCatalogResponse = serde_json::from_slice(&body).unwrap();
        assert_eq!(list.modules.len(), 1);
        assert_eq!(list.modules[0].slug, "blog");
        assert_eq!(list.modules[0].name.as_deref(), Some(LOCALIZED_NAME));

        for (effective, site_default, expected) in [
            ("fr", Some("ru"), LOCALIZED_NAME),
            ("en", Some("ru"), ENGLISH_NAME),
            ("fr", None, ENGLISH_NAME),
        ] {
            let response = get("/catalog/blog", effective, site_default).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let body = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
            let detail: RegistryCatalogModule = serde_json::from_slice(&body).unwrap();
            assert_eq!(detail.name.as_deref(), Some(expected));
        }
    }

    #[test]
    fn catalog_cache_matches_all_valid_entity_tag_fields() {
        let etag = "\"abc123\"";
        let mut headers = HeaderMap::new();
        headers.append(
            IF_NONE_MATCH,
            HeaderValue::from_bytes(b"\"\xff,other\"").unwrap(),
        );
        headers.append(IF_NONE_MATCH, HeaderValue::from_static("W/\"abc123\""));
        assert!(request_matches_etag(&headers, etag));

        headers.append(IF_NONE_MATCH, HeaderValue::from_static("*"));
        assert!(!request_matches_etag(&headers, etag));

        headers.insert(IF_NONE_MATCH, HeaderValue::from_static("\"tag,*,other\""));
        assert!(!request_matches_etag(&headers, etag));
        headers.insert(
            IF_NONE_MATCH,
            HeaderValue::from_static("\"abc123\" \"junk\""),
        );
        assert!(!request_matches_etag(&headers, etag));
        headers.insert(IF_NONE_MATCH, HeaderValue::from_static("*"));
        assert!(request_matches_etag(&headers, etag));
    }

    #[tokio::test]
    async fn catalog_cache_owner_failure_does_not_publish_cacheable_manifest_fallback() {
        use crate::common::settings::{RuntimeHostMode, RustokSettings};
        use crate::services::marketplace_catalog_adapter::localized_release_fixture;
        use crate::services::server_runtime_context::{ServerAuthRuntime, ServerRuntimeContext};
        use axum::{body::Body, http::Request};
        use rustok_api::ResolvedRequestLocale;
        use sea_orm::{ConnectionTrait, DbBackend, Statement};
        use tower::ServiceExt;

        // An active release without its canonical artifact must never be
        // represented by fallback manifest metadata.
        let db = localized_release_fixture("blog").await;
        db.execute_raw(Statement::from_string(
            DbBackend::Sqlite,
            "DELETE FROM registry_module_release_artifacts".to_owned(),
        ))
        .await
        .unwrap();
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = RuntimeHostMode::RegistryOnly;
        let runtime = ServerRuntimeContext::new(db, settings);
        let config = crate::auth::test_auth_config("registry-failure-test-secret-key".to_owned());
        let router =
            super::read_only_router().with_state::<()>(ServerAuthRuntime::new(runtime, config));

        for path in ["/catalog", "/catalog/blog"] {
            let mut request = Request::builder().uri(path).body(Body::empty()).unwrap();
            request.extensions_mut().insert(ResolvedRequestLocale {
                requested_locale: Some("en".to_owned()),
                effective_locale: "en".to_owned(),
            });
            let response = router.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
            assert!(!response.headers().contains_key(axum::http::header::ETAG));
        }
    }

    #[tokio::test]
    async fn catalog_cache_if_match_takes_precedence_over_weak_cache_revalidation() {
        use axum::http::header::{CACHE_CONTROL, ETAG, IF_MATCH};

        let payload = serde_json::json!({"modules": []});
        let mut request = HeaderMap::new();
        let initial = build_registry_response(&request, &payload, Some(0)).unwrap();
        let weak = initial.headers()[ETAG].clone();
        let strong = HeaderValue::from_bytes(&weak.as_bytes()[2..]).unwrap();
        request.insert(IF_NONE_MATCH, weak.clone());

        for validator in [weak, strong, HeaderValue::from_static("\"other\"")] {
            request.insert(IF_MATCH, validator);
            let response = build_registry_response(&request, &payload, Some(0)).unwrap();
            assert_eq!(response.status(), StatusCode::PRECONDITION_FAILED);
            assert_eq!(response.headers()[CACHE_CONTROL], "no-store");
            assert!(
                to_bytes(response.into_body(), 1024)
                    .await
                    .unwrap()
                    .is_empty()
            );
        }

        request.insert(IF_MATCH, HeaderValue::from_static("*"));
        let response = build_registry_response(&request, &payload, Some(0)).unwrap();
        assert_eq!(response.status(), StatusCode::NOT_MODIFIED);

        request.remove(IF_NONE_MATCH);
        let response = build_registry_response(&request, &payload, Some(0)).unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn catalog_cache_revalidation_preserves_headers_without_a_body() {
        use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, ETAG, VARY};

        let payload = serde_json::json!({"modules": []});
        let mut request = HeaderMap::new();
        let initial = build_registry_response(&request, &payload, Some(0)).unwrap();
        assert_eq!(initial.status(), StatusCode::OK);
        assert_eq!(initial.headers()[CONTENT_TYPE], "application/json");
        let validator = initial.headers()[ETAG].clone();
        assert!(validator.as_bytes().starts_with(b"W/"));

        // Older clients may send the previous strong spelling of the same
        // validator. This comparison is weak, and the total can change even
        // though this page's response body did not.
        request.append(IF_NONE_MATCH, HeaderValue::from_static("\"old\""));
        request.append(
            IF_NONE_MATCH,
            HeaderValue::from_bytes(&validator.as_bytes()[2..]).unwrap(),
        );
        let revalidated = build_registry_response(&request, &payload, Some(1)).unwrap();
        assert_eq!(revalidated.status(), StatusCode::NOT_MODIFIED);
        for name in [ETAG, CACHE_CONTROL, VARY] {
            assert_eq!(initial.headers()[&name], revalidated.headers()[&name]);
        }
        assert_eq!(initial.headers()[CACHE_CONTROL], "public, max-age=60");
        assert_eq!(
            initial.headers()[VARY],
            "Accept-Encoding, Accept-Language, Cookie, X-Medusa-Locale, X-Tenant-ID, X-Tenant-Slug"
        );
        assert_eq!(initial.headers()["x-total-count"], "0");
        assert_eq!(revalidated.headers()["x-total-count"], "1");
        assert!(
            to_bytes(revalidated.into_body(), 1024)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            to_bytes(initial.into_body(), 1024).await.unwrap().as_ref(),
            b"{\"modules\":[]}"
        );
    }

    #[tokio::test]
    async fn catalog_cache_validator_is_weak_across_content_encodings() {
        use axum::http::{
            Request,
            header::{ACCEPT_ENCODING, CONTENT_ENCODING, ETAG, VARY},
        };
        use tower::ServiceExt;
        use tower_http::compression::CompressionLayer;

        async fn catalog_fixture(headers: HeaderMap) -> axum::response::Response {
            build_registry_response(
                &headers,
                &serde_json::json!({"modules": ["catalog".repeat(256)]}),
                Some(1),
            )
            .unwrap()
        }
        let router = axum::Router::new()
            .route("/catalog", axum::routing::get(catalog_fixture))
            .layer(CompressionLayer::new());
        let identity = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/catalog")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let gzip = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/catalog")
                    .header(ACCEPT_ENCODING, "gzip")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let revalidated = router
            .oneshot(
                Request::builder()
                    .uri("/catalog")
                    .header(ACCEPT_ENCODING, "gzip")
                    .header(IF_NONE_MATCH, identity.headers()[ETAG].clone())
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(!identity.headers().contains_key(CONTENT_ENCODING));
        assert_eq!(gzip.headers()[CONTENT_ENCODING], "gzip");
        assert!(identity.headers()[ETAG].as_bytes().starts_with(b"W/"));
        assert_eq!(identity.headers()[ETAG], gzip.headers()[ETAG]);
        assert_eq!(revalidated.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(revalidated.headers()[ETAG], gzip.headers()[ETAG]);
        for response in [&identity, &gzip, &revalidated] {
            assert!(
                response.headers().get_all(VARY).iter().any(|value| {
                    value
                        .to_str()
                        .unwrap()
                        .split(',')
                        .any(|name| name.trim().eq_ignore_ascii_case("accept-encoding"))
                }),
                "missing encoding dimension in {:?}",
                response.headers()
            );
        }
    }

    #[test]
    fn permission_denied_mapping_does_not_echo_owner_details() {
        let error = ModuleGovernanceError::PublishRequestArtifactUploadUnauthorized;
        assert_eq!(
            error.category(),
            ModuleGovernanceErrorCategory::PermissionDenied
        );

        let mapped = map_module_governance_error(&error);
        match mapped {
            crate::error::Error::Http(http) => {
                assert_eq!(http.status, StatusCode::FORBIDDEN);
                assert!(!http.message.contains("request"));
                assert!(!http.message.contains("principal"));
            }
            other => panic!("expected HTTP error, got {other:?}"),
        }
    }

    #[test]
    fn required_non_nil_idempotency_key_validates_headers() {
        let mut headers = HeaderMap::new();
        headers.insert(
            HeaderName::from_static("idempotency-key"),
            HeaderValue::from_static("\"00000000-0000-0000-0000-000000000001\""),
        );
        let key = super::required_non_nil_idempotency_key(&headers).expect("should succeed");
        assert_eq!(key, uuid::uuid!("00000000-0000-0000-0000-000000000001"));

        assert!(super::required_non_nil_idempotency_key(&HeaderMap::new()).is_err());

        headers.insert(
            HeaderName::from_static("idempotency-key"),
            HeaderValue::from_static("\"00000000-0000-0000-0000-000000000001"),
        );
        assert!(super::required_non_nil_idempotency_key(&headers).is_err());

        // Reject nil UUID
        let mut nil_headers = HeaderMap::new();
        nil_headers.insert(
            HeaderName::from_static("idempotency-key"),
            HeaderValue::from_static("00000000-0000-0000-0000-000000000000"),
        );
        assert!(super::required_non_nil_idempotency_key(&nil_headers).is_err());

        // Reject duplicates
        let mut dup_headers = HeaderMap::new();
        dup_headers.append(
            HeaderName::from_static("idempotency-key"),
            HeaderValue::from_static("00000000-0000-0000-0000-000000000001"),
        );
        dup_headers.append(
            HeaderName::from_static("idempotency-key"),
            HeaderValue::from_static("00000000-0000-0000-0000-000000000002"),
        );
        assert!(super::required_non_nil_idempotency_key(&dup_headers).is_err());
    }

    #[test]
    fn verified_runner_proof_survives_secret_header_removal() {
        use crate::common::settings::RustokSettings;
        use crate::services::server_runtime_context::ServerRuntimeContext;
        use axum::Extension;
        use sea_orm::DatabaseConnection;

        let mut settings = RustokSettings::default();
        settings.registry.remote_executor.enabled = true;
        settings.registry.remote_executor.shared_token = Some("runner-secret".to_string());
        let ctx = ServerRuntimeContext::new(DatabaseConnection::default(), settings);
        let headers = HeaderMap::new();
        let verified = Extension(VerifiedRegistryRunnerAccess);

        assert!(require_remote_executor_access(&ctx, &headers, Some(&verified)).is_ok());
    }

    #[test]
    fn direct_runner_fallback_rejects_duplicate_identical_secret_headers() {
        use crate::common::settings::RustokSettings;
        use crate::services::server_runtime_context::ServerRuntimeContext;
        use sea_orm::DatabaseConnection;

        let mut settings = RustokSettings::default();
        settings.registry.remote_executor.enabled = true;
        settings.registry.remote_executor.shared_token = Some("runner-secret".to_string());
        let ctx = ServerRuntimeContext::new(DatabaseConnection::default(), settings);
        let mut headers = HeaderMap::new();
        headers.append(
            HeaderName::from_static("x-rustok-runner-token"),
            HeaderValue::from_static("runner-secret"),
        );
        headers.append(
            HeaderName::from_static("x-rustok-runner-token"),
            HeaderValue::from_static("runner-secret"),
        );

        assert!(require_remote_executor_access(&ctx, &headers, None).is_err());
    }

    #[test]
    fn remote_runner_and_claim_identifiers_are_bounded_and_printable() {
        assert_eq!(
            super::validate_runner_id(" runner-01 ").expect("trimmed runner ID"),
            "runner-01"
        );
        assert!(super::validate_runner_id("").is_err());
        assert!(super::validate_runner_id(&"r".repeat(129)).is_err());
        assert!(super::validate_runner_id("runner\n01").is_err());
        assert!(super::validate_runner_id("runner id").is_err());

        assert_eq!(
            super::validate_remote_claim_id("rvc_0123456789").expect("claim ID"),
            "rvc_0123456789"
        );
        assert!(super::validate_remote_claim_id("").is_err());
        assert!(super::validate_remote_claim_id(&"c".repeat(65)).is_err());
        assert!(super::validate_remote_claim_id("claim\r\n").is_err());
    }

    #[test]
    fn validate_registry_slug_validates_format() {
        assert!(super::validate_registry_slug("valid-module-1").is_ok());
        assert!(super::validate_registry_slug("Valid-Module").is_err());
        assert!(super::validate_registry_slug("").is_err());
        assert!(super::validate_registry_slug("invalid_underscore").is_err());
    }
}
