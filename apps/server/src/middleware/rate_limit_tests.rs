use super::*;
use crate::auth::{AuthConfig, encode_access_token, encode_oauth_access_token};
use crate::common::settings::ForwardedHeadersMode;
use axum::body::Body;
use axum::http::HeaderValue;
use rustok_core::UserRole;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use uuid::Uuid;

fn test_auth_config() -> AuthConfig {
    crate::auth::test_auth_config("rate-limit-test-secret-with-sufficient-length".to_string())
        .with_expiration(3600, 3600)
        .expect("expiration")
        .with_issuer("rustok")
        .expect("issuer")
        .with_audience("rustok-admin")
        .expect("audience")
}

fn trusted_request_trust() -> RequestTrustSettings {
    RequestTrustSettings {
        forwarded_headers_mode: ForwardedHeadersMode::TrustedOnly,
        trusted_proxy_cidrs: vec!["10.0.0.0/8".to_string()],
    }
}

fn request_with_peer_ip(peer_ip: IpAddr) -> Request {
    let mut request = Request::builder()
        .uri("/api/test")
        .body(Body::empty())
        .expect("request");
    request
        .extensions_mut()
        .insert(SocketAddr::from((peer_ip, 443)));
    request
}

#[tokio::test]
async fn test_rate_limit_allows_requests_within_limit() {
    let config = RateLimitConfig::new(5, 60);
    let limiter = RateLimiter::new(config);

    for i in 1..=5 {
        let result = limiter.check_rate_limit("test-client").await;
        assert!(result.is_ok(), "Request {} should be allowed", i);

        let info = result.unwrap();
        assert_eq!(info.remaining, 5 - i);
    }
}

#[tokio::test]
async fn test_rate_limit_blocks_excess_requests() {
    let config = RateLimitConfig::new(3, 60);
    let limiter = RateLimiter::new(config);

    for _ in 0..3 {
        assert!(limiter.check_rate_limit("test-client").await.is_ok());
    }

    let result = limiter.check_rate_limit("test-client").await;
    assert!(result.is_err());
    let RateLimitCheckError::Exceeded(exceeded) = result.unwrap_err() else {
        panic!("expected exceeded error");
    };
    assert_eq!(exceeded.limit, 3);
    assert!(exceeded.retry_after > 0);
}

#[tokio::test]
async fn test_rate_limit_resets_after_window() {
    let config = RateLimitConfig::new(2, 1);
    let limiter = RateLimiter::new(config);

    assert!(limiter.check_rate_limit("test-client").await.is_ok());
    assert!(limiter.check_rate_limit("test-client").await.is_ok());
    assert!(limiter.check_rate_limit("test-client").await.is_err());

    tokio::time::sleep(Duration::from_secs(2)).await;

    assert!(limiter.check_rate_limit("test-client").await.is_ok());
}

#[tokio::test]
async fn test_rate_limit_separate_clients() {
    let config = RateLimitConfig::new(2, 60);
    let limiter = RateLimiter::new(config);

    assert!(limiter.check_rate_limit("client-a").await.is_ok());
    assert!(limiter.check_rate_limit("client-a").await.is_ok());
    assert!(limiter.check_rate_limit("client-a").await.is_err());

    assert!(limiter.check_rate_limit("client-b").await.is_ok());
    assert!(limiter.check_rate_limit("client-b").await.is_ok());
}

#[tokio::test]
async fn test_disabled_rate_limiter() {
    let config = RateLimitConfig::disabled();
    let limiter = RateLimiter::new(config);

    for _ in 0..1000 {
        assert!(limiter.check_rate_limit("test-client").await.is_ok());
    }
}

#[tokio::test]
async fn test_cleanup_expired() {
    let config = RateLimitConfig::new(10, 1);
    let limiter = RateLimiter::new(config);

    limiter.check_rate_limit("client-1").await.ok();
    limiter.check_rate_limit("client-2").await.ok();
    limiter.check_rate_limit("client-3").await.ok();

    assert_eq!(limiter.get_stats().await.active_clients, 3);

    tokio::time::sleep(Duration::from_secs(2)).await;

    limiter.cleanup_expired().await;

    assert_eq!(limiter.get_stats().await.active_clients, 0);
}

