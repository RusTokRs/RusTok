//! Operator-only scoped artifact admission API. Admission is not activation.
use axum::{
    Json,
    extract::{DefaultBodyLimit, State},
    http::{HeaderValue, header::CACHE_CONTROL},
    response::Response,
    routing::post,
};
use rustok_api::{
    AuthContext, AuthPrincipalContext, HostAuthorityContext,
    module_marketplace::{
        ArtifactAdmissionConfirmation, ArtifactAdmissionPreviewRequest,
        ArtifactAdmissionPreviewView, ArtifactAdmissionReceiptView,
    },
};
use rustok_web::json_response;

use crate::{
    error::{Error, Result},
    extractors::tenant::CurrentTenant,
    services::{artifact_initial_admission, server_runtime_context::ServerRuntimeContext},
};

const MAX_BODY_BYTES: usize = 8 * 1024;

#[utoipa::path(
    post,
    path = "/api/modules/artifact-admission/preview",
    tag = "modules",
    security(("bearer_auth" = [])),
    request_body = ArtifactAdmissionPreviewRequest,
    responses(
        (status = 200, description = "Reviewed tenant release and exact confirmation digest", body = ArtifactAdmissionPreviewView),
        (status = 400, description = "Invalid release identity"),
        (status = 403, description = "Missing direct session authority or deployment approval"),
        (status = 409, description = "Release or dependency graph is not eligible"),
        (status = 503, description = "Initial admission is unavailable")
    )
)]
pub async fn preview_artifact_admission(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    Json(input): Json<ArtifactAdmissionPreviewRequest>,
) -> Result<Response> {
    if !tenant.is_active {
        return Err(Error::Forbidden("An active tenant is required".into()));
    }
    let result = artifact_initial_admission::preview(
        &ctx,
        tenant.id,
        &auth,
        principal,
        &input.slug,
        &input.version,
    )
    .await?;
    Ok(private_json_response(result))
}

#[utoipa::path(
    post,
    path = "/api/modules/artifact-admission",
    tag = "modules",
    security(("bearer_auth" = [])),
    request_body = ArtifactAdmissionConfirmation,
    responses(
        (status = 200, description = "Durably admitted installation or exact receipt replay; not activation", body = ArtifactAdmissionReceiptView),
        (status = 400, description = "Invalid confirmation"),
        (status = 403, description = "Missing direct session authority or deployment approval"),
        (status = 409, description = "Stale preview or idempotency conflict"),
        (status = 503, description = "Registry, verifier or admission configuration unavailable")
    )
)]
pub async fn confirm_artifact_admission(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    Json(input): Json<ArtifactAdmissionConfirmation>,
) -> Result<Response> {
    if !tenant.is_active {
        return Err(Error::Forbidden("An active tenant is required".into()));
    }
    let result =
        artifact_initial_admission::confirm(&ctx, tenant.id, &auth, principal, input).await?;
    Ok(private_json_response(result))
}

pub(crate) const PLATFORM_PATH: &str = "/api/operator/modules/artifact-admission";
pub(crate) const PLATFORM_PREVIEW_PATH: &str = "/api/operator/modules/artifact-admission/preview";

#[utoipa::path(
    post,
    path = "/api/operator/modules/artifact-admission/preview",
    tag = "modules",
    security(("host_authority" = [])),
    request_body = ArtifactAdmissionPreviewRequest,
    responses(
        (status = 200, description = "Reviewed platform release and exact confirmation digest", body = ArtifactAdmissionPreviewView),
        (status = 400, description = "Invalid release identity"),
        (status = 403, description = "Host manage authority or platform release approval required"),
        (status = 409, description = "Release or dependency graph is not eligible"),
        (status = 503, description = "Initial admission is unavailable")
    )
)]
pub async fn preview_platform_artifact_admission(
    State(ctx): State<ServerRuntimeContext>,
    authority: HostAuthorityContext,
    Json(input): Json<ArtifactAdmissionPreviewRequest>,
) -> Result<Response> {
    let result =
        artifact_initial_admission::preview_platform(&ctx, authority, &input.slug, &input.version)
            .await?;
    Ok(private_json_response(result))
}

#[utoipa::path(
    post,
    path = "/api/operator/modules/artifact-admission",
    tag = "modules",
    security(("host_authority" = [])),
    request_body = ArtifactAdmissionConfirmation,
    responses(
        (status = 200, description = "Durably admitted platform installation or receipt replay; not activation", body = ArtifactAdmissionReceiptView),
        (status = 400, description = "Invalid confirmation"),
        (status = 403, description = "Host manage authority or platform release approval required"),
        (status = 409, description = "Stale preview or idempotency conflict"),
        (status = 503, description = "Registry, verifier or admission configuration unavailable")
    )
)]
pub async fn confirm_platform_artifact_admission(
    State(ctx): State<ServerRuntimeContext>,
    authority: HostAuthorityContext,
    Json(input): Json<ArtifactAdmissionConfirmation>,
) -> Result<Response> {
    let result = artifact_initial_admission::confirm_platform(&ctx, authority, input).await?;
    Ok(private_json_response(result))
}

fn private_json_response<T: serde::Serialize>(value: T) -> Response {
    let mut response = json_response(value);
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    response
}

pub fn router() -> crate::routes::ServerRouter {
    axum::Router::new()
        .route(
            "/api/modules/artifact-admission/preview",
            post(preview_artifact_admission),
        )
        .route(
            "/api/modules/artifact-admission",
            post(confirm_artifact_admission),
        )
        .route(
            PLATFORM_PREVIEW_PATH,
            post(preview_platform_artifact_admission),
        )
        .route(PLATFORM_PATH, post(confirm_platform_artifact_admission))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artifact_initial_admission_transport_rejects_caller_authority_fields() {
        for field in [
            "registry",
            "tenantId",
            "scope",
            "grants",
            "trustPolicyRevision",
            "manifestDigest",
        ] {
            let mut request = serde_json::json!({"slug":"test_module","version":"1.0.0"});
            request[field] = serde_json::json!("untrusted");
            assert!(
                serde_json::from_value::<ArtifactAdmissionPreviewRequest>(request).is_err(),
                "{field}"
            );
            let mut command = serde_json::json!({"slug":"test_module","version":"1.0.0","confirmationDigest":format!("sha256:{}", "a".repeat(64)),"idempotencyKey":uuid::Uuid::new_v4()});
            command[field] = serde_json::json!("untrusted");
            assert!(
                serde_json::from_value::<ArtifactAdmissionConfirmation>(command).is_err(),
                "{field}"
            );
        }
        assert_eq!(
            private_json_response(serde_json::json!({"created":true})).headers()[CACHE_CONTROL],
            "private, no-store"
        );
    }
}
