use axum::{
    Json,
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
};
use rustok_web::{HttpError, HttpResult};
use tracing::info;

use rustok_tenant_ports::{
    PortActor, PortContext, PortError, PortErrorKind, TenantReadFactory, TenantReadRequest,
    TenantReadSelector,
};

const TENANT_LOOKUP_BUDGET: std::time::Duration = std::time::Duration::from_secs(5);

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
    // Resolve only the installed Tenant owner binding. The read port has
    // mandatory deadline semantics; a missing deadline rejects every webhook.
    let tenant_factory = runtime
        .shared_get::<TenantReadFactory<_>>()
        .ok_or_else(|| {
            HttpError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "automation_tenant_provider_unavailable",
                "Tenant provider unavailable",
            )
        })?;
    let db = runtime.db_clone();
    let tenant_port = (tenant_factory.0)(db.clone());
    let context = PortContext::new("", PortActor::system(), "en", "workflow_webhook")
        .with_deadline(TENANT_LOOKUP_BUDGET);
    // Independently enforce the same deadline: a selected alternate provider
    // cannot keep the signed webhook waiting merely by ignoring its context.
    let tenant = tokio::time::timeout(
        TENANT_LOOKUP_BUDGET,
        tenant_port.read_tenant(
            context,
            TenantReadRequest {
                selector: TenantReadSelector::Slug(tenant_slug.clone()),
                include_inactive: false,
            },
        ),
    )
    .await
    .map_err(|_| {
        map_tenant_lookup_error(
            PortError::timeout(
                "tenant.read_deadline_exceeded",
                "Tenant lookup deadline exceeded",
            ),
            &tenant_slug,
        )
    })?
    .map_err(|err| map_tenant_lookup_error(err, &tenant_slug))?;
    if tenant.id.is_nil() || !tenant.is_active || tenant.slug != tenant_slug.trim().to_lowercase() {
        return Err(HttpError::not_found(
            "automation_unavailable",
            "Webhook is unavailable",
        ));
    }

    let signature_values = headers.get_all("x-webhook-signature");
    let mut signatures = signature_values.iter();
    let signature = signatures.next().and_then(|value| value.to_str().ok());
    if signatures.next().is_some() {
        return Err(HttpError::unauthorized(
            "workflow_webhook_unauthorized",
            "Webhook signature verification failed",
        ));
    }

    let factory = runtime
        .shared_get::<rustok_workflow_ports::ScenarioFactory>()
        .ok_or_else(|| {
            HttpError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "automation_workflow_provider_unavailable",
                "Workflow provider unavailable",
            )
        })?;
    let extensions = runtime
        .shared_get::<std::sync::Arc<rustok_core::ModuleRuntimeExtensions>>()
        .ok_or_else(|| {
            HttpError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "automation_workflow_provider_unavailable",
                "Workflow bindings unavailable",
            )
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
        PortErrorKind::Timeout | PortErrorKind::Unavailable | PortErrorKind::InvariantViolation => {
            HttpError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "automation_tenant_provider_unavailable",
                "Tenant lookup unavailable",
            )
        }
        _ => HttpError::bad_request("workflow_operation_failed", "Tenant lookup failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    struct TestTenant {
        slug: &'static str,
        active: bool,
    }
    #[async_trait::async_trait]
    impl rustok_tenant_ports::TenantReadPort for TestTenant {
        async fn read_tenant(
            &self,
            context: PortContext,
            request: TenantReadRequest,
        ) -> Result<rustok_tenant_ports::TenantReadProjection, PortError> {
            context.require_policy(rustok_tenant_ports::PortCallPolicy::read())?;
            assert!(!request.include_inactive);
            assert_eq!(request.selector, TenantReadSelector::Slug("Example".into()));
            Ok(rustok_tenant_ports::TenantReadProjection {
                id: uuid::Uuid::from_u128(1),
                name: "Example".into(),
                slug: self.slug.into(),
                domain: None,
                is_active: self.active,
                default_locale: "en".into(),
                settings: serde_json::Value::Null,
            })
        }

        async fn read_default_active_tenant(
            &self,
            _: PortContext,
        ) -> Result<rustok_tenant_ports::TenantReadProjection, PortError> {
            panic!("Webhook must never fall back to a default tenant")
        }
    }

    struct TestScenario;
    #[async_trait::async_trait]
    impl rustok_workflow_ports::ScenarioPort for TestScenario {
        async fn create_draft(
            &self,
            _: uuid::Uuid,
            _: Option<uuid::Uuid>,
            _: rustok_workflow_ports::ScenarioDraft,
        ) -> crate::error::WorkflowResult<uuid::Uuid> {
            panic!("Webhook must not author a draft")
        }
        async fn receive(
            &self,
            tenant: uuid::Uuid,
            slug: &str,
            body: &[u8],
            signature: Option<&str>,
        ) -> crate::error::WorkflowResult<Vec<uuid::Uuid>> {
            assert_eq!(tenant, uuid::Uuid::from_u128(1));
            assert_eq!(slug, "hook");
            assert_eq!(body, b"original signed bytes");
            if signature != Some("verified-by-owner") {
                return Err(crate::WorkflowError::WebhookSignatureInvalid);
            }
            Ok(vec![uuid::Uuid::from_u128(2)])
        }
    }

    #[tokio::test]
    async fn webhook_uses_selected_factory_with_deadline_and_preserves_signed_bytes() {
        use rustok_api::HostRuntimeContext;
        use std::sync::Arc;
        let host = HostRuntimeContext::new(sea_orm::DatabaseConnection::default());
        let missing = receive(
            State(host.clone()),
            Path(("Example".into(), "hook".into())),
            HeaderMap::new(),
            Bytes::from_static(b"original signed bytes"),
        )
        .await
        .err()
        .unwrap();
        assert_eq!(missing.status, StatusCode::SERVICE_UNAVAILABLE);

        let host = host
            .with_shared_value(TenantReadFactory::<sea_orm::DatabaseConnection>(|_| {
                Arc::new(TestTenant {
                    slug: "example",
                    active: true,
                })
            }))
            .with_shared_value(rustok_workflow_ports::ScenarioFactory(|_, _, _| {
                Arc::new(TestScenario)
            }))
            .with_shared_value(Arc::new(rustok_core::ModuleRuntimeExtensions::default()));
        let mut headers = HeaderMap::new();
        headers.insert("x-webhook-signature", "verified-by-owner".parse().unwrap());
        let response = receive(
            State(host.clone()),
            Path(("Example".into(), "hook".into())),
            headers.clone(),
            Bytes::from_static(b"original signed bytes"),
        )
        .await
        .unwrap();
        assert_eq!(response.0.executions, vec![uuid::Uuid::from_u128(2)]);
        headers.append("x-webhook-signature", "another-value".parse().unwrap());
        let duplicate = receive(
            State(host),
            Path(("Example".into(), "hook".into())),
            headers,
            Bytes::from_static(b"original signed bytes"),
        )
        .await
        .err()
        .unwrap();
        assert_eq!(duplicate.status, StatusCode::UNAUTHORIZED);
    }

    struct StalledTenant;
    #[async_trait::async_trait]
    impl rustok_tenant_ports::TenantReadPort for StalledTenant {
        async fn read_tenant(
            &self,
            _: PortContext,
            _: TenantReadRequest,
        ) -> Result<rustok_tenant_ports::TenantReadProjection, PortError> {
            std::future::pending().await
        }
        async fn read_default_active_tenant(
            &self,
            _: PortContext,
        ) -> Result<rustok_tenant_ports::TenantReadProjection, PortError> {
            panic!("Webhook must never fall back to a default tenant")
        }
    }

    #[tokio::test]
    async fn webhook_bounds_a_stalled_selected_tenant_provider() {
        let host = rustok_api::HostRuntimeContext::new(sea_orm::DatabaseConnection::default())
            .with_shared_value(TenantReadFactory::<sea_orm::DatabaseConnection>(|_| {
                std::sync::Arc::new(StalledTenant)
            }));
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(7),
            receive(
                State(host),
                Path(("Example".into(), "hook".into())),
                HeaderMap::new(),
                Bytes::new(),
            ),
        )
        .await
        .expect("Webhook must enforce its own selected-provider deadline")
        .err()
        .unwrap();
        assert_eq!(result.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(result.code, "automation_tenant_provider_unavailable");
    }

    #[tokio::test]
    async fn webhook_rejects_wrong_or_inactive_owner_response_before_dispatch() {
        use std::sync::Arc;
        for factory in [
            TenantReadFactory::<sea_orm::DatabaseConnection>(|_| {
                Arc::new(TestTenant {
                    slug: "other",
                    active: true,
                })
            }),
            TenantReadFactory::<sea_orm::DatabaseConnection>(|_| {
                Arc::new(TestTenant {
                    slug: "example",
                    active: false,
                })
            }),
        ] {
            let host = rustok_api::HostRuntimeContext::new(sea_orm::DatabaseConnection::default())
                .with_shared_value(factory);
            let error = receive(
                State(host),
                Path(("Example".into(), "hook".into())),
                HeaderMap::new(),
                Bytes::new(),
            )
            .await
            .err()
            .unwrap();
            assert_eq!(error.status, StatusCode::NOT_FOUND);
            assert_eq!(error.code, "automation_unavailable");
        }
    }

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
    fn maps_tenant_contract_corruption_to_unavailable() {
        let err = map_tenant_lookup_error(
            PortError::invariant_violation("tenant", "invalid response"),
            "tenant-1",
        );
        assert_eq!(err.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(err.code, "automation_tenant_provider_unavailable");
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
