use leptos::prelude::*;
use rustok_index_ports::admin_http::*;

#[cfg(feature = "ssr")]
use super::native_http::{IndexAdminUpstream, IndexEndpoint};
#[cfg(feature = "ssr")]
pub use rustok_index::admin_http::IndexAdminReplayStop;

#[cfg(feature = "ssr")]
async fn backend_context() -> Result<
    (
        rustok_api::HostRuntimeContext,
        rustok_index::admin_http::IndexAdminActor,
        rustok_index::admin_http::IndexAdminTenant,
    ),
    ServerFnError,
> {
    let auth = leptos_axum::extract::<rustok_api::AuthContext>()
        .await
        .map_err(ServerFnError::new)?;
    let tenant = leptos_axum::extract::<rustok_api::TenantContext>()
        .await
        .map_err(ServerFnError::new)?;
    let host = use_context::<rustok_api::HostRuntimeContext>()
        .ok_or_else(|| ServerFnError::new("Index host runtime is unavailable"))?;
    Ok((
        host,
        rustok_index::admin_http::IndexAdminActor {
            user_id: auth.user_id,
            tenant_id: auth.tenant_id,
            permissions: auth.permissions,
        },
        rustok_index::admin_http::IndexAdminTenant {
            id: tenant.id,
            slug: tenant.slug,
            name: tenant.name,
            default_locale: tenant.default_locale,
            is_active: tenant.is_active,
        },
    ))
}

#[server(prefix = "/api/fn", endpoint = "index/bootstrap", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
pub async fn fetch_bootstrap_native() -> Result<IndexAdminBootstrap, ServerFnError> {
    if let Some(upstream) = use_context::<IndexAdminUpstream>() {
        return upstream
            .relay(IndexEndpoint::Bootstrap, serde_json::json!({}))
            .await;
    }

    let (host, auth, tenant) = backend_context().await?;
    rustok_index::admin_http::fetch_bootstrap(&host, &auth, tenant)
        .await
        .map_err(ServerFnError::new)
}

#[server(prefix = "/api/fn", endpoint = "index/trigger-replay", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
pub async fn trigger_replay_native(
    input: TriggerReplayInput,
) -> Result<ReplayActionResult, ServerFnError> {
    if let Some(upstream) = use_context::<IndexAdminUpstream>() {
        return upstream
            .relay(
                IndexEndpoint::Trigger,
                serde_json::json!({ "input": input }),
            )
            .await;
    }

    let (host, auth, tenant) = backend_context().await?;
    rustok_index::admin_http::trigger_replay(&host, &auth, tenant, input)
        .await
        .map_err(ServerFnError::new)
}

#[server(prefix = "/api/fn", endpoint = "index/cancel-job", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
pub async fn cancel_job_native(input: CancelJobInput) -> Result<CancelActionResult, ServerFnError> {
    if let Some(upstream) = use_context::<IndexAdminUpstream>() {
        return upstream
            .relay(IndexEndpoint::Cancel, serde_json::json!({ "input": input }))
            .await;
    }

    let (host, auth, tenant) = backend_context().await?;
    rustok_index::admin_http::cancel_job(&host, &auth, tenant, input)
        .await
        .map_err(ServerFnError::new)
}

#[server(prefix = "/api/fn", endpoint = "index/retry-job", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
pub async fn retry_job_native(input: RetryJobInput) -> Result<RetryActionResult, ServerFnError> {
    if let Some(upstream) = use_context::<IndexAdminUpstream>() {
        return upstream
            .relay(IndexEndpoint::Retry, serde_json::json!({ "input": input }))
            .await;
    }

    let (host, auth, tenant) = backend_context().await?;
    rustok_index::admin_http::retry_job(&host, &auth, tenant, input)
        .await
        .map_err(ServerFnError::new)
}
