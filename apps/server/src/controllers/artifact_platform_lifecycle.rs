//! Host-operator artifact lifecycle. No tenant-derived scope or raw activation.
use axum::{
    Json,
    extract::{DefaultBodyLimit, Query, State},
    http::{HeaderValue, header::CACHE_CONTROL},
    response::Response,
    routing::{get, post},
};
use rustok_api::{
    HostAuthorityContext, ModuleTransitionCheckpointView,
    module_marketplace::ArtifactInstallationInventoryItem,
    module_transition::{
        ArtifactLifecycleMutationView, ArtifactRollbackView, GovernedArtifactTransitionView,
    },
};
use rustok_modules::{
    ArtifactActivationRequest, ArtifactDeactivationRequest, ArtifactUninstallRequest,
    GovernedArtifactTransitionCommand, GovernedArtifactTransitionError,
    GovernedArtifactTransitionReceipt, ModuleInstallationError, ModuleInstallationScope,
    ModuleTransitionFinalizeCommand, ModuleTransitionServiceError, TransitionRollbackRequest,
};
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    error::{Error, Result, http_error},
    services::{
        artifact_initial_admission::{
            control_plane, platform_command_context, platform_serving_authorization,
        },
        artifact_runtime::governed_readiness,
        server_runtime_context::ServerRuntimeContext,
    },
};

