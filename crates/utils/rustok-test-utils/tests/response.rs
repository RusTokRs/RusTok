use rustok_test_utils::response::{ResponseCheck, ResponseError};
use serde::Deserialize;
use serde_json::Value;

fn json(body: &[u8]) -> ResponseCheck<'_> {
    ResponseCheck::new(
        "edit post",
        200,
        200,
        Some("application/json; charset=utf-8"),
        Ok::<_, ()>(body),
        1024,
    )
    .unwrap()
}

fn failure(error: ResponseError, assertion: &str, path: Option<&str>) {
    for diagnostic in [error.to_string(), format!("{error:?}")] {
        assert!(diagnostic.contains("edit post"));
        assert!(diagnostic.contains(assertion));
        if let Some(path) = path {
            assert!(diagnostic.contains(path));
        }
        assert!(!diagnostic.contains("SYNTHETIC_SECRET"));
    }
}

#[test]
fn correct_status_cannot_hide_invalid_json() {
    for body in [b"SYNTHETIC_SECRET".as_slice(), b"{", b"true false", b""] {
        failure(
            json(body).json::<Value>().unwrap_err(),
            "invalid JSON",
            None,
        );
    }
    assert!(json(b"true").json::<bool>().unwrap());
    assert_eq!(json(b"\"created\"").json::<String>().unwrap(), "created");
}

#[derive(Debug, Deserialize)]
struct Payload {
    #[serde(rename = "count")]
    _count: u32,
}

