//! Framework-independent Auth client scope, refresh-cookie and session helpers.

mod cookie;

pub use cookie::{RefreshCookieError, RefreshCredential, inspect_refresh_cookie_headers};

pub const ADMIN_TOKEN_KEY: &str = "rustok-admin-token";
pub const ADMIN_TENANT_KEY: &str = "rustok-admin-tenant";
pub const ADMIN_USER_KEY: &str = "rustok-admin-user";
pub const ADMIN_SESSION_KEY: &str = "rustok-admin-session";

/// HttpOnly cookie used by SSR hosts (backend-for-frontend) to hold
/// the refresh token and independent recovery seed on behalf of the browser.
/// The canonical value is `tenant.token.seed`; the previous bare format
/// is rejected and requires reauthentication.
pub const ADMIN_REFRESH_COOKIE: &str = "rustok-admin-refresh-v1";

/// 90 days: the server-side absolute refresh-lineage cap.
const ADMIN_REFRESH_COOKIE_MAX_AGE_SECS: u64 = 90 * 24 * 60 * 60;

/// Persist the BFF credential as one HttpOnly cookie, not a tearable pair.
pub fn refresh_cookie_header(credential: &RefreshCredential, secure: bool) -> String {
    let mut cookie = format!(
        "{ADMIN_REFRESH_COOKIE}={}; Path=/; HttpOnly; SameSite=Lax; Max-Age={ADMIN_REFRESH_COOKIE_MAX_AGE_SECS}",
        credential.cookie_value()
    );
    if secure {
        cookie.push_str("; Secure");
    }
    cookie
}

/// `Set-Cookie` header value clearing the BFF refresh cookie.
pub fn clear_refresh_cookie_header(secure: bool) -> String {
    let mut cookie = format!("{ADMIN_REFRESH_COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0");
    if secure {
        cookie.push_str("; Secure");
    }
    cookie
}

/// Extract the stable session id (`session_id` claim) from an access
/// token WITHOUT verifying it.
///
/// The Fly browser-intent CSRF protocol no longer reads this helper: it derives its secret with
/// `fly_browser::csrf_secret_from_access_token`, so the page renderer and the verifying endpoint
/// share one implementation instead of one caller using this and the other falling back to an
/// empty secret. Keep this helper for host code that needs the id itself; do not build a second
/// CSRF rule on it. The value identifies the refresh
/// lineage and therefore survives token rotation, which makes it the
/// right CSRF-derivation secret for same-origin browser adapters:
/// unguessable (122-bit UUID), embedded by the server into pages it
/// renders, and stable for the whole session lifetime. Callers must
/// still authenticate the token itself through the API — this is a
/// parsing helper, not validation.
pub fn session_id_from_access_token(token: &str) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct SessionClaim {
        session_id: String,
    }
    let claims: SessionClaim = decode_access_claims(token)?;
    (!claims.session_id.is_empty()).then_some(claims.session_id)
}

#[cfg(feature = "ssr")]
pub(crate) fn direct_access_matches(token: &str, tenant_id: &str, user_id: &str) -> bool {
    #[derive(serde::Deserialize)]
    struct Claims {
        tenant_id: String,
        sub: String,
        session_id: String,
        grant_type: String,
    }
    decode_access_claims::<Claims>(token).is_some_and(|claims| {
        claims.tenant_id == tenant_id
            && claims.sub == user_id
            && claims.grant_type == "direct"
            && canonical_session_id(&claims.session_id)
    })
}

/// Read the token's deadline only to cap the local session projection.
/// This does not verify a signature or grant access.
pub(crate) fn access_expiry_from_token(token: &str) -> Option<i64> {
    #[derive(serde::Deserialize)]
    struct ExpiryClaim {
        exp: i64,
    }
    let claims: ExpiryClaim = decode_access_claims(token)?;
    (claims.exp > 0).then_some(claims.exp)
}

fn decode_access_claims<T: serde::de::DeserializeOwned>(token: &str) -> Option<T> {
    let mut parts = token.split('.');
    let header = parts.next()?;
    let payload = parts.next()?;
    let signature = parts.next()?;
    if header.is_empty() || signature.is_empty() || parts.next().is_some() {
        return None;
    }
    let decoded = base64url_decode(payload)?;
    serde_json::from_slice(&decoded).ok()
}

pub(crate) const EXPECTED_SESSION_ID_HEADER: &str = "x-rustok-expected-session-id";

/// Canonical non-nil UUID comparison metadata, not authenticated claims.
pub(crate) fn canonical_session_id(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_digit() || matches!(byte, b'a'..=b'f')
            }
        })
        && value.bytes().any(|byte| byte != b'0' && byte != b'-')
}

fn base64url_decode(input: &str) -> Option<Vec<u8>> {
    fn value_of(byte: u8) -> Option<u8> {
        match byte {
            b'A'..=b'Z' => Some(byte - b'A'),
            b'a'..=b'z' => Some(byte - b'a' + 26),
            b'0'..=b'9' => Some(byte - b'0' + 52),
            b'-' => Some(62),
            b'_' => Some(63),
            _ => None,
        }
    }

    let mut output = Vec::with_capacity(input.len() * 3 / 4);
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    for byte in input.bytes() {
        if byte == b'=' {
            break;
        }
        buffer = (buffer << 6) | u32::from(value_of(byte)?);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            output.push((buffer >> bits) as u8);
        }
    }
    Some(output)
}