pub(crate) const INVENTORY_PATH: &str = "/api/operator/modules/artifacts";
pub(crate) const START_PATH: &str = "/api/operator/modules/artifact-transitions/start";
pub(crate) const CHECKPOINT_PATH: &str = "/api/operator/modules/artifact-transitions/checkpoint";
pub(crate) const ROLLBACK_PATH: &str = "/api/operator/modules/artifact-transitions/rollback";
pub(crate) const FINALIZE_PATH: &str = "/api/operator/modules/artifact-transitions/finalize";
pub(crate) const DEACTIVATE_PATH: &str = "/api/operator/modules/artifacts/deactivate";
pub(crate) const UNINSTALL_PATH: &str = "/api/operator/modules/artifacts/uninstall";

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlatformArtifactActivation {
    installation_id: Uuid,
    expected_revision: String,
    observation_seconds: u64,
    reason: String,
    idempotency_key: Uuid,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlatformArtifactWithdrawal {
    installation_id: Uuid,
    expected_revision: String,
    reason: String,
    idempotency_key: Uuid,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlatformTransitionRollback {
    operation_id: Uuid,
    expected_revision: String,
    reason: String,
    idempotency_key: Uuid,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlatformTransitionFinalization {
    operation_id: Uuid,
    expected_revision: String,
    idempotency_key: Uuid,
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlatformTransitionCheckpoint {
    operation_id: Uuid,
}

fn revision(identity: Uuid, key: Uuid, raw: &str, reason: Option<&str>) -> Result<u64> {
    let value = raw
        .parse::<u64>()
        .ok()
        .filter(|n| *n > 0 && *n < i64::MAX as u64 && n.to_string() == raw);
    if identity.is_nil() || key.is_nil() || reason.is_some_and(|reason| reason.trim().is_empty()) {
        return Err(Error::BadRequest(
            "Invalid lifecycle identity or audit reason".into(),
        ));
    }
    value.ok_or_else(|| Error::BadRequest("Lifecycle revision must be a canonical positive decimal string below the database maximum".into()))
}

fn private_json<T: serde::Serialize>(value: T) -> Response {
    let mut response = rustok_web::json_response(value);
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    response
}

fn unavailable() -> Error {
    http_error(rustok_web::HttpError::service_unavailable(
        "platform_artifact_lifecycle_unavailable",
        "Platform artifact lifecycle is unavailable",
    ))
}

fn installation_error(error: ModuleInstallationError) -> Error {
    match error {
        ModuleInstallationError::OperatorAuthorizationDenied
        | ModuleInstallationError::ServingPolicyDenied => Error::Forbidden(
            "Current host authority and exact deployment serving approval required".into(),
        ),
        ModuleInstallationError::AdmissionRevisionConflict(_)
        | ModuleInstallationError::DependencyLock(_)
        | ModuleInstallationError::DependencyResolution(_)
        | ModuleInstallationError::PermissionRegistration(_) => {
            Error::Conflict("Platform artifact lifecycle conflicts with current owner state".into())
        }
        _ => unavailable(),
    }
}

fn governed_error(error: GovernedArtifactTransitionError) -> Error {
    match error {
        GovernedArtifactTransitionError::AuthorizationDenied => Error::Forbidden(
            "Current host authority and exact deployment serving approval required".into(),
        ),
        GovernedArtifactTransitionError::InvalidCommand(_) => {
            Error::BadRequest("Invalid governed artifact transition".into())
        }
        GovernedArtifactTransitionError::Conflict(_)
        | GovernedArtifactTransitionError::PreflightFailed { .. }
        | GovernedArtifactTransitionError::Readiness(_)
        | GovernedArtifactTransitionError::Coordinator(_) => {
            Error::Conflict("Governed artifact transition is not eligible".into())
        }
        _ => unavailable(),
    }
}

fn transition_error(error: ModuleTransitionServiceError) -> Error {
    match error {
        ModuleTransitionServiceError::AuthorizationDenied => {
            Error::Forbidden("Current host manage authority required".into())
        }
        ModuleTransitionServiceError::NotFound(_) => Error::NotFound,
        ModuleTransitionServiceError::InvalidCommand(_) => {
            Error::BadRequest("Invalid transition command".into())
        }
        ModuleTransitionServiceError::RevisionConflict { .. }
        | ModuleTransitionServiceError::IdempotencyConflict
        | ModuleTransitionServiceError::OperationInProgress
        | ModuleTransitionServiceError::Coordinator(_) => {
            Error::Conflict("Transition conflicts with current owner state".into())
        }
        _ => unavailable(),
    }
}

fn governed_receipt(installation_id: Uuid, receipt: GovernedArtifactTransitionReceipt) -> Response {
    private_json(GovernedArtifactTransitionView {
        installation_id,
        operation_id: receipt.checkpoint.operation_id,
        checkpoint_revision: receipt.checkpoint.revision.to_string(),
        installation_revision: receipt.activation.installation_revision.to_string(),
        predecessor_installation_id: receipt.activation.predecessor_installation_id,
        predecessor_revision: receipt
            .activation
            .predecessor_revision
            .map(|rev| rev.to_string()),
        readiness_receipt_ids: receipt.readiness_receipt_ids,
        resumed: receipt.resumed,
    })
}

#[utoipa::path(get, path = "/api/operator/modules/artifacts", tag = "modules",
    security(("host_authority" = [])),
    responses((status = 200, description = "Exact platform admission inventory, not readiness", body = [ArtifactInstallationInventoryItem]), (status = 403, description = "Host manage authority required")))]
pub async fn platform_artifact_lifecycle_inventory(
    State(ctx): State<ServerRuntimeContext>,
    authority: HostAuthorityContext,
) -> Result<Response> {
    let approved = platform_serving_authorization(&ctx, authority)?;
    let items = control_plane(&ctx)
        .authorized_artifact_serving(approved)
        .platform_artifact_inventory(&platform_command_context(authority, Uuid::new_v4()))
        .await
        .map_err(installation_error)?;
    Ok(private_json(items))
}

#[utoipa::path(post, path = "/api/operator/modules/artifact-transitions/start", tag = "modules",
    security(("host_authority" = [])), request_body = PlatformArtifactActivation,
    responses((status = 200, description = "Governed transition receipt", body = GovernedArtifactTransitionView), (status = 403, description = "Host manage and deployment approval required"), (status = 409, description = "Preflight or revision conflict")))]
pub async fn platform_artifact_lifecycle_start(
    State(ctx): State<ServerRuntimeContext>,
    authority: HostAuthorityContext,
    Json(input): Json<PlatformArtifactActivation>,
) -> Result<Response> {
    let approved = platform_serving_authorization(&ctx, authority)?;
    let expected_revision = revision(
        input.installation_id,
        input.idempotency_key,
        &input.expected_revision,
        Some(&input.reason),
    )?;
    if input.observation_seconds == 0 || input.observation_seconds > 7 * 24 * 60 * 60 {
        return Err(Error::BadRequest(
            "Observation window must be positive and no longer than seven days".into(),
        ));
    }
    let transitions = control_plane(&ctx).authorized_artifact_transitions(approved);
    let request = ArtifactActivationRequest {
        installation_id: input.installation_id,
        scope: ModuleInstallationScope::Platform,
        expected_revision,
        context: platform_command_context(authority, input.idempotency_key),
        reason: input.reason,
    };
    // Exact replay remains independent of mutable placement or verifier readiness.
    if let Some(receipt) = transitions
        .replay_authorized_governed_activation(&request)
        .await
        .map_err(governed_error)?
    {
        ctx.effective_policy_cache().clear();
        return Ok(governed_receipt(request.installation_id, receipt));
    }
    let governed = governed_readiness(&ctx).await.map_err(|_| unavailable())?;
    let receipt = transitions
        .start_governed_automatic_artifact_transition(
            GovernedArtifactTransitionCommand {
                candidate_installation_id: request.installation_id,
                scope: request.scope,
                expected_candidate_revision: request.expected_revision,
                context: request.context,
                reason: request.reason,
                actor_can_manage_modules: true,
                placement_policy: governed.placement_policy.clone(),
                required_pools: governed.required_pools.clone(),
                observation_duration: std::time::Duration::from_secs(input.observation_seconds),
            },
            &governed.readiness_services,
        )
        .await
        .map_err(governed_error)?;
    ctx.effective_policy_cache().clear();
    Ok(governed_receipt(input.installation_id, receipt))
}

