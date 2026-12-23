use axum::{
    Json,
    body::Bytes,
    extract::{Path, State},
    http::HeaderMap,
};
use rustok_web::{HttpError, HttpResult};
use tracing::info;

use rustok_tenant::{
    PortActor, PortContext, PortError, PortErrorKind, TenantReadRequest, TenantReadSelector,
    in_process_tenant_storefront_ports,
};

#[derive(serde::Serialize)]
pub struct WebhookResponse {
    pub executions: Vec<uuid::Uuid>,
}

pub fn axum_webhook_router(
    runtime: &rustok_api::HostRuntimeContext,
) -> crate::error::WorkflowResult<axum::Router> {
    Ok(axum::Router::new()
        .route(
            "/webhooks/{tenant_slug}/{webhook_slug}",
            axum::routing::post(receive),
        )
        .with_state(runtime.clone()))
}

async fn receive(
    State(runtime): State<rustok_api::HostRuntimeContext>,
    Path((tenant_slug, webhook_slug)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> HttpResult<Json<WebhookResponse>> {
    let db = runtime.db_clone();
    let (tenant_port, _) = in_process_tenant_storefront_ports(db.clone());
    let context = PortContext::new("", PortActor::system(), "en", "workflow_webhook");
    let tenant = tenant_port
        .read_tenant(
            context,
            TenantReadRequest {
                selector: TenantReadSelector::Slug(tenant_slug.clone()),
                include_inactive: false,
            },
        )
        .await
        .map_err(|err| map_tenant_lookup_error(err, &tenant_slug))?;

    let signature = headers
        .get("x-webhook-signature")
        .and_then(|value| value.to_str().ok());

    let factory = runtime
        .shared_get::<rustok_workflow_ports::ScenarioFactory>()
        .ok_or_else(|| {
            HttpError::bad_request("workflow_operation_failed", "Workflow provider unavailable")
        })?;
    let extensions = runtime
        .shared_get::<std::sync::Arc<rustok_core::ModuleRuntimeExtensions>>()
        .ok_or_else(|| {
            HttpError::bad_request("workflow_operation_failed", "Workflow bindings unavailable")
        })?;
    let executions = (factory.0)(db, runtime.shared_get(), &extensions)
        .receive(tenant.id, &webhook_slug, &body, signature)
        .await
        .map_err(|err| match err {
            crate::WorkflowError::NotActive(_) => {
                HttpError::not_found("automation_unavailable", "Webhook is unavailable")
            }
            crate::WorkflowError::WebhookSignatureMissing
            | crate::WorkflowError::WebhookSignatureInvalid
            | crate::WorkflowError::WebhookSecretNotConfigured => HttpError::unauthorized(
                "workflow_webhook_unauthorized",
                "Webhook signature verification failed".to_string(),
            ),
            _ => HttpError::bad_request("workflow_operation_failed", "Webhook dispatch failed"),
        })?;

    info!(
        tenant_slug = %tenant_slug,
        webhook_slug = %webhook_slug,
        executions = executions.len(),
        "Workflow webhook triggered execution(s)"
    );

    Ok(Json(WebhookResponse { executions }))
}

fn map_tenant_lookup_error(err: PortError, tenant_slug: &str) -> HttpError {
    match err.kind {
        PortErrorKind::NotFound => HttpError::not_found(
            "workflow_tenant_not_found",
            format!("Tenant not found: {tenant_slug}"),
        ),
        _ => HttpError::bad_request("workflow_operation_failed", "Tenant lookup failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    #[test]
    fn maps_tenant_not_found_to_http_404() {
        let err = map_tenant_lookup_error(
            PortError::not_found("tenant", "Tenant not found"),
            "unknown-tenant",
        );
        assert_eq!(err.status, StatusCode::NOT_FOUND);
        assert_eq!(err.code, "workflow_tenant_not_found");
        assert!(err.message.contains("unknown-tenant"));
    }

    #[test]
    fn maps_other_tenant_errors_to_http_400() {
        let err = map_tenant_lookup_error(
            PortError::validation("tenant", "invalid schema"),
            "tenant-1",
        );
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        assert_eq!(err.code, "workflow_operation_failed");
    }
}
