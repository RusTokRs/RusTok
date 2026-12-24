//! Direct browser authentication against the server's HttpOnly cookie
//! session endpoints and same-origin public token lifecycle endpoints.
//!
//! The refresh token is held by the server in an HttpOnly cookie and
//! never enters JavaScript-readable memory: responses contain only
//! the short-lived access token and the user profile. This path
//! requires the API to be same-origin with the page (the default
//! deployment); cross-origin API bases cannot persist the cookie and
//! should use the SSR (native) transport instead.

use rustok_graphql::TENANT_HEADER;
use serde::Deserialize;
use serde_json::json;

use super::{
    RestAcceptInviteResponse, RestStatusResponse, access_session_deadline, get_api_url,
    now_unix_secs,
};
use crate::model::{AuthError, AuthSession, AuthUser};

#[derive(Debug, Deserialize)]
struct CookieSessionResponse {
    access_token: String,
    #[allow(dead_code)]
    token_type: String,
    expires_in: u64,
    user: CookieUserInfo,
}

#[derive(Debug, Deserialize)]
struct CookieUserInfo {
    id: String,
    email: String,
    name: Option<String>,
    role: String,
    #[allow(dead_code)]
    status: String,
    #[serde(default)]
    permissions: Vec<String>,
    #[serde(default)]
    email_verification_required: bool,
}

fn to_user_session(
    payload: CookieSessionResponse,
    tenant: String,
) -> Result<(AuthUser, AuthSession), AuthError> {
    let expires_at =
        access_session_deadline(now_unix_secs(), payload.expires_in, &payload.access_token)?;
    let user = AuthUser {
        id: payload.user.id,
        email: payload.user.email,
        name: payload.user.name,
        role: payload.user.role,
        email_verification_required: payload.user.email_verification_required,
        permissions: payload.user.permissions,
    };
    let session = AuthSession {
        token: payload.access_token,
        expires_at,
        tenant,
    };
    Ok((user, session))
}

#[cfg(any(test, target_arch = "wasm32"))]
fn cookie_session_is_same_origin(endpoint: &reqwest::Url, page_origin: &str) -> bool {
    endpoint.origin().ascii_serialization() == page_origin
}

fn checked_auth_endpoint(api_url: &str, path: &str) -> Result<reqwest::Url, AuthError> {
    let endpoint = reqwest::Url::parse(&format!("{}{path}", api_url.trim_end_matches('/')))
        .map_err(|_| AuthError::Network)?;
    if !matches!(endpoint.scheme(), "http" | "https")
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
        || !endpoint.path().ends_with(path)
    {
        return Err(AuthError::Network);
    }
    #[cfg(target_arch = "wasm32")]
    {
        // Direct browser auth endpoints must stay on the page origin.
        let page_origin = web_sys::window()
            .and_then(|window| window.location().origin().ok())
            .ok_or(AuthError::Network)?;
        if !cookie_session_is_same_origin(&endpoint, &page_origin) {
            return Err(AuthError::Network);
        }
    }
    Ok(endpoint)
}

fn cookie_session_endpoint(api_url: &str, path: &str) -> Result<reqwest::Url, AuthError> {
    if !matches!(
        path,
        "/api/auth/session/login"
            | "/api/auth/session/register"
            | "/api/auth/session/refresh"
            | "/api/auth/session/logout"
    ) {
        return Err(AuthError::Network);
    }
    checked_auth_endpoint(api_url, path)
}

fn public_auth_endpoint(api_url: &str, path: &str) -> Result<reqwest::Url, AuthError> {
    if !matches!(
        path,
        "/api/auth/reset/confirm"
            | "/api/auth/verify/request"
            | "/api/auth/verify/confirm"
            | "/api/auth/invite/accept"
    ) {
        return Err(AuthError::Network);
    }
    checked_auth_endpoint(api_url, path)
}

// Native reqwest follows redirects by default, including credential-bearing
// POST bodies on 307/308. Reject redirects before forwarding anything.
#[cfg(not(target_arch = "wasm32"))]
static HTTP_CLIENT: std::sync::LazyLock<Result<reqwest::Client, reqwest::Error>> =
    std::sync::LazyLock::new(|| {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
    });