#[utoipa::path(get, path = "/api/operator/modules/artifact-transitions/checkpoint", tag = "modules",
    security(("host_authority" = [])), params(PlatformTransitionCheckpoint),
    responses((status = 200, description = "Platform checkpoint", body = ModuleTransitionCheckpointView), (status = 404, description = "Checkpoint not in platform scope")))]
pub async fn platform_artifact_lifecycle_checkpoint(
    State(ctx): State<ServerRuntimeContext>,
    authority: HostAuthorityContext,
    Query(input): Query<PlatformTransitionCheckpoint>,
) -> Result<Response> {
    let approved = platform_serving_authorization(&ctx, authority)?;
    if input.operation_id.is_nil() {
        return Err(Error::BadRequest(
            "Non-nil operation identity required".into(),
        ));
    }
    let checkpoint = control_plane(&ctx)
        .authorized_artifact_transitions(approved)
        .checkpoint(input.operation_id, None)
        .await
        .map_err(transition_error)?
        .ok_or(Error::NotFound)?;
    Ok(private_json(ModuleTransitionCheckpointView::from(
        checkpoint,
    )))
}

#[utoipa::path(post, path = "/api/operator/modules/artifact-transitions/rollback", tag = "modules",
    security(("host_authority" = [])), request_body = PlatformTransitionRollback,
    responses((status = 200, description = "Exact retained predecessor rollback receipt", body = ArtifactRollbackView), (status = 409, description = "Rollback is not eligible")))]
pub async fn platform_artifact_lifecycle_rollback(
    State(ctx): State<ServerRuntimeContext>,
    authority: HostAuthorityContext,
    Json(input): Json<PlatformTransitionRollback>,
) -> Result<Response> {
    let approved = platform_serving_authorization(&ctx, authority)?;
    let expected_revision = revision(
        input.operation_id,
        input.idempotency_key,
        &input.expected_revision,
        Some(&input.reason),
    )?;
    let result = control_plane(&ctx)
        .authorized_artifact_serving(approved)
        .rollback_transition_operation(TransitionRollbackRequest {
            operation_id: input.operation_id,
            expected_checkpoint_revision: Some(expected_revision),
            scope: ModuleInstallationScope::Platform,
            context: platform_command_context(authority, input.idempotency_key),
            reason: input.reason,
        })
        .await
        .map_err(installation_error)?;
    ctx.effective_policy_cache().clear();
    Ok(private_json(ArtifactRollbackView {
        operation_id: result.operation_id.to_string(),
        source_installation_id: result.source_installation_id.to_string(),
        target_installation_id: result.target_installation_id.to_string(),
        source_revision: i64::try_from(result.source_revision).map_err(|_| unavailable())?,
        target_revision: i64::try_from(result.target_revision).map_err(|_| unavailable())?,
    }))
}

#[utoipa::path(post, path = "/api/operator/modules/artifact-transitions/finalize", tag = "modules",
    security(("host_authority" = [])), request_body = PlatformTransitionFinalization,
    responses((status = 200, description = "Finalized platform checkpoint", body = ModuleTransitionCheckpointView), (status = 409, description = "Observation or revision conflict")))]
