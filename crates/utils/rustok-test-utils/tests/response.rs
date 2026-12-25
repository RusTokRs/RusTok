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

#[test]
fn duplicate_json_members_cannot_be_collapsed_into_a_successful_assertion() {
    for body in [
        br#"{"id":1,"id":2}"#.as_slice(),
        br#"{"nested":{"SYNTHETIC_SECRET":null,"SYNTHETIC_SECRET":true}}"#,
        br#"{"items":[{"name":1,"\u006eame":2}]}"#,
    ] {
        let response = json(body);
        failure(
            response.json::<Value>().unwrap_err(),
            "duplicate JSON object member",
            None,
        );
        failure(
            response.json_missing("/denied").unwrap_err(),
            "duplicate JSON object member",
            None,
        );
        failure(
            response.json_null("/id").unwrap_err(),
            "duplicate JSON object member",
            None,
        );
    }
    let valid =
        json(br#"{"left":{"name":1},"right":{"name":2},"list":[true,null,-1,1.25,"string"]}"#);
    assert_eq!(valid.json_at::<u32>("/right/name").unwrap(), 2);
    assert_eq!(valid.json_at::<f64>("/list/3").unwrap(), 1.25);
}

#[test]
fn absence_does_not_hide_malformed_array_indices_or_wrong_container_types() {
    let response = json(br#"{"items":[1,2],"scalar":7,"null":null,"keys":{"01":true,"-":false}}"#);
    for path in ["/items/01", "/items/-", "/items/+1", "/items/-1", "/items/"] {
        failure(
            response.json_missing(path).unwrap_err(),
            "invalid JSON array index",
            Some(path),
        );
    }
    for path in ["/scalar/field", "/null/field"] {
        failure(
            response.json_missing(path).unwrap_err(),
            "JSON pointer crosses a non-container",
            Some(path),
        );
    }
    response.json_missing("/items/2").unwrap();
    response.json_missing("/unavailable/child").unwrap();
    assert!(response.json_at::<bool>("/keys/01").unwrap());
    assert!(!response.json_at::<bool>("/keys/-").unwrap());

    // GraphQL error-only and explicitly null data are legitimate no-result
    // envelopes. This exception does not excuse a wrong nested shape.
    use rustok_test_utils::response::GraphqlCheck;
    use serde_json::json;
    let no_result = json!({"data": null, "errors": [{"message": "denied"}]});
    let check = GraphqlCheck::new("edit post", &no_result).unwrap();
    check.data_missing("/field").unwrap();
    check.data_null("").unwrap();
    assert!(check.data_missing("").is_err());
    let wrong = json!({"data":{"field":5}});
    failure(
        GraphqlCheck::new("edit post", &wrong)
            .unwrap()
            .data_missing("/field/child")
            .unwrap_err(),
        "JSON pointer crosses a non-container",
        Some("/field/child"),
    );
}

#[test]
fn media_type_rejects_ambiguous_and_malformed_headers() {
    fn check(media: &str) -> ResponseCheck<'_> {
        ResponseCheck::new("edit post", 200, 200, Some(media), Ok::<_, ()>(b"true"), 4).unwrap()
    }
    for invalid in [
        "application/json; charset",
        "application/json; charset=UTF-8, text/plain",
        "application/json; CHARSET=UTF-8; charset=ascii",
        "application/json; profile=\"unterminated",
        "application/json; profile=\"x\ny\"",
        "application/json\r\n",
        "application /json",
        "*/*",
    ] {
        failure(
            check(invalid).json::<bool>().unwrap_err(),
            "unexpected content type",
            None,
        );
    }
    // Comma and semicolon are allowed inside a correctly quoted parameter.
    for valid in [
        "Application/JSON; charset=UTF-8",
        "application/json; profile=\"a,b;c\"",
        "application/json; profile=\"a\\\"quoted\"",
    ] {
        assert!(check(valid).json::<bool>().unwrap());
    }
    failure(
        check("application/json").media_type("*/*").unwrap_err(),
        "invalid expected content type",
        None,
    );
}

#[test]
fn equal_invalid_http_statuses_do_not_pass() {
    for invalid in [0, 99, 600, 999] {
        let error = ResponseCheck::new("edit post", invalid, invalid, None, Ok::<_, ()>(b""), 0)
            .err()
            .unwrap();
        failure(error, "invalid HTTP status code", None);
    }
    for valid in [100, 200, 204, 599] {
        ResponseCheck::new("edit post", valid, valid, None, Ok::<_, ()>(b""), 0)
            .unwrap()
            .empty()
            .unwrap();
    }
}

#[cfg(feature = "axum")]
#[tokio::test]
async fn mounted_adapter_rejects_duplicate_headers_and_bounds_multi_chunk_streams() {
    use axum::{
        body::{Body, Bytes},
        http::{Response, StatusCode, header::CONTENT_TYPE},
    };
    use rustok_test_utils::response::axum::collect;
    let response = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "application/json")
        .header(CONTENT_TYPE, "application/json")
        .body(Body::from("true"))
        .unwrap();
    let collected = collect("edit post", StatusCode::OK, response, 4)
        .await
        .unwrap();
    failure(
        collected.check().json::<bool>().unwrap_err(),
        "unexpected content type",
        None,
    );
    failure(
        collected
            .header(CONTENT_TYPE, "application/json")
            .unwrap_err(),
        "unexpected HTTP header",
        None,
    );

    let chunks = || {
        Body::from_stream(futures_util::stream::iter([
            Ok::<_, std::io::Error>(Bytes::from_static(b"tr")),
            Ok(Bytes::from_static(b"ue")),
        ]))
    };
    let response = |body| {
        Response::builder()
            .status(StatusCode::OK)
            .header(CONTENT_TYPE, "application/json")
            .body(body)
            .unwrap()
    };
    assert!(
        collect("edit post", StatusCode::OK, response(chunks()), 4)
            .await
            .unwrap()
            .check()
            .json::<bool>()
            .unwrap()
    );
    failure(
        collect("edit post", StatusCode::OK, response(chunks()), 3)
            .await
            .err()
            .unwrap(),
        "bounded body collection failed",
        None,
    );
    collect("edit post", StatusCode::OK, response(Body::empty()), 0)
        .await
        .unwrap()
        .check()
        .empty()
        .unwrap();
    failure(
        collect("edit post", StatusCode::OK, response(Body::from("x")), 0)
            .await
            .err()
            .unwrap(),
        "bounded body collection failed",
        None,
    );
}