#[test]
fn memory_capacity_never_evicts_live_counters_and_reclaims_at_fixed_deadline() {
    let mut state = MemoryRateLimitState::new(2);
    let start = Instant::now();
    let window = Duration::from_secs(60);
    let a = [1; 32];
    let b = [2; 32];
    let c = [3; 32];
    assert_eq!(state.charge(a, start, window).unwrap().count, 1);
    assert_eq!(
        state
            .charge(b, start + Duration::from_secs(1), window)
            .unwrap()
            .count,
        1
    );
    let before_deadline = start + window - Duration::from_nanos(1);
    assert!(matches!(
        state.charge(c, before_deadline, window),
        Err(RateLimitCheckError::BackendUnavailable(_))
    ));
    assert_eq!(state.charge(a, before_deadline, window).unwrap().count, 2);
    assert_eq!(state.requests.len(), 2);
    assert_eq!(state.deadlines.len(), 2);
    // The later access did not extend the fixed window.
    assert_eq!(state.charge(c, start + window, window).unwrap().count, 1);
    assert!(!state.requests.contains_key(&a));
    assert_eq!(state.charge(b, start + window, window).unwrap().count, 2);
    assert!(matches!(
        state.charge(a, start + window, window),
        Err(RateLimitCheckError::BackendUnavailable(_))
    ));
    assert_eq!(
        state
            .charge(a, start + window + Duration::from_secs(1), window)
            .unwrap()
            .count,
        1
    );
    assert_eq!(state.deadlines.len(), 2);
}

#[tokio::test]
async fn memory_saturation_denies_new_identity_without_resetting_existing_quota() {
    let limiter = RateLimiter {
        backend: RateLimiterBackend::Memory {
            requests: Arc::new(Mutex::new(MemoryRateLimitState::new(1))),
        },
        config: RateLimitConfig::new(1, 60),
        namespace: "test".into(),
    };
    assert!(limiter.check_rate_limit("existing").await.is_ok());
    for i in 0..32 {
        assert!(matches!(
            limiter.check_rate_limit(&format!("new-{i}")).await,
            Err(RateLimitCheckError::BackendUnavailable(_))
        ));
    }
    assert!(matches!(
        limiter.clone().check_rate_limit("existing").await,
        Err(RateLimitCheckError::Exceeded(_))
    ));
    assert_eq!(limiter.get_stats().await.active_clients, 1);
}

#[tokio::test]
async fn concurrent_same_identity_admits_exactly_the_configured_quota() {
    let limiter = Arc::new(RateLimiter::new(RateLimitConfig::new(7, 60)));
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..64 {
        let limiter = limiter.clone();
        tasks.spawn(async move { limiter.check_rate_limit("same").await });
    }
    let mut admitted = 0;
    while let Some(result) = tasks.join_next().await {
        match result.unwrap() {
            Ok(_) => admitted += 1,
            Err(RateLimitCheckError::Exceeded(_)) => {}
            Err(other) => panic!("unexpected admission error: {other:?}"),
        }
    }
    assert_eq!(admitted, 7);
}

#[tokio::test]
async fn test_concurrent_requests() {
    use tokio::task::JoinSet;

    let config = RateLimitConfig::new(100, 60);
    let limiter = Arc::new(RateLimiter::new(config));

    let mut tasks = JoinSet::new();

    for i in 0..50 {
        let limiter = limiter.clone();
        tasks.spawn(async move { limiter.check_rate_limit(&format!("client-{}", i)).await });
    }

    while let Some(result) = tasks.join_next().await {
        assert!(result.unwrap().is_ok());
    }
}

#[test]
fn extract_client_id_does_not_use_x_user_id() {
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-user-id",
        "550e8400-e29b-41d4-a716-446655440000".parse().unwrap(),
    );
    headers.insert("x-forwarded-for", "1.2.3.4".parse().unwrap());

    let id = extract_client_id(&headers);
    assert_eq!(id, "ip:1.2.3.4", "must use IP, not x-user-id");
}

#[test]
fn extract_client_id_falls_back_to_unknown() {
    let headers = HeaderMap::new();
    let id = extract_client_id(&headers);
    assert_eq!(id, "ip:unknown");
}

