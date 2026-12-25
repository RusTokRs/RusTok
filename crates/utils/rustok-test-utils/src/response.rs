//! Transport-independent assertions for bounded response bodies.
//!
//! Consumers own routing, authentication and body collection. Pass only a
//! static operation label and static expected field paths to diagnostics.

use serde::{
    Deserialize, Deserializer,
    de::{DeserializeOwned, MapAccess, SeqAccess, Visitor},
};
use serde_json::Value;
use std::{collections::BTreeSet, fmt};

/// A failure deliberately omitting response values and decoder error text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResponseError {
    operation: &'static str,
    assertion: &'static str,
    path: Option<&'static str>,
    status: Option<(u16, u16)>,
}

impl fmt::Display for ResponseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.operation, self.assertion)?;
        if let Some(path) = self.path {
            write!(f, " at JSON pointer {path}")?;
        }
        if let Some((expected, actual)) = self.status {
            write!(f, " (expected {expected}, actual {actual})")?;
        }
        Ok(())
    }
}

impl std::error::Error for ResponseError {}

/// Checks a response against an explicit body contract without a router dependency.
///
/// The caller must enforce the same limit while collecting a streaming body.
/// Collection failures are mapped without retaining their (possibly sensitive) text.
pub struct ResponseCheck<'a> {
    operation: &'static str,
    content_type: Option<&'a str>,
    body: &'a [u8],
}

impl<'a> ResponseCheck<'a> {
    /// Verifies the exact status and accepts at most `limit` bytes.
    pub fn new<E>(
        operation: &'static str,
        expected_status: u16,
        actual_status: u16,
        content_type: Option<&'a str>,
        body: Result<&'a [u8], E>,
        limit: usize,
    ) -> Result<Self, ResponseError> {
        let fail = |assertion| ResponseError {
            operation,
            assertion,
            path: None,
            status: None,
        };
        check_status(operation, expected_status, actual_status)?;
        let body = body.map_err(|_| fail("body collection failed"))?;
        if body.len() > limit {
            return Err(fail("body exceeds byte limit"));
        }
        Ok(Self {
            operation,
            content_type,
            body,
        })
    }

    fn fail(&self, assertion: &'static str, path: Option<&'static str>) -> ResponseError {
        ResponseError {
            operation: self.operation,
            assertion,
            path,
            status: None,
        }
    }

    /// Checks one well-formed concrete media type, case-insensitively.
    /// Parameters are validated but do not participate in the comparison.
    /// The expectation is a bare type/subtype, not an Accept media range.
    pub fn media_type(&self, expected: &str) -> Result<(), ResponseError> {
        let expected = parse_media_type(expected, false)
            .ok_or_else(|| self.fail("invalid expected content type", None))?;
        let actual = self
            .content_type
            .and_then(|value| parse_media_type(value, true))
            .ok_or_else(|| self.fail("unexpected content type", None))?;
        if actual.eq_ignore_ascii_case(expected) {
            Ok(())
        } else {
            Err(self.fail("unexpected content type", None))
        }
    }

    /// Requires a truly empty body, not JSON null or whitespace.
    pub fn empty(&self) -> Result<(), ResponseError> {
        if self.body.is_empty() {
            Ok(())
        } else {
            Err(self.fail("expected empty body", None))
        }
    }

