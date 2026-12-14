//! Native Index routes share the wire contract and owner operations with the Leptos adapter.
use axum::{Json, Router, extract::State, http::StatusCode, routing::post};
use rustok_api::{AuthContext, HostRuntimeContext, TenantContext};
use rustok_index::admin_http::{self, AdminError, IndexAdminActor, IndexAdminTenant};
use rustok_index_ports::admin_http::{
    BOOTSTRAP_PATH, CANCEL_JOB_PATH, CancelActionResult, CancelJobInput, IndexAdminBootstrap,
    RETRY_JOB_PATH, ReplayActionResult, RetryActionResult, RetryJobInput, TRIGGER_REPLAY_PATH,
    TriggerReplayInput,
};
use serde::Deserialize;

pub(super) fn routes(host: HostRuntimeContext) -> Router {
    Router::new()
        .route(BOOTSTRAP_PATH, post(bootstrap))
        .route(TRIGGER_REPLAY_PATH, post(trigger_replay))
        .route(CANCEL_JOB_PATH, post(cancel_job))
        .route(RETRY_JOB_PATH, post(retry_job))
        .with_state(host)
}

#[derive(Deserialize)]
struct EmptyInput {}

#[derive(Deserialize)]
struct RequestBody<T> {
    input: T,
}

type IndexReply<T> = Result<Json<T>, (StatusCode, String)>;

fn wire_error(error: AdminError) -> (StatusCode, String) {
    // Native callers and the standalone SSR relay understand this existing
    // server-function error payload. Owner operations expose controlled errors.
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        format!("ServerError|{error}"),
    )
}

fn request_scope(auth: AuthContext, tenant: TenantContext) -> (IndexAdminActor, IndexAdminTenant) {
    (
        IndexAdminActor {
            user_id: auth.user_id,
            tenant_id: auth.tenant_id,
            permissions: auth.permissions,
        },
        IndexAdminTenant {
            id: tenant.id,
            slug: tenant.slug,
            name: tenant.name,
            default_locale: tenant.default_locale,
            is_active: tenant.is_active,
        },
    )
}

async fn bootstrap(
    State(host): State<HostRuntimeContext>,
    auth: AuthContext,
    tenant: TenantContext,
    Json(_): Json<EmptyInput>,
) -> IndexReply<IndexAdminBootstrap> {
    let (auth, tenant) = request_scope(auth, tenant);
    admin_http::fetch_bootstrap(&host, &auth, tenant)
        .await
        .map(Json)
        .map_err(wire_error)
}

async fn trigger_replay(
    State(host): State<HostRuntimeContext>,
    auth: AuthContext,
    tenant: TenantContext,
    Json(RequestBody { input }): Json<RequestBody<TriggerReplayInput>>,
) -> IndexReply<ReplayActionResult> {
    let (auth, tenant) = request_scope(auth, tenant);
    admin_http::trigger_replay(&host, &auth, tenant, input)
        .await
        .map(Json)
        .map_err(wire_error)
}

async fn cancel_job(
    State(host): State<HostRuntimeContext>,
    auth: AuthContext,
    tenant: TenantContext,
    Json(RequestBody { input }): Json<RequestBody<CancelJobInput>>,
) -> IndexReply<CancelActionResult> {
    let (auth, tenant) = request_scope(auth, tenant);
    admin_http::cancel_job(&host, &auth, tenant, input)
        .await
        .map(Json)
        .map_err(wire_error)
}

async fn retry_job(
    State(host): State<HostRuntimeContext>,
    auth: AuthContext,
    tenant: TenantContext,
    Json(RequestBody { input }): Json<RequestBody<RetryJobInput>>,
) -> IndexReply<RetryActionResult> {
    let (auth, tenant) = request_scope(auth, tenant);
    admin_http::retry_job(&host, &auth, tenant, input)
        .await
        .map(Json)
        .map_err(wire_error)
}