#[cfg(not(target_arch = "wasm32"))]
fn http_client() -> Result<&'static reqwest::Client, AuthError> {
    HTTP_CLIENT.as_ref().map_err(|_| AuthError::Network)
}

pub(super) async fn login_tenant() -> Result<rustok_api::context::LoginTenant, AuthError> {
    let endpoint = checked_auth_endpoint(&get_api_url(), rustok_api::context::LoginTenant::PATH)?;
    #[cfg(not(target_arch = "wasm32"))]
    let request = http_client()?.get(endpoint.clone());
    #[cfg(target_arch = "wasm32")]
    let request = reqwest::Client::new()
        .get(endpoint.clone())
        .fetch_credentials_omit();
    let response = request
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .map_err(|_| AuthError::Network)?;
    if response.status() != reqwest::StatusCode::OK || response.url() != &endpoint {
        return Err(AuthError::Network);
    }
    response.json().await.map_err(|_| AuthError::Network)
}

async fn post_session(
    path: &str,
    tenant: &str,
    body: Option<serde_json::Value>,
    session_request: bool,
    is_login: bool,
    expected_session_id: Option<&str>,
) -> Result<CookieSessionResponse, AuthError> {
    let endpoint = cookie_session_endpoint(&get_api_url(), path)?;
    request_session(
        endpoint,
        tenant,
        body,
        session_request,
        is_login,
        expected_session_id,
    )
    .await
}

#[cfg(not(target_arch = "wasm32"))]
async fn request_session<T: serde::de::DeserializeOwned>(
    endpoint: reqwest::Url,
    tenant: &str,
    body: Option<serde_json::Value>,
    session_request: bool,
    is_login: bool,
    expected_session_id: Option<&str>,
) -> Result<T, AuthError> {
    let mut request = http_client()?
        .post(endpoint.clone())
        .timeout(std::time::Duration::from_secs(10))
        .header(TENANT_HEADER, tenant);
    if session_request {
        request = request.header("x-rustok-session-request", "1");
    }
    if let Some(expected) = expected_session_id {
        request = request.header(crate::core::EXPECTED_SESSION_ID_HEADER, expected);
    }
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = request.send().await.map_err(|_| AuthError::Network)?;
    if response.status().is_redirection() || response.url() != &endpoint {
        return Err(AuthError::Network);
    }
    if response.status() != reqwest::StatusCode::OK {
        return Err(AuthError::from_status(response.status().as_u16(), is_login));
    }
    response.json::<T>().await.map_err(|_| AuthError::Network)
}

#[cfg(target_arch = "wasm32")]
async fn request_session<T: serde::de::DeserializeOwned>(
    endpoint: reqwest::Url,
    tenant: &str,
    body: Option<serde_json::Value>,
    session_request: bool,
    is_login: bool,
    expected_session_id: Option<&str>,
) -> Result<T, AuthError> {
    use leptos::wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::JsFuture;
    let window = web_sys::window().ok_or(AuthError::Network)?;
    let headers = web_sys::Headers::new().map_err(|_| AuthError::Network)?;
    headers
        .set(TENANT_HEADER, tenant)
        .map_err(|_| AuthError::Network)?;
    if session_request {
        headers
            .set("x-rustok-session-request", "1")
            .map_err(|_| AuthError::Network)?;
    }
    if let Some(expected) = expected_session_id {
        headers
            .set(crate::core::EXPECTED_SESSION_ID_HEADER, expected)
            .map_err(|_| AuthError::Network)?;
    }
    let init = web_sys::RequestInit::new();
    init.set_method("POST");
    init.set_mode(web_sys::RequestMode::SameOrigin);
    // Public token operations must neither send the browser session nor
    // apply a cookie returned by that operation's response.
    init.set_credentials(if session_request {
        web_sys::RequestCredentials::SameOrigin
    } else {
        web_sys::RequestCredentials::Omit
    });
    init.set_redirect(web_sys::RequestRedirect::Error);
    init.set_cache(web_sys::RequestCache::NoStore);
    let signal = super::browser_lock::timeout_signal(10_000)?;
    init.set_signal(Some(&signal));
    if let Some(body) = body {
        headers
            .set("content-type", "application/json")
            .map_err(|_| AuthError::Network)?;
        init.set_body(&JsValue::from_str(&body.to_string()));
    }
    init.set_headers(headers.as_ref());
    let request = web_sys::Request::new_with_str_and_init(endpoint.as_str(), &init)
        .map_err(|_| AuthError::Network)?;
    let response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(|_| AuthError::Network)?
        .dyn_into::<web_sys::Response>()
        .map_err(|_| AuthError::Network)?;
    if response.redirected() || response.url() != endpoint.as_str() {
        return Err(AuthError::Network);
    }
    if response.status() != reqwest::StatusCode::OK.as_u16() {
        return Err(AuthError::from_status(response.status(), is_login));
    }
    let text = JsFuture::from(response.text().map_err(|_| AuthError::Network)?)
        .await
        .map_err(|_| AuthError::Network)?
        .as_string()
        .ok_or(AuthError::Network)?;
    serde_json::from_str(&text).map_err(|_| AuthError::Network)
}

