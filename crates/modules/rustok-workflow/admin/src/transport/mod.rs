mod graphql_adapter;
mod native_server_adapter;

use crate::core::WorkflowAdminTransportContext;
use crate::model::WorkflowSummary;
use rustok_ui_transport::{UiTransportError, UiTransportPath, execute_selected_transport};

pub type TransportError = UiTransportError;

fn selected_transport_path() -> UiTransportPath {
    #[cfg(any(feature = "ssr", feature = "hydrate"))]
    {
        leptos::prelude::use_context::<UiTransportPath>().unwrap_or(UiTransportPath::NativeServer)
    }
    #[cfg(not(any(feature = "ssr", feature = "hydrate")))]
    {
        UiTransportPath::Graphql
    }
}

pub async fn fetch_workflows(
    context: WorkflowAdminTransportContext,
    actor: Option<String>,
) -> Result<Vec<WorkflowSummary>, TransportError> {
    let slug = context.tenant_slug.clone();
    execute_selected_transport(
        "workflow_admin",
        selected_transport_path(),
        move || native_server_adapter::fetch_workflows_native(actor, slug),
        move || graphql_adapter::fetch_workflows(context.token, context.tenant_slug),
    )
    .await
}

use crate::model::JournalRequest;
pub async fn journal(
    context: WorkflowAdminTransportContext,
    operation: JournalRequest,
) -> Result<serde_json::Value, String> {
    let token = context.token.ok_or("Sign in to inspect workflows")?;
    let slug = context.tenant_slug.ok_or("Tenant required")?;
    let actor = rustok_auth_ui::ui::leptos::storage::load_user()
        .ok()
        .map(|u| u.id);
    let native = (actor, slug.clone(), operation.clone());
    execute_selected_transport(
        "workflow_admin",
        selected_transport_path(),
        move || native_server_adapter::journal_native(native.0, native.1, native.2),
        move || graphql_adapter::journal(token, slug, operation),
    )
    .await
    .map_err(|_| "Workflow journal request failed".to_string())
}
pub async fn inspect(
    context: WorkflowAdminTransportContext,
    id: String,
) -> Result<crate::model::Journal, String> {
    let response = journal(context, JournalRequest::Inspect(id)).await?;
    serde_json::from_value(response).map_err(|_| "Invalid journal response".into())
}