// Existing selector regressions cover the leaf spelling through the
// canonical helpers; admission now always charges the parent as well.
fn build_rate_limit_key(
    headers: &HeaderMap,
    request: &Request,
    auth_config: Option<&AuthConfig>,
    trusted_auth_dimensions: bool,
    request_trust: &RequestTrustSettings,
) -> String {
    let ip_key = extract_client_id_for_request(headers, request, request_trust);
    scoped_rate_limit_key(&ip_key, headers, auth_config, trusted_auth_dimensions).unwrap_or(ip_key)
}

#[tokio::test]
async fn both_http_entrypoints_share_ip_quota_with_deferred_operations() {
    use axum::{Router, middleware::from_fn_with_state, routing::get};
    use tower::ServiceExt;

    let config = test_auth_config();
    let tenant = Uuid::new_v4();
    let direct = encode_access_token(
        &config,
        Uuid::new_v4(),
        tenant,
        UserRole::Admin,
        Uuid::new_v4(),
    )
    .unwrap();
    let oauth = encode_oauth_access_token(
        &config,
        Uuid::new_v4(),
        Uuid::new_v4(),
        UserRole::Customer,
        Uuid::new_v4(),
        &["catalog:read".to_string()],
        "client_credentials",
        3600,
        Uuid::new_v4(),
    )
    .unwrap();

    for path_aware in [false, true] {
        let limiter = Arc::new(RateLimiter::new_with_namespace(
            RateLimitConfig::new(4, 60),
            "api",
        ));
        let app = Router::new().route("/api/test", get(|| async { StatusCode::OK }));
        let app = if path_aware {
            app.layer(from_fn_with_state(
                PathRateLimitMiddlewareState {
                    policies: Arc::new(vec![PathRateLimitPolicy {
                        limiter: limiter.clone(),
                        paths: RateLimitPaths::Prefixes(vec!["/api/"]),
                    }]),
                    auth_config: Some(config.clone()),
                    trusted_auth_dimensions: true,
                    request_trust: RequestTrustSettings::default(),
                },
                super::rate_limit_for_paths,
            ))
        } else {
            app.layer(from_fn_with_state(
                RateLimitMiddlewareState {
                    limiter: limiter.clone(),
                    auth_config: Some(config.clone()),
                    trusted_auth_dimensions: true,
                },
                super::rate_limit_middleware,
            ))
        };
        let request = |token: Option<&str>, ip: [u8; 4]| {
            let mut request = request_with_peer_ip(IpAddr::V4(Ipv4Addr::from(ip)));
            if let Some(token) = token {
                request.headers_mut().insert(
                    header::AUTHORIZATION,
                    HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
                );
            }
            request
        };
        let peer = [192, 0, 2, 1];
        for (index, token) in [None, Some(direct.as_str()), Some(oauth.as_str())]
            .into_iter()
            .enumerate()
        {
            let response = app.clone().oneshot(request(token, peer)).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(
                response.headers()["x-ratelimit-remaining"]
                    .to_str()
                    .unwrap(),
                (3 - index).to_string()
            );
        }

        // Deferred WebSocket start/subscribe uses this same canonical key.
        limiter.check_rate_limit("ip:192.0.2.1").await.unwrap();
        for token in [
            None,
            Some(direct.as_str()),
            Some(oauth.as_str()),
            Some("invalid"),
        ] {
            let response = app.clone().oneshot(request(token, peer)).await.unwrap();
            assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        }
        let response = app
            .oneshot(request(Some(&direct), [192, 0, 2, 2]))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }
}

#[tokio::test]
async fn secondary_denial_does_not_refund_parent_or_charge_after_parent_denial() {
    let config = test_auth_config();
    let tenant = Uuid::new_v4();
    let token = encode_access_token(
        &config,
        Uuid::new_v4(),
        tenant,
        UserRole::Admin,
        Uuid::new_v4(),
    )
    .unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(
        header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
    );
    let limiter = RateLimiter::new_with_namespace(RateLimitConfig::new(1, 60), "api");
    let ip = "ip:192.0.2.1";
    let leaf = scoped_rate_limit_key(ip, &headers, Some(&config), true).unwrap();
    // Legacy leaf counter (e.g. Redis state from a previous deployment).
    limiter.check_rate_limit(&leaf).await.unwrap();
    assert!(matches!(
        check_http_rate_limit(&limiter, ip, &headers, Some(&config), true).await,
        Err(RateLimitCheckError::Exceeded(_))
    ));
    assert!(matches!(
        limiter.check_rate_limit(ip).await,
        Err(RateLimitCheckError::Exceeded(_))
    ));
    let other_ip = "ip:192.0.2.2";
    limiter.check_rate_limit(other_ip).await.unwrap();
    let before = limiter.get_stats().await.active_clients;
    assert!(matches!(
        check_http_rate_limit(&limiter, other_ip, &headers, Some(&config), true).await,
        Err(RateLimitCheckError::Exceeded(_))
    ));
    assert_eq!(
        limiter.get_stats().await.active_clients,
        before,
        "an exhausted parent must not create another scoped counter"
    );
}

