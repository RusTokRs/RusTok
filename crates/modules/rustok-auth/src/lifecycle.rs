use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rustok_api::{AuthPrincipalKind, Permission};
use rustok_core::{Locale, UserRole};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub struct AuthLifecycleContext {
    pub tenant_id: Uuid,
    pub user_id: Option<Uuid>,
    pub session_id: Option<Uuid>,
    pub principal_kind: Option<AuthPrincipalKind>,
    pub permissions: Vec<Permission>,
    pub locale: Locale,
}

#[derive(Clone, Debug)]
pub struct AuthUserRecord {
    pub id: Uuid,
    pub email: String,
    pub name: Option<String>,
    pub role: UserRole,
    pub status: String,
    pub permissions: Vec<String>,
}

#[derive(Clone)]
pub struct AuthTokenRecord {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in: u64,
    pub user: AuthUserRecord,
}

impl std::fmt::Debug for AuthTokenRecord {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AuthTokenRecord")
            .field("access_token", &"<redacted>")
            .field("refresh_token", &"<redacted>")
            .field("expires_in", &self.expires_in)
            .field("user", &self.user)
            .finish()
    }
}

#[derive(Clone, Debug)]
pub struct AuthSessionRecord {
    pub id: Uuid,
    pub ip_address: Option<String>,
    pub user_agent: Option<String>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub expires_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

#[derive(Clone, Debug)]
pub struct AcceptInviteRecord {
    pub email: String,
    pub role: UserRole,
}

/// A minimal identity projection for owner-owned maintenance consumers.
///
/// This deliberately excludes roles, sessions and credentials. Consumers such
/// as the profiles backfill may derive an initial profile from identity data,
/// but must not receive broader auth persistence access.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthUserBackfillRecord {
    pub id: Uuid,
    pub email: String,
    pub name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthUserBackfillReadRequest {
    pub tenant_id: Uuid,
    pub limit: u64,
}

impl AuthUserBackfillReadRequest {
    pub fn bound(scope: rustok_api::StorageScope, limit: u64) -> Self {
        Self {
            tenant_id: scope.for_adapter(),
            limit,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthLifecycleMutationError {
    EmailAlreadyExists,
    InvalidCredentials,
    UserInactive,
    /// Missing and inactive tenants intentionally share one public failure.
    TenantUnavailable,
    AccountLocked,
    EmailNotVerified,
    InvalidRefreshToken,
    RefreshAlreadyRotated,
    SessionLineageMismatch,
    SessionExpired,
    UserNotFound,
    InvalidResetToken,
    InvalidVerificationToken,
    InvalidInviteToken,
    InvalidEmailChangeToken,
    EmailDeliveryUnavailable,
    Unauthorized,
    Validation(String),
    Internal(String),
}

impl std::fmt::Display for AuthLifecycleMutationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmailAlreadyExists => f.write_str("email already exists"),
            Self::InvalidCredentials => f.write_str("invalid credentials"),
            Self::UserInactive => f.write_str("user is inactive"),
            Self::TenantUnavailable => f.write_str("not found"),
            Self::AccountLocked => f.write_str("account is temporarily locked"),
            Self::EmailNotVerified => f.write_str("email address is not verified"),
            Self::InvalidRefreshToken => f.write_str("invalid refresh token"),
            Self::RefreshAlreadyRotated => f.write_str("refresh attempt already rotated"),
            Self::SessionLineageMismatch => f.write_str("session lineage mismatch"),
            Self::SessionExpired => f.write_str("session expired"),
            Self::UserNotFound => f.write_str("user not found"),
            Self::InvalidResetToken => f.write_str("invalid reset token"),
            Self::InvalidVerificationToken => f.write_str("invalid verification token"),
            Self::InvalidInviteToken => f.write_str("invalid invite token"),
            Self::InvalidEmailChangeToken => f.write_str("invalid or expired email change token"),
            Self::EmailDeliveryUnavailable => f.write_str("email delivery is not configured"),
            Self::Unauthorized => f.write_str("authentication required"),
            Self::Validation(message) | Self::Internal(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for AuthLifecycleMutationError {}

#[async_trait]
pub trait AuthUserBackfillReadPort: Send + Sync {
    async fn list_users_for_profile_backfill(
        &self,
        request: AuthUserBackfillReadRequest,
    ) -> Result<Vec<AuthUserBackfillRecord>, AuthLifecycleMutationError>;
}

#[derive(Clone)]
pub struct AuthUserBackfillRuntime {
    port: Arc<dyn AuthUserBackfillReadPort>,
}

impl AuthUserBackfillRuntime {
    pub fn new(port: Arc<dyn AuthUserBackfillReadPort>) -> Self {
        Self { port }
    }

    pub fn port(&self) -> &dyn AuthUserBackfillReadPort {
        self.port.as_ref()
    }
}

#[async_trait]
pub trait AuthLifecyclePort: Send + Sync {
    async fn current_user(
        &self,
        context: &AuthLifecycleContext,
    ) -> Result<AuthUserRecord, AuthLifecycleMutationError>;

    async fn list_sessions(
        &self,
        context: &AuthLifecycleContext,
        limit: u64,
        after: Option<Uuid>,
    ) -> Result<Vec<AuthSessionRecord>, AuthLifecycleMutationError>;

    async fn sign_in(
        &self,
        context: &AuthLifecycleContext,
        email: String,
        password: String,
    ) -> Result<AuthTokenRecord, AuthLifecycleMutationError>;

    async fn sign_up(
        &self,
        context: &AuthLifecycleContext,
        email: String,
        password: String,
        name: Option<String>,
    ) -> Result<AuthTokenRecord, AuthLifecycleMutationError>;

    async fn refresh_token(
        &self,
        context: &AuthLifecycleContext,
        refresh_token: String,
        retry_key: Option<crate::AuthRefreshRetryKey>,
        expected_session_id: Option<Uuid>,
    ) -> Result<AuthTokenRecord, AuthLifecycleMutationError>;

    async fn forgot_password(
        &self,
        context: &AuthLifecycleContext,
        email: String,
    ) -> Result<(), AuthLifecycleMutationError>;

    async fn update_profile(
        &self,
        context: &AuthLifecycleContext,
        name: Option<String>,
    ) -> Result<AuthUserRecord, AuthLifecycleMutationError>;

    async fn request_email_change(
        &self,
        context: &AuthLifecycleContext,
        new_email: String,
        current_password: String,
    ) -> Result<(), AuthLifecycleMutationError>;

    async fn confirm_email_change(
        &self,
        context: &AuthLifecycleContext,
        token: String,
    ) -> Result<String, AuthLifecycleMutationError>;

    async fn change_password(
        &self,
        context: &AuthLifecycleContext,
        current_password: String,
        new_password: String,
    ) -> Result<(), AuthLifecycleMutationError>;

    async fn reset_password(
        &self,
        context: &AuthLifecycleContext,
        token: String,
        new_password: String,
    ) -> Result<(), AuthLifecycleMutationError>;

    async fn logout(
        &self,
        context: &AuthLifecycleContext,
    ) -> Result<(), AuthLifecycleMutationError>;

    async fn revoke_session(
        &self,
        context: &AuthLifecycleContext,
        session_id: Uuid,
    ) -> Result<bool, AuthLifecycleMutationError>;

    /// Preserves the proving session and reports other sessions that were
    /// active at the checked revocation time, not expired rows retired as
    /// part of the same write.
    async fn revoke_all_sessions(
        &self,
        context: &AuthLifecycleContext,
    ) -> Result<u64, AuthLifecycleMutationError>;

    async fn accept_invite(
        &self,
        context: &AuthLifecycleContext,
        token: String,
        password: String,
        name: Option<String>,
    ) -> Result<AcceptInviteRecord, AuthLifecycleMutationError>;
}

#[derive(Clone)]
pub struct AuthLifecycleRuntime {
    port: Arc<dyn AuthLifecyclePort>,
}

impl AuthLifecycleRuntime {
    pub fn new(port: Arc<dyn AuthLifecyclePort>) -> Self {
        Self { port }
    }

    pub fn port(&self) -> &dyn AuthLifecyclePort {
        self.port.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_token_record_debug_redacts_tokens() {
        let record = AuthTokenRecord {
            access_token: "sensitive-access-jwt-token".to_string(),
            refresh_token: "sensitive-refresh-secret".to_string(),
            expires_in: 3600,
            user: AuthUserRecord {
                id: Uuid::new_v4(),
                email: "test@example.com".to_string(),
                name: Some("Test".to_string()),
                role: UserRole::Customer,
                status: "active".to_string(),
                permissions: vec!["users:read".to_string()],
            },
        };

        let formatted = format!("{record:?}");
        assert!(!formatted.contains("sensitive-access-jwt-token"));
        assert!(!formatted.contains("sensitive-refresh-secret"));
        assert!(formatted.contains("<redacted>"));
        assert!(formatted.contains("test@example.com"));
    }
}
