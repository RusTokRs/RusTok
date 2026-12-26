/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! # RusToK GraphQL Client
//!
//! Framework-agnostic GraphQL HTTP client contracts, transport helpers, and error mapping
//! for RusToK UI adapters without direct framework dependencies.

use reqwest_middleware::{ClientBuilder, ClientWithMiddleware};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::str::FromStr;
use std::sync::OnceLock;
use std::time::Duration;

pub const GRAPHQL_ENDPOINT: &str = "/api/graphql";
pub const TENANT_HEADER: &str = "X-Tenant-Slug";
pub const AUTH_HEADER: &str = "Authorization";
pub const ACCEPT_LANGUAGE_HEADER: &str = "Accept-Language";
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// Build-time routing hint for browser clients without an active session selection.
/// Keep this separate from runtime configuration so a server environment
/// cannot override a browser profile.
pub fn build_tenant_slug() -> Option<String> {
    option_env!("RUSTOK_TENANT_SLUG").map(str::to_owned)
}

/// Optional routing hint for public GraphQL requests. The receiving host
/// resolves and authorizes the actual tenant for each request.
pub fn configured_tenant_slug() -> Option<String> {
    [
        "RUSTOK_TENANT_SLUG",
        "NEXT_PUBLIC_TENANT_SLUG",
        "NEXT_PUBLIC_DEFAULT_TENANT_SLUG",
    ]
    .into_iter()
    .find_map(|key| {
        let value = std::env::var(key).ok()?;
        let slug = value.trim();
        (!slug.is_empty()).then(|| slug.to_owned())
    })
}

pub fn default_client() -> Result<&'static ClientWithMiddleware, GraphqlHttpError> {
    static CLIENT: OnceLock<Result<ClientWithMiddleware, GraphqlHttpError>> = OnceLock::new();
    match CLIENT.get_or_init(|| {
        let builder = reqwest::Client::builder();

        #[cfg(not(target_arch = "wasm32"))]
        let builder = builder.timeout(DEFAULT_TIMEOUT).pool_max_idle_per_host(10);

        builder
            .build()
            .map(|client| ClientBuilder::new(client).build())
            .map_err(|_| GraphqlHttpError::Network)
    }) {
        Ok(client) => Ok(client),
        Err(error) => Err(error.clone()),
    }
}

pub fn graphql_endpoint_from_base(base: &str) -> String {
    if let Ok(joined) = url::Url::parse(base).and_then(|base_url| base_url.join(GRAPHQL_ENDPOINT)) {
        return joined.to_string();
    }
    format!(
        "{}/{}",
        base.trim_end_matches('/'),
        GRAPHQL_ENDPOINT.trim_start_matches('/')
    )
}

fn resolve_graphql_url(
    explicit_url: Option<&str>,
    api_base: Option<&str>,
    fallback_base: &str,
) -> String {
    match explicit_url {
        Some(url) => url.to_string(),
        None => graphql_endpoint_from_base(api_base.unwrap_or(fallback_base)),
    }
}

pub fn default_graphql_url() -> String {
    let build_url = option_env!("RUSTOK_GRAPHQL_URL");
    let build_base = option_env!("RUSTOK_API_URL");

    #[cfg(target_arch = "wasm32")]
    {
        let origin = web_sys::window()
            .and_then(|window| window.location().origin().ok())
            .unwrap_or_else(|| "http://localhost:5150".to_string());
        resolve_graphql_url(build_url, build_base, &origin)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let runtime_url = std::env::var("RUSTOK_GRAPHQL_URL").ok();
        let runtime_base = std::env::var("RUSTOK_API_URL").ok();
        resolve_graphql_url(
            build_url.or(runtime_url.as_deref()),
            build_base.or(runtime_base.as_deref()),
            "http://localhost:5150",
        )
    }
}

pub use default_graphql_url as graphql_url;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct GraphqlRequest<V = Value> {
    pub query: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variables: Option<V>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extensions: Option<Value>,
}

