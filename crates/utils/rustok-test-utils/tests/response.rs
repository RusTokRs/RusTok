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
        failure(json(body).json::<Value>().unwrap_err(), "invalid JSON", None);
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
    failure(
        check(201, Ok(b"true".as_slice()), 4).err().unwrap(),
        "unexpected HTTP status",
        None,
    );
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
        ResponseCheck::new("edit post", 204, 204, content_type, Ok::<_, ()>(body), 16)
            .unwrap()
    };
    check(None, b"").empty().unwrap();
    failure(
        check(None, b" ").empty().unwrap_err(),
        "expected empty body",
        None,
    );
    failure(
        check(Some("text/plain"), b"true").json::<bool>().unwrap_err(),
        "unexpected content type",
        None,
    );
    assert_eq!(
        check(Some("text/plain"), b"hello").text("text/plain").unwrap(),
        "hello"
    );
    assert_eq!(
        check(Some("application/octet-stream"), b"\xff")
            .binary("application/octet-stream")
            .unwrap(),
        b"\xff"
    );
    failure(
        check(Some("text/plain"), b"\xff").text("text/plain").unwrap_err(),
        "invalid UTF-8 text",
        None,
    );
}
