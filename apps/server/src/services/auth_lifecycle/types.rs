use chrono::Utc;
use sea_orm::{
    ColumnTrait, DatabaseConnection, DatabaseTransaction, EntityTrait, QueryFilter, QueryOrder,
};

use crate::auth::{AuthConfig, hash_refresh_token};
use crate::error::Error;
use crate::models::{sessions, users};

use super::AuthLifecycleService;
use super::recovery::verify_exact_role_settlement;

/// Relation admission must cover the strongest session operation that the
/// owner transaction will perform after locking its proving row.
#[derive(Clone, Copy)]
pub(crate) enum ProvingSessionUse {
    ReadOnly,
    RevokeSessions,
}

/// In-transaction witness of exact scoped session revocation.
#[derive(Debug)]
pub(crate) struct BulkSessionRevocation {
    pub(super) tenant_id: uuid::Uuid,
    pub(super) user_id: uuid::Uuid,
    pub(super) except_session_id: Option<uuid::Uuid>,
    pub(super) expected: Vec<sessions::Model>,
    pub(super) active_before_revocation: u64,
    pub(super) preserved: Option<sessions::Model>,
}

impl BulkSessionRevocation {
    /// All changed rows, including expired credentials retired by the owner.
    pub(crate) fn count(&self) -> u64 {
        self.expected.len() as u64
    }

    /// Other sessions that still had live authority at the operation's
    /// checked transition time, before the revocation write.
    pub(super) fn active_count(&self) -> u64 {
        self.active_before_revocation
    }

    pub(crate) fn ensure_preserved(
        &self,
        original: &sessions::Model,
    ) -> Result<(), AuthLifecycleError> {
        if self.preserved.as_ref() != Some(original) {
            return Err(AuthLifecycleError::Internal(Error::Message(
                "bulk revocation proving session changed".into(),
            )));
        }
        Ok(())
    }

    pub(crate) async fn verify(&self, tx: &DatabaseTransaction) -> Result<(), AuthLifecycleError> {
        // Bound each IN predicate for SQLite's parameter limit.
        for chunk in self.expected.chunks(256) {
            let actual = sessions::Entity::find()
                .filter(sessions::Column::TenantId.eq(self.tenant_id))
                .filter(sessions::Column::UserId.eq(self.user_id))
                .filter(sessions::Column::Id.is_in(chunk.iter().map(|row| row.id)))
                .order_by_asc(sessions::Column::Id)
                .all(tx)
                .await?;
            if actual.as_slice() != chunk {
                return Err(AuthLifecycleError::Internal(Error::Message(
                    "bulk revocation target rows did not settle".into(),
                )));
            }
        }
        if let Some(id) = self.except_session_id {
            let actual = sessions::Entity::find_by_id(id)
                .filter(sessions::Column::TenantId.eq(self.tenant_id))
                .filter(sessions::Column::UserId.eq(self.user_id))
                .one(tx)
                .await?;
            if actual.as_ref() != self.preserved.as_ref() {
                return Err(AuthLifecycleError::Internal(Error::Message(
                    "bulk revocation changed the excluded session".into(),
                )));
            }
        }
        AuthLifecycleService::verify_session_revocation_settlement(
            tx,
            self.tenant_id,
            self.user_id,
            self.except_session_id,
        )
        .await
    }
}

pub struct AuthTokens {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in: u64,
    pub effective_role: rustok_core::UserRole,
    /// Transaction-issued persisted grants. At runtime publication this is
    /// narrowed to the current Modules-owned active permission projection.
    /// Display-level only: request authorization re-resolves per-request;
    /// filtering the public projection does not rewrite persisted grants or
    /// the signed JWT's persisted-role hint.
    pub permissions: Vec<String>,
    pub(super) access_deadline: chrono::DateTime<Utc>,
    pub(super) refresh_deadline: chrono::DateTime<Utc>,
    pub(super) recovery_rotation: Option<chrono::DateTime<chrono::FixedOffset>>,
}

impl AuthTokens {
    /// Absolute deadline of this persisted refresh credential. Unlike a TTL,
    /// it cannot be restarted by the downstream transport.
    pub(crate) fn refresh_expires_at(&self) -> chrono::DateTime<Utc> {
        self.refresh_deadline
    }