pub(super) async fn sign_in_cookie(
    email: String,
    password: String,
    tenant: String,
) -> Result<(AuthUser, AuthSession), AuthError> {
    let payload = post_session(
        "/api/auth/session/login",
        &tenant,
        Some(json!({ "email": email, "password": password })),
        true,
        true,
        None,
    )
    .await?;
    to_user_session(payload, tenant)
}

pub(super) async fn sign_up_cookie(
    email: String,
    password: String,
    name: Option<String>,
    tenant: String,
) -> Result<(AuthUser, AuthSession), AuthError> {
    let payload = post_session(
        "/api/auth/session/register",
        &tenant,
        Some(json!({ "email": email, "password": password, "name": name })),
        true,
        false,
        None,
    )
    .await?;
    to_user_session(payload, tenant)
}

pub(super) async fn refresh_session_cookie(
    tenant: String,
    expected_session_id: Option<String>,
) -> Result<(AuthSession, AuthUser), AuthError> {
    // The API owns the proof in the HttpOnly envelope. If the old cookie
    // is still present, an ambiguous response can recover the same successor.
    // If Set-Cookie was already applied, the retry starts from the new generation.
    let first = post_session(
        "/api/auth/session/refresh",
        &tenant,
        None,
        true,
        false,
        expected_session_id.as_deref(),
    )
    .await;
    let payload = match first {
        Err(ref error)
            if matches!(error, AuthError::Network)
                || matches!(error, AuthError::Http(status) if super::ambiguous_refresh_status(*status)) =>
        {
            post_session(
                "/api/auth/session/refresh",
                &tenant,
                None,
                true,
                false,
                expected_session_id.as_deref(),
            )
            .await?
        }
        other => other?,
    };
    let (user, session) = to_user_session(payload, tenant)?;
    Ok((session, user))
}

/// Accept an admin-issued invite without credentials or redirects.
pub(super) async fn accept_invite_direct(
    invite_token: String,
    password: String,
    name: Option<String>,
    tenant: String,
) -> Result<(), AuthError> {
    let payload: RestAcceptInviteResponse = post_public_auth(
        "/api/auth/invite/accept",
        &tenant,
        json!({ "token": invite_token, "password": password, "name": name }),
    )
    .await?;
    payload.require_accepted()
}

async fn post_public_auth<T: serde::de::DeserializeOwned>(
    path: &str,
    tenant: &str,
    body: serde_json::Value,
) -> Result<T, AuthError> {
    let endpoint = public_auth_endpoint(&get_api_url(), path)?;
    request_session(endpoint, tenant, Some(body), false, false, None).await
}

