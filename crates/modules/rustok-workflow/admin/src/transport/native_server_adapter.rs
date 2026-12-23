use leptos::prelude::*;

#[cfg(feature = "ssr")]
use crate::model::WorkflowStatus;
use crate::model::WorkflowSummary;

#[server(prefix = "/api/fn", endpoint = "workflow-admin/list-workflows", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
pub async fn fetch_workflows_native(
    actor: Option<String>,
    slug: Option<String>,
) -> Result<Vec<WorkflowSummary>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::use_context;
        use rustok_api::Permission;
        use rustok_api::{
            AuthContext, HostRuntimeContext, TenantContext, has_any_effective_permission,
        };

        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;

        if auth.tenant_id.is_nil()
            || tenant.id.is_nil()
            || auth.tenant_id != tenant.id
            || actor.as_deref() != Some(auth.user_id.to_string().as_str())
            || slug.as_deref() != Some(tenant.slug.as_str())
            || auth.user_id.is_nil()
        {
            return Err(ServerFnError::new("Permission denied: tenant mismatch"));
        }

        if !has_any_effective_permission(&auth.permissions, &[Permission::WORKFLOWS_LIST]) {
            return Err(ServerFnError::new("workflows:list required"));
        }

        let runtime_ctx = use_context::<HostRuntimeContext>()
            .ok_or_else(|| ServerFnError::new("Workflow host unavailable"))?;
        if !rustok_api::is_tenant_module_enabled(runtime_ctx.db(), tenant.id, "workflow")
            .await
            .map_err(|_| ServerFnError::new("Workflow availability unknown"))?
        {
            return Err(ServerFnError::new("Workflow disabled"));
        }
        rustok_workflow::WorkflowService::new(runtime_ctx.db_clone())
            .list(tenant.id)
            .await
            .map(|items| items.into_iter().map(map_workflow_summary).collect())
            .map_err(map_workflow_error)
    }
    #[cfg(not(feature = "ssr"))]
    {
        Err(ServerFnError::new(
            "workflow-admin/list-workflows requires the `ssr` feature",
        ))
    }
}

#[cfg(feature = "ssr")]
fn map_workflow_error(err: rustok_workflow::WorkflowError) -> ServerFnError {
    match err {
        rustok_workflow::WorkflowError::NotFound(id) => {
            ServerFnError::new(format!("Workflow not found: {id}"))
        }
        rustok_workflow::WorkflowError::VersionNotFound(id, version) => ServerFnError::new(
            format!("Workflow version not found: workflow_id={id}, version={version}"),
        ),
        rustok_workflow::WorkflowError::StepNotFound(id) => {
            ServerFnError::new(format!("Workflow step not found: {id}"))
        }
        rustok_workflow::WorkflowError::ExecutionNotFound(id) => {
            ServerFnError::new(format!("Workflow execution not found: {id}"))
        }
        rustok_workflow::WorkflowError::NotActive(status) => {
            ServerFnError::new(format!("Workflow is not active (status: {status})"))
        }
        rustok_workflow::WorkflowError::InvalidTriggerConfig(msg) => {
            ServerFnError::new(format!("Invalid trigger configuration: {msg}"))
        }
        rustok_workflow::WorkflowError::InvalidStepConfig(msg) => {
            ServerFnError::new(format!("Invalid step configuration: {msg}"))
        }
        rustok_workflow::WorkflowError::Database(db_err) => {
            tracing::error!(%db_err, "Workflow database operation failed");
            ServerFnError::new("Internal database error")
        }
        rustok_workflow::WorkflowError::Serialization(ser_err) => {
            tracing::error!(%ser_err, "Workflow serialization failed");
            ServerFnError::new("Serialization error")
        }
        other => {
            tracing::error!(%other, "Workflow operation failed");
            ServerFnError::new("Workflow operation failed")
        }
    }
}

#[cfg(feature = "ssr")]
fn map_workflow_status(status: rustok_workflow::entities::WorkflowStatus) -> WorkflowStatus {
    match status {
        rustok_workflow::entities::WorkflowStatus::Draft => WorkflowStatus::Draft,
        rustok_workflow::entities::WorkflowStatus::Active => WorkflowStatus::Active,
        rustok_workflow::entities::WorkflowStatus::Paused => WorkflowStatus::Paused,
        rustok_workflow::entities::WorkflowStatus::Archived => WorkflowStatus::Archived,
    }
}

#[cfg(feature = "ssr")]
fn map_workflow_summary(value: rustok_workflow::WorkflowSummary) -> WorkflowSummary {
    WorkflowSummary {
        id: value.id.to_string(),
        tenant_id: value.tenant_id.to_string(),
        name: value.name,
        status: map_workflow_status(value.status),
        failure_count: value.failure_count,
        created_at: value.created_at.to_rfc3339(),
        updated_at: value.updated_at.to_rfc3339(),
    }
}

/// Keep the journal and its control decisions on the public Workflow contract.
/// The server only accepts typed operations, never arbitrary GraphQL documents.
#[server(prefix = "/api/fn", endpoint = "workflow-admin/journal", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
pub async fn journal_native(
    actor: Option<String>,
    slug: String,
    operation: crate::model::JournalRequest,
) -> Result<serde_json::Value, ServerFnError> {
    let token =
        if let Some(snapshot) = use_context::<rustok_auth_ui::ui::leptos::ServerAuthSnapshot>() {
            let session = snapshot
                .session
                .ok_or_else(|| ServerFnError::new("Sign in required"))?;
            let user = snapshot
                .user
                .ok_or_else(|| ServerFnError::new("Sign in required"))?;
            if session.tenant != slug || actor.as_ref() != Some(&user.id) {
                return Err(ServerFnError::new("Session changed"));
            }
            session.token
        } else {
            let auth = leptos_axum::extract::<rustok_api::AuthContext>()
                .await
                .map_err(ServerFnError::new)?;
            let tenant = leptos_axum::extract::<rustok_api::TenantContext>()
                .await
                .map_err(ServerFnError::new)?;
            if auth.tenant_id != tenant.id
                || tenant.slug != slug
                || actor.as_ref() != Some(&auth.user_id.to_string())
            {
                return Err(ServerFnError::new("Session changed"));
            }
            let headers = leptos_axum::extract::<http::HeaderMap>()
                .await
                .map_err(ServerFnError::new)?;
            headers
                .get(http::header::AUTHORIZATION)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.strip_prefix("Bearer "))
                .ok_or_else(|| ServerFnError::new("Sign in required"))?
                .to_owned()
        };
    super::graphql_adapter::journal(token, slug, operation)
        .await
        .map_err(|_| ServerFnError::new("Workflow journal request failed"))
}