    /// Returns bytes for an explicitly declared media type.
    pub fn binary(&self, media_type: &str) -> Result<&'a [u8], ResponseError> {
        self.media_type(media_type)?;
        Ok(self.body)
    }

    /// Returns UTF-8 text for an explicitly declared media type.
    pub fn text(&self, media_type: &str) -> Result<&'a str, ResponseError> {
        std::str::from_utf8(self.binary(media_type)?)
            .map_err(|_| self.fail("invalid UTF-8 text", None))
    }

    fn json_value(&self) -> Result<Value, ResponseError> {
        self.media_type("application/json")?;
        let shape: UniqueJsonMembers =
            serde_json::from_slice(self.body).map_err(|_| self.fail("invalid JSON", None))?;
        if shape.0 {
            return Err(self.fail("duplicate JSON object member", None));
        }
        serde_json::from_slice(self.body).map_err(|_| self.fail("invalid JSON", None))
    }

    /// Decodes a non-null JSON response, including scalar JSON.
    pub fn json<T: DeserializeOwned>(&self) -> Result<T, ResponseError> {
        self.json_at("")
    }

    /// Decodes a non-null JSON value at an RFC 6901 JSON pointer.
    ///
    /// Use a static, expected path; never put dynamic response values in it.
    /// An empty pointer refers to the entire response.
    pub fn json_at<T: DeserializeOwned>(&self, path: &'static str) -> Result<T, ResponseError> {
        decode_at(&self.json_value()?, self.operation, path)
    }

    /// Checks that a path exists and explicitly contains JSON null.
    pub fn json_null(&self, path: &'static str) -> Result<(), ResponseError> {
        check_null(&self.json_value()?, self.operation, path)
    }

    /// Checks that a JSON pointer is absent, distinct from explicit null.
    pub fn json_missing(&self, path: &'static str) -> Result<(), ResponseError> {
        check_missing(&self.json_value()?, self.operation, path)
    }
}

fn error(
    operation: &'static str,
    assertion: &'static str,
    path: Option<&'static str>,
) -> ResponseError {
    ResponseError {
        operation,
        assertion,
        path,
        status: None,
    }
}

fn check_status(operation: &'static str, expected: u16, actual: u16) -> Result<(), ResponseError> {
    if !(100..=599).contains(&expected) || !(100..=599).contains(&actual) {
        return Err(error(operation, "invalid HTTP status code", None));
    }
    if expected != actual {
        return Err(status_error(operation, expected, actual));
    }
    Ok(())
}

fn status_error(operation: &'static str, expected: u16, actual: u16) -> ResponseError {
    ResponseError {
        operation,
        assertion: "unexpected HTTP status",
        path: None,
        status: Some((expected, actual)),
    }
}

fn validate_pointer(operation: &'static str, path: &'static str) -> Result<(), ResponseError> {
    let invalid = || error(operation, "invalid JSON pointer", Some(path));
    if !path.is_empty() && !path.starts_with('/') {
        return Err(invalid());
    }
    let mut bytes = path.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'~' && !matches!(bytes.next(), Some(b'0' | b'1')) {
            return Err(invalid());
        }
    }
    Ok(())
}

fn pointer<'a>(
    value: &'a Value,
    operation: &'static str,
    path: &'static str,
) -> Result<Option<&'a Value>, ResponseError> {
    validate_pointer(operation, path)?;
    let Some(references) = path.strip_prefix('/') else {
        return Ok(Some(value));
    };
    let mut current = value;
    for reference in references.split('/') {
        // RFC 6901 unescaping order: ~1 before ~0.
        let token = reference.replace("~1", "/").replace("~0", "~");
        let next = match current {
            Value::Object(object) => object.get(&token),
            Value::Array(items) => {
                if token.is_empty()
                    || (token.len() > 1 && token.starts_with('0'))
                    || !token.bytes().all(|byte| byte.is_ascii_digit())
                {
                    return Err(error(operation, "invalid JSON array index", Some(path)));
                }
                // A canonical numeric index beyond usize is outside every
                // addressable array, not an alternative spelling of an index.
                token
                    .parse::<usize>()
                    .ok()
                    .and_then(|index| items.get(index))
            }
            _ => {
                return Err(error(
                    operation,
                    "JSON pointer crosses a non-container",
                    Some(path),
                ));
            }
        };
        let Some(next) = next else {
            return Ok(None);
        };
        current = next;
    }
    Ok(Some(current))
}

// Traverse the bounded input before Value materialization can silently collapse
// duplicate member names. Keep serde_json's own number/Unicode/depth semantics
// for the second typed parse, rather than implementing a second JSON parser.
struct UniqueJsonMembers(bool);

impl<'de> Deserialize<'de> for UniqueJsonMembers {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(JsonMemberVisitor)
    }
}