#[tokio::test]
async fn auth_namespace_and_disabled_dimensions_charge_only_once() {
    let config = test_auth_config();
    let token = encode_access_token(
        &config,
        Uuid::new_v4(),
        Uuid::new_v4(),
        UserRole::Admin,
        Uuid::new_v4(),
    )
    .unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(
        header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
    );
    for (namespace, dimensions) in [("auth", true), ("api", false)] {
        let limiter = RateLimiter::new_with_namespace(RateLimitConfig::new(2, 60), namespace);
        let info = check_http_rate_limit(
            &limiter,
            "ip:192.0.2.1",
            &headers,
            Some(&config),
            dimensions,
        )
        .await
        .unwrap();
        assert_eq!(info.remaining, 1);
        assert_eq!(limiter.get_stats().await.active_clients, 1);
    }
}

#[test]
fn build_rate_limit_key_uses_ip_only_without_trusted_dimensions() {
    let headers = HeaderMap::new();
    let request = request_with_peer_ip(IpAddr::V4(Ipv4Addr::new(1, 2, 3, 4)));

    let key = build_rate_limit_key(
        &headers,
        &request,
        Some(&test_auth_config()),
        false,
        &RequestTrustSettings::default(),
    );
    assert_eq!(key, "ip:1.2.3.4");
}

#[test]
fn build_rate_limit_key_ignores_invalid_bearer_token() {
    let mut headers = HeaderMap::new();
    headers.insert("x-forwarded-for", "1.2.3.4".parse().unwrap());
    headers.insert(header::AUTHORIZATION, "Bearer broken".parse().unwrap());
    let request = request_with_peer_ip(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 10)));

    let key = build_rate_limit_key(
        &headers,
        &request,
        Some(&test_auth_config()),
        true,
        &trusted_request_trust(),
    );
    assert_eq!(key, "ip:1.2.3.4");
}

#[test]
fn build_rate_limit_key_accepts_case_insensitive_bearer_scheme() {
    let config = test_auth_config();
    let tenant_id = Uuid::new_v4();
    let token = encode_access_token(
        &config,
        Uuid::new_v4(),
        tenant_id,
        UserRole::Admin,
        Uuid::new_v4(),
    )
    .expect("token");

    let mut headers = HeaderMap::new();
    headers.insert("x-forwarded-for", "1.2.3.4".parse().unwrap());
    headers.insert(
        header::AUTHORIZATION,
        format!("BEARER {token}").parse().unwrap(),
    );
    let request = request_with_peer_ip(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 10)));

    let key = build_rate_limit_key(
        &headers,
        &request,
        Some(&config),
        true,
        &trusted_request_trust(),
    );
    assert_eq!(key, format!("ip:1.2.3.4|tenant:{tenant_id}"));
}

#[test]
fn retry_after_never_reports_zero_for_an_active_window() {
    assert_eq!(rate_limit_retry_after(Duration::from_millis(999)), 1);
    assert_eq!(rate_limit_retry_after(Duration::from_secs(2)), 2);
    assert_eq!(rate_limit_retry_after(Duration::ZERO), 1);
}

#[test]
fn diagnostic_key_fingerprint_is_stable_and_redacted() {
    let raw = "ip:192.0.2.10|tenant:550e8400-e29b-41d4-a716-446655440000";
    let fingerprint = rate_limit_key_fingerprint(raw);

    assert_eq!(fingerprint.len(), 16);
    assert_ne!(fingerprint, raw);
    assert!(!fingerprint.contains("192.0.2.10"));
    assert!(!fingerprint.contains("550e8400"));
}