impl<V> GraphqlRequest<V> {
    pub fn new(query: impl Into<String>, variables: Option<V>) -> Self {
        Self {
            query: query.into(),
            variables,
            extensions: None,
        }
    }

    pub fn with_extensions(mut self, extensions: Value) -> Self {
        self.extensions = Some(extensions);
        self
    }

    pub fn is_mutation(&self) -> bool {
        starts_with_graphql_keyword(skip_graphql_trivia(&self.query), "mutation")
    }

    pub fn is_subscription(&self) -> bool {
        starts_with_graphql_keyword(skip_graphql_trivia(&self.query), "subscription")
    }

    pub fn is_query(&self) -> bool {
        !self.is_mutation() && !self.is_subscription()
    }
}

fn skip_graphql_trivia(mut input: &str) -> &str {
    input = input.strip_prefix('\u{feff}').unwrap_or(input);
    loop {
        input = input.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
        if let Some(rest) = input.strip_prefix('#') {
            match rest.find('\n') {
                Some(idx) => input = &rest[idx + 1..],
                None => return "",
            }
        } else {
            return input;
        }
    }
}

fn starts_with_graphql_keyword(input: &str, keyword: &str) -> bool {
    let Some(rest) = input.strip_prefix(keyword) else {
        return false;
    };
    rest.is_empty() || rest.starts_with(|c: char| c.is_whitespace() || matches!(c, '{' | '(' | '@'))
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct GraphqlResponse<T> {
    pub data: Option<T>,
    pub errors: Option<Vec<GraphqlError>>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct GraphqlError {
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extensions: Option<GraphqlErrorExtensions>,
}

/// Owner error metadata is data, not a retry decision. Consumers must recognize their owner's
/// closed codes and explicit durable outcome; auth/admission/HTTP failures stay uncertain.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GraphqlErrorExtensions {
    pub code: Option<String>,
    pub retryable: Option<bool>,
    pub outcome: Option<String>,
}

/// Metadata-preserving execution error. Existing GraphqlHttpError callers keep their original
/// enum and behavior; operation owners may opt into this richer shared transport projection.
#[derive(thiserror::Error, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[error("{error}")]
pub struct GraphqlOperationError {
    pub error: GraphqlHttpError,
    pub extensions: Option<GraphqlErrorExtensions>,
}

impl From<GraphqlHttpError> for GraphqlOperationError {
    fn from(error: GraphqlHttpError) -> Self {
        Self {
            error,
            extensions: None,
        }
    }
}

#[derive(thiserror::Error, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum GraphqlHttpError {
    #[error("Network error")]
    Network,
    #[error("GraphQL error: {0}")]
    Graphql(String),
    #[error("Http error: {0}")]
    Http(String),
    #[error("Unauthorized")]
    Unauthorized,
}

impl FromStr for GraphqlHttpError {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value == "Network error" {
            return Ok(Self::Network);
        }

        if value == "Unauthorized" {
            return Ok(Self::Unauthorized);
        }

        if let Some(message) = value.strip_prefix("GraphQL error: ") {
            return Ok(Self::Graphql(message.to_string()));
        }

        if let Some(message) = value.strip_prefix("Http error: ") {
            return Ok(Self::Http(message.to_string()));
        }

        Err(format!("Unknown GraphqlHttpError: {value}"))
    }
}

pub fn persisted_query_extension(sha256_hash: &str) -> Value {
    serde_json::json!({
        "persistedQuery": {
            "version": 1,
            "sha256Hash": sha256_hash,
        }
    })
}

pub async fn execute<V, T>(
    endpoint: &str,
    request: GraphqlRequest<V>,
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
) -> Result<T, GraphqlHttpError>
where
    V: Serialize,
    T: DeserializeOwned,
{
    execute_with_client(
        default_client()?,
        endpoint,
        request,
        token,
        tenant_slug,
        locale,
    )
    .await
}

