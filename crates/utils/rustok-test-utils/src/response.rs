//! Transport-independent assertions for bounded response bodies.
//!
//! Consumers own routing, authentication and body collection. Pass only a
//! static operation label and static expected field paths to diagnostics.

use serde::de::DeserializeOwned;
use serde_json::Value;
use std::fmt;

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
        if expected_status != actual_status {
            return Err(status_error(operation, expected_status, actual_status));
        }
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

    /// Checks the media type (case-insensitive, ignoring parameters).
    pub fn media_type(&self, expected: &str) -> Result<(), ResponseError> {
        if self
            .content_type
            .and_then(|value| value.split(';').next())
            .is_some_and(|value| value.trim().eq_ignore_ascii_case(expected))
        {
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

fn status_error(operation: &'static str, expected: u16, actual: u16) -> ResponseError {
    ResponseError {
        operation,
        assertion: "unexpected HTTP status",
        path: None,
        status: Some((expected, actual)),
    }
}

fn pointer<'a>(
    value: &'a Value,
    operation: &'static str,
    path: &'static str,
) -> Result<Option<&'a Value>, ResponseError> {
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
    Ok(value.pointer(path))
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
            Some(data) => check_missing(data, self.operation, path),
            None => {
                // Validate pointer syntax even when the entire data field is absent.
                pointer(&Value::Null, self.operation, path)?;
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
    use super::{ResponseCheck, ResponseError, error, status_error};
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
        if parts.status != expected_status {
            return Err(status_error(
                operation,
                expected_status.as_u16(),
                parts.status.as_u16(),
            ));
        }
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
