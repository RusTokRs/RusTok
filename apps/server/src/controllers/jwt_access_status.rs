//! Read-only loopback observation used by the isolated JWT deployment command.

use std::net::SocketAddr;

use axum::extract::{ConnectInfo, DefaultBodyLimit, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router, routing::post};
use rustok_api::HostAuthority;
use rustok_auth::{AccessActivationSelection, JwtLeaseReadiness, JwtOperationalMetrics};
use serde::{Deserialize, Serialize};

use crate::common::access_jwt_status::AccessJwtSigningStatus;
use crate::services::server_runtime_context::ServerRuntimeContext;

pub(crate) const PATH: &str = "/health/jwt-signing";

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RequestedPreflight {
    expected_generation: String,
    kid: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AccessJwtSnapshot {
    access_jwt_signing_status: AccessJwtSigningStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    isolated_access_jwt_promotion_ready: Option<bool>,
}

pub(crate) fn router() -> crate::routes::ServerRouter {
    Router::new().route(PATH, post(observe).layer(DefaultBodyLimit::max(1024)))
}

async fn observe(
    State(runtime): State<ServerRuntimeContext>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Json(preflight): Json<Option<RequestedPreflight>>,
) -> Response {
    let result = if crate::common::is_production_security_mode() || !peer.ip().is_loopback() {
        Err(StatusCode::NOT_FOUND)
    } else if !crate::host_authority::current_host_authority()
        .is_some_and(|authority| authority.allows(HostAuthority::Read))
    {
        Err(StatusCode::FORBIDDEN)
    } else {
        snapshot(&runtime, preflight).await
    };
    (
        [(header::CACHE_CONTROL, "no-store")],
        match result {
            Ok(value) => Json(value).into_response(),
            Err(status) => status.into_response(),
        },
    )
        .into_response()
}

async fn snapshot(
    runtime: &ServerRuntimeContext,
    preflight: Option<RequestedPreflight>,
) -> Result<AccessJwtSnapshot, StatusCode> {
    let selection = preflight
        .map(|requested| {
            AccessActivationSelection::parse(&requested.expected_generation, requested.kid)
                .ok_or(StatusCode::BAD_REQUEST)
        })
        .transpose()?;
    let Some(view) = runtime.shared_get::<JwtLeaseReadiness>() else {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    };
    let ready = match selection {
        None => None,
        Some(selection) => {
            let Some(metrics) = runtime.shared_get::<JwtOperationalMetrics>() else {
                return Err(StatusCode::SERVICE_UNAVAILABLE);
            };
            Some(
                metrics
                    .isolated_access_promotion_ready(selection.generation, &selection.kid)
                    .await
                    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?,
            )
        }
    };
    let observed = view
        .access_signing_observation()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(AccessJwtSnapshot {
        access_jwt_signing_status: observed.into(),
        isolated_access_jwt_promotion_ready: ready,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use rustok_api::HostAuthorityContext;
    use tower::ServiceExt;

    #[tokio::test]
    async fn operator_observation_requires_loopback_and_independent_host_read() {
        let db = rustok_test_utils::setup_test_db().await;
        let runtime = ServerRuntimeContext::new(db, crate::common::RustokSettings::default());
        let app = router().with_state(
            crate::services::server_runtime_context::ServerAuthRuntime::without_auth(runtime),
        );
        let read = HostAuthorityContext::read(uuid::Uuid::new_v4()).unwrap();
        let scoped = |peer: &str| {
            Request::post(PATH)
                .header(header::CONTENT_TYPE, "application/json")
                .extension(ConnectInfo(peer.parse::<SocketAddr>().unwrap()))
                .body(Body::from("null"))
                .unwrap()
        };
        let local = "127.0.0.1:1234";
        let production = crate::common::is_production_security_mode();
        let denied = app.clone().oneshot(scoped(local)).await.unwrap();
        assert_eq!(
            denied.status(),
            if production {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::FORBIDDEN
            }
        );
        assert_eq!(denied.headers()[header::CACHE_CONTROL], "no-store");

        let remote = crate::host_authority::with_host_authority_scope(
            Some(read),
            app.clone().oneshot(scoped("192.0.2.1:1234")),
        )
        .await
        .unwrap();
        assert_eq!(remote.status(), StatusCode::NOT_FOUND);

        // A genuine host-read credential reaches the owner without tenant or
        // user extensions. It still cannot manufacture a missing JWT lease.
        let unavailable = crate::host_authority::with_host_authority_scope(
            Some(read),
            app.oneshot(scoped(local)),
        )
        .await
        .unwrap();
        assert_eq!(
            unavailable.status(),
            if production {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::SERVICE_UNAVAILABLE
            }
        );
    }
}