pub async fn execute_with_client<V, T>(
    client: &ClientWithMiddleware,
    endpoint: &str,
    request: GraphqlRequest<V>,
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
) -> Result<T, GraphqlHttpError>
where
    V: Serialize,
    T: DeserializeOwned,
{
    execute_with_client_metadata(client, endpoint, request, token, tenant_slug, locale)
        .await
        .map_err(|error| error.error)
}

/// Shared execution with owner error metadata and no automatic retries.
pub async fn execute_with_metadata<V, T>(
    endpoint: &str,
    request: GraphqlRequest<V>,
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
) -> Result<T, GraphqlOperationError>
where
    V: Serialize,
    T: DeserializeOwned,
{
    execute_with_client_metadata(
        default_client()?,
        endpoint,
        request,
        token,
        tenant_slug,
        locale,
    )
    .await
}

/// Execute a sensitive operation without following redirects or inheriting
/// browser cookies. Any Authorization header is explicitly supplied by the
/// caller. The default GraphQL transport is unchanged.
pub async fn execute_without_redirects_metadata<V, T>(
    endpoint: &str,
    request: GraphqlRequest<V>,
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
) -> Result<T, GraphqlOperationError>
where
    V: Serialize,
    T: DeserializeOwned,
{
    #[cfg(not(target_arch = "wasm32"))]
    {
        static CLIENT: OnceLock<Result<ClientWithMiddleware, GraphqlHttpError>> = OnceLock::new();
        let client = CLIENT
            .get_or_init(|| {
                reqwest::Client::builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(DEFAULT_TIMEOUT)
                    .pool_max_idle_per_host(10)
                    .build()
                    .map(|client| ClientBuilder::new(client).build())
                    .map_err(|_| GraphqlHttpError::Network)
            })
            .as_ref()
            .map_err(Clone::clone)?;
        execute_with_client_metadata(client, endpoint, request, token, tenant_slug, locale).await
    }

    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::{JsCast, JsValue};
        use wasm_bindgen_futures::JsFuture;

        let future = async move {
            let window = web_sys::window().ok_or(GraphqlHttpError::Network)?;
            let headers = web_sys::Headers::new().map_err(|_| GraphqlHttpError::Network)?;
            headers
                .set("Content-Type", "application/json")
                .map_err(|_| GraphqlHttpError::Network)?;
            if let Some(token) = token {
                headers
                    .set(AUTH_HEADER, &format!("Bearer {token}"))
                    .map_err(|_| GraphqlHttpError::Network)?;
            }
            if let Some(tenant) = tenant_slug {
                headers
                    .set(TENANT_HEADER, &tenant)
                    .map_err(|_| GraphqlHttpError::Network)?;
            }
            if let Some(locale) = locale {
                headers
                    .set(ACCEPT_LANGUAGE_HEADER, &locale)
                    .map_err(|_| GraphqlHttpError::Network)?;
            }

            let body = serde_json::to_string(&request).map_err(|_| GraphqlHttpError::Network)?;
            let init = web_sys::RequestInit::new();
            init.set_method("POST");
            init.set_headers(headers.as_ref());
            init.set_body(&JsValue::from_str(&body));
            init.set_redirect(web_sys::RequestRedirect::Error);
            init.set_credentials(web_sys::RequestCredentials::Omit);
            init.set_cache(web_sys::RequestCache::NoStore);
            let request = web_sys::Request::new_with_str_and_init(endpoint, &init)
                .map_err(|_| GraphqlHttpError::Network)?;
            let response = JsFuture::from(window.fetch_with_request(&request))
                .await
                .map_err(|_| GraphqlHttpError::Network)?
                .dyn_into::<web_sys::Response>()
                .map_err(|_| GraphqlHttpError::Network)?;

            if response.redirected() {
                return Err(GraphqlHttpError::Network.into());
            }
            if response.status() == 401 {
                return Err(GraphqlHttpError::Unauthorized.into());
            }
            if !response.ok() {
                return Err(GraphqlHttpError::Http(response.status().to_string()).into());
            }

            let body = JsFuture::from(response.text().map_err(|_| GraphqlHttpError::Network)?)
                .await
                .map_err(|_| GraphqlHttpError::Network)?
                .as_string()
                .ok_or(GraphqlHttpError::Network)?;
            decode_graphql_body(serde_json::from_str(&body).map_err(|_| GraphqlHttpError::Network)?)
        };
        send_wrapper::SendWrapper::new(future).await
    }
}

