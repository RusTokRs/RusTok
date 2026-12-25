pub(crate) mod browser_epoch;
#[cfg(target_arch = "wasm32")]
pub(crate) mod browser_lock;
mod cookie_adapter;
mod graphql_adapter;
mod native_server_adapter;
#[cfg(feature = "ssr")]
pub(crate) use native_server_adapter::{cookie_request_is_secure, revoke_cookie_session};

use rustok_ui_transport::UiTransportPath;
use serde::{Deserialize, Serialize};

use crate::model::{AuthError, AuthSession, AuthUser};

fn selected_transport_path() -> UiTransportPath {
    if cfg!(all(target_arch = "wasm32", not(feature = "hydrate"))) {
        UiTransportPath::Graphql
    } else {
        UiTransportPath::NativeServer
    }
}

const FORGOT_PASSWORD_MUTATION: &str = r#"
mutation ForgotPassword($input: ForgotPasswordInput!) {
    forgotPassword(input: $input) {
        success
        message
    }
}
"#;

const CURRENT_USER_QUERY: &str = r#"
query CurrentUser {
    me {
        id
        email
        name
        role
        status
        permissions
    }
}
"#;

#[cfg(feature = "ssr")]
const RESET_REQUEST_MESSAGE: &str = "If the email exists, a password reset link has been sent";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct NativeAuthPayload {
    user: AuthUser,
    session: AuthSession,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct NativeCurrentUserPayload {
    user: Option<AuthUser>,
}

#[derive(Debug, Deserialize)]
struct ForgotPasswordResponse {
    #[serde(rename = "forgotPassword")]
    forgot_password: ForgotPasswordPayload,
}

#[derive(Debug, Deserialize)]
struct CurrentUserResponse {
    me: Option<AuthUserGraphql>,
}

#[derive(Debug, Deserialize)]
struct AuthUserGraphql {
    id: String,
    email: String,
    name: Option<String>,
    role: String,
    #[allow(dead_code)]
    status: String,
    #[serde(default)]
    permissions: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct ForgotPasswordPayload {
    success: bool,
    message: String,
}

#[cfg(feature = "ssr")]
#[derive(Deserialize)]
struct RestAuthResponse {
    access_token: String,
    /// Server-side only: moved into the host's HttpOnly BFF cookie and
    /// never included in the payload returned to the browser.
    refresh_token: String,
    #[allow(dead_code)]
    token_type: String,
    expires_in: u64,
    refresh_expires_at: i64,
    user: RestUserInfo,
}

#[cfg(feature = "ssr")]
#[derive(Debug, Clone, Deserialize)]
struct RestUserInfo {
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

#[cfg(feature = "ssr")]
#[derive(Debug, Clone, Deserialize)]
struct RestUserResponse {
    id: String,
    email: String,
    name: Option<String>,
    role: String,
    #[serde(default)]
    permissions: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct RestStatusResponse {
    status: String,
}

impl RestStatusResponse {
    fn require_ok(self) -> Result<(), AuthError> {
        require_ok_status(&self.status)
    }
}

fn require_ok_status(status: &str) -> Result<(), AuthError> {
    if status == "ok" {
        Ok(())
    } else {
        Err(AuthError::Network)
    }
}

#[derive(Debug, Deserialize)]
struct RestAcceptInviteResponse {
    status: String,
    email: String,
}

impl RestAcceptInviteResponse {
    fn require_accepted(self) -> Result<(), AuthError> {
        require_ok_status(&self.status)?;
        if self.email.trim().is_empty() {
            return Err(AuthError::Network);
        }
        Ok(())
    }
}

fn get_api_url() -> String {
    if let Some(url) = option_env!("RUSTOK_GRAPHQL_URL") {
        return url.trim_end_matches("/api/graphql").to_string();
    }

    if let Some(url) = option_env!("RUSTOK_API_URL") {
        return url.trim_end_matches('/').to_string();
    }

    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window()
            .and_then(|w| w.location().origin().ok())
            .unwrap_or_else(|| "http://localhost:5150".to_string())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::env::var("RUSTOK_API_URL").unwrap_or_else(|_| "http://localhost:5150".to_string())
    }
}

fn get_graphql_url() -> String {
    if let Some(url) = option_env!("RUSTOK_GRAPHQL_URL") {
        return url.to_string();
    }

    format!("{}/api/graphql", get_api_url())
}

pub(crate) fn now_unix_secs() -> i64 {
    #[cfg(target_arch = "wasm32")]
    {
        (js_sys::Date::now() / 1000.0) as i64
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }
}

fn access_session_deadline(
    now: i64,
    expires_in: u64,
    access_token: &str,
) -> Result<i64, AuthError> {
    let ttl = i64::try_from(expires_in).map_err(|_| AuthError::Network)?;
    let projected_deadline = now.checked_add(ttl).ok_or(AuthError::Network)?;
    let token_deadline =
        crate::core::access_expiry_from_token(access_token).ok_or(AuthError::Network)?;
    let deadline = projected_deadline.min(token_deadline);
    (deadline > now)
        .then_some(deadline)
        .ok_or(AuthError::Network)
}

#[cfg(feature = "ssr")]
fn rest_payload_to_native(
    payload: RestAuthResponse,
    tenant: String,
) -> Result<NativeAuthPayload, AuthError> {
    let expires_at =
        access_session_deadline(now_unix_secs(), payload.expires_in, &payload.access_token)?;
    Ok(NativeAuthPayload {
        user: AuthUser {
            id: payload.user.id,
            email: payload.user.email,
            name: payload.user.name,
            role: payload.user.role,
            email_verification_required: payload.user.email_verification_required,
            permissions: payload.user.permissions,
        },
        session: AuthSession {
            token: payload.access_token,
            expires_at,
            tenant,
        },
    })
}

/// A timeout is not evidence that the owner failed to rotate the credential.
fn ambiguous_refresh_status(status: u16) -> bool {
    matches!(status, 408 | 499 | 500..=599)
}

fn map_server_auth_error(error: impl std::fmt::Display, is_login: bool) -> AuthError {
    let message = error.to_string();
    let clean_message = message
        .strip_prefix("error running server function: ")
        .unwrap_or(&message);
    if let Some(status) = clean_message
        .strip_prefix("HTTP error: ")
        .or_else(|| clean_message.strip_prefix("Http error: "))
        .and_then(|value| value.parse::<u16>().ok())
    {
        return AuthError::from_status(status, is_login);
    }
    // Native receipt/cookie validation can fail after the owner has committed.
    // Words like "invalid" are not evidence of a credential rejection.
    match clean_message {
        "Invalid credentials" if is_login => AuthError::InvalidCredentials,
        "Unauthorized" => AuthError::Unauthorized,
        "Network error" => AuthError::Network,
        _ => AuthError::Http(500),
    }
}

/// Low-level cookie mutations also participate in the shared browser fence.
/// Provider calls hold the same lock across their full transition and invoke
/// only the crate-private unlocked adapter. Low-level callers receive no
/// published AuthContext identity; they must not act on stale UI intent.
async fn cookie_operation<T: 'static>(
    operation: impl std::future::Future<Output = Result<T, AuthError>> + 'static,
) -> Result<T, AuthError> {
    #[cfg(target_arch = "wasm32")]
    {
        browser_lock::with_cookie_lock(async move {
            let stamp = browser_epoch::publish("transport", true)?;
            let outcome = operation.await;
            if !browser_epoch::matches(&stamp) {
                return Err(AuthError::Http(409));
            }
            browser_epoch::publish("transport", true)?;
            outcome
        })
        .await
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        operation.await
    }
}

/// Bootstrap is a public host decision, before a tenant-bound transport
/// can be selected. Embedded SSR supplies it on the admitted request.
pub async fn login_tenant() -> Result<rustok_api::context::LoginTenant, AuthError> {
    use rustok_api::context::LoginTenant;
    #[cfg(feature = "ssr")]
    if let Some(binding) = leptos::prelude::use_context::<axum::http::request::Parts>()
        .and_then(|parts| parts.extensions.get::<LoginTenant>().cloned())
    {
        return Ok(binding);
    }
    let discovery = cookie_adapter::login_tenant();
    // Browser fetch stays on the originating WASM thread. Leptos resources
    // require a Send future even for this single-threaded transport.
    #[cfg(target_arch = "wasm32")]
    let discovery = send_wrapper::SendWrapper::new(discovery);
    let binding = discovery.await?;
    if let LoginTenant::Fixed { slug } = &binding
        && (slug.is_empty() || slug.trim() != slug)
    {
        return Err(AuthError::Network);
    }
    Ok(binding)
}

pub async fn sign_in(
    email: String,
    password: String,
    tenant: String,
) -> Result<(AuthUser, AuthSession), AuthError> {
    cookie_operation(sign_in_unlocked(email, password, tenant)).await
}

pub(crate) async fn sign_in_unlocked(
    email: String,
    password: String,
    tenant: String,
) -> Result<(AuthUser, AuthSession), AuthError> {
    match selected_transport_path() {
        UiTransportPath::NativeServer => {
            let payload = native_server_adapter::sign_in_native(email, password, tenant)
                .await
                .map_err(|error| map_server_auth_error(error, true))?;
            Ok((payload.user, payload.session))
        }
        // Browser-direct mode talks to the HttpOnly cookie session
        // endpoints; the refresh token never reaches JavaScript.
        UiTransportPath::Graphql => cookie_adapter::sign_in_cookie(email, password, tenant).await,
    }
}

pub async fn sign_up(
    email: String,
    password: String,
    name: Option<String>,
    tenant: String,
) -> Result<(AuthUser, AuthSession), AuthError> {
    cookie_operation(sign_up_unlocked(email, password, name, tenant)).await
}

pub(crate) async fn sign_up_unlocked(
    email: String,
    password: String,
    name: Option<String>,
    tenant: String,
) -> Result<(AuthUser, AuthSession), AuthError> {
    match selected_transport_path() {
        UiTransportPath::NativeServer => {
            let payload = native_server_adapter::sign_up_native(email, password, name, tenant)
                .await
                .map_err(|error| map_server_auth_error(error, false))?;
            Ok((payload.user, payload.session))
        }
        UiTransportPath::Graphql => {
            cookie_adapter::sign_up_cookie(email, password, name, tenant).await
        }
    }
}

pub async fn sign_out(tenant: String) -> Result<(), AuthError> {
    cookie_operation(sign_out_unlocked(tenant, None)).await
}

pub(crate) async fn sign_out_unlocked(
    tenant: String,
    expected_session_id: Option<String>,
) -> Result<(), AuthError> {
    match selected_transport_path() {
        UiTransportPath::NativeServer => {
            native_server_adapter::sign_out_native(tenant, expected_session_id)
                .await
                .map_err(|error| map_server_auth_error(error, false))
        }
        UiTransportPath::Graphql => {
            cookie_adapter::sign_out_cookie(tenant, expected_session_id).await
        }
    }
}

/// Rotate the cookie-held refresh token and return fresh in-memory session state.
/// `None` is an explicit native-host observation that the refresh cookie was absent;
/// an invalid/expired credential or an ambiguous direct-cookie 401 remains an error.
pub async fn refresh_session(tenant: String) -> Result<Option<(AuthSession, AuthUser)>, AuthError> {
    cookie_operation(refresh_session_unlocked(tenant, None)).await
}

pub(crate) async fn refresh_session_unlocked(
    tenant: String,
    expected_session_id: Option<String>,
) -> Result<Option<(AuthSession, AuthUser)>, AuthError> {
    match selected_transport_path() {
        UiTransportPath::NativeServer => {
            let payload = native_server_adapter::refresh_token_native(tenant, expected_session_id)
                .await
                .map_err(|error| map_server_auth_error(error, false))?;
            Ok(payload.map(|payload| (payload.session, payload.user)))
        }
        UiTransportPath::Graphql => {
            cookie_adapter::refresh_session_cookie(tenant, expected_session_id)
                .await
                .map(Some)
        }
    }
}

/// Server-side (SSR host) refresh-token exchange for building the
/// request auth snapshot. Returns the rotated server-only credential and its
/// owner deadline so the host can re-issue its BFF envelope without exposing its seed.
#[cfg(feature = "ssr")]
pub async fn exchange_refresh_token_ssr(
    credential: crate::core::RefreshCredential,
    expected_tenant_id: Option<&str>,
) -> Result<
    (
        AuthUser,
        AuthSession,
        crate::core::RefreshCredential,
        crate::core::RefreshCookieExpiry,
    ),
    AuthError,
> {
    let (payload, rotated, expiry) =
        native_server_adapter::exchange_refresh_token_ssr(credential, expected_tenant_id).await?;
    Ok((payload.user, payload.session, rotated, expiry))
}

/// Accept an admin-issued invite without changing the browser session.
pub async fn accept_invite(
    invite_token: String,
    password: String,
    name: Option<String>,
    tenant: String,
) -> Result<(), AuthError> {
    match selected_transport_path() {
        UiTransportPath::NativeServer => {
            native_server_adapter::accept_invite_native(invite_token, password, name, tenant)
                .await
                .map_err(|error| map_server_auth_error(error, false))
        }
        UiTransportPath::Graphql => {
            cookie_adapter::accept_invite_direct(invite_token, password, name, tenant).await
        }
    }
}

pub async fn forgot_password(email: String, tenant: String) -> Result<String, AuthError> {
    match selected_transport_path() {
        UiTransportPath::NativeServer => {
            native_server_adapter::forgot_password_native(email, tenant)
                .await
                .map_err(|error| map_server_auth_error(error, false))
        }
        UiTransportPath::Graphql => graphql_adapter::forgot_password_graphql(email, tenant).await,
    }
}

pub async fn confirm_password_reset(
    token: String,
    password: String,
    tenant: String,
) -> Result<(), AuthError> {
    match selected_transport_path() {
        UiTransportPath::NativeServer => {
            native_server_adapter::confirm_password_reset_native(token, password, tenant)
                .await
                .map_err(|error| map_server_auth_error(error, false))
        }
        UiTransportPath::Graphql => {
            cookie_adapter::confirm_password_reset_direct(token, password, tenant).await
        }
    }
}

pub async fn request_email_verification(email: String, tenant: String) -> Result<(), AuthError> {
    match selected_transport_path() {
        UiTransportPath::NativeServer => {
            native_server_adapter::request_email_verification_native(email, tenant)
                .await
                .map_err(|error| map_server_auth_error(error, false))
        }
        UiTransportPath::Graphql => {
            cookie_adapter::request_email_verification_direct(email, tenant).await
        }
    }
}

pub async fn confirm_email_verification(token: String, tenant: String) -> Result<(), AuthError> {
    match selected_transport_path() {
        UiTransportPath::NativeServer => {
            native_server_adapter::confirm_email_verification_native(token, tenant)
                .await
                .map_err(|error| map_server_auth_error(error, false))
        }
        UiTransportPath::Graphql => {
            cookie_adapter::confirm_email_verification_direct(token, tenant).await
        }
    }
}

pub async fn fetch_current_user(
    token: String,
    tenant: String,
) -> Result<Option<AuthUser>, AuthError> {
    match selected_transport_path() {
        UiTransportPath::NativeServer => {
            let payload = native_server_adapter::current_user_native(token, tenant)
                .await
                .map_err(|error| map_server_auth_error(error, false))?;
            Ok(payload.user)
        }
        UiTransportPath::Graphql => {
            graphql_adapter::fetch_current_user_graphql(token, tenant).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_graphql_url_shape() {
        let url = get_graphql_url();
        assert!(url.contains("/api/graphql"));
    }
}

#[cfg(test)]
mod response_contract_tests {
    use super::*;

    #[test]
    fn refresh_status_distinguishes_ambiguous_outcomes_from_rejections() {
        for status in [408, 499, 500, 503, 504] {
            assert!(ambiguous_refresh_status(status));
        }
        for status in [200, 202, 400, 401, 409, 429] {
            assert!(!ambiguous_refresh_status(status));
        }
    }

    #[test]
    fn native_auth_status_is_not_parsed_as_error_prose() {
        assert_eq!(
            map_server_auth_error("HTTP error: 401", true),
            AuthError::InvalidCredentials
        );
        assert_eq!(
            map_server_auth_error("HTTP error: 401", false),
            AuthError::Unauthorized
        );
        assert_eq!(
            map_server_auth_error("HTTP error: 429", true),
            AuthError::Http(429)
        );
    }

    #[test]
    fn native_login_receipt_failure_is_not_an_invalid_password() {
        for message in [
            "Invalid authentication response",
            "Invalid authentication cookie",
            "error running server function: Invalid authentication response",
            "HTTP error: 401 invalid receipt",
        ] {
            assert_eq!(map_server_auth_error(message, true), AuthError::Http(500));
        }
    }

    #[test]
    fn access_session_deadline_uses_the_earliest_positive_expiry() {
        const ACCESS_TOKEN: &str = "header.eyJleHAiOjcwMH0.signature";
        assert_eq!(access_session_deadline(100, 900, ACCESS_TOKEN), Ok(700));
        assert_eq!(access_session_deadline(100, 100, ACCESS_TOKEN), Ok(200));
        assert_eq!(
            access_session_deadline(700, 900, ACCESS_TOKEN),
            Err(AuthError::Network)
        );
        assert_eq!(
            access_session_deadline(100, 0, ACCESS_TOKEN),
            Err(AuthError::Network)
        );
        assert_eq!(
            access_session_deadline(100, u64::MAX, ACCESS_TOKEN),
            Err(AuthError::Network)
        );
        assert_eq!(
            access_session_deadline(i64::MAX, 1, ACCESS_TOKEN),
            Err(AuthError::Network)
        );
        for malformed in [
            "",
            "not-a-token",
            "header.e30.signature",
            "header.eyJleHAiOi0xMDB9.signature",
        ] {
            assert_eq!(
                access_session_deadline(100, 900, malformed),
                Err(AuthError::Network)
            );
        }
    }

    #[test]
    fn public_lifecycle_responses_require_explicit_success() {
        for status in ["pending", "", "error"] {
            assert_eq!(require_ok_status(status), Err(AuthError::Network));
        }
        assert_eq!(require_ok_status("ok"), Ok(()));
    }

    #[test]
    fn invitation_acceptance_requires_explicit_success_and_a_mailbox() {
        let decode = |raw: &str| {
            serde_json::from_str::<RestAcceptInviteResponse>(raw)
                .expect("invite response")
                .require_accepted()
        };
        assert_eq!(
            decode(r#"{"status":"ok","email":"member@example.com"}"#),
            Ok(())
        );
        assert_eq!(
            decode(r#"{"status":"pending","email":"member@example.com"}"#),
            Err(AuthError::Network)
        );
        assert_eq!(
            decode(r#"{"status":"ok","email":" "}"#),
            Err(AuthError::Network)
        );
    }
}
