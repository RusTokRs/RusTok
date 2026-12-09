use crate::common::is_production_security_mode;

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use subtle::ConstantTimeEq;

const OBSERVABILITY_TOKEN_ENV: &str = "RUSTOK_OBSERVABILITY_BEARER_TOKEN";
const LEGACY_METRICS_TOKEN_ENV: &str = "RUSTOK_METRICS_BEARER_TOKEN";
const OBSERVABILITY_TOKEN_HEADER: &str = "x-rustok-observability-token";
const MAX_READINESS_BODY_BYTES: usize = 256 * 1024;

/// Protect Prometheus and detailed operational diagnostics without coupling
/// them to tenant resolution.
///
/// Basic liveness (`/health`, `/health/live`) remains public. Public readiness
/// exposes only the aggregate status and translates `unhealthy` into HTTP 503.
/// A valid observability bearer token passes this independent monitoring
/// gate. HostAuthorityContext remains a separate requirement for operator-only
/// diagnostics. Release builds fail closed when no observability bearer is
/// configured.
pub async fn require_bearer(mut request: Request<Body>, next: Next) -> Response {
    let path = request.uri().path();
    tracing::debug!(
        path_group = crate::middleware::http_stack::trace_path_family(path),
        "metrics_auth::require_bearer entry"
    );
    let is_production = is_production_security_mode();

    if path == "/health/ready" {
        let normalize_body = request.method() == Method::GET;
        let reveal_details = request_is_authorized(&request, is_production);
        strip_observability_credentials(request.headers_mut());
        let response = next.run(request).await;
        // HEAD has no representation body and unsupported methods retain
        // the router's method-not-allowed response.
        return if normalize_body {
            normalize_readiness_response(response, reveal_details).await
        } else {
            response
        };
    }

    if !is_protected_observability_path(path) {
        // This header is reserved for observability and must never be passed
        // to unrelated application handlers.
        request.headers_mut().remove(OBSERVABILITY_TOKEN_HEADER);
        return next.run(request).await;
    }

    let configuration = configured_token();
    let ConfiguredToken::Present(expected) = configuration else {
        if matches!(configuration, ConfiguredToken::Missing)
            && allow_unauthenticated_without_token(is_production)
        {
            strip_observability_credentials(request.headers_mut());
            return next.run(request).await;
        }
        if path.starts_with("/health") || path.starts_with("/api/") {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
                serde_json::json!({
                    "error": "service_unavailable",
                    "message": "observability authentication is not configured"
                })
                .to_string(),
            )
                .into_response();
        }
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "observability authentication is not configured",
        )
            .into_response();
    };

    if supplied_token(&request).is_some_and(|supplied| constant_time_eq(supplied, &expected)) {
        strip_observability_credentials(request.headers_mut());
        return next.run(request).await;
    }

    if path.starts_with("/health") || path.starts_with("/api/") {
        (
            StatusCode::UNAUTHORIZED,
            [
                (header::WWW_AUTHENTICATE, "Bearer realm=\"observability\""),
                (header::CONTENT_TYPE, "application/json; charset=utf-8"),
            ],
            serde_json::json!({
                "error": "unauthorized",
                "message": "observability bearer token required"
            })
            .to_string(),
        )
            .into_response()
    } else {
        (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer realm=\"observability\"")],
            "observability bearer token required",
        )
            .into_response()
    }
}

fn request_is_authorized(request: &Request<Body>, is_production: bool) -> bool {
    match configured_token() {
        ConfiguredToken::Present(expected) => {
            supplied_token(request).is_some_and(|supplied| constant_time_eq(supplied, &expected))
        }
        ConfiguredToken::Missing => allow_unauthenticated_without_token(is_production),
        ConfiguredToken::Invalid => false,
    }
}

fn allow_unauthenticated_without_token(is_production: bool) -> bool {
    !is_production
}

fn supplied_token(request: &Request<Body>) -> Option<&str> {
    let mut observability_values = request.headers().get_all(OBSERVABILITY_TOKEN_HEADER).iter();
    if let Some(first) = observability_values.next() {
        // The dedicated header carries the raw observability secret. Reject
        // duplicates and mixed credential transports rather than selecting
        // whichever value an intermediary happens to expose first.
        if observability_values.next().is_some()
            || request.headers().contains_key(header::AUTHORIZATION)
        {
            tracing::warn!("Ambiguous observability credentials on request");
            return None;
        }
        return first
            .to_str()
            .ok()
            .map(str::trim)
            .filter(|token| !token.is_empty());
    }

    // Authorization: Bearer remains a compatibility transport for existing
    // scrapers. It is consumed before the handler and never becomes user auth:
    // auth_context deliberately skips JWT resolution on observability paths.
    let mut values = request.headers().get_all(header::AUTHORIZATION).iter();
    let first = values.next()?;
    if values.next().is_some() {
        tracing::warn!("Duplicate Authorization headers on observability request");
        return None;
    }
    first.to_str().ok().and_then(parse_bearer_token)
}