pub async fn execute_with_client_metadata<V, T>(
    client: &ClientWithMiddleware,
    endpoint: &str,
    request: GraphqlRequest<V>,
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
) -> Result<T, GraphqlOperationError>
where
    V: Serialize,
    T: DeserializeOwned,
{
    let future = async move {
        let mut req = client.post(endpoint).json(&request);

        if let Some(token) = token {
            req = req.header(AUTH_HEADER, format!("Bearer {token}"));
        }

        if let Some(tenant_slug) = tenant_slug {
            req = req.header(TENANT_HEADER, tenant_slug);
        }

        if let Some(locale) = locale {
            req = req.header(ACCEPT_LANGUAGE_HEADER, locale);
        }

        let response = req.send().await.map_err(|_| GraphqlHttpError::Network)?;

        if response.status() == 401 {
            return Err(GraphqlHttpError::Unauthorized.into());
        }

        if !response.status().is_success() {
            return Err(GraphqlHttpError::Http(response.status().to_string()).into());
        }

        let body: GraphqlResponse<T> = response
            .json()
            .await
            .map_err(|_| GraphqlHttpError::Network)?;

        decode_graphql_body(body)
    };
    // All browser fetch state, including response cancellation guards, stays on
    // its originating JS thread. The checked wrapper matches Leptos' browser
    // runtime and makes owned-DTO transport futures usable by Send resources.
    #[cfg(target_arch = "wasm32")]
    let future = send_wrapper::SendWrapper::new(future);
    future.await
}

fn decode_graphql_body<T>(body: GraphqlResponse<T>) -> Result<T, GraphqlOperationError> {
    if let Some(errors) = body.errors
        && let Some(error) = errors.first()
    {
        return Err(GraphqlOperationError {
            error: GraphqlHttpError::Graphql(error.message.clone()),
            extensions: error.extensions.clone(),
        });
    }

    body.data.ok_or_else(|| {
        GraphqlOperationError::from(GraphqlHttpError::Graphql("No data".to_string()))
    })
}

pub async fn execute_with_raw_client<V, T>(
    client: &reqwest::Client,
    endpoint: &str,
    request: GraphqlRequest<V>,
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
) -> Result<T, GraphqlHttpError>
where
    V: Serialize,
    T: DeserializeOwned,
{
    let client = ClientBuilder::new(client.clone()).build();
    execute_with_client(&client, endpoint, request, token, tenant_slug, locale).await
}

#[cfg(test)]
mod tests {
    use super::{GraphqlHttpError, GraphqlRequest, persisted_query_extension};
    use serde_json::json;
    use std::str::FromStr;

    #[test]
    fn owned_dto_execution_future_supports_send_resources() {
        fn require_send(_: impl std::future::Future + Send) {}
        require_send(super::execute::<serde_json::Value, serde_json::Value>(
            "/api/graphql",
            GraphqlRequest::new("query { ok }", None),
            None,
            None,
            None,
        ));
    }

    #[test]
    fn request_omits_empty_optional_fields() {
        let request = GraphqlRequest::<serde_json::Value>::new("query Test { ok }", None);
        let value = serde_json::to_value(request).expect("request serializes");

        assert_eq!(value, json!({ "query": "query Test { ok }" }));
    }

    #[test]
    fn persisted_query_extension_uses_apq_shape() {
        assert_eq!(
            persisted_query_extension("abc"),
            json!({
                "persistedQuery": {
                    "version": 1,
                    "sha256Hash": "abc"
                }
            })
        );
    }

