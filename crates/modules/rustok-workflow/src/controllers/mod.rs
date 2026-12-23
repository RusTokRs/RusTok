use axum::routing::{get, post, put};
use rustok_api::HostRuntimeContext;
use sea_orm::DatabaseConnection;

pub mod executions;
pub mod steps;

pub mod workflows;

use crate::error::WorkflowResult;

#[derive(Clone)]
pub struct WorkflowHttpRuntime {
    db: DatabaseConnection,
    extensions: rustok_core::ModuleRuntimeExtensions,
    events: Option<rustok_core::events::TransactionalEventBus>,
}

impl WorkflowHttpRuntime {
    fn db_clone(&self) -> DatabaseConnection {
        self.db.clone()
    }
}

impl WorkflowHttpRuntime {
    fn from_host(runtime: &HostRuntimeContext) -> Self {
        Self {
            db: runtime.db_clone(),
            extensions: runtime
                .shared_get::<std::sync::Arc<rustok_core::ModuleRuntimeExtensions>>()
                .as_deref()
                .cloned()
                .unwrap_or_default(),
            events: runtime.shared_get(),
        }
    }

    async fn require_workflow(&self, tenant: uuid::Uuid) -> rustok_web::HttpResult<()> {
        if !self
            .execution_service()
            .engine()
            .modules_enabled(tenant, &["workflow"])
            .await
            .map_err(|_| {
                rustok_web::HttpError::forbidden(
                    "workflow_policy_failed",
                    "Workflow policy unavailable",
                )
            })?
        {
            return Err(rustok_web::HttpError::forbidden(
                "workflow_disabled",
                "Workflow unavailable",
            ));
        }
        Ok(())
    }

    async fn require_author(&self, tenant: uuid::Uuid) -> rustok_web::HttpResult<()> {
        if !self
            .execution_service()
            .engine()
            .author_enabled(tenant)
            .await
            .map_err(|_| {
                rustok_web::HttpError::forbidden(
                    "scenario_policy_failed",
                    "Scenario policy unavailable",
                )
            })?
        {
            return Err(rustok_web::HttpError::forbidden(
                "scenario_disabled",
                "Scenario authoring is disabled",
            ));
        }
        Ok(())
    }

    fn execution_service(&self) -> crate::WorkflowService {
        crate::WorkflowService::new(self.db_clone())
            .with_event_bus(self.events.clone())
            .with_extensions(&self.extensions)
    }
}

/// Tenant and auth extractors read separate extensions. Bind them explicitly
/// inside the Workflow transport rather than relying on host middleware.
fn require_request_tenant(
    auth: &rustok_api::AuthContext,
    tenant: uuid::Uuid,
) -> rustok_web::HttpResult<()> {
    if tenant.is_nil() || auth.tenant_id != tenant {
        return Err(rustok_web::HttpError::forbidden(
            "workflow_tenant_mismatch",
            "Authenticated tenant does not match the request tenant",
        ));
    }
    Ok(())
}

pub fn axum_router(runtime: &HostRuntimeContext) -> WorkflowResult<axum::Router> {
    let state = WorkflowHttpRuntime::from_host(runtime);
    Ok(axum::Router::new()
        .route(
            "/api/workflows/",
            get(workflows::list).post(workflows::create),
        )
        .route(
            "/api/workflows/{id}",
            get(workflows::get)
                .put(workflows::update)
                .delete(workflows::delete_workflow),
        )
        .route("/api/workflows/{id}/activate", post(workflows::activate))
        .route("/api/workflows/{id}/pause", post(workflows::pause))
        .route(
            "/api/workflows/{id}/trigger",
            post(workflows::trigger_manual),
        )
        .route("/api/workflows/{id}/steps", post(steps::add_step))
        .route(
            "/api/workflows/{id}/steps/{step_id}",
            put(steps::update_step).delete(steps::delete_step),
        )
        .route(
            "/api/workflows/{id}/executions",
            get(executions::list_executions),
        )
        .route(
            "/api/workflows/executions/{execution_id}",
            get(executions::get_execution),
        )
        .route(
            "/api/workflows/executions/unconfirmed",
            get(executions::list_unconfirmed_executions),
        )
        .route(
            "/api/workflows/cron/reconciliation",
            get(executions::list_cron_reconciliation),
        )
        .route(
            "/api/workflows/cron/reconciliation/{firing_id}",
            post(executions::reconcile_cron_firing),
        )
        .route(
            "/api/workflows/executions/{execution_id}/wait",
            get(executions::pending_wait),
        )
        .route(
            "/api/workflows/executions/{execution_id}/signal",
            post(executions::signal),
        )
        .route(
            "/api/workflows/executions/{execution_id}/review",
            get(executions::review).post(executions::close_interrupted),
        )
        .route(
            "/api/workflows/executions/{execution_id}/cancel",
            post(executions::cancel),
        )
        .with_state(state))
}

#[cfg(test)]
mod tenant_binding_tests {
    use super::*;
    use rustok_api::{AuthContext, Permission};
    use uuid::Uuid;

    #[test]
    fn all_rest_boundaries_can_reject_cross_tenant_principals_before_owner_access() {
        let tenant = Uuid::new_v4();
        let auth = AuthContext {
            user_id: Uuid::new_v4(),
            tenant_id: tenant,
            session_id: Uuid::new_v4(),
            grant_type: "password".into(),
            client_id: None,
            scopes: vec![],
            permissions: vec![Permission::WORKFLOWS_MANAGE],
        };
        assert!(require_request_tenant(&auth, tenant).is_ok());
        let error = require_request_tenant(&auth, Uuid::new_v4()).unwrap_err();
        assert_eq!(error.code, "workflow_tenant_mismatch");
        assert!(require_request_tenant(&auth, Uuid::nil()).is_err());
    }
}