#[test]
fn build_rate_limit_key_adds_trusted_tenant_dimension_for_direct_token() {
    let config = test_auth_config();
    let tenant_id = Uuid::new_v4();
    let token = encode_access_token(
        &config,
        Uuid::new_v4(),
        tenant_id,
        UserRole::Admin,
        Uuid::new_v4(),
    )
    .expect("token");

    let mut headers = HeaderMap::new();
    headers.insert("x-forwarded-for", "1.2.3.4".parse().unwrap());
    headers.insert(
        header::AUTHORIZATION,
        format!("Bearer {token}").parse().unwrap(),
    );
    let request = request_with_peer_ip(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 10)));

    let key = build_rate_limit_key(
        &headers,
        &request,
        Some(&config),
        true,
        &trusted_request_trust(),
    );
    assert_eq!(key, format!("ip:1.2.3.4|tenant:{tenant_id}"));
}

#[test]
fn build_rate_limit_key_adds_oauth_app_dimension_for_oauth_token() {
    let config = test_auth_config();
    let tenant_id = Uuid::new_v4();
    let client_id = Uuid::new_v4();
    let token = encode_oauth_access_token(
        &config,
        Uuid::new_v4(),
        tenant_id,
        UserRole::Customer,
        client_id,
        &["catalog:read".to_string()],
        "client_credentials",
        3600,
        Uuid::new_v4(),
    )
    .expect("token");

    let mut headers = HeaderMap::new();
    headers.insert("x-forwarded-for", "1.2.3.4".parse().unwrap());
    headers.insert(
        header::AUTHORIZATION,
        format!("Bearer {token}").parse().unwrap(),
    );
    let request = request_with_peer_ip(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 10)));

    let key = build_rate_limit_key(
        &headers,
        &request,
        Some(&config),
        true,
        &trusted_request_trust(),
    );
    assert_eq!(
        key,
        format!("ip:1.2.3.4|tenant:{tenant_id}|oauth_app:{client_id}")
    );
}

#[test]
fn build_rate_limit_key_ignores_spoofed_forwarded_ip_for_untrusted_peer() {
    let mut headers = HeaderMap::new();
    headers.insert("x-forwarded-for", "203.0.113.8".parse().unwrap());
    let request = request_with_peer_ip(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50)));

    let key = build_rate_limit_key(
        &headers,
        &request,
        Some(&test_auth_config()),
        false,
        &trusted_request_trust(),
    );

    assert_eq!(key, "ip:192.168.1.50");
}

#[test]
fn build_rate_limit_key_cannot_be_changed_by_spoofing_a_leftmost_proxy_hop() {
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-forwarded-for",
        "198.51.100.66, 203.0.113.8".parse().unwrap(),
    );
    let request = request_with_peer_ip(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 10)));

    let key = build_rate_limit_key(
        &headers,
        &request,
        Some(&test_auth_config()),
        false,
        &trusted_request_trust(),
    );

    assert_eq!(key, "ip:203.0.113.8");
}

#[test]
fn mapped_ipv4_cannot_partition_http_or_websocket_ip_quota() {
    let headers = HeaderMap::new();
    let settings = RequestTrustSettings::default();
    let v4: IpAddr = "192.0.2.1".parse().unwrap();
    let mapped: IpAddr = "::ffff:192.0.2.1".parse().unwrap();
    let request = request_with_peer_ip(mapped);
    assert_eq!(
        extract_client_id_for_request(&headers, &request, &settings),
        "ip:192.0.2.1"
    );
    assert_eq!(
        rate_limit_ip_key(&headers, Some(mapped), &settings),
        rate_limit_ip_key(&headers, Some(v4), &settings)
    );
}

#[test]
fn redis_rate_limit_key_is_bounded_stable_and_redacts_identity() {
    let identity = "ip:1.2.3.4|tenant:550e8400-e29b-41d4-a716-446655440000";
    let first = redis_rate_limit_key("rustok:rate-limit:api", identity);
    let second = redis_rate_limit_key("rustok:rate-limit:api", identity);

    assert_eq!(first, second);
    assert!(first.starts_with("rustok:rate-limit:api:v1:sha256:"));
    assert!(!first.contains("1.2.3.4"));
    assert!(!first.contains("550e8400"));
    assert!(first.len() < 160);
}

