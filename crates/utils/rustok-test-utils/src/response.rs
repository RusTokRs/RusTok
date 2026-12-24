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
}

impl fmt::Display for ResponseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.operation, self.assertion)?;
        if let Some(path) = self.path {
            write!(f, " at JSON pointer {path}")?;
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
        };
        if expected_status != actual_status {
            return Err(fail("unexpected HTTP status"));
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
        let value = self.json_value()?;
        let field = value
            .pointer(path)
            .ok_or_else(|| self.fail("missing JSON path", Some(path)))?;
        if field.is_null() {
            return Err(self.fail("unexpected JSON null", Some(path)));
        }
        serde_json::from_value(field.clone())
            .map_err(|_| self.fail("unexpected JSON type or shape", Some(path)))
    }

    /// Checks that a path exists and explicitly contains JSON null.
    pub fn json_null(&self, path: &'static str) -> Result<(), ResponseError> {
        let value = self.json_value()?;
        match value.pointer(path) {
            None => Err(self.fail("missing JSON path", Some(path))),
            Some(Value::Null) => Ok(()),
            Some(_) => Err(self.fail("expected JSON null", Some(path))),
        }
    }

    /// Checks that a JSON pointer is absent, distinct from explicit null.
    pub fn json_missing(&self, path: &'static str) -> Result<(), ResponseError> {
        if self.json_value()?.pointer(path).is_none() {
            Ok(())
        } else {
            Err(self.fail("expected missing JSON path", Some(path)))
        }
    }
}