pub(super) async fn confirm_password_reset_direct(
    token: String,
    password: String,
    tenant: String,
) -> Result<(), AuthError> {
    let response: RestStatusResponse = post_public_auth(
        "/api/auth/reset/confirm",
        &tenant,
        json!({ "token": token, "password": password }),
    )
    .await?;
    response.require_ok()
}

pub(super) async fn request_email_verification_direct(
    email: String,
    tenant: String,
) -> Result<(), AuthError> {
    let response: RestStatusResponse = post_public_auth(
        "/api/auth/verify/request",
        &tenant,
        json!({ "email": email }),
    )
    .await?;
    response.require_ok()
}

pub(super) async fn confirm_email_verification_direct(
    token: String,
    tenant: String,
) -> Result<(), AuthError> {
    let response: RestStatusResponse = post_public_auth(
        "/api/auth/verify/confirm",
        &tenant,
        json!({ "token": token }),
    )
    .await?;
    response.require_ok()
}

pub(super) async fn sign_out_cookie(
    tenant: String,
    expected_session_id: Option<String>,
) -> Result<(), AuthError> {
    sign_out_cookie_at(&get_api_url(), tenant, expected_session_id.as_deref()).await
}

async fn sign_out_cookie_at(
    api_url: &str,
    tenant: String,
    expected_session_id: Option<&str>,
) -> Result<(), AuthError> {
    let endpoint = cookie_session_endpoint(api_url, "/api/auth/session/logout")?;
    let payload: RestStatusResponse =
        request_session(endpoint, &tenant, None, true, false, expected_session_id).await?;
    payload.require_ok()
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::{
        AuthError, RestStatusResponse, cookie_session_endpoint, cookie_session_is_same_origin,
        public_auth_endpoint, request_session, sign_out_cookie_at,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn mock_api(
        status: &str,
        body: &str,
        headers: &str,
    ) -> (String, tokio::task::JoinHandle<String>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let response = format!(
            "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n{headers}\r\n{body}",
            body.len()
        );
        let received = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buffer = [0u8; 1024];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = socket.read(&mut buffer).await.unwrap();
                assert!(read > 0 && request.len() + read <= 16_384);
                request.extend_from_slice(&buffer[..read]);
            }
            socket.write_all(response.as_bytes()).await.unwrap();
            String::from_utf8(request).unwrap()
        });
        (format!("http://{address}"), received)
    }

    #[tokio::test]
    async fn direct_cookie_logout_forwards_expected_lineage_without_following_conflict() {
        let expected = "a1111111-1111-4111-8111-111111111111";
        let (url, received) = mock_api("409 Conflict", "conflict", "").await;
        assert_eq!(
            sign_out_cookie_at(&url, "shop".into(), Some(expected)).await,
            Err(AuthError::Http(409))
        );
        let request = received.await.unwrap().to_ascii_lowercase();
        assert!(request.contains(&format!("\r\nx-rustok-expected-session-id: {expected}\r\n")));
    }

    #[tokio::test]
    async fn direct_cookie_logout_requires_an_explicit_ok_response() {
        let (url, request) = mock_api("200 OK", r#"{"status":"ok"}"#, "").await;
        assert_eq!(sign_out_cookie_at(&url, "shop".into(), None).await, Ok(()));
        let request = request.await.unwrap().to_ascii_lowercase();
        assert!(request.starts_with("post /api/auth/session/logout http/1.1\r\n"));
        assert!(request.contains("\r\nx-tenant-slug: shop\r\n"));
        assert!(request.contains("\r\nx-rustok-session-request: 1\r\n"));

        for (status, body) in [
            ("200 OK", r#"{"status":"unknown"}"#),
            ("200 OK", "<html>login</html>"),
            ("202 Accepted", r#"{"status":"ok"}"#),
            ("503 Service Unavailable", r#"{"status":"ok"}"#),
        ] {
            let (url, request) = mock_api(status, body, "").await;
            assert!(matches!(
                sign_out_cookie_at(&url, "shop".into(), None).await,
                Err(AuthError::Network | AuthError::Http(_))
            ));
            request.await.unwrap();
        }
    }

    #[tokio::test]
    async fn public_auth_does_not_treat_an_accepted_request_as_a_receipt() {
        let (url, received) = mock_api("202 Accepted", r#"{"status":"ok"}"#, "").await;
        let endpoint = public_auth_endpoint(&url, "/api/auth/verify/confirm").unwrap();
        let result =
            request_session::<RestStatusResponse>(endpoint, "shop", None, false, false, None).await;
        assert!(matches!(result, Err(AuthError::Http(202))));
        let request = received.await.unwrap().to_ascii_lowercase();
        assert!(!request.contains("\r\ncookie:"));
        assert!(!request.contains("\r\nx-rustok-session-request:"));
    }

    #[test]
    fn direct_cookie_session_accepts_only_the_expected_endpoint_paths() {
        for path in [
            "/api/auth/session/login",
            "/api/auth/session/register",
            "/api/auth/session/refresh",
            "/api/auth/session/logout",
        ] {
            let endpoint = cookie_session_endpoint("https://shop.example/prefix/", path).unwrap();
            assert_eq!(endpoint.path(), format!("/prefix{path}"));
        }
        assert!(cookie_session_endpoint("https://shop.example", "/another-endpoint").is_err());
    }

    #[test]
    fn direct_public_auth_allows_only_reset_and_verification_lifecycle_paths() {
        for path in [
            "/api/auth/reset/confirm",
            "/api/auth/verify/request",
            "/api/auth/verify/confirm",
            "/api/auth/invite/accept",
        ] {
            let endpoint = public_auth_endpoint("https://shop.example/prefix/", path).unwrap();
            assert_eq!(endpoint.path(), format!("/prefix{path}"));
        }
        for path in [
            "/api/auth/reset/request",
            "/api/auth/login",
            "/api/auth/session/logout",
            "/api/auth/admin",
        ] {
            assert!(public_auth_endpoint("https://shop.example", path).is_err());
        }
    }

    #[test]
    fn direct_cookie_session_requires_the_browser_page_origin() {
        let endpoint = reqwest::Url::parse("https://shop.example/api/auth/session/logout").unwrap();
        assert!(cookie_session_is_same_origin(
            &endpoint,
            "https://shop.example"
        ));
        assert!(!cookie_session_is_same_origin(
            &endpoint,
            "https://other.example"
        ));
        assert!(!cookie_session_is_same_origin(
            &endpoint,
            "http://shop.example"
        ));
        assert!(!cookie_session_is_same_origin(&endpoint, "null"));
        let other_port =
            reqwest::Url::parse("https://shop.example:8443/api/auth/session/logout").unwrap();
        assert!(!cookie_session_is_same_origin(
            &other_port,
            "https://shop.example"
        ));
    }

    #[tokio::test]
    async fn direct_cookie_logout_rejects_ambiguous_api_bases_before_sending() {
        for api_url in [
            "not a url",
            "ftp://shop.example",
            "https://user@shop.example",
            "https://shop.example/?query=1",
            "https://shop.example/#fragment",
        ] {
            assert_eq!(
                sign_out_cookie_at(api_url, "shop".into(), None).await,
                Err(AuthError::Network),
                "invalid API base should fail before the request"
            );
        }
    }

    #[tokio::test]
    async fn direct_cookie_logout_does_not_accept_a_redirected_ok() {
        for status in [
            "302 Found",
            "307 Temporary Redirect",
            "308 Permanent Redirect",
        ] {
            let (target, mut target_request) = mock_api("200 OK", r#"{"status":"ok"}"#, "").await;
            let headers = format!("location: {target}/another-endpoint\r\n");
            let (url, request) = mock_api(status, "", &headers).await;
            assert_eq!(
                sign_out_cookie_at(&url, "shop".into(), None).await,
                Err(AuthError::Network)
            );
            assert!(request.await.unwrap().starts_with("POST "));
            assert!(
                tokio::time::timeout(std::time::Duration::from_millis(100), &mut target_request)
                    .await
                    .is_err(),
                "redirect target must receive no request"
            );
            target_request.abort();
        }
    }
}