#[tokio::test]
async fn redis_operation_timeout_bounds_stalled_backend_work() {
    let error = redis_with_timeout(
        Duration::from_millis(5),
        "test rate-limit operation",
        std::future::pending::<Result<(), std::io::Error>>(),
    )
    .await
    .unwrap_err();

    assert!(error.contains("timed out"));
}

#[tokio::test]
async fn redis_connection_timeout_includes_waiting_for_initializer() {
    let client = redis::Client::open("redis://127.0.0.1:6379/").expect("Redis client");
    let limiter = RateLimiter::with_redis(
        RateLimitConfig::new(5, 60),
        client.clone(),
        "rate-limit-initializer-test".to_string(),
    );
    let RateLimiterBackend::Redis { connection, .. } = &limiter.backend else {
        panic!("expected Redis backend");
    };

    let held_slot = Arc::clone(connection);
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let initializer = tokio::spawn(async move {
        held_slot
            .get_or_try_init(|| async move {
                started_tx.send(()).expect("initializer started");
                std::future::pending::<Result<redis::aio::ConnectionManager, String>>().await
            })
            .await
            .map(|_| ())
    });
    started_rx.await.expect("initialization slot acquired");

    let result = tokio::time::timeout(
        RATE_LIMIT_REDIS_OPERATION_TIMEOUT + Duration::from_secs(2),
        limiter.redis_connection(&client, connection),
    )
    .await;
    initializer.abort();
    assert!(
        initializer
            .await
            .expect_err("initializer cancelled")
            .is_cancelled()
    );

    let Err(error) = result.expect("waiting for initializer must also be bounded") else {
        panic!("stalled initialization cannot succeed");
    };
    assert!(error.contains("timed out"));
    assert!(connection.get().is_none());
}

#[test]
fn redis_window_millis_saturate_at_i64_max() {
    assert_eq!(bounded_redis_window_millis(Duration::MAX), i64::MAX);
    assert_eq!(bounded_redis_window_millis(Duration::ZERO), 1);
    assert_eq!(
        bounded_redis_window_millis(Duration::from_millis(1500)),
        1500
    );
}

#[test]
fn redis_rate_limit_result_rejects_invalid_counters_and_expiry() {
    for (count, ttl) in [(-1, 1000), (0, 1000), (1, -1), (1, -2), (1, 2001)] {
        assert!(matches!(
            decode_redis_rate_limit_result(count, ttl, 2000),
            Err(RateLimitCheckError::BackendUnavailable(_))
        ));
    }
    assert_eq!(decode_redis_rate_limit_result(1, 0, 2000).unwrap(), (1, 0));
    assert_eq!(
        decode_redis_rate_limit_result(2, 1501, 2000).unwrap(),
        (2, 2)
    );
}

#[test]
fn redis_health_probe_requires_creation_increment_and_nonextended_expiry() {
    assert!(validate_redis_health_probe((1, 5000), (2, 4999)).is_ok());
    assert!(validate_redis_health_probe((1, 5000), (2, 5000)).is_ok());
    for (first, second) in [
        ((2, 5000), (3, 4999)),
        ((1, 5000), (1, 4999)),
        ((1, 4998), (2, 4999)),
        ((1, 5001), (2, 4999)),
        ((1, 5000), (2, -1)),
        ((1, 5000), (2, 0)),
        ((1, 4999), (2, 4998)),
    ] {
        assert!(validate_redis_health_probe(first, second).is_err());
    }
}