pub async fn platform_artifact_lifecycle_finalize(
    State(ctx): State<ServerRuntimeContext>,
    authority: HostAuthorityContext,
    Json(input): Json<PlatformTransitionFinalization>,
) -> Result<Response> {
    let approved = platform_serving_authorization(&ctx, authority)?;
    let expected_revision = revision(
        input.operation_id,
        input.idempotency_key,
        &input.expected_revision,
        None,
    )?;
    let receipt = control_plane(&ctx)
        .authorized_artifact_transitions(approved)
        .finalize(ModuleTransitionFinalizeCommand {
            operation_id: input.operation_id,
            expected_revision,
            context: platform_command_context(authority, input.idempotency_key),
            actor_can_manage_modules: true,
        })
        .await
        .map_err(transition_error)?;
    ctx.effective_policy_cache().clear();
    Ok(private_json(ModuleTransitionCheckpointView::from(
        receipt.checkpoint,
    )))
}

#[utoipa::path(post, path = "/api/operator/modules/artifacts/deactivate", tag = "modules",
    security(("host_authority" = [])), request_body = PlatformArtifactWithdrawal,
    responses((status = 200, description = "Platform deactivation receipt", body = ArtifactLifecycleMutationView), (status = 409, description = "Dependent or revision conflict")))]
pub async fn platform_artifact_lifecycle_deactivate(
    State(ctx): State<ServerRuntimeContext>,
    authority: HostAuthorityContext,
    Json(input): Json<PlatformArtifactWithdrawal>,
) -> Result<Response> {
    let approved = platform_serving_authorization(&ctx, authority)?;
    let expected_revision = revision(
        input.installation_id,
        input.idempotency_key,
        &input.expected_revision,
        Some(&input.reason),
    )?;
    let result = control_plane(&ctx)
        .authorized_artifact_serving(approved)
        .deactivate_artifact(ArtifactDeactivationRequest {
            installation_id: input.installation_id,
            expected_revision,
            scope: ModuleInstallationScope::Platform,
            context: platform_command_context(authority, input.idempotency_key),
            reason: input.reason,
        })
        .await
        .map_err(installation_error)?;
    ctx.effective_policy_cache().clear();
    Ok(private_json(ArtifactLifecycleMutationView {
        installation_id: input.installation_id,
        operation_id: result.operation_id,
        revision: result.revision.to_string(),
    }))
}

#[utoipa::path(post, path = "/api/operator/modules/artifacts/uninstall", tag = "modules",
    security(("host_authority" = [])), request_body = PlatformArtifactWithdrawal,
    responses((status = 200, description = "Inactive platform installation removal receipt", body = ArtifactLifecycleMutationView), (status = 409, description = "Installation is active, retained or conflicts")))]
pub async fn platform_artifact_lifecycle_uninstall(
    State(ctx): State<ServerRuntimeContext>,
    authority: HostAuthorityContext,
    Json(input): Json<PlatformArtifactWithdrawal>,
) -> Result<Response> {
    let approved = platform_serving_authorization(&ctx, authority)?;
    let expected_revision = revision(
        input.installation_id,
        input.idempotency_key,
        &input.expected_revision,
        Some(&input.reason),
    )?;
    let result = control_plane(&ctx)
        .authorized_artifact_serving(approved)
        .uninstall_artifact(ArtifactUninstallRequest {
            installation_id: input.installation_id,
            expected_revision,
            scope: ModuleInstallationScope::Platform,
            context: platform_command_context(authority, input.idempotency_key),
            reason: input.reason,
        })
        .await
        .map_err(installation_error)?;
    ctx.effective_policy_cache().clear();
    Ok(private_json(ArtifactLifecycleMutationView {
        installation_id: input.installation_id,
        operation_id: result.operation_id,
        revision: result.revision.to_string(),
    }))
}