    /// Publish the same active permission projection on REST, cookie and
    /// GraphQL Auth receipts that native request admission observes. Keep
    /// the issuance transaction and JWT persisted-role hint untouched:
    /// this is a read-only narrowing of the already issued grants.
    pub(crate) async fn revalidate_runtime_publication(
        &mut self,
        runtime: &crate::services::server_runtime_context::ServerRuntimeContext,
        config: &AuthConfig,
        user: &users::Model,
    ) -> Result<(), AuthLifecycleError> {
        use crate::services::rbac_module_availability::authoritative_permission_availability_for;
        let unavailable = || {
            AuthLifecycleError::Internal(
                rustok_web::HttpError::new(
                    axum::http::StatusCode::SERVICE_UNAVAILABLE,
                    "auth_projection_unavailable",
                    "Authentication projection is temporarily unavailable",
                )
                .into(),
            )
        };

        // Authentication can issue credentials in an uncomposed runtime,
        // which has no module-specific availability restriction.
        let Some(policy) = authoritative_permission_availability_for(runtime, user.tenant_id, true)
            .await
            .map_err(|_| unavailable())?
        else {
            return self
                .revalidate_persisted_for_publication(runtime.db(), config, user)
                .await;
        };
        let issued = self
            .permissions
            .iter()
            .map(|value| value.parse::<rustok_api::Permission>())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| unavailable())?;
        let active = policy.availability().active_permissions(&issued);
        let role = rustok_rbac::resolve_role_hierarchy_with_permissions_on(
            runtime.db(),
            user.tenant_id,
            user.id,
            &active,
        )
        .await
        .map_err(|_| unavailable())?;
        // Never widen the issuance snapshot or publish an owner policy
        // observation that drifted while the committed session was checked.
        self.revalidate_persisted_for_publication(runtime.db(), config, user)
            .await?;
        if !policy
            .is_current(runtime.db(), user.tenant_id, &active)
            .await
            .map_err(|_| unavailable())?
        {
            return Err(unavailable());
        }
        // Recheck the signing/credential deadline after the final owner IO.
        self.revalidate_for_publication(config)?;
        let mut permissions: Vec<_> = active.iter().map(ToString::to_string).collect();
        permissions.sort_unstable();
        permissions.dedup();
        self.permissions = permissions;
        self.effective_role = role;
        Ok(())
    }

    /// Observe the committed direct-session authority immediately before a
    /// host publishes credentials. One joined statement gives a coherent
    /// tenant/user/session snapshot, without holding locks across response IO.
    /// This is not a new admission or a retry of the committed mutation.
    pub(crate) async fn revalidate_persisted_for_publication(
        &mut self,
        db: &DatabaseConnection,
        config: &AuthConfig,
        user: &users::Model,
    ) -> Result<(), AuthLifecycleError> {
        self.revalidate_for_publication(config)?;
        let claims = crate::auth::decode_access_token(config, &self.access_token)
            .map_err(|_| AuthLifecycleError::Internal(Error::InternalServerError))?;
        if claims.sub != user.id
            || claims.tenant_id != user.tenant_id
            || claims.session_id.is_nil()
            || claims.client_id.is_some()
        {
            return Err(AuthLifecycleError::InvalidCredentials);
        }

        // Registration may intentionally issue an unverified session.
        // Do not turn that into a global email-verification requirement,
        // but never publish using verification that has since been lost.
        let session = sessions::read_live_direct_session(
            db,
            user.tenant_id,
            user.id,
            claims.session_id,
            user.recovery_revision,
            user.is_email_verified(),
        )
        .await?
        .ok_or(AuthLifecycleError::InvalidRefreshToken)?;

        // Recheck local time and the exact JWT after the asynchronous read.
        // Neither the DB observation nor a subsequent rotation can extend
        // the previously computed signed or persisted credential deadlines.
        self.revalidate_for_publication(config)?;
        let now = AuthLifecycleService::response_now(config)?;
        if !session.is_active_at(now) || session.effective_expires_at() < self.refresh_deadline {
            return Err(AuthLifecycleError::SessionExpired);
        }
        if session.token_hash != hash_refresh_token(&self.refresh_token) {
            // A newer refresh response owns this lineage. Do not disclose
            // the obsolete bearer or trigger historical-replay revocation.
            return Err(AuthLifecycleError::RefreshAlreadyRotated);
        }
        Ok(())
    }

    /// Recheck the exact access JWT and original deadlines at publication.
    pub(crate) fn revalidate_for_publication(
        &mut self,
        config: &AuthConfig,
    ) -> Result<(), AuthLifecycleError> {
        rustok_auth::application_clock::check_local()?;
        crate::auth::decode_access_token(config, &self.access_token)
            .map_err(|_| AuthLifecycleError::Internal(Error::InternalServerError))?;
        let now = AuthLifecycleService::response_now(config)?;
        AuthLifecycleService::ensure_refresh_recovery_within_grace(self.recovery_rotation, now)?;
        self.expires_in = self
            .expires_in
            .min(AuthLifecycleService::remaining_refresh_lifetime(
                self.access_deadline,
                now,
            )?);
        AuthLifecycleService::remaining_refresh_lifetime(self.refresh_deadline, now)?;
        Ok(())
    }
}