fn strip_observability_credentials(headers: &mut axum::http::HeaderMap) {
    headers.remove(OBSERVABILITY_TOKEN_HEADER);
    headers.remove(header::AUTHORIZATION);
}

async fn normalize_readiness_response(response: Response, reveal_details: bool) -> Response {
    let (mut parts, body) = response.into_parts();
    let bytes = match to_bytes(body, MAX_READINESS_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => return generic_readiness_response("unhealthy"),
    };
    let value = match serde_json::from_slice::<serde_json::Value>(&bytes) {
        Ok(value) => value,
        Err(_) => return generic_readiness_response("unhealthy"),
    };
    let Some(status) = value
        .get("status")
        .and_then(serde_json::Value::as_str)
        .filter(|status| matches!(*status, "ok" | "degraded" | "unhealthy"))
    else {
        return generic_readiness_response("unhealthy");
    };
    let normalized_status = readiness_http_status(status);
    // A body is not allowed to turn an HTTP failure into a healthy probe.
    // Only the canonical readiness statuses can carry diagnostic details.
    if !matches!(
        parts.status,
        StatusCode::OK | StatusCode::SERVICE_UNAVAILABLE
    ) || (parts.status == StatusCode::SERVICE_UNAVAILABLE && normalized_status == StatusCode::OK)
    {
        return generic_readiness_response("unhealthy");
    }
    parts.status = normalized_status;

    if reveal_details {
        return Response::from_parts(parts, Body::from(bytes));
    }

    // Build a new representation rather than retaining metadata belonging
    // to the privileged body (such as its ETag or content encoding).
    generic_readiness_response(status)
}

fn generic_readiness_response(status: &str) -> Response {
    let status_code = readiness_http_status(status);
    (
        status_code,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        serde_json::json!({ "status": status }).to_string(),
    )
        .into_response()
}

fn readiness_http_status(status: &str) -> StatusCode {
    match status {
        "ok" | "degraded" => StatusCode::OK,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    }
}