#[test]
fn typed_paths_distinguish_missing_null_and_wrong_shape_without_leaking_values() {
    let response = json(br#"{"items":[{"count":"SYNTHETIC_SECRET"},null,{"count":3}]}"#);
    assert_eq!(response.json_at::<u32>("/items/2/count").unwrap(), 3);
    response.json_null("/items/1").unwrap();
    response.json_missing("/items/3").unwrap();
    failure(
        response.json_at::<Payload>("/items/0").unwrap_err(),
        "unexpected JSON type or shape",
        Some("/items/0"),
    );
    failure(
        response.json_at::<Option<u32>>("/items/1").unwrap_err(),
        "unexpected JSON null",
        Some("/items/1"),
    );
    failure(
        response.json_at::<Value>("/items/3").unwrap_err(),
        "missing JSON path",
        Some("/items/3"),
    );
    failure(
        response.json_missing("/items/1").unwrap_err(),
        "expected missing JSON path",
        Some("/items/1"),
    );
    failure(
        response.json_null("/items/3").unwrap_err(),
        "missing JSON path",
        Some("/items/3"),
    );
}

#[test]
fn status_body_limit_and_collection_fail_closed() {
    let check = |status, body: Result<&'static [u8], &'static str>, limit| {
        ResponseCheck::new(
            "edit post",
            200,
            status,
            Some("application/json"),
            body,
            limit,
        )
    };
    assert!(
        check(200, Ok(b"true".as_slice()), 4)
            .unwrap()
            .json::<bool>()
            .unwrap()
    );
    let mismatch = check(201, Ok(b"SYNTHETIC_SECRET".as_slice()), 4)
        .err()
        .unwrap();
    assert!(mismatch.to_string().contains("expected 200, actual 201"));
    failure(mismatch, "unexpected HTTP status", None);
    failure(
        check(200, Ok(b"true ".as_slice()), 4).err().unwrap(),
        "body exceeds byte limit",
        None,
    );
    failure(
        check(200, Err("SYNTHETIC_SECRET"), 4).err().unwrap(),
        "body collection failed",
        None,
    );
}

#[test]
fn formats_are_explicit() {
    let check = |content_type: Option<&'static str>, body: &'static [u8]| {
        ResponseCheck::new("edit post", 204, 204, content_type, Ok::<_, ()>(body), 16).unwrap()
    };
    check(None, b"").empty().unwrap();
    failure(
        check(None, b" ").empty().unwrap_err(),
        "expected empty body",
        None,
    );
    failure(
        check(Some("text/plain"), b"true")
            .json::<bool>()
            .unwrap_err(),
        "unexpected content type",
        None,
    );
    assert_eq!(
        check(Some("text/plain"), b"hello")
            .text("text/plain")
            .unwrap(),
        "hello"
    );
    assert_eq!(
        check(Some("application/octet-stream"), b"\xff")
            .binary("application/octet-stream")
            .unwrap(),
        b"\xff"
    );
    failure(
        check(Some("text/plain"), b"\xff")
            .text("text/plain")
            .unwrap_err(),
        "invalid UTF-8 text",
        None,
    );
}

#[test]
fn malformed_pointer_cannot_pass_missing_check() {
    let response = json(br#"{"a/b":{"~":1}}"#);
    assert_eq!(response.json_at::<u32>("/a~1b/~0").unwrap(), 1);
    failure(
        response.json_missing("/a~2b").unwrap_err(),
        "invalid JSON pointer",
        Some("/a~2b"),
    );
}

#[test]
fn graphql_errors_and_partial_data_are_independent() {
    use rustok_test_utils::response::GraphqlCheck;
    use serde_json::json;
    let value = json!({
        "data": {"result": {"public": 3, "denied": null}},
        "errors": [{
            "message": "SYNTHETIC_SECRET",
            "path": ["result", "denied"],
            "extensions": {"code": "DENIED"}
        }]
    });
    let check = GraphqlCheck::new("edit post", &value).unwrap();
    failure(
        check.assert_no_errors().err().unwrap(),
        "unexpected GraphQL error count",
        Some("/errors"),
    );
    check.assert_error_count(1).unwrap();
    check.error_code(0, "DENIED").unwrap();
    check
        .error_path(0, &[json!("result"), json!("denied")])
        .unwrap();
    check.data_null("/result/denied").unwrap();
    check.data_missing("/result/missing").unwrap();
    assert_eq!(check.data_at::<u32>("/result/public").unwrap(), 3);
    failure(
        check.error_code(0, "WRONG").unwrap_err(),
        "unexpected GraphQL error extension",
        Some("/extensions/code"),
    );
    failure(
        check.error_path(0, &[json!("wrong")]).unwrap_err(),
        "unexpected GraphQL error path",
        Some("/errors/path"),
    );
    failure(
        check.data_missing("/result/denied").unwrap_err(),
        "expected missing JSON path",
        Some("/result/denied"),
    );
    let leaked = json!({"data":{"denied":"SYNTHETIC_SECRET"},"errors":[{"message":"denied"}]});
    failure(
        GraphqlCheck::new("edit post", &leaked)
            .unwrap()
            .data_null("/denied")
            .unwrap_err(),
        "expected JSON null",
        Some("/denied"),
    );
    let success = json!({"data":{"created":true}});
    assert!(
        GraphqlCheck::new("edit post", &success)
            .unwrap()
            .assert_no_errors()
            .unwrap()
            .data_at::<bool>("/created")
            .unwrap()
    );
}

#[cfg(feature = "axum")]
#[tokio::test]
async fn mounted_adapter_rejects_invalid_json_and_stream_failures() {
    use axum::{
        body::{Body, Bytes},
        http::{Response, StatusCode},
    };
    use rustok_test_utils::response::axum::collect;

    let response = |body| {
        Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "application/json")
            .body(body)
            .unwrap()
    };
    let mismatch = collect(
        "edit post",
        StatusCode::CREATED,
        response(Body::from("SYNTHETIC_SECRET")),
        4,
    )
    .await
    .err()
    .unwrap();
    assert!(mismatch.to_string().contains("expected 201, actual 200"));
    failure(mismatch, "unexpected HTTP status", None);
    let exact = collect("edit post", StatusCode::OK, response(Body::from("true")), 4)
        .await
        .unwrap();
    assert!(exact.check().json::<bool>().unwrap());
    let invalid = collect(
        "edit post",
        StatusCode::OK,
        response(Body::from("SYNTHETIC_SECRET")),
        32,
    )
    .await
    .unwrap();
    failure(
        invalid.check().json::<Value>().unwrap_err(),
        "invalid JSON",
        None,
    );
    let too_large = collect(
        "edit post",
        StatusCode::OK,
        response(Body::from("true ")),
        4,
    )
    .await;
    failure(
        too_large.err().unwrap(),
        "bounded body collection failed",
        None,
    );
    let broken = Body::from_stream(futures_util::stream::iter([
        Ok(Bytes::from_static(b"true")),
        Err(std::io::Error::other("SYNTHETIC_SECRET")),
    ]));
    failure(
        collect("edit post", StatusCode::OK, response(broken), 32)
            .await
            .err()
            .unwrap(),
        "bounded body collection failed",
        None,
    );
}

#[test]
fn malformed_graphql_envelopes_cannot_claim_no_errors() {
    use rustok_test_utils::response::GraphqlCheck;
    use serde_json::json;
    for (envelope, assertion, path) in [
        (
            json!({"data":{"ok":true},"errors":[]}),
            "invalid GraphQL errors",
            Some("/errors"),
        ),
        (
            json!({"data":null}),
            "missing or null GraphQL data without errors",
            Some("/data"),
        ),
        (
            json!({"extensions":{"extra":"SYNTHETIC_SECRET"}}),
            "missing or null GraphQL data without errors",
            Some("/data"),
        ),
        (
            json!({"data":{"ok":true},"extensions":"SYNTHETIC_SECRET"}),
            "invalid GraphQL extensions",
            Some("/extensions"),
        ),
        (
            json!({"data":{"ok":true},"unexpected":"SYNTHETIC_SECRET"}),
            "unexpected GraphQL response member",
            None,
        ),
        (
            json!({"errors":[{"message": "SYNTHETIC_SECRET", "extensions": 42}]}),
            "invalid GraphQL error extensions",
            Some("/errors/extensions"),
        ),
        (
            json!({"errors":[{"message":"SYNTHETIC_SECRET","path":["result",-1]}]}),
            "invalid GraphQL error path",
            Some("/errors/path"),
        ),
        (
            json!({"errors":[{"message":"SYNTHETIC_SECRET","path":["result",true]}]}),
            "invalid GraphQL error path",
            Some("/errors/path"),
        ),
        (
            json!({"errors":[{"message":"SYNTHETIC_SECRET","locations":[{"line":0,"column":1}]}]}),
            "invalid GraphQL error locations",
            Some("/errors/locations"),
        ),
        (
            json!({"errors":[{"message":42}]}),
            "invalid GraphQL error message",
            Some("/errors/message"),
        ),
    ] {
        failure(
            GraphqlCheck::new("edit post", &envelope)
                .err()
                .expect("invalid envelope"),
            assertion,
            path,
        );
    }
    for envelope in [
        json!({"errors":[{"message":"denied","extensions":{"code":"DENIED"}}]}),
        json!({"data":null,"errors":[{"message":"failed","path":["result",0],"locations":[{"line":1,"column":2}]}]}),
        json!({"data":{"result":null},"errors":[{"message":"failed","path":["result"]}],"extensions":{"trace":"opaque"}}),
    ] {
        let check = GraphqlCheck::new("edit post", &envelope).unwrap();
        check.assert_error_count(1).unwrap();
        assert!(check.assert_no_errors().is_err());
    }
}
