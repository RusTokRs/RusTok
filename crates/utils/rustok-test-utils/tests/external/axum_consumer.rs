// Compiled in an independent Cargo project, with the public Axum adapter as
// a dev dependency. The consumer owns its routes, request and response data.
use axum::{
    Json, Router,
    body::Body,
    http::{Request, Response, StatusCode, header::HeaderName},
    routing::get,
};
use rustok_test_utils::response::axum::collect;
use serde_json::json;
use tower::ServiceExt;

async fn request(router: Router, path: &str) -> Response<Body> {
    router
        .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
        .await
        .unwrap()
}

#[tokio::test]
async fn independent_router_preserves_typed_response_and_headers() {
    let router = Router::new().route(
        "/measurements/current",
        get(|| async {
            (
                [(HeaderName::from_static("x-observation-source"), "sensor")],
                Json(json!({"reading": {"count": 42, "optional": null}})),
            )
        }),
    );
    let response = request(router, "/measurements/current").await;
    let collected = collect("read measurement", StatusCode::OK, response, 128)
        .await
        .unwrap();
    collected
        .header(HeaderName::from_static("x-observation-source"), "sensor")
        .unwrap();
    let check = collected.check();
    assert_eq!(check.json_at::<u64>("/reading/count").unwrap(), 42);
    check.json_null("/reading/optional").unwrap();
    check.json_missing("/reading/unavailable").unwrap();
    assert!(check.json_at::<String>("/reading/count").is_err());
}

#[tokio::test]
async fn independent_router_rejects_ambiguous_headers_and_media_type() {
    let router = Router::new().route(
        "/measurements/current",
        get(|| async {
            Response::builder()
                .header("content-type", "application/json")
                .header("content-type", "text/plain")
                .header("x-observation-source", "sensor")
                .header("x-observation-source", "SYNTHETIC_PRIVATE_VALUE")
                .body(Body::from("42"))
                .unwrap()
        }),
    );
    let collected = collect(
        "read measurement",
        StatusCode::OK,
        request(router, "/measurements/current").await,
        2,
    )
    .await
    .unwrap();
    let header_error = collected
        .header(HeaderName::from_static("x-observation-source"), "sensor")
        .unwrap_err();
    assert!(header_error.to_string().contains("unexpected HTTP header"));
    assert!(!format!("{header_error:?} {header_error}").contains("SYNTHETIC_PRIVATE_VALUE"));
    let media_error = collected.check().json::<u64>().unwrap_err();
    assert!(media_error.to_string().contains("unexpected content type"));
}

#[tokio::test]
async fn independent_router_rejects_wrong_status_and_oversized_body() {
    let router = Router::new().route(
        "/measurements/current",
        get(|| async {
            Response::builder()
                .status(StatusCode::ACCEPTED)
                .header("content-type", "application/json")
                .body(Body::from("SYNTHETIC_PRIVATE_VALUE"))
                .unwrap()
        }),
    );
    let status = collect(
        "read measurement",
        StatusCode::OK,
        request(router.clone(), "/measurements/current").await,
        0,
    )
    .await
    .err()
    .unwrap();
    assert!(status.to_string().contains("expected 200, actual 202"));
    let bounded = collect(
        "read measurement",
        StatusCode::ACCEPTED,
        request(router, "/measurements/current").await,
        4,
    )
    .await
    .err()
    .unwrap();
    assert!(
        bounded
            .to_string()
            .contains("bounded body collection failed")
    );
    for error in [status, bounded] {
        assert!(!format!("{error:?} {error}").contains("SYNTHETIC_PRIVATE_VALUE"));
    }
}
