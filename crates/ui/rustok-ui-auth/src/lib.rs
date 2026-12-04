//! # RusToK UI Auth
//!
//! Framework-neutral client authentication contracts, session lifecycle models,
//! and token expiration evaluation shared across RusToK UI adapters.
//!
//! Server authentication and authorization remain owned by Auth and RBAC modules.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuthUser {
    pub id: String,
    pub email: String,
    pub name: Option<String>,
    pub role: String,
    /// True only when this account must verify its email before protected
    /// authentication flows are admitted by the server.
    #[serde(default)]
    pub email_verification_required: bool,
    /// Effective RBAC permission snapshot (`"{resource}:{action}"` strings,
    /// e.g. `pages:update`) as resolved by the backend auth service. The
    /// role string stays for display only; capability decisions must read
    /// this list. Payloads from older backends that omit the field
    /// deserialize to an empty snapshot, which every consumer treats as
    /// least privilege.
    #[serde(default)]
    pub permissions: Vec<String>,
}

/// In-memory browser session: the short-lived access token only.
///
/// The refresh token is deliberately NOT part of this value — it
/// lives in an HttpOnly cookie (direct cookie endpoints for CSR, the
/// SSR host's BFF cookie for native transport) so that no JavaScript
/// in the page can ever read or exfiltrate it.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuthSession {
    pub token: String,
    pub expires_at: i64,
    pub tenant: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, thiserror::Error)]
pub enum AuthError {
    #[error("Unauthorized")]
    Unauthorized,
    #[error("Invalid credentials")]
    InvalidCredentials,
    #[error("Network error")]
    Network,
    #[error("HTTP error: {0}")]
    Http(u16),
}

impl std::fmt::Debug for AuthSession {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AuthSession")
            .field("token", &"<redacted>")
            .field("expires_at", &self.expires_at)
            .field("tenant", &self.tenant)
            .finish()
    }
}

impl AuthSession {
    /// Remaining lifetime relative to the host-supplied Unix time.
    pub fn secs_until_expiry(&self, now: i64) -> i64 {
        self.expires_at.saturating_sub(now)
    }

    /// Whether the session is within the client's existing refresh safety window.
    pub fn is_expired(&self, now: i64) -> bool {
        now >= self.expires_at.saturating_sub(60)
    }
}

impl AuthError {
    pub fn from_status(status: u16, is_login: bool) -> Self {
        match status {
            401 if is_login => Self::InvalidCredentials,
            401 => Self::Unauthorized,
            status => Self::Http(status),
        }
    }
}

#[cfg(test)]
mod contract_tests;
