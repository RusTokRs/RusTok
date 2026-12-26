//! Selected native qualification cases exercise the actual compiled router
//! surfaces, without production DB, traffic or auth credentials.
#[cfg(feature = "embed-admin")]
use super::build_admin_router;
#[cfg(feature = "embed-storefront")]
use super::build_storefront_router;
#[cfg(feature = "embed-storefront")]
use axum::http::header::CACHE_CONTROL;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use tower::ServiceExt;

#[cfg(feature = "embed-admin")]
#[tokio::test]
async fn embedded_admin_rejects_missing_static_asset() {
    let app = build_admin_router();
    let response = app
        .oneshot(
            Request::builder()
                .uri("/pkg/rustok-release-probe-absent-asset.js")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[cfg(feature = "embed-storefront")]
#[tokio::test]
async fn embedded_storefront_rejects_duplicate_query_before_runtime_access() {
    let db = rustok_test_utils::setup_test_db().await;
    let app = build_storefront_router(rustok_api::HostRuntimeContext::new(db));
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/?lang=en&lang=ru")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(response.headers()[CACHE_CONTROL], "private, no-store");

    // A real mounted SSR route renders the fail-closed locale document,
    // rather than falling through to Home or calling an owner for invalid input.
    let absent = app
        .oneshot(
            Request::builder()
                .uri("/12/modules/release-probe")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(absent.status(), StatusCode::NOT_FOUND);
    assert_eq!(absent.headers()["x-robots-tag"], "noindex");
    assert!(
        absent.headers()[CACHE_CONTROL]
            .to_str()
            .unwrap()
            .contains("no-store")
    );
    let body = axum::body::to_bytes(absent.into_body(), 1024 * 1024)
        .await
        .unwrap();
    assert!(String::from_utf8_lossy(&body).contains("RusToK Storefront"));
}