// Keep the durable deadline until the last fallible step before commit;
// computing a cookie lifetime before database and policy work overstates it.
pub(super) struct PreparedSessionTokens {
    pub(super) access_token: String,
    pub(super) refresh_token: String,
    pub(super) access_deadline: chrono::DateTime<Utc>,
    pub(super) refresh_deadline: chrono::DateTime<Utc>,
    pub(super) effective_role: rustok_core::UserRole,
    pub(super) permissions: Vec<String>,
}

impl PreparedSessionTokens {
    pub(super) fn ensure_live(&self, now: chrono::DateTime<Utc>) -> Result<(), AuthLifecycleError> {
        AuthLifecycleService::remaining_refresh_lifetime(self.refresh_deadline, now)?;
        AuthLifecycleService::remaining_refresh_lifetime(self.access_deadline, now)?;
        Ok(())
    }

    pub(super) fn finish_live(self, config: &AuthConfig) -> Result<AuthTokens, AuthLifecycleError> {
        let mut tokens = self.finish(AuthLifecycleService::response_now(config)?)?;
        tokens.revalidate_for_publication(config)?;
        Ok(tokens)
    }

    pub(super) fn finish(
        self,
        now: chrono::DateTime<Utc>,
    ) -> Result<AuthTokens, AuthLifecycleError> {
        AuthLifecycleService::remaining_refresh_lifetime(self.refresh_deadline, now)?;
        let expires_in =
            AuthLifecycleService::remaining_refresh_lifetime(self.access_deadline, now)?;
        Ok(AuthTokens {
            access_token: self.access_token,
            refresh_token: self.refresh_token,
            expires_in,
            effective_role: self.effective_role,
            permissions: self.permissions,
            access_deadline: self.access_deadline,
            refresh_deadline: self.refresh_deadline,
            recovery_rotation: None,
        })
    }
}

#[derive(Debug)]
pub enum AuthLifecycleError {
    EmailAlreadyExists,
    InvalidCredentials,
    UserInactive,
    TenantInactive,
    AccountLocked,
    EmailNotVerified,
    InvalidRefreshToken,
    RefreshAlreadyRotated,
    SessionLineageMismatch,
    SessionExpired,
    UserNotFound,
    InvalidResetToken,
    InvalidVerificationToken,
    InvalidEmailChangeToken,
    EmailDeliveryUnavailable,
    Validation(String),
    Internal(Error),
}

impl std::fmt::Display for AuthLifecycleError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AuthLifecycleError::EmailAlreadyExists => formatter.write_str("email already exists"),
            AuthLifecycleError::InvalidCredentials => formatter.write_str("invalid credentials"),
            AuthLifecycleError::UserInactive => formatter.write_str("user is inactive"),
            AuthLifecycleError::TenantInactive => formatter.write_str("tenant is inactive"),
            AuthLifecycleError::AccountLocked => {
                formatter.write_str("account is temporarily locked")
            }
            AuthLifecycleError::EmailNotVerified => {
                formatter.write_str("email address is not verified")
            }
            AuthLifecycleError::InvalidRefreshToken => formatter.write_str("invalid refresh token"),
            AuthLifecycleError::RefreshAlreadyRotated => {
                formatter.write_str("refresh token was already rotated by another request")
            }
            AuthLifecycleError::SessionLineageMismatch => {
                formatter.write_str("session lineage mismatch")
            }
            AuthLifecycleError::SessionExpired => formatter.write_str("session expired"),
            AuthLifecycleError::UserNotFound => formatter.write_str("user not found"),
            AuthLifecycleError::InvalidResetToken => formatter.write_str("invalid reset token"),
            AuthLifecycleError::InvalidVerificationToken => {
                formatter.write_str("invalid verification token")
            }
            AuthLifecycleError::InvalidEmailChangeToken => {
                formatter.write_str("invalid or expired email change token")
            }
            AuthLifecycleError::EmailDeliveryUnavailable => {
                formatter.write_str("email delivery is not configured")
            }
            AuthLifecycleError::Validation(message) => formatter.write_str(message),
            AuthLifecycleError::Internal(err) => write!(formatter, "{err}"),
        }
    }
}

impl From<Error> for AuthLifecycleError {
    fn from(value: Error) -> Self {
        Self::Internal(value)
    }
}