#[tokio::test]
#[ignore = "requires an isolated Redis instance via RUSTOK_CACHE_REAL_REDIS_URL"]
async fn real_redis_rate_limit_preserves_precision_and_rejects_corrupt_counters() {
    let url = std::env::var("RUSTOK_CACHE_REAL_REDIS_URL").expect("isolated Redis URL");
    let client = redis::Client::open(url).expect("Redis client");
    let mut connection = client.get_multiplexed_async_connection().await.unwrap();
    let prefix = format!("rate-limit-regression:{}", Uuid::new_v4());
    let key = redis_rate_limit_key(&prefix, "client");
    let script = Script::new(RATE_LIMIT_REDIS_SCRIPT_SOURCE);
    let window_ms = 60_501_i64;

    let (count, ttl): (i64, i64) = script
        .key(&key)
        .arg(window_ms)
        .invoke_async(&mut connection)
        .await
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(ttl, window_ms);

    let _: () = redis::cmd("SET")
        .arg(&key)
        .arg(-1)
        .query_async(&mut connection)
        .await
        .unwrap();
    let limiter = RateLimiter::with_redis(RateLimitConfig::new(5, 60), client, prefix);
    for _ in 0..2 {
        assert!(matches!(
            limiter.check_rate_limit("client").await,
            Err(RateLimitCheckError::BackendUnavailable(_))
        ));
    }
    let stored: i64 = redis::cmd("GET")
        .arg(&key)
        .query_async(&mut connection)
        .await
        .unwrap();
    assert_eq!(stored, -1);
    let ttl: i64 = redis::cmd("PTTL")
        .arg(&key)
        .query_async(&mut connection)
        .await
        .unwrap();
    assert!(ttl > 0 && ttl <= 60_000);

    // A longer configured window from another writer must not be silently
    // shortened, renewed, or charged under the local policy.
    let _: () = redis::cmd("SET")
        .arg(&key)
        .arg(2)
        .arg("PX")
        .arg(120_000)
        .query_async(&mut connection)
        .await
        .unwrap();
    assert!(matches!(
        limiter.check_rate_limit("client").await,
        Err(RateLimitCheckError::BackendUnavailable(_))
    ));
    let stored: i64 = redis::cmd("GET")
        .arg(&key)
        .query_async(&mut connection)
        .await
        .unwrap();
    assert_eq!(stored, 2);
    let ttl: i64 = redis::cmd("PTTL")
        .arg(&key)
        .query_async(&mut connection)
        .await
        .unwrap();
    assert!(ttl > 60_000 && ttl <= 120_000);

    // Probe exercises real writes without charging the existing user key.
    limiter.check_backend_health().await.unwrap();
    let stored: i64 = redis::cmd("GET")
        .arg(&key)
        .query_async(&mut connection)
        .await
        .unwrap();
    assert_eq!(stored, 2);

    // Overflow must not leave persistent counters blocked indefinitely.
    for invalid in ["9223372036854775807", "9223372036854775808"] {
        let _: () = redis::cmd("SET")
            .arg(&key)
            .arg(invalid)
            .query_async(&mut connection)
            .await
            .unwrap();
        for _ in 0..2 {
            assert!(matches!(
                limiter.check_rate_limit("client").await,
                Err(RateLimitCheckError::BackendUnavailable(_))
            ));
        }
        let stored: String = redis::cmd("GET")
            .arg(&key)
            .query_async(&mut connection)
            .await
            .unwrap();
        assert_eq!(stored, invalid);
        let ttl: i64 = redis::cmd("PTTL")
            .arg(&key)
            .query_async(&mut connection)
            .await
            .unwrap();
        assert!(ttl > 0 && ttl <= 60_000);
    }

    // GET can also fail on a restored wrong-type key.
    let _: u64 = redis::cmd("DEL")
        .arg(&key)
        .query_async(&mut connection)
        .await
        .unwrap();
    let _: u64 = redis::cmd("RPUSH")
        .arg(&key)
        .arg("invalid-counter")
        .query_async(&mut connection)
        .await
        .unwrap();
    assert!(matches!(
        limiter.check_rate_limit("client").await,
        Err(RateLimitCheckError::BackendUnavailable(_))
    ));
    let ttl: i64 = redis::cmd("PTTL")
        .arg(&key)
        .query_async(&mut connection)
        .await
        .unwrap();
    assert!(ttl > 0 && ttl <= 60_000);

    let deleted: u64 = redis::cmd("DEL")
        .arg(&key)
        .query_async(&mut connection)
        .await
        .unwrap();
    assert_eq!(deleted, 1);
}

#[tokio::test]
async fn rate_limited_response_includes_contract_headers() {
    let response = rate_limited_response(&RateLimitExceeded::new(20, 42));

    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(response.headers()["retry-after"], "42");
    assert_eq!(response.headers()["x-ratelimit-limit"], "20");
    assert_eq!(response.headers()["x-ratelimit-remaining"], "0");
    assert_eq!(response.headers()["x-ratelimit-reset"], "42");
    assert_eq!(response.headers()["content-type"], "application/json");
    let body = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        body,
        serde_json::json!({
            "code": "rate_limit_exceeded",
            "message": "Rate limit exceeded"
        })
    );
}