struct JsonMemberVisitor;
impl<'de> Visitor<'de> for JsonMemberVisitor {
    type Value = UniqueJsonMembers;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Self::Value, E> {
        Ok(UniqueJsonMembers(false))
    }
    fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Self::Value, E> {
        Ok(UniqueJsonMembers(false))
    }
    fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Self::Value, E> {
        Ok(UniqueJsonMembers(false))
    }
    fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> {
        Ok(UniqueJsonMembers(false))
    }
    fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<Self::Value, E> {
        Ok(UniqueJsonMembers(false))
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
        Ok(UniqueJsonMembers(false))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut duplicate = false;
        while let Some(member) = seq.next_element::<UniqueJsonMembers>()? {
            duplicate |= member.0;
        }
        Ok(UniqueJsonMembers(duplicate))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut names = BTreeSet::new();
        let mut duplicate = false;
        while let Some(name) = map.next_key::<String>()? {
            duplicate |= !names.insert(name);
            duplicate |= map.next_value::<UniqueJsonMembers>()?.0;
        }
        Ok(UniqueJsonMembers(duplicate))
    }
}

// The SDK intentionally has no mandatory HTTP stack dependency. Validate the
// narrow RFC 9110 Content-Type grammar here, not general HTTP header syntax.
fn parse_media_type(value: &str, allow_parameters: bool) -> Option<&str> {
    let value = value.trim_matches([' ', '\t']);
    let mut rest = value.as_bytes();
    let kind = media_token(&mut rest)?;
    rest = rest.strip_prefix(b"/")?;
    let subtype = media_token(&mut rest)?;
    if kind == b"*" || subtype == b"*" {
        return None;
    }
    let base = &value[..value.len() - rest.len()];
    let mut names = BTreeSet::new();
    loop {
        skip_ows(&mut rest);
        if rest.is_empty() {
            return Some(base);
        }
        if !allow_parameters {
            return None;
        }
        rest = rest.strip_prefix(b";")?;
        skip_ows(&mut rest);
        // RFC 9110 permits empty parameter slots.
        if rest.is_empty() || rest.starts_with(b";") {
            continue;
        }
        let name = media_token(&mut rest)?;
        if !names.insert(name.to_ascii_lowercase()) {
            return None;
        }
        rest = rest.strip_prefix(b"=")?;
        if rest.starts_with(b"\"") {
            rest = quoted_parameter(rest)?;
        } else {
            media_token(&mut rest)?;
        }
    }
}

fn skip_ows(rest: &mut &[u8]) {
    *rest = &rest[rest
        .iter()
        .take_while(|byte| matches!(**byte, b' ' | b'\t'))
        .count()..];
}

fn media_token<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    let length = rest
        .iter()
        .take_while(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(*byte))
        .count();
    if length == 0 {
        return None;
    }
    let (token, tail) = rest.split_at(length);
    *rest = tail;
    Some(token)
}

fn quoted_parameter(value: &[u8]) -> Option<&[u8]> {
    let mut index = 1;
    while let Some(&byte) = value.get(index) {
        match byte {
            b'"' => return Some(&value[index + 1..]),
            b'\\' => {
                index += 1;
                let escaped = *value.get(index)?;
                if !matches!(escaped, b'\t' | b' '..=b'~' | 0x80..=0xff) {
                    return None;
                }
            }
            b'\t' | b' ' | b'!' | b'#'..=b'[' | b']'..=b'~' | 0x80..=0xff => {}
            _ => return None,
        }
        index += 1;
    }
    None
}

fn decode_at<T: DeserializeOwned>(
    value: &Value,
    operation: &'static str,
    path: &'static str,
) -> Result<T, ResponseError> {
    let field = pointer(value, operation, path)?
        .ok_or_else(|| error(operation, "missing JSON path", Some(path)))?;
    if field.is_null() {
        return Err(error(operation, "unexpected JSON null", Some(path)));
    }
    serde_json::from_value(field.clone())
        .map_err(|_| error(operation, "unexpected JSON type or shape", Some(path)))
}

fn check_null(
    value: &Value,
    operation: &'static str,
    path: &'static str,
) -> Result<(), ResponseError> {
    match pointer(value, operation, path)? {
        None => Err(error(operation, "missing JSON path", Some(path))),
        Some(Value::Null) => Ok(()),
        Some(_) => Err(error(operation, "expected JSON null", Some(path))),
    }
}