fn sanitize_token(value: &str) -> Option<String> {
    let trimmed = value.trim().trim_matches('"').trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

#[derive(PartialEq, Eq)]
enum ConfiguredToken {
    Missing,
    Invalid,
    Present(String),
}

fn configured_token() -> ConfiguredToken {
    resolve_configured_token(std::env::var(OBSERVABILITY_TOKEN_ENV), || {
        std::env::var(LEGACY_METRICS_TOKEN_ENV)
    })
}

fn resolve_configured_token(
    primary: Result<String, std::env::VarError>,
    legacy: impl FnOnce() -> Result<String, std::env::VarError>,
) -> ConfiguredToken {
    // The legacy setting is a fallback only when the primary is absent.
    // An explicitly configured but unusable credential must not enable
    // anonymous development access or silently restore an older secret.
    let selected = match primary {
        Err(std::env::VarError::NotPresent) => legacy(),
        other => other,
    };
    match selected {
        Ok(value) => match sanitize_token(&value) {
            Some(token) => ConfiguredToken::Present(token),
            None => ConfiguredToken::Invalid,
        },
        Err(std::env::VarError::NotPresent) => ConfiguredToken::Missing,
        Err(std::env::VarError::NotUnicode(_)) => ConfiguredToken::Invalid,
    }
}

/// The same classification is consumed by authentication and edge policy.
pub(crate) fn is_observability_auth_path(path: &str) -> bool {
    path == "/health/ready" || is_protected_observability_path(path)
}

fn is_protected_observability_path(path: &str) -> bool {
    matches!(
        path,
        "/metrics" | "/metrics/" | "/api/_health/metrics" | "/health/runtime" | "/health/modules"
    )
}

fn parse_bearer_token(value: &str) -> Option<&str> {
    let (scheme, token) = value.trim().split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let token = token.trim();
    (!token.is_empty()).then_some(token)
}

fn constant_time_eq(left: &str, right: &str) -> bool {
    bool::from(left.as_bytes().ct_eq(right.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::{
        OBSERVABILITY_TOKEN_HEADER, allow_unauthenticated_without_token, constant_time_eq,
        is_protected_observability_path, normalize_readiness_response, parse_bearer_token,
        readiness_http_status, sanitize_token, strip_observability_credentials, supplied_token,
    };
    use axum::{
        body::Body,
        http::{Request, StatusCode, header},
    };

    #[test]
    fn protects_metrics_and_detailed_health_only() {
        for path in [
            "/metrics",
            "/metrics/",
            "/api/_health/metrics",
            "/health/runtime",
            "/health/modules",
        ] {
            assert!(is_protected_observability_path(path), "{path}");
        }
        assert!(!is_protected_observability_path("/health"));
        assert!(!is_protected_observability_path("/health/live"));
        assert!(!is_protected_observability_path("/health/ready"));
        assert!(!is_protected_observability_path("/api/graphql"));
    }

    #[tokio::test]
    async fn readiness_does_not_promote_failure_or_expose_invalid_diagnostics() {
        use axum::response::IntoResponse;

        for reveal_details in [false, true] {
            for (http_status, body) in [
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    r#"{"status":"ok","internal":"diagnostic"}"#,
                ),
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    r#"{"status":"degraded","internal":"diagnostic"}"#,
                ),
                (
                    StatusCode::OK,
                    r#"{"status":"unknown","internal":"diagnostic"}"#,
                ),
                (StatusCode::OK, "not JSON"),
            ] {
                let response = normalize_readiness_response(
                    (http_status, body).into_response(),
                    reveal_details,
                )
                .await;
                assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
                let bytes = axum::body::to_bytes(response.into_body(), 1024)
                    .await
                    .expect("readiness body");
                assert_eq!(
                    serde_json::from_slice::<serde_json::Value>(&bytes).expect("JSON"),
                    serde_json::json!({"status": "unhealthy"}),
                );
            }
        }
    }

    #[tokio::test]
    async fn readiness_redaction_replaces_body_specific_metadata() {
        use axum::response::IntoResponse;

        let response = normalize_readiness_response(
            (
                StatusCode::OK,
                [(header::ETAG, "\"privileged-body\"")],
                r#"{"status":"degraded","internal":"diagnostic"}"#,
            )
                .into_response(),
            false,
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(!response.headers().contains_key(header::ETAG));
        let bytes = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .expect("readiness body");
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&bytes).expect("JSON"),
            serde_json::json!({"status": "degraded"}),
        );
    }

    #[tokio::test]
    async fn readiness_head_and_unsupported_methods_keep_router_status() {
        use axum::{Router, middleware, routing::get};
        use tower::ServiceExt;

        let app = Router::new()
            .route(
                "/health/ready",
                get(|| async { axum::Json(serde_json::json!({"status": "ok"})) }),
            )
            .layer(middleware::from_fn(super::require_bearer));
        for (method, expected) in [
            ("HEAD", StatusCode::OK),
            ("POST", StatusCode::METHOD_NOT_ALLOWED),
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri("/health/ready")
                        .body(Body::empty())
                        .expect("request"),
                )
                .await
                .expect("response");
            assert_eq!(response.status(), expected);
        }
    }

    #[test]
    fn missing_token_is_fail_closed_only_for_production_environment() {
        assert!(!allow_unauthenticated_without_token(true));
        assert!(allow_unauthenticated_without_token(false));
    }

    #[test]
    fn configured_token_distinguishes_absence_from_invalid_explicit_settings() {
        use super::{ConfiguredToken, resolve_configured_token};
        use std::{env::VarError, ffi::OsString};

        assert!(matches!(
            resolve_configured_token(Err(VarError::NotPresent), || Err(VarError::NotPresent)),
            ConfiguredToken::Missing
        ));
        assert!(matches!(
            resolve_configured_token(Err(VarError::NotPresent), || Ok("legacy".into())),
            ConfiguredToken::Present(token) if token == "legacy"
        ));
        assert!(matches!(
            resolve_configured_token(Ok("primary".into()), || panic!("legacy must not be read")),
            ConfiguredToken::Present(token) if token == "primary"
        ));
        for invalid in [
            Ok("  ".into()),
            Ok("\"\"".into()),
            Err(VarError::NotUnicode(OsString::from("invalid"))),
        ] {
            assert!(matches!(
                resolve_configured_token(invalid.clone(), || panic!("legacy must not be read")),
                ConfiguredToken::Invalid
            ));
            assert!(matches!(
                resolve_configured_token(Err(VarError::NotPresent), || invalid),
                ConfiguredToken::Invalid
            ));
        }
    }

    #[test]
    fn readiness_status_controls_http_availability() {
        assert_eq!(readiness_http_status("ok"), StatusCode::OK);
        assert_eq!(readiness_http_status("degraded"), StatusCode::OK);
        assert_eq!(
            readiness_http_status("unhealthy"),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            readiness_http_status("invalid"),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }

    #[test]
    fn accepts_only_non_empty_bearer_credentials() {
        assert_eq!(parse_bearer_token("Bearer secret"), Some("secret"));
        assert_eq!(parse_bearer_token("bearer secret"), Some("secret"));
        assert_eq!(parse_bearer_token("Basic secret"), None);
        assert_eq!(parse_bearer_token("Bearer   "), None);
    }

    #[test]
    fn token_comparison_is_exact() {
        assert!(constant_time_eq("metrics-secret", "metrics-secret"));
        assert!(!constant_time_eq("metrics-secret", "metrics-secret-2"));
    }

    #[test]
    fn sanitize_token_strips_quotes_and_whitespace() {
        assert_eq!(
            sanitize_token("  \"metrics-secret\"  "),
            Some("metrics-secret".to_string())
        );
        assert_eq!(
            sanitize_token("metrics-secret"),
            Some("metrics-secret".to_string())
        );
        assert_eq!(sanitize_token("   "), None);
        assert_eq!(sanitize_token("\"\""), None);
    }

    #[test]
    fn supplied_token_rejects_duplicate_and_conflicting_headers() {
        let mut req = Request::builder()
            .uri("/metrics")
            .body(Body::empty())
            .unwrap();
        req.headers_mut()
            .append(header::AUTHORIZATION, "Bearer tok1".parse().unwrap());
        req.headers_mut()
            .append(header::AUTHORIZATION, "Bearer tok1".parse().unwrap());
        assert_eq!(supplied_token(&req), None);

        let mut single = Request::builder()
            .uri("/metrics")
            .body(Body::empty())
            .unwrap();
        single
            .headers_mut()
            .append(header::AUTHORIZATION, "Bearer tok1".parse().unwrap());
        assert_eq!(supplied_token(&single), Some("tok1"));

        let mut req2 = Request::builder()
            .uri("/metrics")
            .body(Body::empty())
            .unwrap();
        req2.headers_mut()
            .append(header::AUTHORIZATION, "Bearer tok1".parse().unwrap());
        req2.headers_mut()
            .append(header::AUTHORIZATION, "Bearer tok2".parse().unwrap());
        assert_eq!(supplied_token(&req2), None);
    }

    #[test]
    fn dedicated_observability_header_is_supported_and_ambiguous_transports_fail_closed() {
        let mut dedicated = Request::builder()
            .uri("/metrics")
            .body(Body::empty())
            .unwrap();
        dedicated
            .headers_mut()
            .insert(OBSERVABILITY_TOKEN_HEADER, "secret".parse().unwrap());
        assert_eq!(supplied_token(&dedicated), Some("secret"));

        let mut duplicate = Request::builder()
            .uri("/metrics")
            .body(Body::empty())
            .unwrap();
        duplicate
            .headers_mut()
            .append(OBSERVABILITY_TOKEN_HEADER, "secret".parse().unwrap());
        duplicate
            .headers_mut()
            .append(OBSERVABILITY_TOKEN_HEADER, "secret".parse().unwrap());
        assert_eq!(supplied_token(&duplicate), None);

        let mut mixed = Request::builder()
            .uri("/metrics")
            .body(Body::empty())
            .unwrap();
        mixed
            .headers_mut()
            .insert(OBSERVABILITY_TOKEN_HEADER, "secret".parse().unwrap());
        mixed
            .headers_mut()
            .insert(header::AUTHORIZATION, "Bearer secret".parse().unwrap());
        assert_eq!(supplied_token(&mixed), None);
    }

    #[test]
    fn observability_credentials_are_removed_before_handlers_run() {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(OBSERVABILITY_TOKEN_HEADER, "secret".parse().unwrap());
        headers.insert(header::AUTHORIZATION, "Bearer secret".parse().unwrap());
        strip_observability_credentials(&mut headers);
        assert!(!headers.contains_key(OBSERVABILITY_TOKEN_HEADER));
        assert!(!headers.contains_key(header::AUTHORIZATION));
    }
}