impl From<sea_orm::DbErr> for AuthLifecycleError {
    fn from(value: sea_orm::DbErr) -> Self {
        Self::Internal(value.into())
    }
}

impl From<rustok_auth::AuthError> for AuthLifecycleError {
    fn from(value: rustok_auth::AuthError) -> Self {
        match value {
            rustok_auth::AuthError::Validation(message) => Self::Validation(message),
            other => Self::Internal(crate::auth::auth_err(other)),
        }
    }
}

impl From<AuthLifecycleError> for Error {
    fn from(value: AuthLifecycleError) -> Self {
        match value {
            AuthLifecycleError::EmailAlreadyExists => {
                Error::BadRequest("Email already exists".into())
            }
            AuthLifecycleError::InvalidCredentials => {
                Error::Unauthorized("Invalid credentials".into())
            }
            AuthLifecycleError::UserInactive => Error::Unauthorized("User is inactive".into()),
            AuthLifecycleError::TenantInactive => Error::NotFound,
            AuthLifecycleError::AccountLocked => {
                Error::Unauthorized("Account is temporarily locked".into())
            }
            AuthLifecycleError::EmailNotVerified => {
                Error::Unauthorized("Email address is not verified".into())
            }
            AuthLifecycleError::InvalidRefreshToken => {
                Error::Unauthorized("Invalid refresh token".into())
            }
            AuthLifecycleError::RefreshAlreadyRotated => {
                Error::Conflict("Refresh token was already rotated by another request".into())
            }
            AuthLifecycleError::SessionLineageMismatch => {
                Error::Conflict("Session lineage mismatch".into())
            }
            AuthLifecycleError::SessionExpired => Error::Unauthorized("Session expired".into()),
            AuthLifecycleError::UserNotFound => Error::Unauthorized("User not found".into()),
            AuthLifecycleError::InvalidResetToken => {
                Error::Unauthorized("Invalid reset token".into())
            }
            AuthLifecycleError::InvalidVerificationToken => {
                Error::Unauthorized("Invalid verification token".into())
            }
            AuthLifecycleError::InvalidEmailChangeToken => {
                Error::Unauthorized("Invalid or expired email change token".into())
            }
            AuthLifecycleError::EmailDeliveryUnavailable => {
                Error::Message("Email delivery is not configured".into())
            }
            AuthLifecycleError::Validation(message) => Error::BadRequest(message),
            AuthLifecycleError::Internal(err) => err,
        }
    }
}

/// New-account credentials after canonical validation and Argon2
/// hashing (see `AuthLifecycleService::prepare_new_user`). Fields stay
/// inside the Auth lifecycle implementation.
#[derive(Clone)]
pub(crate) struct PreparedNewUser {
    pub(super) email: String,
    pub(super) name: Option<String>,
    pub(super) password_hash: String,
    pub(super) email_verified_at: Option<chrono::DateTime<chrono::FixedOffset>>,
}

impl PreparedNewUser {
    /// Verify the actual committed candidate against validated input, not
    /// INSERT/UPDATE RETURNING. Never infer a missing membership as Customer.
    /// The caller still owns the transaction and its existing identity locks.
    pub(crate) async fn verify_creation_settlement(
        &self,
        tx: &DatabaseTransaction,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        status: &rustok_core::UserStatus,
        role_slug: &str,
        expected_role_id: Option<uuid::Uuid>,
    ) -> Result<users::Model, AuthLifecycleError> {
        let mismatch = || {
            AuthLifecycleError::Internal(Error::Message(
                "New account settlement did not retain the expected identity and role".into(),
            ))
        };
        let user = users::Entity::find_by_id(user_id)
            .filter(users::Column::TenantId.eq(tenant_id))
            .one(tx)
            .await?
            .ok_or_else(mismatch)?;
        if user.email != self.email
            || user.name != self.name
            || user.password_hash != self.password_hash
            || &user.status != status
            || user.recovery_revision != 0
            || user.email_verified_at != self.email_verified_at
            || user.password_changed_at.is_some()
            || user.failed_login_count != 0
            || user.locked_until.is_some()
        {
            return Err(mismatch());
        }
        verify_exact_role_settlement(tx, tenant_id, user_id, role_slug, expected_role_id).await?;
        Ok(user)
    }
}

impl std::fmt::Debug for PreparedNewUser {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PreparedNewUser")
            .field("email", &self.email)
            .field("name", &self.name)
            .field("password_hash", &"<redacted>")
            .field("email_verified_at", &self.email_verified_at)
            .finish()
    }
}