    #[test]
    fn graphql_http_error_round_trips_display_strings() {
        assert_eq!(
            GraphqlHttpError::from_str("GraphQL error: denied"),
            Ok(GraphqlHttpError::Graphql("denied".to_string()))
        );
        assert_eq!(
            GraphqlHttpError::from_str("Http error: 500"),
            Ok(GraphqlHttpError::Http("500".to_string()))
        );
        assert_eq!(
            GraphqlHttpError::from_str("Unauthorized"),
            Ok(GraphqlHttpError::Unauthorized)
        );
    }

    #[test]
    fn default_client_returns_same_instance() {
        let client1 = super::default_client().expect("default client should build");
        let client2 = super::default_client().expect("default client should remain available");
        assert!(std::ptr::eq(client1, client2));
    }

    #[test]
    fn explicit_graphql_endpoint_takes_priority_over_api_base() {
        assert_eq!(
            super::resolve_graphql_url(
                Some("https://api.example.com/custom/graphql"),
                Some("https://other.example.com/"),
                "https://store.example.com",
            ),
            "https://api.example.com/custom/graphql"
        );
    }

    #[test]
    fn configured_api_base_takes_priority_over_origin() {
        assert_eq!(
            super::resolve_graphql_url(
                None,
                Some("https://api.example.com/"),
                "https://store.example.com",
            ),
            "https://api.example.com/api/graphql"
        );
        assert_eq!(
            super::resolve_graphql_url(None, None, "https://store.example.com"),
            "https://store.example.com/api/graphql"
        );
    }

    #[test]
    fn graphql_endpoint_from_base_normalizes_correctly() {
        assert_eq!(
            super::graphql_endpoint_from_base("http://localhost:5150"),
            "http://localhost:5150/api/graphql"
        );
        assert_eq!(
            super::graphql_endpoint_from_base("http://localhost:5150/"),
            "http://localhost:5150/api/graphql"
        );
        assert_eq!(
            super::graphql_endpoint_from_base("/prefix"),
            "/prefix/api/graphql"
        );
    }

    #[test]
    fn graphql_request_identifies_operation_type() {
        let query = GraphqlRequest::<()>::new("query GetItems { items { id } }", None);
        assert!(query.is_query());
        assert!(!query.is_mutation());

        let anonymous_query = GraphqlRequest::<()>::new("{ items { id } }", None);
        assert!(anonymous_query.is_query());
        assert!(!anonymous_query.is_mutation());

        let mutation = GraphqlRequest::<()>::new("mutation CreateItem { create { id } }", None);
        assert!(mutation.is_mutation());
        assert!(!mutation.is_query());
    }
    #[test]
    fn error_metadata_is_optional_and_preserved_without_inventing_an_outcome() {
        let response: super::GraphqlResponse<serde_json::Value> = serde_json::from_value(json!({ "errors": [{ "message": "refused", "extensions": { "code": "PRODUCT_VARIANT_AXES_STALE", "retryable": false, "outcome": "rejected", "correlation_id": "opaque" } }] })).unwrap();
        let metadata = response.errors.unwrap()[0].extensions.clone().unwrap();
        assert_eq!(metadata.code.as_deref(), Some("PRODUCT_VARIANT_AXES_STALE"));
        assert_eq!(metadata.retryable, Some(false));
        assert_eq!(metadata.outcome.as_deref(), Some("rejected"));
        let legacy: super::GraphqlError =
            serde_json::from_value(json!({ "message": "older server" })).unwrap();
        assert_eq!(legacy.extensions, None);
        let partial: super::GraphqlError = serde_json::from_value(json!({ "message": "not a durable decision", "extensions": { "code": "PRODUCT_VALIDATION" } })).unwrap();
        assert_eq!(partial.extensions.unwrap().outcome, None);
    }
}

#[cfg(test)]
mod contract_tests;