pub fn router() -> crate::routes::ServerRouter {
    axum::Router::new()
        .route(INVENTORY_PATH, get(platform_artifact_lifecycle_inventory))
        .route(START_PATH, post(platform_artifact_lifecycle_start))
        .route(CHECKPOINT_PATH, get(platform_artifact_lifecycle_checkpoint))
        .route(ROLLBACK_PATH, post(platform_artifact_lifecycle_rollback))
        .route(FINALIZE_PATH, post(platform_artifact_lifecycle_finalize))
        .route(
            DEACTIVATE_PATH,
            post(platform_artifact_lifecycle_deactivate),
        )
        .route(UNINSTALL_PATH, post(platform_artifact_lifecycle_uninstall))
        .layer(DefaultBodyLimit::max(8 * 1024))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::server_runtime_context::ServerAuthRuntime;
    use axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    };
    use rustok_api::with_host_authority_scope;
    use tower::ServiceExt;

    #[test]
    fn platform_artifact_lifecycle_revision_and_input_are_strict() {
        let id = Uuid::new_v4();
        let key = Uuid::new_v4();
        assert_eq!(revision(id, key, "2", Some("reviewed")).unwrap(), 2);
        for value in ["0", "01", "-1", "+1", "1.0", "9223372036854775807"] {
            assert!(revision(id, key, value, Some("reviewed")).is_err());
        }
        assert!(revision(id, key, "2", Some(" ")).is_err());
        assert!(revision(Uuid::nil(), key, "2", None).is_err());
        let request = serde_json::json!({"installationId":id,"expectedRevision":"2","observationSeconds":60,"reason":"reviewed","idempotencyKey":key});
        assert!(serde_json::from_value::<PlatformArtifactActivation>(request.clone()).is_ok());
        for field in [
            "scope",
            "tenantId",
            "actorId",
            "requiredPools",
            "placementPolicy",
            "predecessorInstallationId",
            "verificationEvidence",
        ] {
            let mut invalid = request.clone();
            invalid[field] = serde_json::json!("untrusted");
            assert!(
                serde_json::from_value::<PlatformArtifactActivation>(invalid).is_err(),
                "{field}"
            );
        }
        let rollback = serde_json::json!({"operationId":id,"expectedRevision":"2","reason":"reviewed","idempotencyKey":key,"targetInstallationId":Uuid::new_v4()});
        assert!(serde_json::from_value::<PlatformTransitionRollback>(rollback).is_err());
    }

    #[tokio::test]
    async fn platform_artifact_lifecycle_host_scope_and_route_inventory() {
        let db = rustok_test_utils::db::setup_test_db_with_migrations::<
            rustok_migrations::SqliteTestMigrator,
        >()
        .await;
        let ctx = ServerRuntimeContext::new(db, Default::default());
        let app = router().with_state(ServerAuthRuntime::without_auth(ctx));
        let actor = Uuid::new_v4();
        let manage = HostAuthorityContext::manage(actor).unwrap();
        let read = HostAuthorityContext::read(actor).unwrap();
        let id = Uuid::new_v4();
        let lifecycle = serde_json::json!({"installationId":id,"expectedRevision":"1","reason":"review","idempotencyKey":Uuid::new_v4()});
        let mut start = lifecycle.clone();
        start["observationSeconds"] = serde_json::json!(60);
        let rollback = serde_json::json!({"operationId":id,"expectedRevision":"1","reason":"recover","idempotencyKey":Uuid::new_v4()});
        let finalize = serde_json::json!({"operationId":id,"expectedRevision":"1","idempotencyKey":Uuid::new_v4()});
        for (method, path, body) in [
            ("GET", INVENTORY_PATH.to_string(), None),
            ("GET", format!("{CHECKPOINT_PATH}?operationId={id}"), None),
            ("POST", START_PATH.into(), Some(start)),
            ("POST", ROLLBACK_PATH.into(), Some(rollback)),
            ("POST", FINALIZE_PATH.into(), Some(finalize)),
            ("POST", DEACTIVATE_PATH.into(), Some(lifecycle.clone())),
            ("POST", UNINSTALL_PATH.into(), Some(lifecycle)),
        ] {
            for (authority, task_scope) in
                [(None, None), (Some(read), Some(read)), (Some(manage), None)]
            {
                let mut request = Request::builder()
                    .method(method)
                    .uri(&path)
                    .header("Content-Type", "application/json")
                    .body(
                        body.as_ref()
                            .map(|value| Body::from(value.to_string()))
                            .unwrap_or_else(Body::empty),
                    )
                    .unwrap();
                if let Some(authority) = authority {
                    request.extensions_mut().insert(authority);
                }
                let response = with_host_authority_scope(task_scope, app.clone().oneshot(request))
                    .await
                    .unwrap();
                assert_eq!(response.status(), StatusCode::FORBIDDEN, "{path}");
            }
        }
        let mut request = Request::builder()
            .uri(INVENTORY_PATH)
            .body(Body::empty())
            .unwrap();
        request.extensions_mut().insert(manage);
        let response = with_host_authority_scope(Some(manage), app.oneshot(request))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[CACHE_CONTROL], "private, no-store");
        assert_eq!(
            to_bytes(response.into_body(), 128).await.unwrap().as_ref(),
            b"[]"
        );
    }
}