#[tokio::test]
async fn redis_backend_errors_do_not_expose_connection_or_reply_details() {
    let result = redis_with_timeout(
        Duration::from_secs(1),
        "redis rate-limit script",
        std::future::ready(Err::<(), _>(std::io::Error::other(
            "backend reply with password=secret",
        ))),
    )
    .await;
    assert_eq!(result.unwrap_err(), "redis rate-limit script failed");
}

#[test]
fn rate_limit_backend_unavailable_response_includes_contract_headers_and_status() {
    let response = rate_limit_backend_unavailable_response();

    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()["retry-after"], "1");
    assert_eq!(response.headers()["content-type"], "application/json");
}

#[test]
fn matching_path_policy_uses_first_matching_policy_order() {
    let oauth = PathRateLimitPolicy {
        limiter: Arc::new(RateLimiter::new_with_namespace(
            RateLimitConfig::new(1, 60),
            "oauth",
        )),
        paths: RateLimitPaths::Prefixes(vec!["/api/oauth", "/api/auth"]),
    };
    let auth = PathRateLimitPolicy {
        limiter: Arc::new(RateLimiter::new_with_namespace(
            RateLimitConfig::new(1, 60),
            "auth",
        )),
        paths: RateLimitPaths::Prefixes(vec!["/api/auth"]),
    };
    let api = PathRateLimitPolicy {
        limiter: Arc::new(RateLimiter::new_with_namespace(
            RateLimitConfig::new(1, 60),
            "api",
        )),
        paths: RateLimitPaths::Prefixes(vec!["/api"]),
    };

    let policies = vec![oauth, auth, api];

    let selected = matching_path_policy(&policies, "/api/auth/login", None).expect("policy");

    assert_eq!(selected.limiter.namespace(), "oauth");
}

#[test]
fn matching_path_policy_does_not_overmatch_unrelated_path_segments() {
    let policies = vec![PathRateLimitPolicy {
        limiter: Arc::new(RateLimiter::new_with_namespace(
            RateLimitConfig::new(1, 60),
            "auth",
        )),
        paths: RateLimitPaths::Prefixes(vec!["/api/auth", "/health/ready"]),
    }];

    assert!(matching_path_policy(&policies, "/api/auth", None).is_some());
    assert!(matching_path_policy(&policies, "/api/auth/login", None).is_some());
    assert!(matching_path_policy(&policies, "/health/ready", None).is_some());
    assert!(matching_path_policy(&policies, "/api/authentication", None).is_none());
    assert!(matching_path_policy(&policies, "/api/auth2/login", None).is_none());
    assert!(matching_path_policy(&policies, "/health/readiness", None).is_none());
}

#[test]
fn matching_path_policy_respects_explicit_trailing_slash_prefixes() {
    let policies = vec![PathRateLimitPolicy {
        limiter: Arc::new(RateLimiter::new_with_namespace(
            RateLimitConfig::new(1, 60),
            "api",
        )),
        paths: RateLimitPaths::Prefixes(vec!["/api/"]),
    }];

    assert!(matching_path_policy(&policies, "/api/graphql", None).is_some());
    assert!(matching_path_policy(&policies, "/api/", None).is_some());
    assert!(matching_path_policy(&policies, "/apiculture", None).is_none());
}

#[test]
fn matching_path_policy_returns_none_for_unmatched_path() {
    let policies = vec![PathRateLimitPolicy {
        limiter: Arc::new(RateLimiter::new_with_namespace(
            RateLimitConfig::new(1, 60),
            "api",
        )),
        paths: RateLimitPaths::Prefixes(vec!["/api"]),
    }];

    assert!(matching_path_policy(&policies, "/health/ready", None).is_none());
}

#[test]
fn extract_bearer_token_rejects_duplicate_authorization_headers() {
    let mut headers = HeaderMap::new();
    headers.append(
        header::AUTHORIZATION,
        HeaderValue::from_static("Bearer token-one"),
    );
    headers.append(
        header::AUTHORIZATION,
        HeaderValue::from_static("Bearer token-two"),
    );

    assert_eq!(extract_bearer_token(&headers), None);
}