fn check_missing(
    value: &Value,
    operation: &'static str,
    path: &'static str,
) -> Result<(), ResponseError> {
    if pointer(value, operation, path)?.is_none() {
        Ok(())
    } else {
        Err(error(operation, "expected missing JSON path", Some(path)))
    }
}

/// Checks the caller-supplied GraphQL response envelope without depending on a
/// schema engine or equating schema execution with mounted HTTP authentication.
pub struct GraphqlCheck<'a> {
    operation: &'static str,
    response: &'a Value,
    errors: &'a [Value],
}

impl<'a> GraphqlCheck<'a> {
    /// Checks a single GraphQL response envelope (not a multipart stream).
    /// An error list, when present, must be nonempty. A missing or null
    /// data entry requires errors. Metadata is structurally checked, not printed.
    pub fn new(operation: &'static str, response: &'a Value) -> Result<Self, ResponseError> {
        let object = response
            .as_object()
            .ok_or_else(|| error(operation, "invalid GraphQL envelope", None))?;
        if object
            .keys()
            .any(|key| !matches!(key.as_str(), "data" | "errors" | "extensions"))
        {
            return Err(error(operation, "unexpected GraphQL response member", None));
        }
        if object
            .get("extensions")
            .is_some_and(|value| !value.is_object())
        {
            return Err(error(
                operation,
                "invalid GraphQL extensions",
                Some("/extensions"),
            ));
        }
        let errors = match object.get("errors") {
            None => &[][..],
            Some(Value::Array(errors)) if !errors.is_empty() => errors.as_slice(),
            Some(_) => return Err(error(operation, "invalid GraphQL errors", Some("/errors"))),
        };
        for entry in errors {
            if !entry.get("message").is_some_and(Value::is_string) {
                return Err(error(
                    operation,
                    "invalid GraphQL error message",
                    Some("/errors/message"),
                ));
            }
            if entry
                .get("extensions")
                .is_some_and(|value| !value.is_object())
            {
                return Err(error(
                    operation,
                    "invalid GraphQL error extensions",
                    Some("/errors/extensions"),
                ));
            }
            if entry.get("path").is_some_and(|value| {
                !value.as_array().is_some_and(|segments| {
                    !segments.is_empty()
                        && segments.iter().all(|segment| {
                            segment.as_str().is_some_and(|name| !name.is_empty())
                                || segment.as_u64().is_some()
                        })
                })
            }) {
                return Err(error(
                    operation,
                    "invalid GraphQL error path",
                    Some("/errors/path"),
                ));
            }
            if entry.get("locations").is_some_and(|value| {
                !value.as_array().is_some_and(|locations| {
                    locations.iter().all(|location| {
                        ["line", "column"].into_iter().all(|key| {
                            location
                                .get(key)
                                .and_then(Value::as_u64)
                                .is_some_and(|number| number > 0)
                        })
                    })
                })
            }) {
                return Err(error(
                    operation,
                    "invalid GraphQL error locations",
                    Some("/errors/locations"),
                ));
            }
        }
        match object.get("data") {
            None | Some(Value::Null) if errors.is_empty() => {
                return Err(error(
                    operation,
                    "missing or null GraphQL data without errors",
                    Some("/data"),
                ));
            }
            Some(data) if !data.is_null() && !data.is_object() => {
                return Err(error(operation, "invalid GraphQL data", Some("/data")));
            }
            _ => {}
        }
        Ok(Self {
            operation,
            response,
            errors,
        })
    }

    pub fn assert_no_errors(&self) -> Result<&Self, ResponseError> {
        self.assert_error_count(0)?;
        Ok(self)
    }

    pub fn assert_error_count(&self, expected: usize) -> Result<(), ResponseError> {
        if self.errors.len() != expected {
            return Err(error(
                self.operation,
                "unexpected GraphQL error count",
                Some("/errors"),
            ));
        }
        Ok(())
    }

    /// Typed value relative to the data object. Always assert the error
    /// contract independently, particularly when partial data is expected.
    pub fn data_at<T: DeserializeOwned>(&self, path: &'static str) -> Result<T, ResponseError> {
        let data = self
            .response
            .get("data")
            .ok_or_else(|| error(self.operation, "missing GraphQL data", Some("/data")))?;
        decode_at(data, self.operation, path)
    }

