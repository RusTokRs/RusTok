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
            AuthContext, HostRuntimeContext, PortContext, TenantContext,
            has_any_effective_permission, module_policy::SharedModuleEffectivePolicyReader,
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
        let policy = runtime_ctx
            .shared_get::<SharedModuleEffectivePolicyReader>()
            .ok_or_else(|| ServerFnError::new("Workflow availability unknown"))?;
        let snapshot = policy
            .0
            .resolve(tenant.id)
            .await
            .map_err(|_| ServerFnError::new("Workflow availability unknown"))?;
        if !snapshot
            .decisions
            .iter()
            .any(|decision| decision.module_slug == "workflow" && decision.enabled)
        {
            return Err(ServerFnError::new("Workflow disabled"));
        }
        use rustok_workflow::WorkflowReadPort;
        let context = PortContext::new(
            tenant.id.to_string(),
            auth.port_actor(),
            tenant.default_locale,
            "workflow-admin/list-workflows",
        )
        .with_deadline(std::time::Duration::from_secs(5));
        rustok_workflow::WorkflowService::new(runtime_ctx.db_clone())
            .list_workflows(context)
            .await
            .map(|items| items.into_iter().map(map_workflow_summary).collect())
            .map_err(|error| ServerFnError::new(error.message))
    }
    #[cfg(not(feature = "ssr"))]
    {
        Err(ServerFnError::new(
            "workflow-admin/list-workflows requires the `ssr` feature",
        ))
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
