use std::{
    net::IpAddr,
    sync::{Arc, OnceLock},
    time::Duration,
};

use async_graphql::Data;
use async_graphql::http::{GraphQLPlaygroundConfig, WebSocketProtocols, WsMessage};
use axum::{
    Extension, Json,
    extract::{
        State,
        rejection::JsonRejection,
        ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use futures_util::{SinkExt, StreamExt};
use rustok_api::{Action, AuthPrincipalContext, ChannelContext, OptionalChannel, Permission};

use rustok_core::i18n::Locale;
use tokio_stream::wrappers::ReceiverStream;

use crate::common::RequestContext;
use crate::context::{AuthContext, TenantContext};
use crate::extractors::auth::{WebSocketAuthLease, resolve_current_user_from_access_token};
use crate::graphql::AppSchema;
use crate::graphql::persisted::is_cataloged_admin_hash;
use crate::graphql::security::AuthenticatedHttpQueryDelivery;
use crate::middleware::auth_context::AdmittedHttpRbacScope;
use crate::middleware::rate_limit::{
    RateLimitCheckError, RateLimiter, SharedApiRateLimiter, TRUSTED_CLIENT_IP_HEADER,
    rate_limit_ip_key,
};
use crate::middleware::tenant;
use crate::services::rbac_request_scope::{
    OwnedRbacRequestScope, RbacRequestScope, ensure_http_graphql_scope_binding,
    with_owned_rbac_scope, with_rbac_request_scope,
};
use crate::services::server_runtime_context::{ServerAuthRuntime, ServerRuntimeContext};
use rustok_api::context::{AuthContextExtension, AuthPrincipalContextExtension};
use rustok_core::ModuleRegistry;
use rustok_web::CspNonce;

const WS_CLOSE_UNAUTHORIZED: u16 = 4401;
const WS_AUTHORITY_CHANGED_REASON: &str = "authorization changed; reconnect required";
const WS_MAX_MESSAGE_SIZE: usize = 256 * 1024;
const WS_MAX_FRAME_SIZE: usize = 256 * 1024;
const WS_INCOMING_QUEUE_CAPACITY: usize = 32;
const WS_CONNECTION_INIT_TIMEOUT: Duration = Duration::from_secs(10);
const WS_CONNECTION_INIT_VALIDATION_TIMEOUT: Duration = Duration::from_secs(15);
const WS_CONNECTION_INIT_TIMEOUT_CLOSE: u16 = 4408;
const WS_CONNECTION_INIT_TIMEOUT_REASON: &str = "Connection initialisation timeout";
const WS_MAX_ACTIVE_OPERATIONS: usize = 32;
const WS_MAX_OPERATION_ID_LEN: usize = 128;
const WS_AUTH_REVALIDATION_INTERVAL: Duration = Duration::from_secs(30);
const WS_CHANNEL_GENERATION_TIMEOUT: Duration = Duration::from_secs(2);
const WS_SEND_TIMEOUT: Duration = Duration::from_secs(5);
const WS_FORWARDER_ABORT_JOIN_GRACE: Duration = Duration::from_secs(2);
const WS_CLOSE_DUPLICATE_OPERATION: u16 = 4409;
const WS_CLOSE_TOO_MANY_OPERATIONS: u16 = 4429;
const WS_CLOSE_INVALID_OPERATION: u16 = 4400;
const WS_DUPLICATE_OPERATION_REASON: &str = "Subscriber for this operation id already exists";
const WS_TOO_MANY_OPERATIONS_REASON: &str = "Too many active GraphQL operations";
const WS_INVALID_OPERATION_REASON: &str = "Invalid GraphQL operation id";
const WS_RATE_LIMIT_REASON: &str = "GraphQL operation rate limit exceeded";
const WS_RATE_LIMIT_UNAVAILABLE_REASON: &str = "GraphQL operation rate limiter unavailable";

/// Normalize canonical RBAC implications for GraphQL policies that inspect an
/// immutable permission vector directly.
///
/// The task-local RBAC lease keeps the original snapshot for drift detection.
/// Only GraphQL request data receives the concrete read/list permissions that
/// are already implied by `manage`, preventing false denials without widening
/// OAuth authority beyond the token's effective snapshot.
fn graphql_permissions(mut permissions: Vec<Permission>) -> Vec<Permission> {
    let managed_resources = permissions
        .iter()
        .filter(|permission| permission.action == Action::Manage)
        .map(|permission| permission.resource)
        .collect::<Vec<_>>();

    for resource in managed_resources {
        for action in [Action::Read, Action::List] {
            let implied = Permission::new(resource, action);
            if !permissions.contains(&implied) {
                permissions.push(implied);
            }
        }
    }

    permissions.sort_by_cached_key(ToString::to_string);
    permissions.dedup();
    permissions
}

#[allow(clippy::too_many_arguments)]
async fn graphql_handler(
    State(runtime_ctx): State<ServerRuntimeContext>,
    Extension(registry): Extension<ModuleRegistry>,
    Extension(schema): Extension<Arc<AppSchema>>,
    tenant_ctx: TenantContext,
    request_context: RequestContext,
    site_locales: Option<Extension<rustok_api::SiteLocaleAdmission>>,
    site_metadata: Option<Extension<Arc<crate::middleware::locale::SiteLanguageMetadata>>>,
    channel_language: Option<Extension<rustok_channel_ports::ChannelLocaleProjection>>,
    admitted: Option<Extension<AdmittedHttpRbacScope>>,
    auth: Option<Extension<AuthContextExtension>>,
    principal: Option<Extension<AuthPrincipalContextExtension>>,
    OptionalChannel(channel): OptionalChannel,
    headers: HeaderMap,
    json_request: Result<Json<async_graphql::Request>, JsonRejection>,
) -> Response {
    let Json(req) = match json_request {
        Ok(request) => request,
        Err(rejection) => return graphql_json_rejection_response(rejection),
    };

    let admission = match bind_http_graphql_admission(
        tenant_ctx.id,
        headers.contains_key(header::AUTHORIZATION),
        admitted.map(|Extension(value)| value),
        auth.map(|Extension(value)| value.0),
        principal.map(|Extension(value)| value.0),
    ) {
        Ok(admission) => admission,
        Err(status) => {
            return rustok_web::HttpError::new(
                status,
                "graphql_authority_unavailable",
                "GraphQL request authority is unavailable",
            )
            .into_response();
        }
    };

    let p_hash = persisted_query_hash(&req);
    tracing::debug!(
        tenant_id = %tenant_ctx.id,
        locale = %request_context.locale,
        user_id = ?admission.as_ref().map(|(auth, _, _)| auth.user_id),
        persisted_query_hash = ?p_hash,
        "Handling GraphQL HTTP request"
    );

    let db = runtime_ctx.db_clone();
    let locale = Locale::parse(&request_context.locale).unwrap_or_default();
    if let Some(hash) = p_hash {
        tracing::debug!(
            persisted_query_hash = hash,
            cataloged_admin_hash = is_cataloged_admin_hash(hash),
            "Observed persisted query hash for GraphQL telemetry"
        );
    }

    let mut request = req
        .data(runtime_ctx)
        .data(db)
        .data(tenant_ctx)
        .data(request_context)
        .data(headers)
        .data(registry)
        .data(locale);
    if let Some(Extension(site_locales)) = site_locales {
        request = request.data(site_locales);
    }
    if let Some(channel) = channel {
        request = request.data(channel);
    }
    if let Some(Extension(proof)) = channel_language {
        request = request.data(proof);
    }

    let response = if let Some((mut auth, principal, scope)) = admission {
        auth.permissions = graphql_permissions(auth.permissions);
        request = request
            .data(auth)
            .data(principal)
            .data(scope)
            .data(AuthenticatedHttpQueryDelivery);
        // Keep the original middleware task-local state, including its
        // terminal invalidation bit and original credential ceiling.
        schema.execute(request).await
    } else {
        if let Some(Extension(metadata)) = site_metadata {
            request = request.data(metadata);
        }
        with_rbac_request_scope(None, schema.execute(request)).await
    };
    graphql_http_response(response)
}

fn bind_http_graphql_admission(
    tenant_id: uuid::Uuid,
    presented_credentials: bool,
    admitted: Option<AdmittedHttpRbacScope>,
    auth: Option<AuthContext>,
    principal: Option<AuthPrincipalContext>,
) -> Result<Option<(AuthContext, AuthPrincipalContext, RbacRequestScope)>, StatusCode> {
    match (presented_credentials, admitted, auth, principal) {
        (false, None, None, None) => Ok(None),
        (true, Some(AdmittedHttpRbacScope(scope)), Some(auth), Some(principal)) => {
            if auth.tenant_id != tenant_id || scope.tenant_id != tenant_id {
                return Err(StatusCode::FORBIDDEN);
            }
            ensure_http_graphql_scope_binding(&scope, &auth, principal.kind)
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
            Ok(Some((auth, principal, scope)))
        }
        // A bearer without middleware admission, or a partial/injected
        // context, must never be treated as anonymous or re-authenticated.
        _ => Err(StatusCode::UNAUTHORIZED),
    }
}

fn graphql_json_rejection_message(status: StatusCode) -> &'static str {
    if status == StatusCode::PAYLOAD_TOO_LARGE {
        "GraphQL request body is too large"
    } else {
        "Invalid GraphQL JSON request"
    }
}

fn graphql_json_rejection_response(rejection: JsonRejection) -> Response {
    let status = if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE {
        StatusCode::PAYLOAD_TOO_LARGE
    } else {
        StatusCode::BAD_REQUEST
    };

    (
        status,
        Json(serde_json::json!({
            "errors": [{
                "message": graphql_json_rejection_message(status)
            }]
        })),
    )
        .into_response()
}

fn graphql_http_response(response: async_graphql::Response) -> Response {
    let graphql_headers = response.http_headers.clone();
    let mut response = Json(response).into_response();
    response.headers_mut().extend(graphql_headers);
    response
}

fn persisted_query_hash(req: &async_graphql::Request) -> Option<&str> {
    use async_graphql::Value;

    let value = req.extensions.get("persistedQuery")?;
    let Value::Object(obj) = value else {
        return None;
    };
    let Value::String(hash) = obj.get("sha256Hash")? else {
        return None;
    };

    let hash = hash.as_str();
    (hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(hash)
}

async fn graphql_playground(csp_nonce: Option<Extension<CspNonce>>) -> Response {
    if crate::common::settings::is_production_security_mode() {
        return graphql_playground_status_response(StatusCode::NOT_FOUND);
    }

    let Some(Extension(nonce)) = csp_nonce else {
        tracing::error!("GraphQL Playground request is missing its CSP nonce");
        return graphql_playground_status_response(StatusCode::INTERNAL_SERVER_ERROR);
    };

    tracing::debug!("Handling GraphQL playground HTML request");
    let source = async_graphql::http::playground_source(
        GraphQLPlaygroundConfig::new(GRAPHQL_HTTP_PATH).subscription_endpoint(GRAPHQL_WS_PATH),
    );
    let Some(html) = nonce_graphql_playground_html(&source, nonce.as_str()) else {
        tracing::error!(
            "GraphQL Playground template changed; refusing to serve HTML without a nonce"
        );
        return graphql_playground_status_response(StatusCode::INTERNAL_SERVER_ERROR);
    };

    let mut response = axum::response::Html(html).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn graphql_playground_status_response(status: StatusCode) -> Response {
    let mut response = status.into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn nonce_graphql_playground_html(source: &str, nonce: &str) -> Option<String> {
    const INLINE_SCRIPT_TAG: &str = "<script type=\"text/javascript\">";

    // The pinned async-graphql Playground template has one inline bootstrap
    // script and one external CDN script. Fail closed if an upgrade changes it.
    if source.matches("<script").count() != 2 || source.matches(INLINE_SCRIPT_TAG).count() != 1 {
        return None;
    }

    let nonce_script_tag = format!("<script type=\"text/javascript\" nonce=\"{}\">", nonce);
    Some(
        source
            .replace(INLINE_SCRIPT_TAG, nonce_script_tag.as_str())
            .replace("//cdn.jsdelivr.net/", "https://cdn.jsdelivr.net/"),
    )
}

async fn graphql_schema_sdl(Extension(schema): Extension<Arc<AppSchema>>) -> impl IntoResponse {
    tracing::debug!("Handling GraphQL schema SDL request");
    (
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        schema.sdl(),
    )
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
struct GraphqlWsInitPayload {
    token: Option<String>,
    #[serde(rename = "tenantSlug", alias = "tenant_slug")]
    tenant_slug: Option<String>,
    locale: Option<String>,
}

async fn graphql_ws_handler(
    ws: WebSocketUpgrade,
    State(runtime_ctx): State<ServerRuntimeContext>,
    State(auth_runtime): State<ServerAuthRuntime>,
    Extension(registry): Extension<ModuleRegistry>,
    Extension(schema): Extension<Arc<AppSchema>>,
    request: axum::http::Request<axum::body::Body>,
) -> impl IntoResponse {
    let ws = ws
        .protocols(async_graphql::http::ALL_WEBSOCKET_PROTOCOLS)
        .max_message_size(WS_MAX_MESSAGE_SIZE)
        .max_frame_size(WS_MAX_FRAME_SIZE);
    let selected_proto = ws
        .selected_protocol()
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<WebSocketProtocols>().ok());
    tracing::debug!(
        selected_protocol = ?selected_proto,
        "Handling GraphQL WebSocket upgrade request"
    );
    let Some(protocol) = selected_proto else {
        return (
            axum::http::StatusCode::BAD_REQUEST,
            "GraphQL WebSocket subprotocol negotiation is required",
        )
            .into_response();
    };

    let headers = request.headers().clone();
    let query = request.uri().query().map(str::to_owned);
    let peer_ip = crate::common::peer_ip_from_extensions(request.extensions());
    // Resolve the limiter before issuing 101. An enabled ingress policy must
    // not silently disappear because runtime composition omitted its handle.
    let rate_limiter = runtime_ctx
        .shared_get::<SharedApiRateLimiter>()
        .map(|shared| shared.0);
    if runtime_ctx.settings().rate_limit.enabled && rate_limiter.is_none() {
        rustok_telemetry::metrics::record_rate_limit_backend_unavailable("api");
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let operation_budget = WsOperationBudget {
        limiter: rate_limiter,
        key: rate_limit_ip_key(
            &headers,
            peer_ip,
            &runtime_ctx.settings().runtime.request_trust,
        ),
    };

    let shutdown = crate::services::stop_handle::HttpShutdown::ensure(&runtime_ctx);
    let Some(admission) = shutdown.admit_websocket() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };

    ws.on_upgrade(move |socket| async move {
        let _admission = admission;
        handle_graphql_ws(
            socket,
            schema,
            runtime_ctx,
            auth_runtime,
            registry,
            protocol,
            headers,
            query,
            peer_ip,
            operation_budget,
        )
        .await;
    })
}

async fn handle_graphql_ws(
    socket: WebSocket,
    schema: Arc<AppSchema>,
    runtime_ctx: ServerRuntimeContext,
    auth_runtime: ServerAuthRuntime,
    registry: ModuleRegistry,
    protocol: WebSocketProtocols,
    headers: HeaderMap,
    query: Option<String>,
    peer_ip: Option<IpAddr>,
    operation_budget: WsOperationBudget,
) {
    let shutdown = crate::services::stop_handle::HttpShutdown::ensure(&runtime_ctx);
    let (mut sink, mut source) = socket.split();
    let (incoming_tx, incoming_rx) =
        tokio::sync::mpsc::channel::<String>(WS_INCOMING_QUEUE_CAPACITY);
    let auth_lease = Arc::new(OnceLock::<WsConnectionLease>::new());
    let connection_init_received = Arc::new(OnceLock::<()>::new());
    let operations = Arc::new(std::sync::Mutex::new(WsOperationTracker::default()));
    let (close_tx, mut close_rx) = tokio::sync::mpsc::channel::<WsCloseReason>(1);
    let _close_tx_keepalive = close_tx.clone();
    let budget_close_tx = close_tx.clone();

    let schema_for_stream = schema.as_ref().clone();
    let runtime_ctx_for_init = runtime_ctx.clone();
    let auth_runtime_for_init = auth_runtime.clone();
    let registry_for_init = registry.clone();
    let headers_for_init = headers;
    let query_for_init = query;
    let auth_lease_for_init = Arc::clone(&auth_lease);
    let connection_init_received_for_init = Arc::clone(&connection_init_received);
    let mut graphql_stream = async_graphql::http::WebSocket::new(
        schema_for_stream,
        WsAdmissionStream::new(incoming_rx, Arc::clone(&operations), close_tx),
        protocol,
    )
    .on_connection_init(move |payload| {
        if connection_init_received_for_init.set(()).is_err() {
            tracing::debug!("GraphQL WebSocket connection init was already recorded");
        }
        bounded_ws_connection_init(
            build_ws_connection_data(
                runtime_ctx_for_init.clone(),
                auth_runtime_for_init.clone(),
                registry_for_init.clone(),
                headers_for_init.clone(),
                query_for_init.clone(),
                peer_ip,
                Arc::clone(&auth_lease_for_init),
                payload,
            ),
            WS_CONNECTION_INIT_VALIDATION_TIMEOUT,
        )
    });

    let forward_incoming = tokio::spawn(async move {
        while let Some(message) = source.next().await {
            let text = match message {
                Ok(Message::Text(text)) => text.to_string(),
                Ok(Message::Binary(bytes)) => {
                    let Ok(text) = String::from_utf8(bytes.to_vec()) else {
                        continue;
                    };
                    text
                }
                Ok(Message::Close(_)) => break,
                Ok(Message::Ping(_)) | Ok(Message::Pong(_)) => continue,
                Err(_) => break,
            };

            // Charge each attempted operation before it reaches the
            // protocol engine or the bounded admission queue. Reconnecting,
            // changing operation IDs or cancelling cannot refund a charge.
            if let Err(reason) = operation_budget.admit(&text).await {
                if let Err(error) = budget_close_tx.try_send(reason) {
                    tracing::debug!(
                        ?error,
                        "GraphQL WebSocket close reason channel already full or closed"
                    );
                }
                break;
            }
            if incoming_tx.send(text).await.is_err() {
                break;
            }
        }
    });

    let _forwarder_guard = WsForwarderAbortGuard(forward_incoming.abort_handle());

    // The timeout covers receipt of the init message, not tenant/auth/locale validation after
    // the callback starts. `connection_init_received` is set at callback entry so a slow but
    // legitimately received initialization is not cancelled by the transport deadline.
    let mut connection_init_deadline = Box::pin(tokio::time::sleep(WS_CONNECTION_INIT_TIMEOUT));
    let mut auth_revalidation = tokio::time::interval(WS_AUTH_REVALIDATION_INTERVAL);
    auth_revalidation.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    // Shutdown interrupts pending protocol work just like peer disconnect.
    let stopping = tokio::select! {
        biased;
        _ = shutdown.wait() => true,
        _ = async {
            loop {
                let scope_before_poll = match auth_lease.get() {
                    Some(lease) => match lease.revalidate(&auth_runtime).await {
                        Ok(()) => Some(&lease.scope),
                        Err(_) => {
                            close_ws_for_auth_change_observed(&mut sink).await;
                            break;
                        }
                    },
                    None => None,
                };

                let next_message = tokio::select! {
                    timed_out = connection_init_timed_out(
                        connection_init_deadline.as_mut(), &connection_init_received,
                    ), if auth_lease.get().is_none() && connection_init_received.get().is_none() =>
                    {
                        // The init callback may have started while this select was pending.
                        // Guards are evaluated only when select starts, so check again.
                        if !timed_out {
                            continue;
                        }
                        close_ws_observed(
                            &mut sink,
                            WS_CONNECTION_INIT_TIMEOUT_CLOSE,
                            WS_CONNECTION_INIT_TIMEOUT_REASON,
                        )
                        .await;
                        break;
                    }
                    _ = async {
                        if let Some(lease) = auth_lease.get() {
                            tokio::time::sleep(lease.remaining()).await;
                        }
                    }, if auth_lease.get().is_some() => {
                        close_ws_for_auth_change_observed(&mut sink).await;
                        break;
                    }
                    reason = close_rx.recv() => {
                        if let Some(reason) = reason {
                            close_ws_observed(&mut sink, reason.code, reason.message).await;
                        }
                        break;
                    }
                    _ = auth_revalidation.tick(), if auth_lease.get().is_some() => {
                        if let Some(lease) = auth_lease.get()
                            && lease.revalidate(&auth_runtime).await.is_err()
                        {
                            close_ws_for_auth_change_observed(&mut sink).await;
                            break;
                        }
                        continue;
                    }
                    message = with_owned_rbac_scope(scope_before_poll, graphql_stream.next()) => message,
                };
                // Admission may reject an input while the protocol engine also has a
                // ready output. Prioritize the close over that output.
                if let Ok(reason) = close_rx.try_recv() {
                    close_ws_observed(&mut sink, reason.code, reason.message).await;
                    break;
                }
                let Some(message) = next_message else {
                    break;
                };

                if let Some(lease) = auth_lease.get()
                    && lease.revalidate(&auth_runtime).await.is_err()
                {
                    close_ws_for_auth_change_observed(&mut sink).await;
                    break;
                }

                let message = match message {
                    WsMessage::Text(text) => {
                        if !ws_should_forward_text(
                            protocol,
                            &text,
                            &mut operations
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner),
                        ) {
                            continue;
                        }
                        Message::Text(text.into())
                    }
                    WsMessage::Close(code, reason) => Message::Close(Some(CloseFrame {
                        code,
                        reason: reason.into(),
                    })),
                };

                if let Some(lease) = auth_lease.get()
                    && lease.ensure_local_authority(&auth_runtime).is_err()
                {
                    close_ws_for_auth_change_observed(&mut sink).await;
                    break;
                }
                let remaining = auth_lease.get().map(WsConnectionLease::remaining);
                if !send_ws_message(&mut sink, message, remaining).await {
                    break;
                }
            }
        } => false,
    };
    // Close admission immediately, before potentially slow close-frame
    // delivery or inbound-task cleanup. Captures share this validity state.
    if let Some(lease) = auth_lease.get() {
        lease.scope.invalidate();
    }
    drop(graphql_stream);
    // Abort the inbound task promptly, and use the sink and join budgets in
    // parallel so they fit inside the host's reservation drain window.
    let (forwarder_cleanup, ()) = tokio::join!(
        biased;
        abort_and_join_incoming_forwarder(forward_incoming, WS_FORWARDER_ABORT_JOIN_GRACE),
        async {
            if stopping {
                close_ws_observed(&mut sink, 1001, "server shutting down").await;
            }
        },
    );
    if forwarder_cleanup.incomplete_shutdown(shutdown.is_stopping()) {
        crate::services::app_lifecycle::record_runtime_shutdown_failure(
            &runtime_ctx,
            "GraphQL WebSocket inbound forwarder",
        );
    }
}

/// Cancellation or unwind must not detach the connection's inbound task.
struct WsForwarderAbortGuard(tokio::task::AbortHandle);

impl Drop for WsForwarderAbortGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[derive(Clone, Copy)]
enum WsForwarderCleanup {
    Joined,
    Failed,
    TimedOut,
}

impl WsForwarderCleanup {
    fn incomplete_shutdown(self, stopping: bool) -> bool {
        // A timed-out join loses completion evidence even before shutdown.
        matches!(self, Self::TimedOut) || (stopping && matches!(self, Self::Failed))
    }
}

async fn abort_and_join_incoming_forwarder(
    task: tokio::task::JoinHandle<()>,
    grace: Duration,
) -> WsForwarderCleanup {
    task.abort();
    match tokio::time::timeout(grace, task).await {
        Ok(Ok(())) => WsForwarderCleanup::Joined,
        Ok(Err(error)) if error.is_cancelled() => WsForwarderCleanup::Joined,
        Ok(Err(_)) => {
            tracing::warn!(
                failure_code = "graphql_ws_forwarder_join_failed",
                "GraphQL WebSocket inbound forwarding task failed"
            );
            WsForwarderCleanup::Failed
        }
        Err(_) => {
            tracing::warn!(
                failure_code = "graphql_ws_forwarder_join_timeout",
                "GraphQL WebSocket inbound forwarding task did not stop within the join grace"
            );
            WsForwarderCleanup::TimedOut
        }
    }
}

fn strip_ws_bearer_scheme(value: &str) -> &str {
    let value = value.trim();
    if let Some((scheme, token)) = value.split_once(' ')
        && scheme.eq_ignore_ascii_case("bearer")
    {
        return token.trim();
    }
    value
}

async fn bounded_ws_connection_init<F>(
    validation: F,
    timeout: Duration,
) -> async_graphql::Result<Data>
where
    F: std::future::Future<Output = async_graphql::Result<Data>>,
{
    match tokio::time::timeout(timeout, validation).await {
        Ok(result) => result,
        Err(_) => {
            tracing::warn!("GraphQL WebSocket initialization validation timed out");
            Err(async_graphql::Error::new(
                "Connection initialization timed out",
            ))
        }
    }
}

async fn connection_init_timed_out(
    deadline: std::pin::Pin<&mut tokio::time::Sleep>,
    connection_init_received: &OnceLock<()>,
) -> bool {
    deadline.await;
    connection_init_received.get().is_none()
}

// Bound writes by both a fixed timeout and the remaining credential lifetime;
// a blocked peer cannot keep the connection task alive indefinitely.
async fn send_ws_message<S>(sink: &mut S, message: Message, remaining: Option<Duration>) -> bool
where
    S: futures_util::Sink<Message> + Unpin,
{
    let timeout = remaining.unwrap_or(WS_SEND_TIMEOUT).min(WS_SEND_TIMEOUT);
    if timeout.is_zero() {
        return false;
    }
    match tokio::time::timeout(timeout, sink.send(message)).await {
        Ok(Ok(())) => true,
        Ok(Err(_)) => {
            tracing::debug!("GraphQL WebSocket send failed");
            false
        }
        Err(_) => {
            tracing::debug!("GraphQL WebSocket send timed out");
            false
        }
    }
}

async fn close_ws<S>(sink: &mut S, code: u16, reason: &'static str) -> bool
where
    S: futures_util::Sink<Message> + Unpin,
{
    send_ws_message(
        sink,
        Message::Close(Some(CloseFrame {
            code,
            reason: reason.into(),
        })),
        None,
    )
    .await
}

/// A peer that has already gone away cannot fail the host shutdown path, but a
/// missed close frame must stay observable instead of being silently discarded.
async fn close_ws_observed<S>(sink: &mut S, code: u16, reason: &'static str)
where
    S: futures_util::Sink<Message> + Unpin,
{
    if !close_ws(sink, code, reason).await {
        tracing::debug!(
            code,
            reason,
            "GraphQL WebSocket close frame was not delivered"
        );
    }
}

async fn close_ws_for_auth_change_observed<S>(sink: &mut S)
where
    S: futures_util::Sink<Message> + Unpin,
{
    close_ws_observed(sink, WS_CLOSE_UNAUTHORIZED, WS_AUTHORITY_CHANGED_REASON).await;
}

#[derive(Clone, Copy, Debug)]
struct WsCloseReason {
    code: u16,
    message: &'static str,
}

/// The upgrade spends the Auth IP budget; subsequent operation starts
/// spend the shared API IP-only budget. Do not partition the connection
/// budget by selectors or credentials embedded in protocol messages.
struct WsOperationBudget {
    limiter: Option<Arc<RateLimiter>>,
    key: String,
}

impl WsOperationBudget {
    async fn admit(&self, text: &str) -> Result<(), WsCloseReason> {
        let Some(limiter) = self.limiter.as_ref() else {
            return Ok(());
        };
        if !limiter.enabled() {
            return Ok(());
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
            // The protocol engine owns malformed-message handling.
            return Ok(());
        };
        if !matches!(
            value.get("type").and_then(serde_json::Value::as_str),
            Some("start" | "subscribe")
        ) {
            return Ok(());
        }
        match limiter.check_rate_limit(&self.key).await {
            Ok(_) => Ok(()),
            Err(RateLimitCheckError::Exceeded(_)) => {
                rustok_telemetry::metrics::record_rate_limit_exceeded(limiter.namespace());
                Err(WsCloseReason {
                    code: WS_CLOSE_TOO_MANY_OPERATIONS,
                    message: WS_RATE_LIMIT_REASON,
                })
            }
            Err(RateLimitCheckError::BackendUnavailable(_)) => {
                rustok_telemetry::metrics::record_rate_limit_backend_unavailable(
                    limiter.namespace(),
                );
                Err(WsCloseReason {
                    code: 1011,
                    message: WS_RATE_LIMIT_UNAVAILABLE_REASON,
                })
            }
        }
    }
}

/// Admits operations only as the protocol engine consumes the bounded input
/// queue. A server completion is handled before the engine is polled again,
/// so cancellation and id reuse cannot race ahead of that completion.
struct WsAdmissionStream {
    incoming: ReceiverStream<String>,
    operations: Arc<std::sync::Mutex<WsOperationTracker>>,
    close_tx: tokio::sync::mpsc::Sender<WsCloseReason>,
    rejected: bool,
}

impl WsAdmissionStream {
    fn new(
        incoming: tokio::sync::mpsc::Receiver<String>,
        operations: Arc<std::sync::Mutex<WsOperationTracker>>,
        close_tx: tokio::sync::mpsc::Sender<WsCloseReason>,
    ) -> Self {
        Self {
            incoming: ReceiverStream::new(incoming),
            operations,
            close_tx,
            rejected: false,
        }
    }
}

impl futures_util::Stream for WsAdmissionStream {
    type Item = String;

    fn poll_next(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if this.rejected {
            return std::task::Poll::Pending;
        }
        let text = match futures_util::Stream::poll_next(std::pin::Pin::new(&mut this.incoming), cx)
        {
            std::task::Poll::Ready(Some(text)) => text,
            std::task::Poll::Ready(None) => return std::task::Poll::Ready(None),
            std::task::Poll::Pending => return std::task::Poll::Pending,
        };
        let result = this
            .operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .observe_client_message(&text);
        if let Err(reason) = result {
            this.rejected = true;
            // The one-slot channel has a single sender and this stream stops
            // after its first rejection. Waking the receiver lets the host send
            // the intended close frame instead of handing invalid input to the engine.
            if let Err(error) = this.close_tx.try_send(reason) {
                tracing::debug!(
                    ?error,
                    "GraphQL WebSocket admission close signal could not be queued"
                );
            }
            return std::task::Poll::Pending;
        }
        std::task::Poll::Ready(Some(text))
    }
}

#[derive(Default)]
struct WsOperationTracker {
    active: std::collections::HashSet<String>,
    cancelling: std::collections::HashSet<String>,
}

impl WsOperationTracker {
    fn observe_client_message(&mut self, text: &str) -> Result<(), WsCloseReason> {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
            return Ok(());
        };
        let message_type = value.get("type").and_then(serde_json::Value::as_str);
        if matches!(message_type, Some("stop" | "complete")) {
            if let Some(id) = value.get("id").and_then(serde_json::Value::as_str)
                && self.active.contains(id)
            {
                self.cancelling.insert(id.to_string());
            }
            return Ok(());
        }
        if !matches!(message_type, Some("start" | "subscribe")) {
            return Ok(());
        }
        let id = value
            .get("id")
            .and_then(serde_json::Value::as_str)
            .filter(|id| !id.is_empty() && id.len() <= WS_MAX_OPERATION_ID_LEN)
            .ok_or(WsCloseReason {
                code: WS_CLOSE_INVALID_OPERATION,
                message: WS_INVALID_OPERATION_REASON,
            })?;
        if self.active.contains(id) {
            return Err(WsCloseReason {
                code: WS_CLOSE_DUPLICATE_OPERATION,
                message: WS_DUPLICATE_OPERATION_REASON,
            });
        }
        if self.active.len() >= WS_MAX_ACTIVE_OPERATIONS {
            return Err(WsCloseReason {
                code: WS_CLOSE_TOO_MANY_OPERATIONS,
                message: WS_TOO_MANY_OPERATIONS_REASON,
            });
        }
        self.active.insert(id.to_string());
        Ok(())
    }

    /// Release the engine's completed operation and report whether the
    /// completion was caused by a client cancellation.
    fn release(&mut self, id: &str) -> bool {
        self.active.remove(id);
        self.cancelling.remove(id)
    }
}

fn ws_should_forward_text(
    protocol: WebSocketProtocols,
    text: &str,
    operations: &mut WsOperationTracker,
) -> bool {
    let Some(id) = ws_server_operation_message_id(text) else {
        return true;
    };

    if ws_server_terminal_id(text).is_some() {
        let cancelled_by_client = operations.release(&id);
        // graphql-transport-ws treats client completion as final; echoing the
        // engine's completion may be attributed to a new operation reusing the id.
        // The legacy subscriptions-transport-ws protocol expects this response.
        return !(cancelled_by_client && protocol == WebSocketProtocols::GraphQLWS);
    }

    // A payload already queued by the engine can race with a client stop/complete.
    // Do not deliver that stale payload after cancellation has been observed.
    !operations.cancelling.contains(&id)
}

fn ws_server_operation_message_id(text: &str) -> Option<String> {
    let value = serde_json::from_str::<serde_json::Value>(text).ok()?;
    if !matches!(
        value.get("type").and_then(serde_json::Value::as_str),
        Some("next" | "data" | "complete" | "error")
    ) {
        return None;
    }
    value
        .get("id")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
}

fn ws_server_terminal_id(text: &str) -> Option<String> {
    let value = serde_json::from_str::<serde_json::Value>(text).ok()?;
    if !matches!(
        value.get("type").and_then(serde_json::Value::as_str),
        Some("complete" | "error")
    ) {
        return None;
    }
    value
        .get("id")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
}

/// Keep authorization, durable channel and the selected locale owner snapshot in one publication.
struct WsConnectionLease {
    auth: WebSocketAuthLease,
    channel_generation: u64,
    locale_policy: crate::middleware::locale::WsLocalePolicyLease,
    scope: OwnedRbacRequestScope,
}

impl WsConnectionLease {
    fn remaining(&self) -> Duration {
        if self.scope.is_valid() {
            self.auth.remaining()
        } else {
            Duration::ZERO
        }
    }

    fn ensure_local_authority(&self, auth_runtime: &ServerAuthRuntime) -> Result<(), ()> {
        if !self.scope.is_valid()
            || self.auth.ensure_local_authority(auth_runtime).is_err()
            || !self
                .locale_policy
                .is_current_locally(auth_runtime.runtime_ctx())
            || !self.scope.is_valid()
        {
            self.scope.invalidate();
            return Err(());
        }
        Ok(())
    }

    async fn revalidate(&self, auth_runtime: &ServerAuthRuntime) -> Result<(), ()> {
        let result = async {
            if !self.scope.is_valid() {
                return Err(());
            }
            let observed = self.auth.revalidate(auth_runtime).await.map_err(|_| ())?;
            if !self.scope.matches_valid(&observed) {
                return Err(());
            }
            require_ws_channel_generation(
                auth_runtime.runtime_ctx().db(),
                self.channel_generation,
                self.remaining(),
            )
            .await?;
            self.locale_policy
                .revalidate(auth_runtime.runtime_ctx(), self.remaining())
                .await?;
            // A slow generation lookup cannot extend the credential lifetime
            // or revive locally revoked authority.
            self.ensure_local_authority(auth_runtime)
        }
        .await;
        if result.is_err() {
            self.scope.invalidate();
        }
        result
    }
}

async fn require_ws_channel_generation(
    db: &sea_orm::DatabaseConnection,
    expected: u64,
    remaining: Duration,
) -> Result<(), ()> {
    let budget = remaining.min(WS_CHANNEL_GENERATION_TIMEOUT);
    if budget.is_zero() {
        return Err(());
    }
    let generation = tokio::time::timeout(
        budget,
        rustok_channel::read_resolution_invalidation_generation(db),
    )
    .await
    .map_err(|_| ())?
    .map_err(|_| ())?;
    if generation != expected {
        return Err(());
    }
    Ok(())
}

/// Build the minimal request-header context consumed by GraphQL security extensions.
///
/// HTTP GraphQL requests carry the ingress header map. WebSocket operations do not,
/// so preserve only the client IP resolved by the same trusted-proxy policy used by
/// the WebSocket operation budget. Never copy raw handshake headers (credentials,
/// cookies or retry proofs) into every operation's GraphQL context.
fn auth_graphql_rate_limit_headers(rate_limit_key: &str) -> HeaderMap {
    let Some(raw_ip) = rate_limit_key.strip_prefix("ip:") else {
        return HeaderMap::new();
    };
    if raw_ip == "unknown" {
        return HeaderMap::new();
    }
    let Ok(ip) = raw_ip.parse::<IpAddr>() else {
        return HeaderMap::new();
    };
    let Ok(value) = HeaderValue::try_from(ip.to_string()) else {
        return HeaderMap::new();
    };

    let mut headers = HeaderMap::new();
    headers.insert(HeaderName::from_static(TRUSTED_CLIENT_IP_HEADER), value);
    headers
}

async fn build_ws_connection_data(
    runtime_ctx: ServerRuntimeContext,
    auth_runtime: ServerAuthRuntime,
    registry: ModuleRegistry,
    headers: HeaderMap,
    query: Option<String>,
    peer_ip: Option<IpAddr>,
    auth_lease: Arc<OnceLock<WsConnectionLease>>,
    payload: serde_json::Value,
) -> async_graphql::Result<Data> {
    let payload: GraphqlWsInitPayload = serde_json::from_value(payload)
        .map_err(|_| async_graphql::Error::new("Invalid connection_init payload"))?;
    let tenant_slug = payload
        .tenant_slug
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| async_graphql::Error::new("connection_init.tenantSlug is required"))?;
    let token = payload
        .token
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| async_graphql::Error::new("connection_init.token is required"))?;

    let tenant_ctx = tenant::resolve_tenant_context_by_slug(&runtime_ctx, &tenant_slug)
        .await
        .map_err(|error| {
            tracing::warn!(
                failure_code = "graphql_ws_tenant_resolution_failed",
                "GraphQL WebSocket tenant resolution failed"
            );
            async_graphql::Error::new(error.client_message())
        })?;
    let access_token = strip_ws_bearer_scheme(token.trim()).to_string();
    let current_user =
        resolve_current_user_from_access_token(&auth_runtime, tenant_ctx.id, &access_token)
            .await
            .map_err(|(_, message)| async_graphql::Error::new(message))?;

    let request_scope =
        RbacRequestScope::authenticated(&current_user, current_user.access_token_expires_at);

    // Resolve Channel from the normalized request preference, not from an
    // unrelated authoring policy. Only the selected authority is read below.
    let preferences =
        rustok_api::locale::RuntimeLocalePreferences::explicit(payload.locale.as_deref());
    let channel_facts = crate::middleware::channel::build_request_facts_for_context(
        tenant_ctx.id,
        &headers,
        query.as_deref(),
        peer_ip,
        runtime_ctx.settings(),
        current_user.oauth_app_id(),
        crate::middleware::channel::ChannelRequestLocales {
            effective: preferences.preferred_locale().map(str::to_owned),
            fallback: Some(rustok_api::PLATFORM_FALLBACK_LOCALE.to_owned()),
        },
    )
    .map_err(|status| {
        if status == StatusCode::BAD_REQUEST {
            async_graphql::Error::new("Invalid channel selector")
        } else {
            async_graphql::Error::new("Channel resolution failed")
        }
    })?;
    let (channel, channel_generation) =
        crate::middleware::channel::resolve_durable_channel_context(&runtime_ctx, channel_facts)
            .await
            .map_err(|_| async_graphql::Error::new("Channel resolution failed"))?;
    ensure_ws_channel_tenant(channel.as_ref(), tenant_ctx.id)?;
    let (locale, site_locales, locale_policy) = if let Some(selected) = channel.as_ref()
        && !(current_user.principal_kind.is_direct_user()
            && selected.resolution_source == rustok_api::ChannelResolutionSource::Default)
    {
        crate::middleware::locale::resolve_ws_channel_locale_policy(
            &runtime_ctx,
            selected,
            &preferences,
        )
        .await
        .map_err(|_| async_graphql::Error::new("Channel language policy unavailable"))?
    } else {
        resolve_ws_locale(&runtime_ctx, &tenant_ctx, payload.locale.as_deref()).await?
    };
    let channel_language = locale_policy.channel_projection().cloned();

    let mut tenant_ctx = tenant_ctx;
    tenant_ctx.default_locale = site_locales.default_locale().to_owned();

    let lease = WsConnectionLease {
        auth: WebSocketAuthLease::new(access_token, &current_user),
        channel_generation,
        locale_policy,
        scope: OwnedRbacRequestScope::new(request_scope.clone()),
    };
    lease.revalidate(&auth_runtime).await.map_err(|_| {
        async_graphql::Error::new("WebSocket authority changed during initialization")
    })?;
    auth_lease
        .set(lease)
        .map_err(|_| async_graphql::Error::new("RBAC connection scope was already initialized"))?;
    let principal_context = AuthPrincipalContext::new(current_user.principal_kind);
    let auth_ctx = AuthContext {
        user_id: current_user.user.id,
        session_id: current_user.session_id,
        tenant_id: current_user.user.tenant_id,
        permissions: graphql_permissions(current_user.permissions),
        client_id: current_user.client_id,
        scopes: current_user.scopes,
        grant_type: current_user.grant_type,
    };

    let request_context = RequestContext {
        tenant_id: tenant_ctx.id,
        user_id: Some(current_user.user.id),
        channel_id: channel.as_ref().map(|channel| channel.id),
        channel_slug: channel.as_ref().map(|channel| channel.slug.clone()),
        channel_resolution_source: channel
            .as_ref()
            .map(|channel| channel.resolution_source.clone()),
        locale: locale.clone(),
        correlation_id: uuid::Uuid::new_v4().to_string(),
    };
    let mut data = Data::default();
    let auth_rate_limit_key = rate_limit_ip_key(
        &headers,
        peer_ip,
        &runtime_ctx.settings().runtime.request_trust,
    );
    data.insert(auth_graphql_rate_limit_headers(&auth_rate_limit_key));
    data.insert(runtime_ctx.db_clone());
    data.insert(runtime_ctx);
    data.insert(registry);
    // Match HTTP: the system-message enum is a rendering projection only.
    data.insert(Locale::parse(&locale).unwrap_or_default());
    data.insert(site_locales);
    if let Some(proof) = channel_language {
        data.insert(proof);
    }
    data.insert(request_context);
    data.insert(tenant_ctx);
    data.insert(auth_ctx);
    data.insert(principal_context);
    data.insert(request_scope);
    if let Some(channel) = channel {
        data.insert(channel);
    }
    Ok(data)
}

fn ensure_ws_channel_tenant(
    channel: Option<&ChannelContext>,
    tenant_id: uuid::Uuid,
) -> async_graphql::Result<()> {
    if let Some(channel) = channel
        && channel.tenant_id != tenant_id
    {
        return Err(async_graphql::Error::new(
            "connection_init channel does not belong to the resolved tenant",
        ));
    }
    Ok(())
}

async fn resolve_ws_locale(
    runtime_ctx: &ServerRuntimeContext,
    tenant_ctx: &TenantContext,
    requested_locale: Option<&str>,
) -> Result<
    (
        String,
        rustok_api::SiteLocaleAdmission,
        crate::middleware::locale::WsLocalePolicyLease,
    ),
    async_graphql::Error,
> {
    crate::middleware::locale::resolve_ws_locale_policy(
        runtime_ctx,
        tenant_ctx.id,
        &rustok_api::locale::RuntimeLocalePreferences::explicit(requested_locale),
    )
    .await
    .map_err(|_| async_graphql::Error::new("Tenant locale policy unavailable"))
}

pub(crate) const GRAPHQL_HTTP_PATH: &str = "/api/graphql";
pub(crate) const GRAPHQL_WS_PATH: &str = "/api/graphql/ws";

pub fn router() -> crate::routes::ServerRouter {
    axum::Router::new()
        .route(
            GRAPHQL_HTTP_PATH,
            get(graphql_playground).post(graphql_handler),
        )
        .route("/api/graphql/schema.graphql", get(graphql_schema_sdl))
        .route(GRAPHQL_WS_PATH, get(graphql_ws_handler))
}

#[cfg(test)]
#[path = "graphql_ws_channel_locale_tests.rs"]
mod ws_channel_locale_tests;

#[cfg(test)]
mod tests {
    use super::{
        CspNonce, GRAPHQL_HTTP_PATH, GraphQLPlaygroundConfig, WS_CONNECTION_INIT_TIMEOUT,
        WS_CONNECTION_INIT_TIMEOUT_CLOSE, WS_CONNECTION_INIT_TIMEOUT_REASON,
        WS_INCOMING_QUEUE_CAPACITY, WS_MAX_FRAME_SIZE, WS_MAX_MESSAGE_SIZE, graphql_http_response,
        graphql_permissions, graphql_playground, nonce_graphql_playground_html,
    };
    use crate::{
        common::settings::{RequestTrustSettings, RustokSettings},
        middleware::tenant,
        services::server_runtime_context::ServerRuntimeContext,
    };
    use async_graphql::http::WebSocketProtocols;
    use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
    use rustok_api::{Permission, Resource};
    use rustok_cache::CacheService;
    use rustok_migrations::SqliteTestMigrator as Migrator;
    use sea_orm::{ActiveModelTrait, Set};
    use serial_test::serial;
    use std::net::IpAddr;

    #[test]
    fn websocket_auth_rate_limit_context_uses_only_the_resolved_client_ip() {
        let mut handshake_headers = HeaderMap::new();
        // A caller-supplied copy of the internal header must not become authority.
        handshake_headers.insert(
            super::TRUSTED_CLIENT_IP_HEADER,
            HeaderValue::from_static("198.51.100.66"),
        );
        let rate_limit_key = super::rate_limit_ip_key(
            &handshake_headers,
            Some(IpAddr::from([203, 0, 113, 7])),
            &RequestTrustSettings::default(),
        );

        let auth_headers = super::auth_graphql_rate_limit_headers(&rate_limit_key);
        assert_eq!(auth_headers.len(), 1);
        assert_eq!(
            auth_headers
                .get(super::TRUSTED_CLIENT_IP_HEADER)
                .and_then(|value| value.to_str().ok()),
            Some("203.0.113.7")
        );
        assert!(
            super::auth_graphql_rate_limit_headers("ip:unknown").is_empty(),
            "an unresolved client identity must retain the explicit unknown bucket"
        );
    }

    #[test]
    fn graphql_http_admission_rejects_missing_or_partial_authority() {
        let tenant = uuid::Uuid::new_v4();
        let auth = super::AuthContext {
            user_id: uuid::Uuid::new_v4(),
            session_id: uuid::Uuid::new_v4(),
            tenant_id: tenant,
            permissions: vec![Permission::USERS_READ],
            client_id: None,
            scopes: vec![],
            grant_type: "direct".into(),
        };
        let principal = super::AuthPrincipalContext::new(rustok_api::AuthPrincipalKind::DirectUser);
        assert!(
            super::bind_http_graphql_admission(tenant, false, None, None, None)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            super::bind_http_graphql_admission(tenant, true, None, None, None).unwrap_err(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            super::bind_http_graphql_admission(
                tenant,
                false,
                None,
                Some(auth.clone()),
                Some(principal),
            )
            .unwrap_err(),
            StatusCode::UNAUTHORIZED
        );
        let scope = super::RbacRequestScope::new(
            tenant,
            auth.user_id,
            auth.permissions.clone(),
            rustok_core::UserRole::Admin,
        );
        assert_eq!(
            super::bind_http_graphql_admission(
                uuid::Uuid::new_v4(),
                true,
                Some(super::AdmittedHttpRbacScope(scope)),
                Some(auth),
                Some(principal),
            )
            .unwrap_err(),
            StatusCode::FORBIDDEN
        );
    }

    #[test]
    fn graphql_playground_html_nonces_inline_bootstrap_and_uses_https_cdn() {
        let source = async_graphql::http::playground_source(
            GraphQLPlaygroundConfig::new(GRAPHQL_HTTP_PATH)
                .subscription_endpoint("/api/graphql/ws"),
        );
        let html = nonce_graphql_playground_html(&source, "test-nonce")
            .expect("known async-graphql Playground template");

        assert_eq!(
            html.matches("<script type=\"text/javascript\" nonce=\"test-nonce\">")
                .count(),
            1
        );
        assert!(!html.contains("<script type=\"text/javascript\">"));
        assert!(!html.contains("//cdn.jsdelivr.net/"));
        assert!(html.contains("https://cdn.jsdelivr.net/"));
        assert!(html.contains("https://fonts.googleapis.com"));
    }

    #[test]
    fn graphql_playground_template_changes_fail_closed() {
        assert!(nonce_graphql_playground_html("<html></html>", "test-nonce").is_none());
    }

    #[tokio::test]
    async fn graphql_playground_is_dev_only_no_store_and_requires_nonce() {
        if crate::common::settings::is_production_security_mode() {
            let response = graphql_playground(None).await;
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            assert_eq!(
                response
                    .headers()
                    .get(header::CACHE_CONTROL)
                    .and_then(|value| value.to_str().ok()),
                Some("no-store")
            );
            return;
        }

        let missing_nonce = graphql_playground(None).await;
        assert_eq!(missing_nonce.status(), StatusCode::INTERNAL_SERVER_ERROR);

        let response = graphql_playground(Some(axum::Extension(CspNonce::generate()))).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get(header::CACHE_CONTROL)
                .and_then(|value| value.to_str().ok()),
            Some("no-store")
        );
    }

    #[test]
    fn persisted_query_telemetry_accepts_only_sha256_hex_identifiers() {
        let valid = serde_json::json!({
            "persistedQuery": {
                "version": 1,
                "sha256Hash": "a".repeat(64),
            }
        });
        let request = async_graphql::Request::new("{ __typename }");
        let mut request = request;
        request.extensions = async_graphql::Extensions::default();
        request.extensions.insert(
            "persistedQuery".to_string(),
            async_graphql::Value::from_json(valid["persistedQuery"].clone()).expect("json value"),
        );

        assert_eq!(
            super::persisted_query_hash(&request),
            Some("a".repeat(64).as_str())
        );

        let mut request = async_graphql::Request::new("{ __typename }");
        request.extensions = async_graphql::Extensions::default();
        request.extensions.insert(
            "persistedQuery".to_string(),
            async_graphql::Value::from_json(serde_json::json!({
                "version": 1,
                "sha256Hash": "b".repeat(65)
            }))
            .expect("json value"),
        );
        assert!(super::persisted_query_hash(&request).is_none());
    }

    #[test]
    fn graphql_ws_protocols_are_not_defaulted_without_negotiation() {
        let protocols = async_graphql::http::ALL_WEBSOCKET_PROTOCOLS;
        assert!(
            protocols
                .iter()
                .all(|protocol| protocol.parse::<WebSocketProtocols>().is_ok()),
            "all advertised GraphQL websocket protocols must be parseable"
        );
    }

    #[tokio::test]
    async fn websocket_generation_revalidation_rejects_drift_and_missing_authority() {
        use sea_orm::ConnectionTrait;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE channel_resolution_invalidation_state (scope TEXT PRIMARY KEY, generation BIGINT NOT NULL)",
        ).await.unwrap();
        db.execute_unprepared(
            "INSERT INTO channel_resolution_invalidation_state (scope, generation) VALUES ('resolution', 7)",
        ).await.unwrap();
        let budget = std::time::Duration::from_secs(2);
        assert!(
            super::require_ws_channel_generation(&db, 7, budget)
                .await
                .is_ok()
        );
        assert!(
            super::require_ws_channel_generation(&db, 7, std::time::Duration::ZERO)
                .await
                .is_err()
        );
        db.execute_unprepared("UPDATE channel_resolution_invalidation_state SET generation = 9")
            .await
            .unwrap();
        assert!(
            super::require_ws_channel_generation(&db, 7, budget)
                .await
                .is_err()
        );
        assert!(
            super::require_ws_channel_generation(&db, 9, budget)
                .await
                .is_ok()
        );
        db.execute_unprepared("DELETE FROM channel_resolution_invalidation_state")
            .await
            .unwrap();
        assert!(
            super::require_ws_channel_generation(&db, 9, budget)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn websocket_operations_share_ip_budget_across_connections_and_protocols() {
        use crate::middleware::rate_limit::{RateLimitConfig, RateLimiter};
        use std::sync::Arc;
        let limiter = Arc::new(RateLimiter::new_with_namespace(
            RateLimitConfig::new(3, 60),
            "api",
        ));
        let key = "ip:192.0.2.1".to_string();
        let first = super::WsOperationBudget {
            limiter: Some(limiter.clone()),
            key: key.clone(),
        };
        let second = super::WsOperationBudget {
            limiter: Some(limiter.clone()),
            key: key.clone(),
        };

        // One ordinary IP-only HTTP API request consumes the same counter.
        limiter.check_rate_limit(&key).await.unwrap();
        first
            .admit(r#"{"type":"subscribe","id":"a"}"#)
            .await
            .unwrap();
        first
            .admit(r#"{"type":"complete","id":"a"}"#)
            .await
            .unwrap();
        second.admit(r#"{"type":"start","id":"b"}"#).await.unwrap();
        let denied = second
            .admit(r#"{"type":"subscribe","id":"c"}"#)
            .await
            .unwrap_err();
        assert_eq!(denied.code, super::WS_CLOSE_TOO_MANY_OPERATIONS);
        assert_eq!(denied.message, super::WS_RATE_LIMIT_REASON);
        first.admit(r#"{"type":"stop","id":"b"}"#).await.unwrap();
        first.admit(r#"{"type":"ping"}"#).await.unwrap();
    }

    #[tokio::test]
    async fn websocket_operation_budget_ignores_spoofed_identity_and_honors_disabled_policy() {
        use crate::middleware::rate_limit::{RateLimitConfig, RateLimiter, rate_limit_ip_key};
        use std::sync::Arc;
        let mut headers = HeaderMap::new();
        headers.insert("x-rustok-trusted-client-ip", "203.0.113.1".parse().unwrap());
        headers.insert("x-forwarded-for", "203.0.113.2".parse().unwrap());
        let key = rate_limit_ip_key(
            &headers,
            Some("192.0.2.1".parse().unwrap()),
            &Default::default(),
        );
        assert_eq!(key, "ip:192.0.2.1");
        let budget = super::WsOperationBudget {
            limiter: Some(Arc::new(RateLimiter::new_with_namespace(
                RateLimitConfig::disabled(),
                "api",
            ))),
            key,
        };
        for _ in 0..4 {
            budget.admit(r#"{"type":"start","id":"a"}"#).await.unwrap();
        }
    }

    #[test]
    fn graphql_ws_transport_limits_are_bounded() {
        assert_eq!(WS_MAX_MESSAGE_SIZE, 256 * 1024);
        assert_eq!(WS_MAX_FRAME_SIZE, 256 * 1024);
        assert_eq!(WS_INCOMING_QUEUE_CAPACITY, 32);
        assert_eq!(super::WS_MAX_ACTIVE_OPERATIONS, 32);
        assert_eq!(super::WS_MAX_OPERATION_ID_LEN, 128);
        assert_eq!(
            super::WS_AUTH_REVALIDATION_INTERVAL,
            std::time::Duration::from_secs(30)
        );
    }

    #[test]
    fn graphql_ws_operation_tracker_bounds_active_ids_and_rejects_duplicates() {
        let mut tracker = super::WsOperationTracker::default();
        for index in 0..super::WS_MAX_ACTIVE_OPERATIONS {
            let message = serde_json::json!({ "type": "subscribe", "id": index.to_string() });
            tracker
                .observe_client_message(&message.to_string())
                .expect("operation within cap");
        }

        let duplicate = serde_json::json!({ "type": "subscribe", "id": "0" }).to_string();
        let error = tracker
            .observe_client_message(&duplicate)
            .expect_err("duplicate operation id must be rejected");
        assert_eq!(error.code, super::WS_CLOSE_DUPLICATE_OPERATION);

        let overflow = serde_json::json!({ "type": "start", "id": "overflow" }).to_string();
        let error = tracker
            .observe_client_message(&overflow)
            .expect_err("operation cap must be enforced");
        assert_eq!(error.code, super::WS_CLOSE_TOO_MANY_OPERATIONS);

        tracker.release("0");
        tracker
            .observe_client_message(&overflow)
            .expect("released slot is reusable");
    }

    #[test]
    fn graphql_ws_operation_tracker_validates_ids_and_ignores_non_start_messages() {
        let mut tracker = super::WsOperationTracker::default();
        for message in [
            serde_json::json!({ "type": "connection_init" }).to_string(),
            serde_json::json!({ "type": "ping" }).to_string(),
            "not json".to_string(),
        ] {
            tracker
                .observe_client_message(&message)
                .expect("non-start messages are forwarded to the protocol engine");
        }

        let missing_id = serde_json::json!({ "type": "subscribe" }).to_string();
        assert_eq!(
            tracker
                .observe_client_message(&missing_id)
                .expect_err("missing id")
                .code,
            super::WS_CLOSE_INVALID_OPERATION
        );
        let long_id = serde_json::json!({
            "type": "start",
            "id": "a".repeat(super::WS_MAX_OPERATION_ID_LEN + 1),
        })
        .to_string();
        assert_eq!(
            tracker
                .observe_client_message(&long_id)
                .expect_err("long id")
                .code,
            super::WS_CLOSE_INVALID_OPERATION
        );
    }

    #[test]
    fn graphql_ws_server_complete_releases_operation_slot() {
        let complete = serde_json::json!({ "type": "complete", "id": "op-1" }).to_string();
        assert_eq!(
            super::ws_server_terminal_id(&complete),
            Some("op-1".to_string())
        );
        let next = serde_json::json!({ "type": "next", "id": "op-1" }).to_string();
        assert_eq!(super::ws_server_terminal_id(&next), None);

        let mut tracker = super::WsOperationTracker::default();
        let start = serde_json::json!({ "type": "subscribe", "id": "op-1" }).to_string();
        tracker.observe_client_message(&start).expect("start");
        if let Some(id) = super::ws_server_terminal_id(&complete) {
            tracker.release(&id);
        }
        tracker
            .observe_client_message(&start)
            .expect("id is reusable after complete");
    }

    #[test]
    fn graphql_ws_server_error_releases_operation_slot() {
        let error = serde_json::json!({
            "type": "error",
            "id": "op-1",
            "payload": [{ "message": "resolver failed" }],
        })
        .to_string();
        assert_eq!(
            super::ws_server_terminal_id(&error),
            Some("op-1".to_string())
        );

        let mut tracker = super::WsOperationTracker::default();
        let start = serde_json::json!({ "type": "subscribe", "id": "op-1" }).to_string();
        tracker.observe_client_message(&start).expect("start");
        assert!(super::ws_should_forward_text(
            WebSocketProtocols::GraphQLWS,
            &error,
            &mut tracker,
        ));
        assert!(!tracker.active.contains("op-1"));
        tracker
            .observe_client_message(&start)
            .expect("id is reusable after terminal error");
    }

    #[test]
    fn graphql_ws_client_cancellation_error_is_protocol_specific() {
        for (protocol, start_type, stop_type, should_forward) in [
            (
                WebSocketProtocols::GraphQLWS,
                "subscribe",
                "complete",
                false,
            ),
            (
                WebSocketProtocols::SubscriptionsTransportWS,
                "start",
                "stop",
                true,
            ),
        ] {
            let mut tracker = super::WsOperationTracker::default();
            let start = serde_json::json!({ "type": start_type, "id": "op" }).to_string();
            let stop = serde_json::json!({ "type": stop_type, "id": "op" }).to_string();
            let error = serde_json::json!({
                "type": "error",
                "id": "op",
                "payload": [{ "message": "resolver failed" }],
            })
            .to_string();

            tracker.observe_client_message(&start).expect("start");
            tracker.observe_client_message(&stop).expect("stop");
            assert_eq!(
                super::ws_should_forward_text(protocol, &error, &mut tracker),
                should_forward
            );
            assert!(!tracker.active.contains("op"));
            assert!(tracker.cancelling.is_empty());
        }
    }

    #[test]
    fn graphql_ws_client_cancellation_completion_is_protocol_specific() {
        for (protocol, start, stop, forward_cancelled) in [
            (
                WebSocketProtocols::GraphQLWS,
                "subscribe",
                "complete",
                false,
            ),
            (
                WebSocketProtocols::SubscriptionsTransportWS,
                "start",
                "stop",
                true,
            ),
        ] {
            let mut tracker = super::WsOperationTracker::default();
            let start = serde_json::json!({"type": start, "id": "op"}).to_string();
            let stop = serde_json::json!({"type": stop, "id": "op"}).to_string();
            let complete = serde_json::json!({"type": "complete", "id": "op"}).to_string();
            let next = serde_json::json!({"type": "next", "id": "op"}).to_string();
            // Stopping an unknown ID must not mark a future operation as cancelled.
            tracker.observe_client_message(&stop).unwrap();
            tracker.observe_client_message(&start).unwrap();
            assert!(super::ws_should_forward_text(protocol, &next, &mut tracker));
            assert!(super::ws_should_forward_text(
                protocol,
                &complete,
                &mut tracker
            ));
            tracker.observe_client_message(&start).unwrap();
            tracker.observe_client_message(&stop).unwrap();
            assert_eq!(
                super::ws_should_forward_text(protocol, &complete, &mut tracker),
                forward_cancelled
            );
            tracker.observe_client_message(&start).unwrap();
            assert!(tracker.active.contains("op"));
            assert!(tracker.cancelling.is_empty());
        }
    }

    #[test]
    fn graphql_ws_client_cancellation_suppresses_late_operation_payloads() {
        for (protocol, start_type, stop_type, payload_type, forward_completion) in [
            (
                WebSocketProtocols::GraphQLWS,
                "subscribe",
                "complete",
                "next",
                false,
            ),
            (
                WebSocketProtocols::SubscriptionsTransportWS,
                "start",
                "stop",
                "data",
                true,
            ),
        ] {
            let mut tracker = super::WsOperationTracker::default();
            let start = serde_json::json!({ "type": start_type, "id": "op" }).to_string();
            let stop = serde_json::json!({ "type": stop_type, "id": "op" }).to_string();
            let payload = serde_json::json!({
                "type": payload_type,
                "id": "op",
                "payload": { "data": { "value": "stale" } },
            })
            .to_string();
            let complete = serde_json::json!({ "type": "complete", "id": "op" }).to_string();

            tracker.observe_client_message(&start).expect("start");
            tracker
                .observe_client_message(&stop)
                .expect("client cancellation");
            assert!(
                !super::ws_should_forward_text(protocol, &payload, &mut tracker),
                "queued operation payload must not be forwarded after cancellation"
            );
            assert!(tracker.active.contains("op"));
            assert!(tracker.cancelling.contains("op"));

            assert_eq!(
                super::ws_should_forward_text(protocol, &complete, &mut tracker),
                forward_completion
            );
            assert!(!tracker.active.contains("op"));
            assert!(tracker.cancelling.is_empty());
        }
    }

    #[tokio::test]
    async fn graphql_ws_admission_follows_protocol_cancellation_order() {
        use async_graphql::{EmptyMutation, Object, Schema, Subscription};
        use futures_util::StreamExt;
        use std::sync::{Arc, Mutex};
        use std::time::Duration;

        struct Query;
        #[Object]
        impl Query {
            async fn ping(&self) -> bool {
                true
            }
        }
        struct Subscriptions;
        #[Subscription]
        impl Subscriptions {
            async fn pending_value(&self) -> impl futures_util::Stream<Item = i32> {
                futures_util::stream::pending()
            }
        }

        for (protocol, start, stop) in [
            (WebSocketProtocols::GraphQLWS, "subscribe", "complete"),
            (
                WebSocketProtocols::SubscriptionsTransportWS,
                "start",
                "stop",
            ),
        ] {
            let schema = Schema::build(Query, EmptyMutation, Subscriptions).finish();
            let (incoming_tx, incoming_rx) = tokio::sync::mpsc::channel(128);
            let (close_tx, mut close_rx) = tokio::sync::mpsc::channel(1);
            let operations = Arc::new(Mutex::new(super::WsOperationTracker::default()));
            let incoming =
                super::WsAdmissionStream::new(incoming_rx, Arc::clone(&operations), close_tx);
            let mut stream = async_graphql::http::WebSocket::new(schema, incoming, protocol);
            incoming_tx
                .send(serde_json::json!({"type": "connection_init"}).to_string())
                .await
                .unwrap();
            let ack = tokio::time::timeout(Duration::from_secs(2), stream.next())
                .await
                .unwrap();
            assert!(
                matches!(ack, Some(async_graphql::http::WsMessage::Text(text)) if text.contains("connection_ack"))
            );

            // All input is queued before the protocol stream is polled. Every
            // cancellation must complete before the next id is admitted.
            for index in 0..40 {
                let id = format!("op-{index}");
                incoming_tx.send(serde_json::json!({"type": start, "id": id, "payload": {"query": "subscription { pendingValue }"}}).to_string()).await.unwrap();
                incoming_tx
                    .send(serde_json::json!({"type": stop, "id": id}).to_string())
                    .await
                    .unwrap();
            }
            for index in 0..40 {
                let message = tokio::time::timeout(Duration::from_secs(2), stream.next())
                    .await
                    .unwrap();
                let Some(async_graphql::http::WsMessage::Text(text)) = message else {
                    panic!("expected completion")
                };
                let id = super::ws_server_terminal_id(&text).expect("complete message");
                assert_eq!(id, format!("op-{index}"));
                assert_eq!(
                    super::ws_should_forward_text(protocol, &text, &mut operations.lock().unwrap()),
                    protocol == WebSocketProtocols::SubscriptionsTransportWS
                );
            }
            assert!(close_rx.try_recv().is_err());

            // A natural completion may race an already queued cancellation.
            // Once its completion has been observed, a redundant stop must not
            // prevent another operation from reusing that id.
            incoming_tx.send(serde_json::json!({"type": start, "id": "natural", "payload": {"query": "{ ping }"}}).to_string()).await.unwrap();
            let response = tokio::time::timeout(Duration::from_secs(2), stream.next())
                .await
                .unwrap();
            assert!(
                matches!(response, Some(async_graphql::http::WsMessage::Text(text)) if !text.contains("complete"))
            );
            let completion = tokio::time::timeout(Duration::from_secs(2), stream.next())
                .await
                .unwrap();
            let Some(async_graphql::http::WsMessage::Text(text)) = completion else {
                panic!("expected natural completion")
            };
            let id = super::ws_server_terminal_id(&text).unwrap();
            assert_eq!(id, "natural");
            assert!(super::ws_should_forward_text(
                protocol,
                &text,
                &mut operations.lock().unwrap()
            ));
            incoming_tx
                .send(serde_json::json!({"type": stop, "id": "natural"}).to_string())
                .await
                .unwrap();
            incoming_tx.send(serde_json::json!({"type": start, "id": "natural", "payload": {"query": "{ ping }"}}).to_string()).await.unwrap();
            let response = tokio::time::timeout(Duration::from_secs(2), stream.next())
                .await
                .unwrap();
            assert!(
                matches!(response, Some(async_graphql::http::WsMessage::Text(text)) if !text.contains("complete"))
            );
            let completion = tokio::time::timeout(Duration::from_secs(2), stream.next())
                .await
                .unwrap();
            let Some(async_graphql::http::WsMessage::Text(text)) = completion else {
                panic!("expected reused natural completion")
            };
            let id = super::ws_server_terminal_id(&text).unwrap();
            assert_eq!(id, "natural");
            assert!(super::ws_should_forward_text(
                protocol,
                &text,
                &mut operations.lock().unwrap()
            ));

            // Cancel between the query's response and its natural completion,
            // then reuse the id before the engine processes that cancellation.
            let race_query =
                serde_json::json!({"type": start, "id": "race", "payload": {"query": "{ ping }"}})
                    .to_string();
            incoming_tx.send(race_query.clone()).await.unwrap();
            let response = tokio::time::timeout(Duration::from_secs(2), stream.next())
                .await
                .unwrap();
            assert!(
                matches!(response, Some(async_graphql::http::WsMessage::Text(text)) if !text.contains("complete"))
            );
            incoming_tx
                .send(serde_json::json!({"type": stop, "id": "race"}).to_string())
                .await
                .unwrap();
            incoming_tx.send(race_query).await.unwrap();
            let completion = tokio::time::timeout(Duration::from_secs(2), stream.next())
                .await
                .unwrap();
            let Some(async_graphql::http::WsMessage::Text(text)) = completion else {
                panic!("expected cancelled completion")
            };
            let id = super::ws_server_terminal_id(&text).unwrap();
            assert_eq!(id, "race");
            assert_eq!(
                super::ws_should_forward_text(protocol, &text, &mut operations.lock().unwrap()),
                protocol == WebSocketProtocols::SubscriptionsTransportWS
            );
            let response = tokio::time::timeout(Duration::from_secs(2), stream.next())
                .await
                .unwrap();
            assert!(
                matches!(response, Some(async_graphql::http::WsMessage::Text(text)) if !text.contains("complete"))
            );
            let completion = tokio::time::timeout(Duration::from_secs(2), stream.next())
                .await
                .unwrap();
            let Some(async_graphql::http::WsMessage::Text(text)) = completion else {
                panic!("expected reused race completion")
            };
            let id = super::ws_server_terminal_id(&text).unwrap();
            assert_eq!(id, "race");
            assert!(super::ws_should_forward_text(
                protocol,
                &text,
                &mut operations.lock().unwrap()
            ));

            let start_message = serde_json::json!({"type": start, "id": "reused", "payload": {"query": "subscription { pendingValue }"}}).to_string();
            let stop_message = serde_json::json!({"type": stop, "id": "reused"}).to_string();
            incoming_tx.send(start_message.clone()).await.unwrap();
            incoming_tx.send(stop_message.clone()).await.unwrap();
            incoming_tx.send(start_message.clone()).await.unwrap();
            let old = tokio::time::timeout(Duration::from_secs(2), stream.next())
                .await
                .unwrap();
            let Some(async_graphql::http::WsMessage::Text(text)) = old else {
                panic!("expected old completion")
            };
            let id = super::ws_server_terminal_id(&text).unwrap();
            assert_eq!(id, "reused");
            assert_eq!(
                super::ws_should_forward_text(protocol, &text, &mut operations.lock().unwrap()),
                protocol == WebSocketProtocols::SubscriptionsTransportWS
            );
            // Polling again admits the replacement subscription; the old
            // completion has already been accounted for, so it remains active.
            assert!(
                tokio::time::timeout(Duration::from_millis(20), stream.next())
                    .await
                    .is_err()
            );
            assert!(operations.lock().unwrap().active.contains("reused"));
            assert!(close_rx.try_recv().is_err());
            incoming_tx.send(start_message).await.unwrap();
            let reason = tokio::time::timeout(Duration::from_secs(2), async {
                tokio::select! {
                    reason = close_rx.recv() => reason.expect("duplicate close reason"),
                    message = stream.next() => panic!("unexpected protocol output: {message:?}"),
                }
            })
            .await
            .unwrap();
            assert_eq!(reason.code, super::WS_CLOSE_DUPLICATE_OPERATION);
        }
    }

    #[tokio::test]
    async fn graphql_ws_admission_rejects_overflow_before_protocol_consumes_it() {
        use async_graphql::{EmptyMutation, Object, Schema, Subscription};
        use futures_util::StreamExt;
        use std::sync::{Arc, Mutex};
        use std::time::Duration;

        struct Query;
        #[Object]
        impl Query {
            async fn ping(&self) -> bool {
                true
            }
        }
        struct Subscriptions;
        #[Subscription]
        impl Subscriptions {
            async fn pending_value(&self) -> impl futures_util::Stream<Item = i32> {
                futures_util::stream::pending()
            }
        }
        for (protocol, start) in [
            (WebSocketProtocols::GraphQLWS, "subscribe"),
            (WebSocketProtocols::SubscriptionsTransportWS, "start"),
        ] {
            let schema = Schema::build(Query, EmptyMutation, Subscriptions).finish();
            let (incoming_tx, incoming_rx) = tokio::sync::mpsc::channel(64);
            let (close_tx, mut close_rx) = tokio::sync::mpsc::channel(1);
            let operations = Arc::new(Mutex::new(super::WsOperationTracker::default()));
            let incoming =
                super::WsAdmissionStream::new(incoming_rx, Arc::clone(&operations), close_tx);
            let mut stream = async_graphql::http::WebSocket::new(schema, incoming, protocol);
            incoming_tx
                .send(serde_json::json!({"type": "connection_init"}).to_string())
                .await
                .unwrap();
            tokio::time::timeout(Duration::from_secs(2), stream.next())
                .await
                .unwrap()
                .expect("ack");
            for index in 0..=super::WS_MAX_ACTIVE_OPERATIONS {
                incoming_tx.send(serde_json::json!({"type": start, "id": index.to_string(), "payload": {"query": "subscription { pendingValue }"}}).to_string()).await.unwrap();
            }
            let reason = tokio::time::timeout(Duration::from_secs(2), async {
                tokio::select! {
                    reason = close_rx.recv() => reason.expect("overflow close reason"),
                    message = stream.next() => panic!("unexpected protocol output: {message:?}"),
                }
            })
            .await
            .unwrap();
            assert_eq!(reason.code, super::WS_CLOSE_TOO_MANY_OPERATIONS);
            let tracker = operations.lock().unwrap();
            assert_eq!(tracker.active.len(), super::WS_MAX_ACTIVE_OPERATIONS);
            assert!(
                !tracker
                    .active
                    .contains(&super::WS_MAX_ACTIVE_OPERATIONS.to_string())
            );
        }
    }

    #[tokio::test]
    async fn graphql_ws_slow_received_init_does_not_timeout_and_can_finish() {
        use async_graphql::{Data, EmptyMutation, EmptySubscription, Object, Schema};
        use futures_util::StreamExt;
        use std::sync::{Arc, OnceLock};
        use std::time::Duration;
        use tokio_stream::wrappers::ReceiverStream;

        struct Query;
        #[Object]
        impl Query {
            async fn ping(&self) -> bool {
                true
            }
        }

        let schema = Schema::build(Query, EmptyMutation, EmptySubscription).finish();
        let (incoming_tx, incoming_rx) = tokio::sync::mpsc::channel::<String>(1);
        incoming_tx
            .send(r#"{"type":"connection_init"}"#.to_string())
            .await
            .unwrap();
        let received = Arc::new(OnceLock::new());
        let received_for_init = Arc::clone(&received);
        let (finish_init, wait_for_init) = tokio::sync::oneshot::channel::<()>();
        let mut stream = async_graphql::http::WebSocket::new(
            schema,
            ReceiverStream::new(incoming_rx),
            WebSocketProtocols::GraphQLWS,
        )
        .on_connection_init(move |_| {
            received_for_init
                .set(())
                .expect("init callback called once");
            async move {
                wait_for_init.await.expect("initializer released");
                Ok(Data::default())
            }
        });
        let mut deadline = Box::pin(tokio::time::sleep(Duration::from_millis(20)));
        let timed_out = tokio::select! {
            biased;
            message = stream.next() => panic!("initializer must remain pending: {message:?}"),
            timed_out = super::connection_init_timed_out(deadline.as_mut(), &received) => timed_out,
        };
        assert!(
            !timed_out,
            "an accepted init must not time out during validation"
        );
        finish_init.send(()).unwrap();
        let message = tokio::time::timeout(Duration::from_secs(2), stream.next())
            .await
            .expect("initializer must resume after the deadline");
        assert!(
            matches!(message, Some(async_graphql::http::WsMessage::Text(text)) if text.contains("connection_ack"))
        );

        let absent = OnceLock::new();
        let mut deadline = Box::pin(tokio::time::sleep(Duration::from_millis(1)));
        assert!(super::connection_init_timed_out(deadline.as_mut(), &absent).await);
    }

    #[tokio::test]
    async fn graphql_ws_init_validation_is_bounded() {
        use std::time::Duration;

        let result = super::bounded_ws_connection_init(
            std::future::pending::<async_graphql::Result<async_graphql::Data>>(),
            Duration::from_millis(20),
        )
        .await;
        assert!(
            matches!(result, Err(error) if error.message == "Connection initialization timed out")
        );
        assert!(
            super::bounded_ws_connection_init(
                std::future::ready(Ok(async_graphql::Data::default())),
                Duration::from_secs(1),
            )
            .await
            .is_ok()
        );
    }

    #[tokio::test]
    async fn graphql_ws_send_is_bounded_by_expiry_and_backpressure() {
        use axum::extract::ws::Message;
        use std::convert::Infallible;
        use std::pin::Pin;
        use std::task::{Context, Poll};
        use std::time::Duration;

        struct BlockedSink;
        impl futures_util::Sink<Message> for BlockedSink {
            type Error = Infallible;

            fn poll_ready(
                self: Pin<&mut Self>,
                _: &mut Context<'_>,
            ) -> Poll<Result<(), Self::Error>> {
                Poll::Pending
            }
            fn start_send(self: Pin<&mut Self>, _: Message) -> Result<(), Self::Error> {
                panic!("a blocked sink cannot accept a message")
            }
            fn poll_flush(
                self: Pin<&mut Self>,
                _: &mut Context<'_>,
            ) -> Poll<Result<(), Self::Error>> {
                Poll::Pending
            }
            fn poll_close(
                self: Pin<&mut Self>,
                _: &mut Context<'_>,
            ) -> Poll<Result<(), Self::Error>> {
                Poll::Pending
            }
        }

        let mut ready = futures_util::sink::drain::<Message>();
        assert!(
            !super::send_ws_message(
                &mut ready,
                Message::Text("expired".into()),
                Some(Duration::ZERO),
            )
            .await
        );
        assert!(
            super::send_ws_message(
                &mut ready,
                Message::Text("valid".into()),
                Some(Duration::from_secs(1)),
            )
            .await
        );
        let mut blocked = BlockedSink;
        let bounded = tokio::time::timeout(
            Duration::from_secs(1),
            super::send_ws_message(
                &mut blocked,
                Message::Text("blocked".into()),
                Some(Duration::from_millis(20)),
            ),
        )
        .await
        .expect("send must not block indefinitely");
        assert!(!bounded);
    }

    #[test]
    fn graphql_ws_connection_init_wait_is_bounded_and_protocol_compliant() {
        assert_eq!(
            WS_CONNECTION_INIT_TIMEOUT,
            std::time::Duration::from_secs(10)
        );
        assert_eq!(WS_CONNECTION_INIT_TIMEOUT_CLOSE, 4408);
        assert_eq!(
            WS_CONNECTION_INIT_TIMEOUT_REASON,
            "Connection initialisation timeout"
        );
    }

    #[test]
    fn websocket_tenant_resolution_does_not_log_raw_slug_payload() {
        let source = include_str!("graphql.rs");
        let production_source = source.split("#[cfg(test)]").next().unwrap_or(source);
        let warn_pattern = format!("{}(tenant_slug", "tracing::warn!");
        let error_pattern = format!("{}(tenant_slug", "tracing::error!");
        let info_pattern = format!("{}(tenant_slug", "tracing::info!");
        let debug_pattern = format!("{}(tenant_slug", "tracing::debug!");
        assert!(!production_source.contains(&warn_pattern));
        assert!(!production_source.contains(&error_pattern));
        assert!(!production_source.contains(&info_pattern));
        assert!(!production_source.contains(&debug_pattern));
    }

    #[test]
    fn graphql_router_uses_the_canonical_http_path() {
        assert_eq!(GRAPHQL_HTTP_PATH, "/api/graphql");
    }

    #[test]
    fn graphql_json_rejection_messages_are_stable_and_non_internal() {
        assert_eq!(
            super::graphql_json_rejection_message(StatusCode::PAYLOAD_TOO_LARGE),
            "GraphQL request body is too large"
        );
        assert_eq!(
            super::graphql_json_rejection_message(StatusCode::BAD_REQUEST),
            "Invalid GraphQL JSON request"
        );
        assert_eq!(
            super::graphql_json_rejection_message(StatusCode::UNPROCESSABLE_ENTITY),
            "Invalid GraphQL JSON request"
        );
    }

    #[test]
    fn graphql_http_response_preserves_extension_headers() {
        let mut headers = HeaderMap::new();
        headers.insert(header::RETRY_AFTER, "23".parse().expect("valid header"));
        let graphql_response =
            async_graphql::Response::new(async_graphql::Value::Null).http_headers(headers);

        let http_response = graphql_http_response(graphql_response);

        assert_eq!(
            http_response
                .headers()
                .get(header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok()),
            Some("23")
        );
        assert_eq!(
            http_response
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok()),
            Some("application/json")
        );
    }

    #[tokio::test]
    #[serial]
    async fn graphql_ws_tenant_handshake_fails_closed() {
        let db = rustok_test_utils::db::setup_test_db_with_migrations::<Migrator>().await;
        let runtime = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        tenant::init_tenant_cache_infrastructure(&runtime, &CacheService::from_url(None))
            .await
            .expect("initialize tenant cache");

        let malformed = match tenant::resolve_tenant_context_by_slug(&runtime, "../../other").await
        {
            Ok(_) => panic!("malformed WebSocket tenant slug must be rejected"),
            Err(error) => error,
        };
        assert_eq!(malformed.client_message(), "Invalid tenant identifier");

        let unknown =
            match tenant::resolve_tenant_context_by_slug(&runtime, "missing-ws-tenant").await {
                Ok(_) => panic!("unknown WebSocket tenant must be rejected"),
                Err(error) => error,
            };
        assert_eq!(unknown.client_message(), "Tenant not found");

        let now = chrono::Utc::now();
        rustok_tenant::entities::tenant::ActiveModel {
            id: Set(uuid::Uuid::new_v4()),
            name: Set("Disabled WS tenant".to_string()),
            slug: Set("disabled-ws-tenant".to_string()),
            domain: Set(None),
            settings: Set(serde_json::json!({})),
            default_locale: Set("en".to_string()),
            is_active: Set(false),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        }
        .insert(&db)
        .await
        .expect("disabled tenant should insert");

        let disabled =
            match tenant::resolve_tenant_context_by_slug(&runtime, "disabled-ws-tenant").await {
                Ok(_) => panic!("disabled WebSocket tenant must be rejected"),
                Err(error) => error,
            };
        assert_eq!(disabled.client_message(), "Tenant is disabled");
    }

    #[test]
    fn websocket_auth_lease_is_published_after_fallible_locale_resolution() {
        let source = include_str!("graphql.rs");
        let locale_call = source
            .find("resolve_ws_locale(&runtime_ctx")
            .expect("locale resolution call should exist");
        let lease_set = source
            .find(
                "auth_lease
        .set(lease)",
            )
            .expect("auth lease publication should exist");
        assert!(
            locale_call < lease_set,
            "auth lease must not be published before locale policy resolution"
        );
    }

    #[tokio::test]
    #[serial]
    async fn websocket_locale_selection_preserves_full_runtime_identity() {
        let db = rustok_test_utils::db::setup_test_db_with_migrations::<Migrator>().await;
        let runtime = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        tenant::init_tenant_cache_infrastructure(&runtime, &CacheService::from_url(None))
            .await
            .expect("initialize tenant cache");

        for (slug, default_locale) in [("ws-locale-de", "de-DE"), ("ws-locale-ja", "ja")] {
            let now = chrono::Utc::now();
            rustok_tenant::entities::tenant::ActiveModel {
                id: Set(uuid::Uuid::new_v4()),
                name: Set(slug.to_owned()),
                slug: Set(slug.to_owned()),
                domain: Set(None),
                settings: Set(serde_json::json!({})),
                default_locale: Set(default_locale.to_owned()),
                is_active: Set(true),
                created_at: Set(now.into()),
                updated_at: Set(now.into()),
            }
            .insert(&db)
            .await
            .expect("tenant should insert");
            let tenant_ctx = tenant::resolve_tenant_context_by_slug(&runtime, slug)
                .await
                .expect("resolve tenant");
            for requested in [None, Some(default_locale), Some("und"), Some("fr")] {
                let (effective, policy, lease) =
                    super::resolve_ws_locale(&runtime, &tenant_ctx, requested)
                        .await
                        .expect("valid tenant locale must admit the handshake");
                assert_eq!(effective, default_locale);
                assert_eq!(policy.default_locale(), default_locale);
                assert!(
                    lease
                        .revalidate(&runtime, std::time::Duration::from_secs(2))
                        .await
                        .is_ok()
                );
                assert!(
                    lease
                        .revalidate(&runtime, std::time::Duration::ZERO)
                        .await
                        .is_err()
                );
            }
            let (_, _, lease) = super::resolve_ws_locale(&runtime, &tenant_ctx, None)
                .await
                .expect("capture locale policy");
            crate::middleware::locale::invalidate_tenant_locale_cache(
                &runtime,
                uuid::Uuid::new_v4(),
            )
            .await;
            assert!(lease.is_current_locally(&runtime));

            // Fixture-only owner-row mutation without notification: durable
            // revalidation must detect a missed invalidation, even at revision 0.
            use sea_orm::EntityTrait;
            let row = rustok_tenant::entities::tenant::Entity::find_by_id(tenant_ctx.id)
                .one(&db)
                .await
                .unwrap()
                .unwrap();
            let mut row: rustok_tenant::entities::tenant::ActiveModel = row.into();
            row.default_locale = Set("fr".to_owned());
            row.update(&db).await.unwrap();
            assert!(
                lease
                    .revalidate(&runtime, std::time::Duration::from_secs(2))
                    .await
                    .is_err()
            );

            let (effective, _, fresh) = super::resolve_ws_locale(&runtime, &tenant_ctx, None)
                .await
                .expect("fresh handshake reads the owner");
            assert_eq!(effective, "fr");
            crate::middleware::locale::invalidate_tenant_locale_cache(&runtime, tenant_ctx.id)
                .await;
            assert!(!fresh.is_current_locally(&runtime));
        }
    }

    #[test]
    fn websocket_channel_must_belong_to_the_resolved_tenant() {
        let tenant_id = uuid::Uuid::new_v4();
        let mut channel = rustok_api::ChannelContext {
            id: uuid::Uuid::new_v4(),
            tenant_id,
            slug: "web".to_string(),
            name: "Web".to_string(),
            is_active: true,
            status: "active".to_string(),
            target_type: None,
            target_value: None,
            settings: serde_json::json!({}),
            resolution_source: rustok_api::ChannelResolutionSource::Default,
            resolution_trace: Vec::new(),
        };
        assert!(super::ensure_ws_channel_tenant(Some(&channel), tenant_id).is_ok());
        assert!(super::ensure_ws_channel_tenant(None, tenant_id).is_ok());
        channel.tenant_id = uuid::Uuid::new_v4();
        assert!(super::ensure_ws_channel_tenant(Some(&channel), tenant_id).is_err());
    }

    #[test]
    fn manage_implies_graphql_read_and_list_without_widening_other_resources() {
        let permissions = graphql_permissions(vec![Permission::USERS_MANAGE]);

        assert!(permissions.contains(&Permission::USERS_MANAGE));
        assert!(permissions.contains(&Permission::USERS_READ));
        assert!(permissions.contains(&Permission::USERS_LIST));
        assert!(!permissions.contains(&Permission::new(
            Resource::Settings,
            rustok_api::Action::Read,
        )));
    }

    #[test]
    fn concrete_permissions_remain_stable_and_deduplicated() {
        let permissions = graphql_permissions(vec![
            Permission::USERS_READ,
            Permission::USERS_READ,
            Permission::USERS_LIST,
        ]);

        assert_eq!(
            permissions
                .iter()
                .filter(|permission| **permission == Permission::USERS_READ)
                .count(),
            1
        );
        assert_eq!(
            permissions
                .iter()
                .filter(|permission| **permission == Permission::USERS_LIST)
                .count(),
            1
        );
    }
}

#[cfg(test)]
mod incoming_forwarder_shutdown_tests {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    struct SetOnDrop(Arc<AtomicBool>);

    impl Drop for SetOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn aborting_incoming_forwarder_waits_for_task_drop() {
        let dropped = Arc::new(AtomicBool::new(false));
        let task_dropped = Arc::clone(&dropped);
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _drop_signal = SetOnDrop(task_dropped);
            started_tx.send(()).expect("forwarder started");
            std::future::pending::<()>().await;
        });
        started_rx.await.expect("forwarder was polled");

        assert!(matches!(
            super::abort_and_join_incoming_forwarder(task, std::time::Duration::from_secs(1)).await,
            super::WsForwarderCleanup::Joined
        ));
        assert!(dropped.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn aborting_incoming_forwarder_reports_unfinished_cleanup() {
        use std::time::Duration;

        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let task = tokio::task::spawn_blocking(move || {
            started_tx.send(()).expect("forwarder started");
            if release_rx.recv().is_err() {}
        });
        started_rx.await.expect("blocking task was polled");

        let outcome = tokio::time::timeout(
            Duration::from_secs(1),
            super::abort_and_join_incoming_forwarder(task, Duration::ZERO),
        )
        .await;
        release_tx.send(()).expect("release blocking test task");
        let cleanup = outcome.expect("join grace must bound the wait");
        assert!(matches!(cleanup, super::WsForwarderCleanup::TimedOut));
        assert!(cleanup.incomplete_shutdown(false));
        assert!(!super::WsForwarderCleanup::Failed.incomplete_shutdown(false));
        assert!(super::WsForwarderCleanup::Failed.incomplete_shutdown(true));
    }

    #[tokio::test]
    async fn dropping_connection_guard_aborts_incoming_forwarder() {
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            started_tx.send(()).expect("forwarder started");
            std::future::pending::<()>().await;
        });
        started_rx.await.expect("forwarder was polled");
        drop(super::WsForwarderAbortGuard(task.abort_handle()));
        let error = tokio::time::timeout(std::time::Duration::from_secs(1), task)
            .await
            .expect("forwarder stopped")
            .expect_err("forwarder was aborted");
        assert!(error.is_cancelled());
    }

    #[test]
    fn websocket_bearer_scheme_is_case_insensitive() {
        for value in [
            "Bearer access-token",
            "bearer access-token",
            "BEARER access-token",
            "bEaReR access-token",
        ] {
            assert_eq!(super::strip_ws_bearer_scheme(value), "access-token");
        }
        assert_eq!(
            super::strip_ws_bearer_scheme("raw-access-token"),
            "raw-access-token"
        );
    }
}