    pub fn data_null(&self, path: &'static str) -> Result<(), ResponseError> {
        let data = self
            .response
            .get("data")
            .ok_or_else(|| error(self.operation, "missing GraphQL data", Some("/data")))?;
        check_null(data, self.operation, path)
    }

    pub fn data_missing(&self, path: &'static str) -> Result<(), ResponseError> {
        match self.response.get("data") {
            // A null root with errors is GraphQL's explicit no-result state.
            // Members are absent; the root itself remains explicitly null.
            Some(Value::Null) if !path.is_empty() => {
                validate_pointer(self.operation, path)?;
                Ok(())
            }
            Some(data) => check_missing(data, self.operation, path),
            None => {
                validate_pointer(self.operation, path)?;
                Ok(())
            }
        }
    }

    fn error_at(&self, index: usize) -> Result<&Value, ResponseError> {
        self.errors
            .get(index)
            .ok_or_else(|| error(self.operation, "missing GraphQL error", Some("/errors")))
    }

    pub fn error_code(&self, index: usize, expected: &str) -> Result<(), ResponseError> {
        self.error_extension(index, "/extensions/code", expected)
    }

    /// Checks a string-valued error extension at the supplied static pointer.
    pub fn error_extension(
        &self,
        index: usize,
        path: &'static str,
        expected: &str,
    ) -> Result<(), ResponseError> {
        let field = pointer(self.error_at(index)?, self.operation, path)?;
        if field.and_then(Value::as_str) != Some(expected) {
            return Err(error(
                self.operation,
                "unexpected GraphQL error extension",
                Some(path),
            ));
        }
        Ok(())
    }

    pub fn error_path(&self, index: usize, expected: &[Value]) -> Result<(), ResponseError> {
        if self
            .error_at(index)?
            .get("path")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            != Some(expected)
        {
            return Err(error(
                self.operation,
                "unexpected GraphQL error path",
                Some("/errors/path"),
            ));
        }
        Ok(())
    }
}

/// Optional mounted Axum adapter. Collects the stream with an enforced byte
/// limit before exposing the transport-neutral assertions.
#[cfg(feature = "axum")]
pub mod axum {
    use super::{ResponseCheck, ResponseError, check_status, error};
    use ::axum::{
        body::{Body, Bytes, to_bytes},
        http::{HeaderMap, HeaderName, StatusCode, header::CONTENT_TYPE},
        response::Response,
    };

    pub struct CollectedResponse {
        operation: &'static str,
        headers: HeaderMap,
        body: Bytes,
    }

    impl CollectedResponse {
        /// The supplied response header must exactly match the expected value.
        /// The name/value contents are not emitted in failure diagnostics.
        pub fn header(&self, name: HeaderName, expected: &str) -> Result<(), ResponseError> {
            let values = self.headers.get_all(name);
            let mut values = values.iter();
            if values.next().and_then(|value| value.to_str().ok()) == Some(expected)
                && values.next().is_none()
            {
                Ok(())
            } else {
                Err(error(self.operation, "unexpected HTTP header", None))
            }
        }

        pub fn check(&self) -> ResponseCheck<'_> {
            // Multiple content type headers are ambiguous even if one looks valid.
            let content_type = if self.headers.get_all(CONTENT_TYPE).iter().count() == 1 {
                self.headers
                    .get(CONTENT_TYPE)
                    .and_then(|value| value.to_str().ok())
            } else {
                None
            };
            ResponseCheck {
                operation: self.operation,
                content_type,
                body: &self.body,
            }
        }
    }

    pub async fn collect(
        operation: &'static str,
        expected_status: StatusCode,
        response: Response<Body>,
        limit: usize,
    ) -> Result<CollectedResponse, ResponseError> {
        let (parts, body) = response.into_parts();
        check_status(operation, expected_status.as_u16(), parts.status.as_u16())?;
        let body = to_bytes(body, limit)
            .await
            .map_err(|_| error(operation, "bounded body collection failed", None))?;
        Ok(CollectedResponse {
            operation,
            headers: parts.headers,
            body,
        })
    }
}
