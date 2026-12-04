use crate::error::Error;
use rustok_auth::{AuthRefreshRetryKey, CredentialAuthority, lock_active_auth_tenant};
use rustok_events::DomainEvent;

use chrono::{Duration, Utc};
use sea_orm::{
    AccessMode, ActiveModelTrait, ColumnTrait, Condition, ConnectionTrait, DatabaseBackend,
    DatabaseConnection, DatabaseTransaction, EntityTrait, IsolationLevel, QueryFilter, QueryOrder,
    QuerySelect, Set, Statement,
    TransactionTrait, sea_query::Expr,
};

use crate::auth::{
    AuthConfig, MAX_PASSWORD_LENGTH_BYTES, generate_refresh_token, hash_password_async,
    hash_refresh_token, normalize_display_name, normalize_email, password_hash_needs_rehash,
    validate_password_policy, verify_password_async,
};
use crate::models::{
    _entities::{session_refresh_history, tenants},
    sessions, users,
};
use crate::services::event_bus::transactional_event_bus_from_context;
use crate::services::server_runtime_context::ServerRuntimeContext;
use std::sync::atomic::{AtomicU64, Ordering};
use tracing::instrument;

use super::rbac_service::RbacService;

/// Relation admission must cover the strongest session operation that the
/// owner transaction will perform after locking its proving row.
#[derive(Clone, Copy)]
pub(crate) enum ProvingSessionUse {
    ReadOnly,
    RevokeSessions,
}

enum SessionView {
    Active,
    History,
}

/// In-transaction witness of exact scoped session revocation.
#[derive(Debug)]
pub(crate) struct BulkSessionRevocation {
    tenant_id: uuid::Uuid,
    user_id: uuid::Uuid,
    except_session_id: Option<uuid::Uuid>,
    expected: Vec<sessions::Model>,
    preserved: Option<sessions::Model>,
}

impl BulkSessionRevocation {
    pub(crate) fn count(&self) -> u64 {
        self.expected.len() as u64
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
    /// Remaining lifetime of the persisted refresh session, bounded by its
    /// original absolute deadline. Used for the browser cookie Max-Age.
    pub refresh_expires_in: u64,
    pub effective_role: rustok_core::UserRole,
    /// Effective RBAC permission snapshot (`"{resource}:{action}"` strings)
    /// resolved on the same transaction that issued the session, so every
    /// user payload returned at authentication time carries the grants the
    /// backend will enforce for the session. Display-level only: request
    /// authorization re-resolves per-request.
    pub permissions: Vec<String>,
    access_deadline: chrono::DateTime<Utc>,
    refresh_deadline: chrono::DateTime<Utc>,
    recovery_rotation: Option<chrono::DateTime<chrono::FixedOffset>>,
}

impl AuthTokens {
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

        let mut query = sessions::Entity::find_by_id(claims.session_id)
            .inner_join(users::Entity)
            .inner_join(tenants::Entity)
            .filter(sessions::Column::TenantId.eq(user.tenant_id))
            .filter(sessions::Column::UserId.eq(user.id))
            .filter(users::Column::TenantId.eq(user.tenant_id))
            .filter(users::Column::Status.eq(rustok_core::UserStatus::Active))
            .filter(users::Column::RecoveryRevision.eq(user.recovery_revision))
            .filter(tenants::Column::IsActive.eq(true));
        // Registration may intentionally issue an unverified session.
        // Do not turn that into a global email-verification requirement,
        // but never publish using verification that has since been lost.
        if user.is_email_verified() {
            query = query.filter(users::Column::EmailVerifiedAt.is_not_null());
        }
        let session = query
            .one(db)
            .await
            .map_err(AuthLifecycleError::from)?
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
        self.refresh_expires_in =
            self.refresh_expires_in
                .min(AuthLifecycleService::remaining_refresh_lifetime(
                    self.refresh_deadline,
                    now,
                )?);
        Ok(())
    }
}

// Keep the durable deadline until the last fallible step before commit;
// computing a cookie lifetime before database and policy work overstates it.
struct PreparedSessionTokens {
    access_token: String,
    refresh_token: String,
    access_deadline: chrono::DateTime<Utc>,
    refresh_deadline: chrono::DateTime<Utc>,
    effective_role: rustok_core::UserRole,
    permissions: Vec<String>,
}

impl PreparedSessionTokens {
    fn ensure_live(&self, now: chrono::DateTime<Utc>) -> Result<(), AuthLifecycleError> {
        AuthLifecycleService::remaining_refresh_lifetime(self.refresh_deadline, now)?;
        AuthLifecycleService::remaining_refresh_lifetime(self.access_deadline, now)?;
        Ok(())
    }

    fn finish_live(self, config: &AuthConfig) -> Result<AuthTokens, AuthLifecycleError> {
        let mut tokens = self.finish(AuthLifecycleService::response_now(config)?)?;
        tokens.revalidate_for_publication(config)?;
        Ok(tokens)
    }

    fn finish(self, now: chrono::DateTime<Utc>) -> Result<AuthTokens, AuthLifecycleError> {
        let refresh_expires_in =
            AuthLifecycleService::remaining_refresh_lifetime(self.refresh_deadline, now)?;
        let expires_in =
            AuthLifecycleService::remaining_refresh_lifetime(self.access_deadline, now)?;
        Ok(AuthTokens {
            access_token: self.access_token,
            refresh_token: self.refresh_token,
            expires_in,
            refresh_expires_in,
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

/// The checked account transition must be the state actually retained by the
/// transaction, including database-owned recovery revision changes. Read
/// again after all owner writes and outbox publication; UPDATE RETURNING can
/// precede SQLite AFTER triggers. Do not compare unrelated profile metadata.
pub(super) async fn verify_recovery_user_settlement(
    tx: &DatabaseTransaction,
    expected: &users::Model,
) -> Result<users::Model, AuthLifecycleError> {
    let stored = users::Entity::find_by_id(expected.id)
        .filter(users::Column::TenantId.eq(expected.tenant_id))
        .one(tx)
        .await?;
    let stored = stored
        .filter(|user| {
            user.matches_recovery_identity(
                expected.tenant_id,
                expected.id,
                &expected.email,
                expected.recovery_revision,
            ) && user.status == expected.status
                && user.password_hash == expected.password_hash
                && user.password_changed_at == expected.password_changed_at
                && user.email_verified_at == expected.email_verified_at
                && user.failed_login_count == expected.failed_login_count
                && user.locked_until == expected.locked_until
        })
        .ok_or_else(|| {
            AuthLifecycleError::Internal(Error::Message(
                "Account recovery settlement did not retain the expected authority".into(),
            ))
        })?;
    Ok(stored)
}

/// Build the password successor from the locked predecessor. Both reset and
/// authenticated password change must retain exactly one recovery revision.
pub(super) fn expected_password_replacement(
    tx: &DatabaseTransaction,
    mut user: users::Model,
    new_hash: String,
    now: chrono::DateTime<Utc>,
) -> Result<users::Model, AuthLifecycleError> {
    user.password_hash = new_hash;
    user.password_changed_at = Some(recovery_persisted_timestamp(tx, now)?);
    user.recovery_revision = user
        .recovery_revision
        .checked_add(1)
        .ok_or(AuthLifecycleError::Internal(Error::InternalServerError))?;
    user.failed_login_count = 0;
    user.locked_until = None;
    Ok(user)
}

/// Acknowledge a security transition only if its session, OAuth and mailbox
/// cleanup still holds after the owner transaction's final writes.
pub(super) async fn verify_recovery_credential_retirement(
    tx: &DatabaseTransaction,
    tenant_id: uuid::Uuid,
    user_id: uuid::Uuid,
    sessions: &BulkSessionRevocation,
) -> Result<(), AuthLifecycleError> {
    sessions.verify(tx).await?;
    super::oauth_token_service::verify_user_delegated_revocation_settlement(tx, tenant_id, user_id)
        .await?;
    super::auth_email_change::verify_email_change_cleanup_settlement(tx, tenant_id, user_id)
        .await?;
    Ok(())
}

/// The existing target/role fences must already be held. This read-only
/// postcondition checks physical membership, never a fallback projection.
pub(super) async fn verify_exact_role_settlement(
    tx: &DatabaseTransaction,
    tenant_id: uuid::Uuid,
    user_id: uuid::Uuid,
    role_slug: &str,
) -> Result<(), AuthLifecycleError> {
    use crate::models::_entities::{roles, user_roles};

    let memberships = user_roles::Entity::find()
        .filter(user_roles::Column::UserId.eq(user_id))
        .limit(2)
        .all(tx)
        .await?;
    if memberships.len() != 1
        || roles::Entity::find_by_id(memberships[0].role_id)
            .filter(roles::Column::TenantId.eq(tenant_id))
            .filter(roles::Column::Slug.eq(role_slug))
            .one(tx)
            .await?
            .is_none()
    {
        return Err(AuthLifecycleError::Internal(Error::Message(
            "Account role settlement did not retain the exact target membership".into(),
        )));
    }
    Ok(())
}

/// Normalize only newly written timestamps to the database's precision.
/// Previously read values retain exact equality.
pub(super) fn recovery_persisted_timestamp(
    tx: &DatabaseTransaction,
    now: chrono::DateTime<Utc>,
) -> Result<chrono::DateTime<chrono::FixedOffset>, AuthLifecycleError> {
    match tx.get_database_backend() {
        DatabaseBackend::Postgres => {
            chrono::DateTime::<Utc>::from_timestamp_micros(now.timestamp_micros())
                .map(|at| at.fixed_offset())
                .ok_or(AuthLifecycleError::Internal(Error::InternalServerError))
        }
        DatabaseBackend::Sqlite => Ok(now.fixed_offset()),
        _ => Err(AuthLifecycleError::Internal(Error::InternalServerError)),
    }
}

/// An outer COMMIT is a settlement boundary, not a retryable statement.
/// A failed acknowledgement may mean the server committed but the client
/// did not receive confirmation. Do not expose a driver conflict here or
/// claim rollback, and never re-execute the mutation inside this helper.
pub(crate) async fn commit_auth_transaction(
    tx: DatabaseTransaction,
    operation: &'static str,
) -> Result<(), Error> {
    tx.commit()
        .await
        .map_err(|error| unconfirmed_auth_commit(operation, error))
}

fn unconfirmed_auth_commit(operation: &'static str, _error: sea_orm::DbErr) -> Error {
    // Driver details may contain credential or identity values. The static
    // operation label is sufficient to locate the uncertain boundary.
    tracing::error!(
        operation,
        error_code = "auth_commit_unconfirmed",
        "Auth transaction commit was not confirmed"
    );
    Error::Message("Auth transaction commit was not confirmed".into())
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
/// hashing (see `AuthLifecycleService::prepare_new_user`). Fields are
/// crate-private so the only way to obtain one is through that
/// validation point.
#[derive(Clone)]
pub(crate) struct PreparedNewUser {
    email: String,
    name: Option<String>,
    password_hash: String,
    email_verified_at: Option<chrono::DateTime<chrono::FixedOffset>>,
}

impl PreparedNewUser {
    /// Verify the actual committed candidate against validated input, not
    /// INSERT/UPDATE RETURNING. Never infer a missing membership as Customer.
    /// The caller still owns the transaction and its existing identity locks.
    pub(super) async fn verify_creation_settlement(
        &self,
        tx: &DatabaseTransaction,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        status: &rustok_core::UserStatus,
        role_slug: &str,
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
        verify_exact_role_settlement(tx, tenant_id, user_id, role_slug).await?;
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

pub struct AuthLifecycleService;

#[derive(Clone, Copy, Debug, Default)]
pub struct AuthLifecycleMetricsSnapshot {
    pub password_reset_sessions_revoked_total: u64,
    pub change_password_sessions_revoked_total: u64,
    pub flow_inconsistency_total: u64,
    pub login_inactive_user_attempt_total: u64,
}

static AUTH_PASSWORD_RESET_SESSIONS_REVOKED_TOTAL: AtomicU64 = AtomicU64::new(0);
static AUTH_CHANGE_PASSWORD_SESSIONS_REVOKED_TOTAL: AtomicU64 = AtomicU64::new(0);
static AUTH_FLOW_INCONSISTENCY_TOTAL: AtomicU64 = AtomicU64::new(0);
static AUTH_LOGIN_INACTIVE_USER_ATTEMPT_TOTAL: AtomicU64 = AtomicU64::new(0);

const MAX_SESSION_LIST_LIMIT: u64 = 100;

/// Consecutive failed credential checks after which an account locks.
/// Combined with Argon2 cost and IP rate limiting, this bounds online
/// guessing per account across every transport and source address.
const MAX_FAILED_LOGIN_ATTEMPTS: i32 = 10;

/// How long an account stays locked once the failure threshold is hit.
/// A successful password reset or password change clears the lock early.
const LOGIN_LOCKOUT_MINUTES: i64 = 15;

/// Only a retry proving the original operation can recover its still-current
/// successor in this window. Other duplicates conflict without revocation;
/// historical credentials replayed outside the window revoke the lineage.
const REFRESH_REUSE_GRACE_SECONDS: i64 = 30;

impl AuthLifecycleService {
    /// Fresh DB corroboration on the same connection, then the live JWT gate.
    async fn credential_now(
        db: &impl ConnectionTrait,
        config: &AuthConfig,
    ) -> Result<chrono::DateTime<Utc>, AuthLifecycleError> {
        let verified = rustok_auth::application_clock::verified_now(db).await?;
        let live = config.credential_now()?;
        Ok(rustok_auth::application_clock::decision_time(
            verified, live,
        )?)
    }

    fn response_now(config: &AuthConfig) -> Result<chrono::DateTime<Utc>, AuthLifecycleError> {
        rustok_auth::application_clock::check_local()?;
        Ok(config.credential_now()?)
    }

    /// Acquire the tenant-scoped user mutation fence before reading the current
    /// row. PostgreSQL/MySQL use a row lock; SQLite reserves its writer before
    /// the read so a deferred read-to-write upgrade cannot race another user
    /// status, role, or credential mutation.
    pub(crate) async fn lock_user_for_mutation<C>(
        db: &C,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
    ) -> Result<Option<users::Model>, sea_orm::DbErr>
    where
        C: ConnectionTrait,
    {
        let query =
            || users::Entity::find_by_id(user_id).filter(users::Column::TenantId.eq(tenant_id));

        match db.get_database_backend() {
            DatabaseBackend::Postgres | DatabaseBackend::MySql => {
                query().lock_exclusive().one(db).await
            }
            DatabaseBackend::Sqlite => {
                let result = users::Entity::update_many()
                    .col_expr(
                        users::Column::UpdatedAt,
                        Expr::col(users::Column::UpdatedAt),
                    )
                    .filter(users::Column::Id.eq(user_id))
                    .filter(users::Column::TenantId.eq(tenant_id))
                    .exec(db)
                    .await?;
                if result.rows_affected != 1 {
                    return Ok(None);
                }
                query().one(db).await
            }
            _ => Err(sea_orm::DbErr::Custom(
                "unsupported database backend for user mutation locking".to_string(),
            )),
        }
    }

    /// Acquire the active tenant before the user mutation fence, then check
    /// the signed recovery deadline. The returned timestamp is the admission
    /// instant, not a timestamp captured before hashing or waiting for a lock.
    pub(crate) async fn lock_user_for_recovery(
        tx: &DatabaseTransaction,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        expires_at: chrono::DateTime<Utc>,
    ) -> Result<Option<(users::Model, chrono::DateTime<Utc>)>, sea_orm::DbErr> {
        if !lock_active_auth_tenant(tx, tenant_id).await? {
            return Ok(None);
        }
        let user = Self::lock_user_for_mutation(tx, tenant_id, user_id).await?;
        let now = rustok_auth::application_clock::verified_now(tx).await?;
        Ok(user.filter(|_| now < expires_at).map(|user| (user, now)))
    }

    pub fn metrics_snapshot() -> AuthLifecycleMetricsSnapshot {
        AuthLifecycleMetricsSnapshot {
            password_reset_sessions_revoked_total: AUTH_PASSWORD_RESET_SESSIONS_REVOKED_TOTAL
                .load(Ordering::Relaxed),
            change_password_sessions_revoked_total: AUTH_CHANGE_PASSWORD_SESSIONS_REVOKED_TOTAL
                .load(Ordering::Relaxed),
            flow_inconsistency_total: AUTH_FLOW_INCONSISTENCY_TOTAL.load(Ordering::Relaxed),
            login_inactive_user_attempt_total: AUTH_LOGIN_INACTIVE_USER_ATTEMPT_TOTAL
                .load(Ordering::Relaxed),
        }
    }

    pub fn record_flow_inconsistency() {
        AUTH_FLOW_INCONSISTENCY_TOTAL.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_password_reset_sessions_revoked(count: u64) {
        AUTH_PASSWORD_RESET_SESSIONS_REVOKED_TOTAL.fetch_add(count, Ordering::Relaxed);
    }

    /// Publish a user audit event inside the caller's transaction so
    /// the event is durably recorded exactly when the state change it
    /// describes commits (transactional outbox).
    #[instrument(skip(ctx, tx, event))]
    pub(crate) async fn publish_user_event_in_tx(
        ctx: &ServerRuntimeContext,
        tx: &DatabaseTransaction,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        event: DomainEvent,
    ) -> std::result::Result<(), AuthLifecycleError> {
        let event_bus = transactional_event_bus_from_context(ctx);
        event_bus
            .publish_in_tx(tx, tenant_id, Some(user_id), event)
            .await
            .map_err(|error| AuthLifecycleError::Internal(error.into()))
    }

    #[cfg(test)]
    fn reset_metrics_for_tests() {
        AUTH_PASSWORD_RESET_SESSIONS_REVOKED_TOTAL.store(0, Ordering::Relaxed);
        AUTH_CHANGE_PASSWORD_SESSIONS_REVOKED_TOTAL.store(0, Ordering::Relaxed);
        AUTH_FLOW_INCONSISTENCY_TOTAL.store(0, Ordering::Relaxed);
        AUTH_LOGIN_INACTIVE_USER_ATTEMPT_TOTAL.store(0, Ordering::Relaxed);
    }

    #[instrument(skip(ctx, password, email, name))]
    pub async fn create_user_runtime(
        ctx: &ServerRuntimeContext,
        tenant_id: uuid::Uuid,
        email: &str,
        password: &str,
        name: Option<String>,
        role: rustok_core::UserRole,
        status: Option<rustok_core::UserStatus>,
        min_password_length: usize,
    ) -> std::result::Result<users::Model, AuthLifecycleError> {
        Self::create_user_runtime_inner(
            ctx,
            tenant_id,
            email,
            password,
            name,
            role,
            status,
            min_password_length,
            false,
        )
        .await
    }

    /// Create an operator-provisioned bootstrap identity. Unlike public
    /// registration/invitation, this path is trusted to assert mailbox
    /// ownership because the credential is supplied by the deployment
    /// operator, and it uses the live AuthConfig password policy.
    pub async fn create_bootstrap_user_runtime(
        ctx: &ServerRuntimeContext,
        tenant_id: uuid::Uuid,
        email: &str,
        password: &str,
        name: Option<String>,
        role: rustok_core::UserRole,
        status: Option<rustok_core::UserStatus>,
        min_password_length: usize,
    ) -> std::result::Result<users::Model, AuthLifecycleError> {
        Self::create_user_runtime_inner(
            ctx,
            tenant_id,
            email,
            password,
            name,
            role,
            status,
            min_password_length,
            true,
        )
        .await
    }

    async fn create_user_runtime_inner(
        ctx: &ServerRuntimeContext,
        tenant_id: uuid::Uuid,
        email: &str,
        password: &str,
        name: Option<String>,
        role: rustok_core::UserRole,
        status: Option<rustok_core::UserStatus>,
        min_password_length: usize,
        mark_email_verified: bool,
    ) -> std::result::Result<users::Model, AuthLifecycleError> {
        let mut prepared =
            Self::prepare_new_user(email, password, name, min_password_length).await?;
        if mark_email_verified {
            rustok_auth::application_clock::admit_now(ctx.db())
                .await
                .map_err(AuthLifecycleError::from)?;
        }

        let tx = ctx.db().begin().await.map_err(AuthLifecycleError::from)?;
        if !lock_active_auth_tenant(&tx, tenant_id).await? {
            return Err(AuthLifecycleError::TenantInactive);
        }
        if mark_email_verified {
            let verified_at = rustok_auth::application_clock::verified_now(&tx)
                .await
                .map_err(AuthLifecycleError::from)?;
            prepared.email_verified_at = Some(verified_at.fixed_offset());
        }

        let expected_status = status.clone().unwrap_or(rustok_core::UserStatus::Active);
        let role_slug = role.to_string();
        let user =
            Self::create_user_in_tx(&tx, tenant_id, prepared.clone(), role.clone(), status).await?;
        let user = prepared
            .verify_creation_settlement(&tx, tenant_id, user.id, &expected_status, &role_slug)
            .await?;
        Self::publish_user_event_in_tx(
            ctx,
            &tx,
            tenant_id,
            user.id,
            DomainEvent::UserAccountRegistered { user_id: user.id },
        )
        .await?;
        crate::services::auth_lifecycle::commit_auth_transaction(tx, "create_user_runtime")
            .await
            .map_err(AuthLifecycleError::from)?;
        Ok(user)
    }

    #[instrument(skip(db, password, email, name))]
    pub(crate) async fn create_user_db(
        db: &DatabaseConnection,
        tenant_id: uuid::Uuid,
        email: &str,
        password: &str,
        name: Option<String>,
        role: rustok_core::UserRole,
        status: Option<rustok_core::UserStatus>,
        min_password_length: usize,
    ) -> std::result::Result<users::Model, AuthLifecycleError> {
        let prepared = Self::prepare_new_user(email, password, name, min_password_length).await?;
        let expected_status = status.clone().unwrap_or(rustok_core::UserStatus::Active);
        let role_slug = role.to_string();
        let tx = db.begin().await.map_err(AuthLifecycleError::from)?;
        if !lock_active_auth_tenant(&tx, tenant_id).await? {
            return Err(AuthLifecycleError::TenantInactive);
        }

        let user =
            Self::create_user_in_tx(&tx, tenant_id, prepared.clone(), role.clone(), status).await?;
        let user = prepared
            .verify_creation_settlement(&tx, tenant_id, user.id, &expected_status, &role_slug)
            .await?;

        crate::services::auth_lifecycle::commit_auth_transaction(tx, "create_user_db")
            .await
            .map_err(AuthLifecycleError::from)?;

        Ok(user)
    }

    /// Validate new credentials and finish Argon2 before opening the owner transaction.
    pub(crate) async fn prepare_new_user(
        email: &str,
        password: &str,
        name: Option<String>,
        min_password_length: usize,
    ) -> std::result::Result<PreparedNewUser, AuthLifecycleError> {
        let email = normalize_email(email).map_err(AuthLifecycleError::from)?;
        let name = normalize_display_name(name.as_deref()).map_err(AuthLifecycleError::from)?;
        validate_password_policy(password, min_password_length)
            .map_err(AuthLifecycleError::from)?;
        let password_hash = hash_password_async(password.to_owned())
            .await
            .map_err(AuthLifecycleError::from)?;

        Ok(PreparedNewUser {
            email,
            name,
            password_hash,
            email_verified_at: None,
        })
    }

    pub(crate) async fn create_user_in_tx<C>(
        db: &C,
        tenant_id: uuid::Uuid,
        prepared: PreparedNewUser,
        role: rustok_core::UserRole,
        status: Option<rustok_core::UserStatus>,
    ) -> std::result::Result<users::Model, AuthLifecycleError>
    where
        C: ConnectionTrait,
    {
        let user = Self::insert_new_user_in_tx(db, tenant_id, prepared, status).await?;
        RbacService::replace_user_role(db, &user.id, &tenant_id, role)
            .await
            .map_err(AuthLifecycleError::from)?;
        Ok(user)
    }

    /// Create an account directly with a previously authorized, locked custom
    /// role. The caller owns the transaction and must roll it back on error.
    /// Never materialize or assign an unrelated built-in role as a baseline.
    pub(super) async fn create_user_with_custom_role_in_tx(
        tx: &DatabaseTransaction,
        tenant_id: uuid::Uuid,
        prepared: PreparedNewUser,
        role_slug: &str,
        status: Option<rustok_core::UserStatus>,
    ) -> std::result::Result<users::Model, AuthLifecycleError> {
        if role_slug.parse::<rustok_core::UserRole>().is_ok() {
            return Err(AuthLifecycleError::Internal(Error::InternalServerError));
        }
        let user = Self::insert_new_user_in_tx(tx, tenant_id, prepared, status).await?;
        rustok_rbac::replace_persisted_user_role_by_slug_on(tx, tenant_id, user.id, role_slug)
            .await
            .map_err(|error| match error {
                rustok_rbac::RbacRolePersistenceError::Database(error)
                | rustok_rbac::RbacRolePersistenceError::Assignment(
                    rustok_rbac::RbacRoleAssignmentError::Statement(error),
                ) => AuthLifecycleError::Internal(Error::Database(error)),
                other => {
                    tracing::error!(error = %other, "New account custom role assignment failed");
                    AuthLifecycleError::Internal(Error::InternalServerError)
                }
            })?;
        Ok(user)
    }

    /// Shared validated account insertion. Only role-assigning creation
    /// methods expose this operation to other lifecycle paths.
    async fn insert_new_user_in_tx<C>(
        db: &C,
        tenant_id: uuid::Uuid,
        prepared: PreparedNewUser,
        status: Option<rustok_core::UserStatus>,
    ) -> std::result::Result<users::Model, AuthLifecycleError>
    where
        C: ConnectionTrait,
    {
        if users::Entity::find()
            .filter(users::Column::TenantId.eq(tenant_id))
            .filter(users::Column::Email.eq(prepared.email.as_str()))
            .one(db)
            .await
            .map_err(AuthLifecycleError::from)?
            .is_some()
        {
            return Err(AuthLifecycleError::EmailAlreadyExists);
        }

        let mut user = users::ActiveModel::new(tenant_id, &prepared.email, &prepared.password_hash);
        user.name = Set(prepared.name);
        user.email_verified_at = Set(prepared.email_verified_at);
        if let Some(status) = status {
            user.status = Set(status);
        }

        let user = match user.insert(db).await {
            Ok(user) => user,
            Err(err) => {
                // Do not re-SELECT here: on PostgreSQL the failed INSERT
                // aborts the transaction, so a follow-up query errors out
                // and the duplicate-email race degrades into a 500. The
                // unique (tenant_id, email) constraint is the authority.
                if matches!(
                    err.sql_err(),
                    Some(sea_orm::SqlErr::UniqueConstraintViolation(_))
                ) {
                    return Err(AuthLifecycleError::EmailAlreadyExists);
                }

                return Err(AuthLifecycleError::from(err));
            }
        };

        Ok(user)
    }

    /// Deactivate a tenant user without erasing records referenced by audits,
    /// orders, sessions, or permissions. Session revocation is coordinated by
    /// the administrative mutation in the same transaction.
    pub(crate) async fn deactivate_user_in_tx(
        db: &DatabaseTransaction,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
    ) -> std::result::Result<(), AuthLifecycleError> {
        let user = users::Entity::find_by_id(user_id)
            .filter(users::Column::TenantId.eq(tenant_id))
            .one(db)
            .await
            .map_err(AuthLifecycleError::from)?
            .ok_or(AuthLifecycleError::UserNotFound)?;

        if user.status != rustok_core::UserStatus::Inactive {
            let previous_revision = user.recovery_revision;
            let mut active: users::ActiveModel = user.into();
            active.status = Set(rustok_core::UserStatus::Inactive);
            active.update(db).await.map_err(AuthLifecycleError::from)?;
            // Read after the statement, including SQLite AFTER triggers.
            let persisted = users::Entity::find_by_id(user_id)
                .filter(users::Column::TenantId.eq(tenant_id))
                .one(db)
                .await?
                .ok_or(AuthLifecycleError::UserNotFound)?;
            if persisted.status != rustok_core::UserStatus::Inactive
                || persisted.recovery_revision <= previous_revision
            {
                return Err(AuthLifecycleError::Internal(Error::Message(
                    "account deactivation did not persist its authority transition".into(),
                )));
            }
        }
        // Inactive is not a receipt for profile, credential or Outbox cleanup.
        Ok(())
    }

    #[instrument(skip(ctx, authority, name))]
    pub async fn update_profile_runtime(
        ctx: &ServerRuntimeContext,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        authority: CredentialAuthority,
        name: Option<String>,
    ) -> std::result::Result<users::Model, AuthLifecycleError> {
        Self::update_profile_db(ctx, tenant_id, user_id, authority, name).await
    }

    async fn update_profile_db(
        ctx: &ServerRuntimeContext,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        authority: CredentialAuthority,
        name: Option<String>,
    ) -> std::result::Result<users::Model, AuthLifecycleError> {
        let CredentialAuthority::DirectSession {
            session_id,
            expires_at,
            recovery_revision,
        } = authority
        else {
            return Err(AuthLifecycleError::InvalidCredentials);
        };
        if session_id.is_nil() || recovery_revision < 0 {
            return Err(AuthLifecycleError::InvalidCredentials);
        }
        let next_name = name
            .as_deref()
            .map(|value| normalize_display_name(Some(value)))
            .transpose()
            .map_err(AuthLifecycleError::from)?;

        rustok_auth::application_clock::admit_now(ctx.db()).await?;
        let tx = ctx.db().begin().await.map_err(AuthLifecycleError::from)?;
        if !lock_active_auth_tenant(&tx, tenant_id).await? {
            return Err(AuthLifecycleError::TenantInactive);
        }
        let user = Self::find_user_for_update_in_tx(&tx, tenant_id, user_id)
            .await?
            .ok_or(AuthLifecycleError::UserNotFound)?;
        if !user.is_active() {
            return Err(AuthLifecycleError::UserInactive);
        }
        if user.recovery_revision != recovery_revision {
            return Err(AuthLifecycleError::InvalidCredentials);
        }
        let (session, _) = Self::lock_admitted_direct_session_in_tx(
            &tx,
            tenant_id,
            user_id,
            session_id,
            expires_at,
            ProvingSessionUse::ReadOnly,
        )
        .await?;

        // Omitted and unchanged names do not produce a profile update or event.
        // A blank supplied name still explicitly clears the stored value.
        let mut expected = user;
        if let Some(next_name) = next_name.filter(|next| expected.name != *next) {
            let mut active: users::ActiveModel = expected.clone().into();
            active.name = Set(next_name.clone());
            expected.name = next_name;
            active.update(&tx).await.map_err(AuthLifecycleError::from)?;
            Self::publish_user_event_in_tx(
                ctx,
                &tx,
                tenant_id,
                user_id,
                DomainEvent::UserUpdated { user_id },
            )
            .await?;
        }

        // RETURNING can precede AFTER triggers. Resolve the response from
        // the persisted candidate, not from the statement result.
        let updated = verify_recovery_user_settlement(&tx, &expected).await?;
        if updated.name != expected.name {
            return Err(AuthLifecycleError::Internal(Error::Message(
                "Profile settlement did not retain the requested name".into(),
            )));
        }
        let stored_session = sessions::Entity::find_by_id(session_id)
            .filter(sessions::Column::TenantId.eq(tenant_id))
            .filter(sessions::Column::UserId.eq(user_id))
            .one(&tx)
            .await?;
        if stored_session.as_ref() != Some(&session) {
            return Err(AuthLifecycleError::Internal(Error::Message(
                "Profile settlement changed the proving session".into(),
            )));
        }

        // Include time spent persisting and verifying the profile and event
        // in the original credential's exclusive admission deadline.
        let final_now = rustok_auth::application_clock::verified_now(&tx).await?;
        Self::ensure_admitted_session_live_at(&session, expires_at, final_now)?;
        crate::services::auth_lifecycle::commit_auth_transaction(tx, "update_profile_db")
            .await
            .map_err(AuthLifecycleError::from)?;
        Ok(updated)
    }

    pub async fn register_runtime(
        ctx: &ServerRuntimeContext,
        config: &AuthConfig,
        tenant_id: uuid::Uuid,
        email: &str,
        password: &str,
        name: Option<String>,
    ) -> std::result::Result<(users::Model, AuthTokens), AuthLifecycleError> {
        let prepared =
            Self::prepare_new_user(email, password, name, config.min_password_length()).await?;
        rustok_auth::application_clock::admit_now(ctx.db()).await?;
        let tx = ctx.db().begin().await.map_err(AuthLifecycleError::from)?;
        if !lock_active_auth_tenant(&tx, tenant_id).await? {
            tx.rollback().await.map_err(AuthLifecycleError::from)?;
            return Err(AuthLifecycleError::TenantInactive);
        }
        let user = Self::create_user_in_tx(
            &tx,
            tenant_id,
            prepared.clone(),
            rustok_core::UserRole::Customer,
            None,
        )
        .await?;
        // Do not issue from an INSERT result that disagrees with validated
        // input or silently falls back to Customer when membership is absent.
        let user = prepared
            .verify_creation_settlement(
                &tx,
                tenant_id,
                user.id,
                &rustok_core::UserStatus::Active,
                "customer",
            )
            .await?;
        let (prepared_tokens, expected_session) =
            Self::create_session_and_tokens_in_tx(&tx, config, tenant_id, &user, None, None)
                .await?;

        Self::publish_user_event_in_tx(
            ctx,
            &tx,
            tenant_id,
            user.id,
            DomainEvent::UserAccountRegistered { user_id: user.id },
        )
        .await?;

        let user = prepared
            .verify_creation_settlement(
                &tx,
                tenant_id,
                user.id,
                &rustok_core::UserStatus::Active,
                "customer",
            )
            .await?;
        Self::verify_new_session_settlement(&tx, &expected_session).await?;
        prepared_tokens.ensure_live(Self::credential_now(&tx, config).await?)?;
        crate::services::auth_lifecycle::commit_auth_transaction(tx, "register_runtime")
            .await
            .map_err(AuthLifecycleError::from)?;

        Ok((user, prepared_tokens.finish_live(config)?))
    }

    pub async fn login_runtime(
        ctx: &ServerRuntimeContext,
        config: &AuthConfig,
        tenant_id: uuid::Uuid,
        email: &str,
        password: &str,
        ip_address: Option<String>,
        user_agent: Option<String>,
        require_email_verification: bool,
    ) -> std::result::Result<(users::Model, AuthTokens), AuthLifecycleError> {
        Self::login_with_config(
            ctx,
            config,
            tenant_id,
            email,
            password,
            ip_address,
            user_agent,
            require_email_verification,
        )
        .await
    }

    async fn login_with_config(
        ctx: &ServerRuntimeContext,
        config: &AuthConfig,
        tenant_id: uuid::Uuid,
        email: &str,
        password: &str,
        ip_address: Option<String>,
        user_agent: Option<String>,
        require_email_verification: bool,
    ) -> std::result::Result<(users::Model, AuthTokens), AuthLifecycleError> {
        let db = ctx.db();
        // Gate before lookup so a clock outage cannot distinguish known emails.
        rustok_auth::application_clock::admit_now(db).await?;
        let admitted_at = Self::credential_now(db, config).await?;
        // Lookup-only canonicalization: login must not reject malformed
        // input with a distinct validation error (that would be an account
        // enumeration oracle), it simply finds no user and fails as
        // InvalidCredentials below.
        let email = email.trim().to_lowercase();
        let user = match users::Entity::find_by_email(db, tenant_id, &email)
            .await
            .map_err(AuthLifecycleError::from)?
        {
            Some(user) => user,
            None => {
                // Run a full Argon2 verification against a dummy hash so
                // an unknown email takes as long as a wrong password:
                // without this, login latency enumerates accounts.
                crate::auth::mask_auth_lookup_timing()
                    .await
                    .map_err(AuthLifecycleError::from)?;
                return Err(AuthLifecycleError::InvalidCredentials);
            }
        };

        // A locked account must not expose whether a submitted password is
        // correct. Failed attempts are no longer counted during the lockout,
        // so verifying the real hash here would create an unlimited password
        // oracle (InvalidCredentials vs AccountLocked). Match the unknown-user
        // path with the same dummy hash and generic failure.
        if Self::is_login_locked_at(&user, admitted_at) {
            crate::auth::mask_auth_lookup_timing()
                .await
                .map_err(AuthLifecycleError::from)?;
            return Err(AuthLifecycleError::InvalidCredentials);
        }

        let needs_timing_mask = Self::requires_password_timing_mask(password, &user.password_hash);
        let password_matches = if needs_timing_mask {
            // Run the real verifier and a fixed-cost dummy verifier concurrently.
            // Sequential padding would make weak legacy hashes slower than both
            // current hashes and unknown-account lookups, preserving a timing signal.
            let (password_matches, timing_mask) = tokio::join!(
                verify_password_async(password.to_string(), user.password_hash.clone()),
                crate::auth::mask_auth_lookup_timing(),
            );
            timing_mask.map_err(AuthLifecycleError::from)?;
            password_matches.map_err(AuthLifecycleError::from)?
        } else {
            verify_password_async(password.to_string(), user.password_hash.clone())
                .await
                .map_err(AuthLifecycleError::from)?
        };
        if !password_matches {
            Self::register_failed_login_attempt(db, tenant_id, &user).await?;
            return Err(AuthLifecycleError::InvalidCredentials);
        }

        if !user.is_active() {
            AUTH_LOGIN_INACTIVE_USER_ATTEMPT_TOTAL.fetch_add(1, Ordering::Relaxed);
            return Err(AuthLifecycleError::UserInactive);
        }

        if require_email_verification && !user.is_email_verified() {
            return Err(AuthLifecycleError::EmailNotVerified);
        }

        // Transparently upgrade a stored hash whose Argon2id parameters
        // predate the current target: the plaintext is only available here,
        // at a successful verification. The new hash is computed before the
        // transaction opens and applied inside it only after the locked row
        // proves the credential did not rotate in the meantime.
        let upgraded_password_hash = if password_hash_needs_rehash(&user.password_hash) {
            Some(
                hash_password_async(password.to_string())
                    .await
                    .map_err(AuthLifecycleError::from)?,
            )
        } else {
            None
        };

        let txn = db.begin().await.map_err(AuthLifecycleError::from)?;
        if !lock_active_auth_tenant(&txn, tenant_id).await? {
            txn.rollback().await.map_err(AuthLifecycleError::from)?;
            return Err(AuthLifecycleError::TenantInactive);
        }
        let locked_user = Self::find_user_for_login_in_tx(&txn, tenant_id, &email)
            .await?
            .ok_or(AuthLifecycleError::InvalidCredentials)?;

        if locked_user.id != user.id
            || locked_user.recovery_revision != user.recovery_revision
            || locked_user.password_hash != user.password_hash
        {
            return Err(AuthLifecycleError::InvalidCredentials);
        }
        let now = Self::credential_now(&txn, config).await?;
        if Self::is_login_locked_at(&locked_user, now) {
            // The lock may have been activated after the initial user lookup.
            // Keep the result identical to the wrong-password path.
            return Err(AuthLifecycleError::InvalidCredentials);
        }
        if !locked_user.is_active() {
            AUTH_LOGIN_INACTIVE_USER_ATTEMPT_TOTAL.fetch_add(1, Ordering::Relaxed);
            return Err(AuthLifecycleError::UserInactive);
        }
        if require_email_verification && !locked_user.is_email_verified() {
            return Err(AuthLifecycleError::EmailNotVerified);
        }

        let mut expected_user = locked_user.clone();
        let mut user_active: users::ActiveModel = locked_user.into();
        if let Some(upgraded_password_hash) = upgraded_password_hash {
            // The database advances recovery_revision for any changed hash,
            // including transparent rehash, but not password_changed_at.
            if expected_user.password_hash != upgraded_password_hash {
                expected_user.recovery_revision = expected_user
                    .recovery_revision
                    .checked_add(1)
                    .ok_or(AuthLifecycleError::Internal(Error::InternalServerError))?;
            }
            expected_user.password_hash = upgraded_password_hash.clone();
            user_active.password_hash = Set(upgraded_password_hash);
        }
        let login_at = recovery_persisted_timestamp(&txn, now)?;
        expected_user.last_login_at = Some(login_at);
        expected_user.failed_login_count = 0;
        expected_user.locked_until = None;
        user_active.last_login_at = Set(Some(login_at));
        user_active.failed_login_count = Set(0);
        user_active.locked_until = Set(None);
        user_active.update(&txn).await?;
        let user = Self::verify_login_settlement(&txn, &expected_user).await?;

        let (prepared_tokens, expected_session) = Self::create_session_and_tokens_in_tx(
            &txn, config, tenant_id, &user, ip_address, user_agent,
        )
        .await?;
        Self::publish_user_event_in_tx(
            ctx,
            &txn,
            tenant_id,
            user.id,
            DomainEvent::UserLoggedIn { user_id: user.id },
        )
        .await?;
        let user = Self::verify_login_settlement(&txn, &expected_user).await?;
        Self::verify_new_session_settlement(&txn, &expected_session).await?;
        prepared_tokens.ensure_live(Self::credential_now(&txn, config).await?)?;
        crate::services::auth_lifecycle::commit_auth_transaction(txn, "login_with_config")
            .await
            .map_err(AuthLifecycleError::from)?;

        Ok((user, prepared_tokens.finish_live(config)?))
    }

    async fn verify_login_settlement(
        tx: &DatabaseTransaction,
        expected: &users::Model,
    ) -> Result<users::Model, AuthLifecycleError> {
        let user = users::Entity::find_by_id(expected.id)
            .filter(users::Column::TenantId.eq(expected.tenant_id))
            .one(tx)
            .await?;
        let mismatch =
            || AuthLifecycleError::Internal(Error::Message("login account did not settle".into()));
        let user = user.ok_or_else(mismatch)?;
        if !user.matches_recovery_identity(
            expected.tenant_id,
            expected.id,
            &expected.email,
            expected.recovery_revision,
        ) || user.status != expected.status
            || user.password_hash != expected.password_hash
            || user.password_changed_at != expected.password_changed_at
            || user.email_verified_at != expected.email_verified_at
            || user.failed_login_count != expected.failed_login_count
            || user.locked_until != expected.locked_until
            || user.last_login_at != expected.last_login_at
        {
            return Err(mismatch());
        }
        Ok(user)
    }

    #[cfg(test)]
    fn is_login_locked(user: &users::Model) -> bool {
        Self::is_login_locked_at(user, Utc::now())
    }

    fn requires_password_timing_mask(password: &str, password_hash: &str) -> bool {
        password.is_empty()
            || password.len() > MAX_PASSWORD_LENGTH_BYTES
            || password_hash_needs_rehash(password_hash)
    }

    fn is_login_locked_at(user: &users::Model, now: chrono::DateTime<Utc>) -> bool {
        user.locked_until
            .as_ref()
            .is_some_and(|locked_until| locked_until.with_timezone(&Utc) > now)
    }

    /// Serialize failed attempts with successful login and credential changes.
    /// A failure verified against an old password must not lock the new owner.
    async fn register_failed_login_attempt(
        db: &DatabaseConnection,
        tenant_id: uuid::Uuid,
        observed_user: &users::Model,
    ) -> std::result::Result<(), AuthLifecycleError> {
        let tx = db.begin().await.map_err(AuthLifecycleError::from)?;
        if !lock_active_auth_tenant(&tx, tenant_id).await? {
            tx.rollback().await.map_err(AuthLifecycleError::from)?;
            return Err(AuthLifecycleError::TenantInactive);
        }
        let user = Self::find_user_for_update_in_tx(&tx, tenant_id, observed_user.id).await?;
        let now = rustok_auth::application_clock::verified_now(&tx).await?;
        if let Some(user) = user.filter(|u| {
            u.is_active()
                && u.email == observed_user.email
                && u.recovery_revision == observed_user.recovery_revision
                && u.password_hash == observed_user.password_hash
                && !Self::is_login_locked_at(u, now)
        }) {
            let attempts = user.failed_login_count.saturating_add(1);
            let mut expected = user.clone();
            if attempts >= MAX_FAILED_LOGIN_ATTEMPTS {
                expected.failed_login_count = 0;
                let deadline = now
                    .checked_add_signed(Duration::minutes(LOGIN_LOCKOUT_MINUTES))
                    .ok_or(AuthLifecycleError::Internal(Error::InternalServerError))?;
                // PostgreSQL stores microseconds. The postcondition must
                // compare against the same precision that the DB writes.
                expected.locked_until = Some(recovery_persisted_timestamp(&tx, deadline)?);
            } else {
                expected.failed_login_count = attempts;
                if expected
                    .locked_until
                    .as_ref()
                    .is_some_and(|deadline| deadline.with_timezone(&Utc) <= now)
                {
                    expected.locked_until = None;
                }
            }

            let mut active: users::ActiveModel = user.into();
            active.failed_login_count = Set(expected.failed_login_count);
            active.locked_until = Set(expected.locked_until.clone());
            active.update(&tx).await.map_err(AuthLifecycleError::from)?;

            // SQLite AFTER triggers and database-side guards may rewrite an
            // UPDATE after its RETURNING image was produced. A failed login
            // must not be reported as recorded unless the exact lockout state
            // survived in this transaction.
            verify_recovery_user_settlement(&tx, &expected).await?;
        }
        rustok_auth::application_clock::verified_now(&tx).await?;
        crate::services::auth_lifecycle::commit_auth_transaction(
            tx,
            "register_failed_login_attempt",
        )
        .await
        .map_err(AuthLifecycleError::from)?;
        Ok(())
    }

    pub async fn refresh_runtime(
        ctx: &ServerRuntimeContext,
        config: &AuthConfig,
        tenant_id: uuid::Uuid,
        refresh_token: &str,
        require_email_verification: bool,
        retry_key: Option<&AuthRefreshRetryKey>,
        expected_session_id: Option<uuid::Uuid>,
    ) -> std::result::Result<(users::Model, AuthTokens), AuthLifecycleError> {
        Self::refresh_with_config_db(
            ctx.db(),
            config,
            tenant_id,
            refresh_token,
            require_email_verification,
            retry_key,
            expected_session_id,
        )
        .await
    }

    async fn find_user_for_login_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: uuid::Uuid,
        email: &str,
    ) -> std::result::Result<Option<users::Model>, AuthLifecycleError> {
        let normalized_email = email.to_lowercase();
        let query = users::Entity::find()
            .filter(users::Column::TenantId.eq(tenant_id))
            .filter(users::Column::Email.eq(&normalized_email));

        match txn.get_database_backend() {
            DatabaseBackend::Postgres | DatabaseBackend::MySql => query
                .lock_exclusive()
                .one(txn)
                .await
                .map_err(AuthLifecycleError::from),
            DatabaseBackend::Sqlite => {
                // Reserve SQLite's write lock by the unique tenant/email key
                // before loading the account. This avoids a deferred
                // read-then-write upgrade racing a concurrent login or
                // credential mutation.
                let statement = Statement::from_sql_and_values(
                    DatabaseBackend::Sqlite,
                    "UPDATE users SET updated_at = updated_at WHERE tenant_id = ?1 AND email = ?2",
                    [tenant_id.into(), normalized_email.into()],
                );
                let result = txn
                    .execute_raw(statement)
                    .await
                    .map_err(AuthLifecycleError::from)?;
                if result.rows_affected() != 1 {
                    return Ok(None);
                }
                query.one(txn).await.map_err(AuthLifecycleError::from)
            }
            _ => Err(AuthLifecycleError::Internal(Error::InternalServerError)),
        }
    }

    pub(crate) async fn find_session_by_id_for_update_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: uuid::Uuid,
        session_id: uuid::Uuid,
    ) -> std::result::Result<Option<sessions::Model>, AuthLifecycleError> {
        Self::find_session_record_for_update_in_tx(txn, tenant_id, session_id, false).await
    }

    // Expected-lineage logout needs retained revocation evidence, while all
    // other callers of the active-row helper must continue excluding revoked rows.
    async fn find_session_record_for_update_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: uuid::Uuid,
        session_id: uuid::Uuid,
        include_revoked: bool,
    ) -> std::result::Result<Option<sessions::Model>, AuthLifecycleError> {
        let query = || {
            let query = sessions::Entity::find_by_id(session_id)
                .filter(sessions::Column::TenantId.eq(tenant_id));
            if include_revoked {
                query
            } else {
                query.filter(sessions::Column::RevokedAt.is_null())
            }
        };
        match txn.get_database_backend() {
            DatabaseBackend::Postgres => {
                // Reserve the relation mode needed by UPDATE before locking
                // the row. A late upgrade must not wait behind maintenance
                // while holding the user/session mutation fences.
                txn.execute_unprepared("LOCK TABLE sessions IN ROW EXCLUSIVE MODE NOWAIT")
                    .await?;
                query()
                    .lock_exclusive()
                    .one(txn)
                    .await
                    .map_err(AuthLifecycleError::from)
            }
            DatabaseBackend::MySql => query()
                .lock_exclusive()
                .one(txn)
                .await
                .map_err(AuthLifecycleError::from),
            DatabaseBackend::Sqlite => {
                // The id is already known, so reserve the SQLite write lock
                // before reading. A concurrent refresh/logout cannot change
                // the session between the state read and the revocation write.
                let sql = if include_revoked {
                    "UPDATE sessions SET last_used_at = last_used_at WHERE tenant_id = ?1 AND id = ?2"
                } else {
                    "UPDATE sessions SET last_used_at = last_used_at WHERE tenant_id = ?1 AND id = ?2 AND revoked_at IS NULL"
                };
                let statement = Statement::from_sql_and_values(
                    DatabaseBackend::Sqlite,
                    sql,
                    [tenant_id.into(), session_id.into()],
                );
                let result = txn
                    .execute_raw(statement)
                    .await
                    .map_err(AuthLifecycleError::from)?;
                if result.rows_affected() != 1 {
                    return Ok(None);
                }
                query().one(txn).await.map_err(AuthLifecycleError::from)
            }
            _ => Err(AuthLifecycleError::Internal(Error::InternalServerError)),
        }
    }

    /// History is read under the exact session fence. Reserve only the mode
    /// actually needed: recovery and replay cleanup never insert history.
    /// The PostgreSQL FK parent guard is nonwaiting in the reverse direction.
    async fn reserve_refresh_history_relation(
        txn: &DatabaseTransaction,
        write: bool,
    ) -> Result<(), AuthLifecycleError> {
        if txn.get_database_backend() == DatabaseBackend::Postgres {
            let sql = if write {
                "LOCK TABLE session_refresh_history IN ROW EXCLUSIVE MODE NOWAIT"
            } else {
                "LOCK TABLE session_refresh_history IN ACCESS SHARE MODE NOWAIT"
            };
            txn.execute_unprepared(sql).await?;
        }
        Ok(())
    }

    #[cfg(test)]
    async fn find_refresh_session_for_update_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: uuid::Uuid,
        token_hash: &str,
    ) -> std::result::Result<Option<sessions::Model>, AuthLifecycleError> {
        Self::find_refresh_session_by_hash_for_update_in_tx(txn, tenant_id, token_hash, false).await
    }

    /// Logout can arrive with the token from the immediately preceding
    /// rotation when the response carrying the new cookie was lost.
    /// Resolve that digest as well, while holding the same row lock used by
    /// refresh, so a successful logout revokes the active lineage.
    #[cfg(test)]
    async fn find_previous_refresh_session_for_update_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: uuid::Uuid,
        token_hash: &str,
    ) -> std::result::Result<Option<sessions::Model>, AuthLifecycleError> {
        Self::find_refresh_session_by_hash_for_update_in_tx(txn, tenant_id, token_hash, true).await
    }

    #[cfg(test)]
    async fn find_refresh_session_by_hash_for_update_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: uuid::Uuid,
        token_hash: &str,
        previous_hash: bool,
    ) -> std::result::Result<Option<sessions::Model>, AuthLifecycleError> {
        let column = if previous_hash {
            sessions::Column::PreviousTokenHash
        } else {
            sessions::Column::TokenHash
        };
        let mut query = sessions::Entity::find()
            .filter(sessions::Column::TenantId.eq(tenant_id))
            .filter(column.eq(token_hash));
        // Preserve the refresh API contract: a matching revoked current
        // token returns SessionExpired rather than looking like an unknown
        // token. The previous-token logout fallback only selects live rows.
        if previous_hash {
            query = query.filter(sessions::Column::RevokedAt.is_null());
        }

        let session = match txn.get_database_backend() {
            DatabaseBackend::Postgres | DatabaseBackend::MySql => query
                .lock_exclusive()
                .one(txn)
                .await
                .map_err(AuthLifecycleError::from)?,
            DatabaseBackend::Sqlite => {
                // Match by digest in the write fence itself. This reserves the
                // SQLite writer before reading the row and avoids promoting a
                // stale deferred read transaction after another rotation.
                let sql = if previous_hash {
                    "UPDATE sessions SET last_used_at = last_used_at WHERE tenant_id = ?1 AND previous_token_hash = ?2 AND revoked_at IS NULL"
                } else {
                    "UPDATE sessions SET last_used_at = last_used_at WHERE tenant_id = ?1 AND token_hash = ?2"
                };
                let statement = Statement::from_sql_and_values(
                    DatabaseBackend::Sqlite,
                    sql,
                    [tenant_id.into(), token_hash.to_string().into()],
                );
                let result = txn
                    .execute_raw(statement)
                    .await
                    .map_err(AuthLifecycleError::from)?;
                if result.rows_affected() != 1 {
                    return Ok(None);
                }
                query.one(txn).await.map_err(AuthLifecycleError::from)?
            }
            _ => return Err(AuthLifecycleError::Internal(Error::InternalServerError)),
        };

        Ok(session)
    }

    async fn refresh_with_config_db(
        db: &DatabaseConnection,
        config: &AuthConfig,
        tenant_id: uuid::Uuid,
        refresh_token: &str,
        require_email_verification: bool,
        retry_key: Option<&AuthRefreshRetryKey>,
        expected_session_id: Option<uuid::Uuid>,
    ) -> std::result::Result<(users::Model, AuthTokens), AuthLifecycleError> {
        rustok_auth::application_clock::admit_now(db).await?;
        Self::credential_now(db, config).await?;
        let token_hash = hash_refresh_token(refresh_token);
        // Current and historical digests are only routing hints until the
        // tenant-scoped subject and session have been reloaded under locks.
        let observed = sessions::Entity::find()
            .filter(sessions::Column::TenantId.eq(tenant_id))
            .filter(sessions::Column::TokenHash.eq(&token_hash))
            .one(db)
            .await
            .map_err(AuthLifecycleError::from)?;
        let observed = match observed {
            Some(session) => session,
            None => {
                let history = session_refresh_history::Entity::find_by_id(token_hash.clone())
                    .inner_join(sessions::Entity)
                    .filter(sessions::Column::TenantId.eq(tenant_id))
                    .one(db)
                    .await
                    .map_err(AuthLifecycleError::from)?
                    .ok_or(AuthLifecycleError::InvalidRefreshToken)?;
                sessions::Entity::find_by_id(history.session_id)
                    .filter(sessions::Column::TenantId.eq(tenant_id))
                    .one(db)
                    .await
                    .map_err(AuthLifecycleError::from)?
                    .ok_or(AuthLifecycleError::InvalidRefreshToken)?
            }
        };
        // The expected ID is only a consistency precondition, never authority.
        // Reject before any reuse-detection path can revoke a different lineage.
        if expected_session_id.is_some_and(|id| id != observed.id) {
            return Err(AuthLifecycleError::SessionLineageMismatch);
        }
        let txn = db.begin().await.map_err(AuthLifecycleError::from)?;
        if !lock_active_auth_tenant(&txn, tenant_id).await? {
            txn.rollback().await.map_err(AuthLifecycleError::from)?;
            Self::detect_refresh_reuse_after_tenant_deactivation(
                db,
                config,
                tenant_id,
                &observed,
                &token_hash,
            )
            .await?;
            return Err(AuthLifecycleError::TenantInactive);
        }
        // All paths, including history-only recovery, use tenant -> user -> session
        // ordering and SQLite acquires its writer before transactional reads.
        let user = Self::find_user_for_update_in_tx(&txn, tenant_id, observed.user_id)
            .await?
            .ok_or(AuthLifecycleError::UserNotFound)?;

        // The digest lookup was only a routing hint. Lock the exact observed
        // session under the observed user, never another session that happens
        // to own the digest by the time this transaction resumes.
        let session =
            Self::find_session_record_for_update_in_tx(&txn, tenant_id, observed.id, true)
                .await?
                .filter(|session| session.user_id == user.id)
                .ok_or(AuthLifecycleError::InvalidRefreshToken)?;
        Self::reserve_refresh_history_relation(&txn, false).await?;
        let (session, historical_rotation) = if session.token_hash == token_hash {
            (session, None)
        } else {
            match Self::detect_refresh_reuse_in_tx(&txn, config, session, &token_hash).await? {
                Some((session, rotated_at)) => (session, Some(rotated_at)),
                None => {
                    // Commit a possible lineage revocation before reporting
                    // an invalid historical credential.
                    Self::credential_now(&txn, config).await?;
                    crate::services::auth_lifecycle::commit_auth_transaction(
                        txn,
                        "refresh_with_config_db",
                    )
                    .await
                    .map_err(AuthLifecycleError::from)?;
                    return Err(AuthLifecycleError::InvalidRefreshToken);
                }
            }
        };

        if expected_session_id.is_some_and(|id| id != session.id) {
            return Err(AuthLifecycleError::SessionLineageMismatch);
        }
        let now = Self::credential_now(&txn, config).await?;
        if !session.is_active_at(now) {
            return Err(AuthLifecycleError::SessionExpired);
        }
        if !user.is_active() {
            return Err(AuthLifecycleError::UserInactive);
        }
        if require_email_verification && !user.is_email_verified() {
            return Err(AuthLifecycleError::EmailNotVerified);
        }

        let absolute_deadline = session.absolute_deadline();
        if now >= absolute_deadline || now >= session.expires_at {
            return Err(AuthLifecycleError::SessionExpired);
        }

        let new_refresh_token = match retry_key {
            Some(key) => key
                .derive_token(config, tenant_id, session.id)
                .map_err(AuthLifecycleError::from)?,
            None if historical_rotation.is_some() => {
                return Err(AuthLifecycleError::RefreshAlreadyRotated);
            }
            None => generate_refresh_token().map_err(AuthLifecycleError::from)?,
        };
        let new_token_hash = hash_refresh_token(&new_refresh_token);
        let recovery_rotation = if let Some(rotated_at) = historical_rotation {
            // A correct proof alone does not authorize an older generation.
            // Only the exact immediately preceding digest may recover the
            // current successor; history is the grace authority.
            if session.previous_token_hash.as_deref() != Some(token_hash.as_str())
                || new_token_hash != session.token_hash
            {
                return Err(AuthLifecycleError::RefreshAlreadyRotated);
            }
            Some(rotated_at)
        } else if new_token_hash == session.token_hash {
            // A cookie may have been applied before the response body was
            // lost. Recognize the same operation with the new credential too,
            // but do not let a proof become a permanent refresh credential.
            if retry_key.is_none() {
                return Err(AuthLifecycleError::Internal(Error::InternalServerError));
            }
            let previous = session
                .previous_token_hash
                .as_ref()
                .ok_or(AuthLifecycleError::RefreshAlreadyRotated)?;
            let history = session_refresh_history::Entity::find_by_id(previous.clone())
                .filter(session_refresh_history::Column::SessionId.eq(session.id))
                .one(&txn)
                .await
                .map_err(AuthLifecycleError::from)?;
            let rotated_at = history
                .and_then(|history| history.rotated_at)
                .ok_or(AuthLifecycleError::RefreshAlreadyRotated)?;
            Some(rotated_at)
        } else {
            // Reusing an operation key must never resurrect a historical
            // digest as a new active credential.
            if session_refresh_history::Entity::find_by_id(new_token_hash.clone())
                .one(&txn)
                .await
                .map_err(AuthLifecycleError::from)?
                .is_some()
            {
                return Err(AuthLifecycleError::RefreshAlreadyRotated);
            }
            None
        };

        // History lookups can outlast the observed session or retry window.
        // Recheck at the transition, not at a timestamp taken before IO.
        let now = Self::credential_now(&txn, config).await?;
        if now >= absolute_deadline || now >= session.expires_at {
            return Err(AuthLifecycleError::SessionExpired);
        }
        Self::ensure_refresh_recovery_within_grace(recovery_rotation, now)?;

        let session_id = session.id;
        let (expected_session, expected_history) = if let Some(rotated_at) = recovery_rotation {
            // Recovery is read-only. Retain the exact already-admitted
            // predecessor evidence instead of constructing a new rotation.
            let previous = session
                .previous_token_hash
                .clone()
                .ok_or(AuthLifecycleError::RefreshAlreadyRotated)?;
            let history = session_refresh_history::Model {
                token_hash: previous,
                session_id,
                rotated_at: Some(rotated_at),
            };
            (session, history)
        } else {
            Self::reserve_refresh_history_relation(&txn, true).await?;
            // Relation admission must precede the fresh mutation timestamp.
            let now = Self::credential_now(&txn, config).await?;
            if !session.is_active_at(now) {
                return Err(AuthLifecycleError::SessionExpired);
            }
            let expires_at =
                Self::session_expiration(now, config.refresh_expiration())?.min(absolute_deadline);
            let rotated_at = recovery_persisted_timestamp(&txn, now)?;
            let persisted_expiry = recovery_persisted_timestamp(&txn, expires_at)?;
            let replaced_token_hash = session.token_hash.clone();
            let mut expected = session.clone();
            expected.token_hash = new_token_hash.clone();
            expected.previous_token_hash = Some(replaced_token_hash.clone());
            expected.previous_token_revoked_at = Some(rotated_at);
            expected.expires_at = persisted_expiry;
            expected.last_used_at = Some(rotated_at);
            expected.updated_at = rotated_at;
            // A legacy NULL deadline is materialized once. Existing explicit
            // caps remain unchanged and effective_expires_at clamps them.
            let materialize_absolute_deadline = session.absolute_expires_at.is_none();
            let mut session_model: sessions::ActiveModel = session.into();
            session_model.token_hash = Set(new_token_hash);
            session_model.previous_token_hash = Set(Some(replaced_token_hash.clone()));
            session_model.previous_token_revoked_at = Set(Some(rotated_at));
            if materialize_absolute_deadline {
                let cap = recovery_persisted_timestamp(&txn, absolute_deadline)?;
                expected.absolute_expires_at = Some(cap);
                session_model.absolute_expires_at = Set(Some(cap));
            }
            session_model.expires_at = Set(persisted_expiry);
            session_model.last_used_at = Set(Some(rotated_at));
            session_model.updated_at = Set(rotated_at);
            // The UPDATE owns outgoing history creation through the Auth
            // rotation-effect trigger. RETURNING is not the final row.
            session_model.update(&txn).await?;
            let history = session_refresh_history::Model {
                token_hash: replaced_token_hash,
                session_id,
                rotated_at: Some(rotated_at),
            };
            (expected, history)
        };
        let expires_at = expected_session.effective_expires_at();

        // A recovered refresh credential is idempotent session state, not a
        // replay of stale access claims. Always sign using current authority
        // and permissions, and never move the persisted refresh deadline.
        let effective_role = Self::resolve_effective_role(&txn, tenant_id, user.id).await?;
        let effective_permissions =
            Self::resolve_effective_permission_strings(&txn, tenant_id, user.id).await?;
        Self::ensure_refresh_recovery_within_grace(
            recovery_rotation,
            Self::credential_now(&txn, config).await?,
        )?;
        let issued = rustok_auth::issue_direct_access_token(
            config,
            user.id,
            tenant_id,
            effective_role.clone(),
            session_id,
            Some(expires_at),
        )?;
        // Compare independent persisted state after rotation, RBAC resolution
        // and signing; an UPDATE RETURNING row can predate AFTER triggers.
        Self::verify_refresh_settlement(&txn, &expected_session, &expected_history).await?;
        // Do not disclose a recovered credential after the exclusive window
        // closes during RBAC or signing. This operation was admitted during
        // grace; only a new historical presentation outside grace revokes.
        let finished_at = Self::credential_now(&txn, config).await?;
        Self::ensure_refresh_recovery_within_grace(recovery_rotation, finished_at)?;
        let tokens = PreparedSessionTokens {
            access_token: issued.token,
            refresh_token: new_refresh_token,
            access_deadline: issued.expires_at,
            refresh_deadline: expires_at,
            effective_role,
            permissions: effective_permissions,
        };
        // Reject dead credentials before committing, but account for commit
        // latency too. A recovered operation does not change the lineage.
        tokens.ensure_live(finished_at)?;
        crate::services::auth_lifecycle::commit_auth_transaction(txn, "refresh_with_config_db")
            .await
            .map_err(AuthLifecycleError::from)?;
        let committed_at = Self::response_now(config)?;
        Self::ensure_refresh_recovery_within_grace(recovery_rotation, committed_at)?;
        let mut tokens = tokens.finish(committed_at)?;
        tokens.recovery_rotation = recovery_rotation;
        tokens.revalidate_for_publication(config)?;
        Ok((user, tokens))
    }

    async fn verify_refresh_settlement(
        tx: &DatabaseTransaction,
        expected: &sessions::Model,
        history: &session_refresh_history::Model,
    ) -> Result<(), AuthLifecycleError> {
        let persisted = sessions::Entity::find_by_id(expected.id)
            .filter(sessions::Column::TenantId.eq(expected.tenant_id))
            .filter(sessions::Column::UserId.eq(expected.user_id))
            .one(tx)
            .await?;
        let persisted_history =
            session_refresh_history::Entity::find_by_id(history.token_hash.clone())
                .filter(session_refresh_history::Column::SessionId.eq(expected.id))
                .one(tx)
                .await?;
        if persisted.as_ref() != Some(expected)
            || persisted_history.as_ref() != Some(history)
            || expected.previous_token_hash.as_deref() != Some(history.token_hash.as_str())
            || expected.previous_token_revoked_at != history.rotated_at
        {
            return Err(AuthLifecycleError::Internal(Error::Message(
                "refresh session or history did not settle".into(),
            )));
        }
        Ok(())
    }

    fn ensure_refresh_recovery_within_grace(
        rotated_at: Option<chrono::DateTime<chrono::FixedOffset>>,
        now: chrono::DateTime<Utc>,
    ) -> Result<(), AuthLifecycleError> {
        if rotated_at.is_some() && !Self::refresh_rotation_within_grace(rotated_at, now) {
            return Err(AuthLifecycleError::RefreshAlreadyRotated);
        }
        Ok(())
    }

    fn refresh_rotation_within_grace(
        rotated_at: Option<chrono::DateTime<chrono::FixedOffset>>,
        now: chrono::DateTime<Utc>,
    ) -> bool {
        rotated_at.is_some_and(|rotated_at| {
            let age = now.signed_duration_since(rotated_at.with_timezone(&Utc));
            age >= Duration::zero() && age < Duration::seconds(REFRESH_REUSE_GRACE_SECONDS)
        })
    }

    /// Tenant deactivation blocks new session credentials, but it must not
    /// suppress replay revocation for a refresh request that passed preflight
    /// while the tenant was active. This cleanup path deliberately omits the
    /// tenant fence and retains the user -> session lock order.
    async fn detect_refresh_reuse_after_tenant_deactivation(
        db: &DatabaseConnection,
        config: &AuthConfig,
        tenant_id: uuid::Uuid,
        observed: &sessions::Model,
        token_hash: &str,
    ) -> std::result::Result<(), AuthLifecycleError> {
        // Do not trust the preflight token_hash snapshot here: another
        // refresh may have rotated it before tenant deactivation won the
        // admission fence. Re-read under the user/session locks first.
        let txn = db.begin().await.map_err(AuthLifecycleError::from)?;
        let Some(user) =
            Self::find_user_for_update_in_tx(&txn, tenant_id, observed.user_id).await?
        else {
            txn.rollback().await.map_err(AuthLifecycleError::from)?;
            return Ok(());
        };
        let Some(session) =
            Self::find_session_record_for_update_in_tx(&txn, tenant_id, observed.id, true)
                .await?
                .filter(|session| session.user_id == user.id)
        else {
            txn.rollback().await.map_err(AuthLifecycleError::from)?;
            return Ok(());
        };

        if session.token_hash == token_hash {
            txn.rollback().await.map_err(AuthLifecycleError::from)?;
            return Ok(());
        }

        // A result inside the retry grace window is intentionally not
        // revoked. The tenant is inactive, so no recovery token is published;
        // the caller still receives TenantInactive below.
        Self::reserve_refresh_history_relation(&txn, false).await?;
        let _ = Self::detect_refresh_reuse_in_tx(&txn, config, session, token_hash).await?;
        crate::services::auth_lifecycle::commit_auth_transaction(
            txn,
            "detect_refresh_reuse_after_tenant_deactivation",
        )
        .await
        .map_err(AuthLifecycleError::from)?;
        Ok(())
    }

    /// Read replay evidence only after acquiring the exact user and session
    /// fences. Return a live session only during grace; outside grace revoke
    /// it durably before the caller reports an invalid credential.
    async fn detect_refresh_reuse_in_tx(
        txn: &DatabaseTransaction,
        config: &AuthConfig,
        session: sessions::Model,
        token_hash: &str,
    ) -> std::result::Result<
        Option<(sessions::Model, chrono::DateTime<chrono::FixedOffset>)>,
        AuthLifecycleError,
    > {
        let history = session_refresh_history::Entity::find_by_id(token_hash.to_owned())
            .filter(session_refresh_history::Column::SessionId.eq(session.id))
            .inner_join(sessions::Entity)
            .filter(sessions::Column::TenantId.eq(session.tenant_id))
            .one(txn)
            .await
            .map_err(AuthLifecycleError::from)?;
        let Some(history) = history else {
            return Ok(None);
        };
        let now = Self::credential_now(txn, config).await?;
        if !session.is_active_at(now) {
            return Ok(None);
        }
        if history
            .rotated_at
            .is_some_and(|at| at.with_timezone(&Utc) > now)
        {
            // Future rotation evidence cannot establish elapsed grace.
            return Err(AuthLifecycleError::Internal(Error::InternalServerError));
        }
        if let Some(rotated_at) = history.rotated_at
            && Self::refresh_rotation_within_grace(Some(rotated_at), now)
        {
            return Ok(Some((session, rotated_at)));
        }

        tracing::warn!(
            session_id = %session.id,
            user_id = %session.user_id,
            "refresh token reuse detected; revoking session lineage"
        );
        let expected = Self::write_exact_session_revocation(txn, session, now, true).await?;
        Self::verify_exact_session_revocation(txn, &expected).await?;
        Ok(None)
    }

    pub async fn change_password_runtime(
        ctx: &ServerRuntimeContext,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        authority: CredentialAuthority,
        current_password: &str,
        new_password: &str,
        min_password_length: usize,
    ) -> std::result::Result<(), AuthLifecycleError> {
        Self::change_password_db(
            ctx,
            tenant_id,
            user_id,
            authority,
            current_password,
            new_password,
            min_password_length,
        )
        .await
    }

    async fn find_user_for_update_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
    ) -> std::result::Result<Option<users::Model>, AuthLifecycleError> {
        Self::lock_user_for_mutation(txn, tenant_id, user_id)
            .await
            .map_err(AuthLifecycleError::from)
    }

    async fn reserve_proving_session_relation(
        txn: &DatabaseTransaction,
        session_use: ProvingSessionUse,
    ) -> Result<(), AuthLifecycleError> {
        if txn.get_database_backend() == DatabaseBackend::Postgres {
            let sql = match session_use {
                ProvingSessionUse::ReadOnly => "LOCK TABLE sessions IN ROW SHARE MODE NOWAIT",
                ProvingSessionUse::RevokeSessions => {
                    "LOCK TABLE sessions IN ROW EXCLUSIVE MODE NOWAIT"
                }
            };
            txn.execute_unprepared(sql).await?;
        }
        Ok(())
    }

    pub(crate) async fn find_current_session_for_password_change_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        session_id: uuid::Uuid,
        session_use: ProvingSessionUse,
    ) -> std::result::Result<Option<sessions::Model>, AuthLifecycleError> {
        // Reserve the eventual relation mode before taking any session row
        // lock. A read-only proof must not demand the bulk writer's mode.
        Self::reserve_proving_session_relation(txn, session_use).await?;
        // Use corroborated time to avoid locking an obviously expired
        // candidate, then revalidate after the database row-lock wait.
        let candidate_now = rustok_auth::application_clock::verified_now(txn).await?;
        let query = sessions::Entity::find()
            .filter(sessions::Column::TenantId.eq(tenant_id))
            .filter(sessions::Column::UserId.eq(user_id))
            .filter(sessions::Column::Id.eq(session_id))
            .filter(sessions::Column::RevokedAt.is_null())
            .filter(sessions::Column::CreatedAt.lte(candidate_now.clone()))
            .filter(sessions::Column::ExpiresAt.gt(candidate_now.clone()))
            .filter(
                Condition::any()
                    .add(sessions::Column::AbsoluteExpiresAt.gt(candidate_now.clone()))
                    .add(sessions::Column::AbsoluteExpiresAt.is_null()),
            );

        let session = match txn.get_database_backend() {
            DatabaseBackend::Postgres | DatabaseBackend::MySql => query
                .lock_exclusive()
                .one(txn)
                .await
                .map_err(AuthLifecycleError::from)?,
            DatabaseBackend::Sqlite => {
                // Acquire SQLite's writer lock only for a potentially live
                // row. The model check also enforces the legacy 90-day cap.
                let statement = Statement::from_sql_and_values(
                    DatabaseBackend::Sqlite,
                    "UPDATE sessions SET last_used_at = last_used_at WHERE tenant_id = ?1 AND user_id = ?2 AND id = ?3 AND revoked_at IS NULL AND created_at <= ?4 AND expires_at > ?4 AND (absolute_expires_at IS NULL OR absolute_expires_at > ?4)",
                    [
                        tenant_id.into(),
                        user_id.into(),
                        session_id.into(),
                        candidate_now.clone().into(),
                    ],
                );
                let result = txn
                    .execute_raw(statement)
                    .await
                    .map_err(AuthLifecycleError::from)?;
                if result.rows_affected() != 1 {
                    return Ok(None);
                }
                query.one(txn).await.map_err(AuthLifecycleError::from)?
            }
            _ => return Err(AuthLifecycleError::Internal(Error::InternalServerError)),
        };

        let validated_now = rustok_auth::application_clock::verified_now(txn).await?;
        Ok(session.filter(|session| session.is_active_at(validated_now)))
    }

    /// Revalidate the original access ceiling, not just the sliding refresh
    /// lifetime. The caller must hold the user fence and, for operations
    /// requiring active-tenant admission, the preceding tenant fence.
    pub(super) async fn lock_admitted_direct_session_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        session_id: uuid::Uuid,
        expires_at: chrono::DateTime<Utc>,
        session_use: ProvingSessionUse,
    ) -> Result<(sessions::Model, chrono::DateTime<Utc>), AuthLifecycleError> {
        let session = Self::find_current_session_for_password_change_in_tx(
            txn,
            tenant_id,
            user_id,
            session_id,
            session_use,
        )
        .await?
        .ok_or(AuthLifecycleError::SessionExpired)?;
        let now = rustok_auth::application_clock::verified_now(txn).await?;
        Self::ensure_admitted_session_live_at(&session, expires_at, now)?;
        Ok((session, now))
    }

    pub(super) fn ensure_admitted_session_live_at(
        session: &sessions::Model,
        expires_at: chrono::DateTime<Utc>,
        now: chrono::DateTime<Utc>,
    ) -> Result<(), AuthLifecycleError> {
        if now >= expires_at
            || !session.is_active_at(now)
            || session.effective_expires_at() < expires_at
        {
            return Err(AuthLifecycleError::SessionExpired);
        }
        Ok(())
    }

    async fn change_password_db(
        ctx: &ServerRuntimeContext,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        authority: CredentialAuthority,
        current_password: &str,
        new_password: &str,
        min_password_length: usize,
    ) -> std::result::Result<(), AuthLifecycleError> {
        let CredentialAuthority::DirectSession {
            session_id: current_session_id,
            expires_at,
            recovery_revision,
        } = authority
        else {
            return Err(AuthLifecycleError::InvalidCredentials);
        };
        if current_session_id.is_nil() || recovery_revision < 0 {
            return Err(AuthLifecycleError::InvalidCredentials);
        }
        let db = ctx.db();
        validate_password_policy(new_password, min_password_length)
            .map_err(AuthLifecycleError::from)?;
        if rustok_auth::application_clock::verified_now(db).await? >= expires_at {
            return Err(AuthLifecycleError::SessionExpired);
        }

        let initial_user = users::Entity::find_by_id(user_id)
            .filter(users::Column::TenantId.eq(tenant_id))
            .one(db)
            .await
            .map_err(AuthLifecycleError::from)?
            .ok_or(AuthLifecycleError::InvalidCredentials)?;

        if !initial_user.is_active() {
            return Err(AuthLifecycleError::UserInactive);
        }
        if initial_user.recovery_revision != recovery_revision {
            return Err(AuthLifecycleError::InvalidCredentials);
        }
        if !verify_password_async(
            current_password.to_string(),
            initial_user.password_hash.clone(),
        )
        .await
        .map_err(AuthLifecycleError::from)?
        {
            return Err(AuthLifecycleError::InvalidCredentials);
        }

        let new_password_hash = hash_password_async(new_password.to_string())
            .await
            .map_err(AuthLifecycleError::from)?;

        // Password verification and hashing deliberately precede domain locks.
        // Persist clock admission after that work, before acquiring the tenant.
        if rustok_auth::application_clock::admit_now(db).await? >= expires_at {
            return Err(AuthLifecycleError::SessionExpired);
        }
        let txn = db.begin().await.map_err(AuthLifecycleError::from)?;
        if !lock_active_auth_tenant(&txn, tenant_id).await? {
            return Err(AuthLifecycleError::TenantInactive);
        }
        let user = Self::find_user_for_update_in_tx(&txn, tenant_id, user_id)
            .await?
            .ok_or(AuthLifecycleError::InvalidCredentials)?;

        if user.password_hash != initial_user.password_hash
            || user.recovery_revision != recovery_revision
        {
            return Err(AuthLifecycleError::InvalidCredentials);
        }
        if !user.is_active() {
            return Err(AuthLifecycleError::UserInactive);
        }

        let (session, now) = Self::lock_admitted_direct_session_in_tx(
            &txn,
            tenant_id,
            user_id,
            current_session_id,
            expires_at,
            ProvingSessionUse::RevokeSessions,
        )
        .await?;
        let mut user_active: users::ActiveModel = user.clone().into();
        user_active.set_replacement_password(new_password_hash.clone(), now);
        let expected = expected_password_replacement(&txn, user, new_password_hash, now)?;
        user_active
            .update(&txn)
            .await
            .map_err(AuthLifecycleError::from)?;

        let revoked_sessions = Self::revoke_user_sessions_db_with_connection(
            &txn,
            tenant_id,
            user_id,
            Some(current_session_id),
            now,
        )
        .await?;
        let _revoked_oauth_tokens =
            crate::services::oauth_token_service::revoke_user_delegated_tokens_in_tx(
                &txn, tenant_id, user_id, now,
            )
            .await
            .map_err(AuthLifecycleError::from)?;
        crate::services::auth_email_change::delete_user_email_change_requests_in_tx(
            &txn, tenant_id, user_id,
        )
        .await?;
        Self::publish_user_event_in_tx(
            ctx,
            &txn,
            tenant_id,
            user_id,
            DomainEvent::UserPasswordChanged { user_id },
        )
        .await?;
        verify_recovery_user_settlement(&txn, &expected).await?;
        revoked_sessions.ensure_preserved(&session)?;
        verify_recovery_credential_retirement(&txn, tenant_id, user_id, &revoked_sessions).await?;
        let final_now = rustok_auth::application_clock::verified_now(&txn).await?;
        // The password replacement itself advances recovery_revision; do not
        // reject our own write by comparing that successor to the old revision.
        Self::ensure_admitted_session_live_at(&session, expires_at, final_now)?;
        crate::services::auth_lifecycle::commit_auth_transaction(txn, "change_password_db")
            .await
            .map_err(AuthLifecycleError::from)?;
        AUTH_CHANGE_PASSWORD_SESSIONS_REVOKED_TOTAL
            .fetch_add(revoked_sessions.count(), Ordering::Relaxed);

        Ok(())
    }

    /// Revoke the session identified by the supplied refresh token.
    ///
    /// The lookup and revocation share one transaction so a concurrent refresh
    /// cannot rotate the token between an initial read and the revoke write.
    pub async fn logout_by_refresh_token_runtime(
        ctx: &ServerRuntimeContext,
        tenant_id: uuid::Uuid,
        refresh_token: &str,
        expected_session_id: Option<uuid::Uuid>,
    ) -> std::result::Result<(), AuthLifecycleError> {
        let token_hash = hash_refresh_token(refresh_token);
        let db = ctx.db();
        // Locate without taking a session lock, then serialize on the user.
        // A digest or expected ID is not proof of ownership until re-read.
        let observed = if let Some(expected) = expected_session_id {
            sessions::Entity::find_by_id(expected)
                .filter(sessions::Column::TenantId.eq(tenant_id))
                .one(db)
                .await
                .map_err(AuthLifecycleError::from)?
                .ok_or(AuthLifecycleError::SessionLineageMismatch)?
        } else {
            // Observe current and previous digests in one routing snapshot.
            sessions::Entity::find()
                .filter(sessions::Column::TenantId.eq(tenant_id))
                .filter(
                    Condition::any()
                        .add(sessions::Column::TokenHash.eq(&token_hash))
                        .add(
                            Condition::all()
                                .add(sessions::Column::PreviousTokenHash.eq(&token_hash))
                                .add(sessions::Column::RevokedAt.is_null()),
                        ),
                )
                .one(db)
                .await
                .map_err(AuthLifecycleError::from)?
                .ok_or(AuthLifecycleError::InvalidRefreshToken)?
        };

        Self::logout_observed_session(ctx, tenant_id, &token_hash, expected_session_id, observed)
            .await
    }

    async fn logout_observed_session(
        ctx: &ServerRuntimeContext,
        tenant_id: uuid::Uuid,
        token_hash: &str,
        expected_session_id: Option<uuid::Uuid>,
        observed: sessions::Model,
    ) -> Result<(), AuthLifecycleError> {
        let invalid = || {
            if expected_session_id.is_some() {
                AuthLifecycleError::SessionLineageMismatch
            } else {
                AuthLifecycleError::InvalidRefreshToken
            }
        };
        // Token-only callers must have matched the original projection.
        // An expected ID is a hint, never a substitute for digest evidence.
        if observed.tenant_id != tenant_id
            || expected_session_id.is_some_and(|id| id != observed.id)
            || (expected_session_id.is_none()
                && observed.token_hash != token_hash
                && !(observed.revoked_at.is_none()
                    && observed.previous_token_hash.as_deref() == Some(token_hash)))
        {
            return Err(invalid());
        }
        let txn = ctx.db().begin().await.map_err(AuthLifecycleError::from)?;
        Self::lock_user_for_mutation(&txn, tenant_id, observed.user_id)
            .await
            .map_err(AuthLifecycleError::from)?
            .ok_or_else(invalid)?;
        let session =
            Self::find_session_record_for_update_in_tx(&txn, tenant_id, observed.id, true)
                .await?
                .filter(|session| session.user_id == observed.user_id)
                .ok_or_else(invalid)?;
        let known = if session.token_hash == token_hash
            || session.previous_token_hash.as_deref() == Some(token_hash)
        {
            true
        } else {
            // An admitted digest may move into older history while waiting
            // for the locks. Revalidate it against the exact locked lineage.
            // Fresh token-only requests with older digests fail preflight.
            Self::reserve_refresh_history_relation(&txn, false).await?;
            session_refresh_history::Entity::find_by_id(token_hash.to_owned())
                .filter(session_refresh_history::Column::SessionId.eq(session.id))
                .one(&txn)
                .await
                .map_err(AuthLifecycleError::from)?
                .is_some()
        };
        if !known {
            return Err(invalid());
        }
        // Security-reducing logout accepts known expired credentials, never
        // a different lineage. Preserve the existing revoked-row contract.
        if session.revoked_at.is_some() {
            return Err(if expected_session_id.is_some() {
                AuthLifecycleError::SessionExpired
            } else {
                AuthLifecycleError::InvalidRefreshToken
            });
        }

        Self::persist_logout_in_tx(ctx, &txn, session).await?;
        crate::services::auth_lifecycle::commit_auth_transaction(
            txn,
            "logout_by_refresh_token_runtime",
        )
        .await
        .map_err(AuthLifecycleError::from)?;
        Ok(())
    }

    /// Revoke the exact direct session admitted by the host. This protective
    /// operation never discovers an actor from a caller-selected session ID.
    pub async fn logout_runtime(
        ctx: &ServerRuntimeContext,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        authority: CredentialAuthority,
    ) -> Result<(), AuthLifecycleError> {
        let CredentialAuthority::DirectSession { session_id, .. } = authority else {
            return Err(AuthLifecycleError::InvalidCredentials);
        };
        if session_id.is_nil() || user_id.is_nil() {
            return Err(AuthLifecycleError::InvalidCredentials);
        }
        Self::logout_db(ctx, tenant_id, user_id, session_id).await
    }

    async fn logout_db(
        ctx: &ServerRuntimeContext,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        session_id: uuid::Uuid,
    ) -> Result<(), AuthLifecycleError> {
        let db = ctx.db();
        // Preserve the unknown/revoked no-op without permitting a foreign
        // session ID to choose which user's mutation lock we acquire.
        let observed = sessions::Entity::find_by_id(session_id)
            .filter(sessions::Column::TenantId.eq(tenant_id))
            .one(db)
            .await?;
        let Some(observed) = observed else {
            return Ok(());
        };
        if observed.user_id != user_id {
            return Err(AuthLifecycleError::InvalidCredentials);
        }
        if observed.revoked_at.is_some() {
            return Ok(());
        }

        let tx = db.begin().await.map_err(AuthLifecycleError::from)?;
        if Self::lock_user_for_mutation(&tx, tenant_id, user_id)
            .await?
            .is_none()
        {
            tx.rollback().await.map_err(AuthLifecycleError::from)?;
            return Ok(());
        }
        let session = Self::find_session_by_id_for_update_in_tx(&tx, tenant_id, session_id).await?;
        if let Some(session) = session {
            if session.user_id != user_id {
                return Err(AuthLifecycleError::InvalidCredentials);
            }
            // No active-tenant, account-revision or expiry gate here:
            // once admitted, logout only reduces the exact session authority.
            Self::persist_logout_in_tx(ctx, &tx, session).await?;
        }

        crate::services::auth_lifecycle::commit_auth_transaction(tx, "logout_db")
            .await
            .map_err(AuthLifecycleError::from)?;
        Ok(())
    }

    async fn persist_logout_in_tx(
        ctx: &ServerRuntimeContext,
        tx: &DatabaseTransaction,
        session: sessions::Model,
    ) -> Result<(), AuthLifecycleError> {
        let tenant_id = session.tenant_id;
        let user_id = session.user_id;
        let now = Utc::now();
        let expected = Self::write_exact_session_revocation(tx, session, now, false).await?;
        Self::publish_user_event_in_tx(
            ctx,
            tx,
            tenant_id,
            user_id,
            DomainEvent::UserLoggedOut { user_id },
        )
        .await?;
        // Event persistence may itself invoke database triggers. Verify the
        // exact terminal session only after all transactional side effects.
        Self::verify_exact_session_revocation(tx, &expected).await
    }

    /// The caller already owns the exact user/session fences. Preserve the
    /// locked row as the expected settlement, except for the explicit
    /// revocation fields (and the replay-only predecessor removal).
    async fn write_exact_session_revocation(
        tx: &DatabaseTransaction,
        mut expected: sessions::Model,
        now: chrono::DateTime<Utc>,
        clear_predecessor: bool,
    ) -> Result<sessions::Model, AuthLifecycleError> {
        let revoked_at = recovery_persisted_timestamp(tx, now)?;
        let mut query = sessions::Entity::update_many()
            .col_expr(sessions::Column::RevokedAt, Expr::value(now))
            .col_expr(sessions::Column::UpdatedAt, Expr::value(now))
            .filter(sessions::Column::Id.eq(expected.id))
            .filter(sessions::Column::TenantId.eq(expected.tenant_id))
            .filter(sessions::Column::UserId.eq(expected.user_id))
            .filter(sessions::Column::RevokedAt.is_null());
        if clear_predecessor {
            query = query.col_expr(
                sessions::Column::PreviousTokenHash,
                Expr::value(Option::<String>::None),
            );
            expected.previous_token_hash = None;
        }
        let result = query.exec(tx).await?;
        if result.rows_affected != 1 {
            return Err(AuthLifecycleError::Internal(Error::Message(
                "exact session revocation did not affect one row".into(),
            )));
        }
        expected.revoked_at = Some(revoked_at);
        expected.updated_at = revoked_at;
        Ok(expected)
    }

    async fn verify_exact_session_revocation(
        tx: &DatabaseTransaction,
        expected: &sessions::Model,
    ) -> Result<(), AuthLifecycleError> {
        let persisted = sessions::Entity::find_by_id(expected.id)
            .filter(sessions::Column::TenantId.eq(expected.tenant_id))
            .filter(sessions::Column::UserId.eq(expected.user_id))
            .one(tx)
            .await?;
        if persisted.as_ref() != Some(expected) {
            return Err(AuthLifecycleError::Internal(Error::Message(
                "exact session revocation did not settle".into(),
            )));
        }
        Ok(())
    }

    /// List active sessions for a user, newest first (max `limit`).
    pub async fn list_sessions_runtime(
        ctx: &ServerRuntimeContext,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        authority: CredentialAuthority,
        limit: u64,
    ) -> Result<Vec<sessions::Model>, AuthLifecycleError> {
        Self::read_session_view(
            ctx,
            tenant_id,
            user_id,
            authority,
            limit,
            SessionView::Active,
        )
        .await
    }

    /// Retained login history includes expired and revoked sessions.
    pub(crate) async fn login_history_runtime(
        ctx: &ServerRuntimeContext,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        authority: CredentialAuthority,
        limit: u64,
    ) -> Result<Vec<sessions::Model>, AuthLifecycleError> {
        Self::read_session_view(
            ctx,
            tenant_id,
            user_id,
            authority,
            limit,
            SessionView::History,
        )
        .await
    }

    async fn read_session_view(
        ctx: &ServerRuntimeContext,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        authority: CredentialAuthority,
        limit: u64,
        view: SessionView,
    ) -> Result<Vec<sessions::Model>, AuthLifecycleError> {
        let CredentialAuthority::DirectSession {
            session_id,
            expires_at,
            recovery_revision,
        } = authority
        else {
            return Err(AuthLifecycleError::InvalidCredentials);
        };
        if session_id.is_nil() || user_id.is_nil() || recovery_revision < 0 {
            return Err(AuthLifecycleError::InvalidCredentials);
        }
        let db = ctx.db();
        let tx = match db.get_database_backend() {
            DatabaseBackend::Postgres => {
                db.begin_with_config(
                    Some(IsolationLevel::RepeatableRead),
                    Some(AccessMode::ReadOnly),
                )
                .await?
            }
            DatabaseBackend::Sqlite => db.begin().await?,
            _ => return Err(AuthLifecycleError::Internal(Error::InternalServerError)),
        };

        // The proving session and the projected rows must come from the same
        // storage snapshot. Do not lock or write the proving session to list it.
        let now = rustok_auth::application_clock::verified_now(&tx).await?;
        let session = sessions::read_live_direct_session(
            &tx,
            tenant_id,
            user_id,
            session_id,
            recovery_revision,
            false,
        )
        .await?
        .ok_or(AuthLifecycleError::InvalidCredentials)?;
        Self::ensure_admitted_session_live_at(&session, expires_at, now)?;
        let rows = match view {
            SessionView::Active => {
                Self::list_active_sessions_at(&tx, tenant_id, user_id, limit, now).await?
            }
            SessionView::History => {
                Self::session_read_query(&tx, tenant_id, user_id)?
                    .limit(Self::clamp_session_list_limit(limit))
                    .all(&tx)
                    .await?
            }
        };
        tx.rollback().await?;
        let final_now = rustok_auth::application_clock::local_now()?;
        Self::ensure_admitted_session_live_at(&session, expires_at, final_now)?;
        Ok(rows)
    }

    #[cfg(test)]
    async fn list_sessions_db(
        db: &DatabaseConnection,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        limit: u64,
    ) -> Result<Vec<sessions::Model>, AuthLifecycleError> {
        let now = rustok_auth::application_clock::verified_now(db).await?;
        Self::list_active_sessions_at(db, tenant_id, user_id, limit, now).await
    }

    async fn list_active_sessions_at(
        db: &impl ConnectionTrait,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        limit: u64,
        now: chrono::DateTime<Utc>,
    ) -> Result<Vec<sessions::Model>, AuthLifecycleError> {
        let limit = Self::clamp_session_list_limit(limit);
        let original_cutoff = now
            .checked_sub_signed(Duration::days(sessions::SESSION_ABSOLUTE_LIFETIME_DAYS))
            .ok_or(AuthLifecycleError::Internal(Error::InternalServerError))?;
        let query = Self::session_read_query(db, tenant_id, user_id)?
            .filter(sessions::Column::RevokedAt.is_null());
        let query = match db.get_database_backend() {
            DatabaseBackend::Sqlite => query.filter(Expr::cust_with_values(
                "julianday(created_at) > julianday(?) AND julianday(created_at) <= julianday(?) \
                 AND julianday(expires_at) > julianday(?) \
                 AND (absolute_expires_at IS NULL OR julianday(absolute_expires_at) > julianday(?))",
                [original_cutoff, now, now, now],
            )),
            _ => query
                .filter(sessions::Column::CreatedAt.gt(original_cutoff))
                .filter(sessions::Column::CreatedAt.lte(now))
                .filter(sessions::Column::ExpiresAt.gt(now))
                .filter(
                    Condition::any()
                        .add(sessions::Column::AbsoluteExpiresAt.gt(now))
                        .add(sessions::Column::AbsoluteExpiresAt.is_null()),
                ),
        };
        let mut rows = query.limit(limit).all(db).await?;
        // SQLite date functions have millisecond resolution. Keep the
        // exact model predicate as a final conservative check at the boundary.
        rows.retain(|session| session.is_active_at(now));
        Ok(rows)
    }

    fn session_read_query(
        db: &impl ConnectionTrait,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
    ) -> Result<sea_orm::Select<sessions::Entity>, AuthLifecycleError> {
        let query = sessions::Entity::find()
            .filter(sessions::Column::TenantId.eq(tenant_id))
            .filter(sessions::Column::UserId.eq(user_id));
        let query = match db.get_database_backend() {
            // SQLite stores offset-bearing timestamps as text; lexicographic
            // ordering is not chronological. Normalize before applying LIMIT.
            DatabaseBackend::Sqlite => query
                .filter(Expr::cust("julianday(created_at) IS NOT NULL"))
                .order_by_desc(Expr::cust("julianday(created_at)")),
            DatabaseBackend::Postgres => query.order_by_desc(sessions::Column::CreatedAt),
            _ => return Err(AuthLifecycleError::Internal(Error::InternalServerError)),
        };
        Ok(query.order_by_desc(sessions::Column::Id))
    }

    /// Revoke a specific session under the original admitted credential.
    /// Missing, foreign-owned and already revoked targets return false.
    pub async fn revoke_session_runtime(
        ctx: &ServerRuntimeContext,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        authority: CredentialAuthority,
        session_id: uuid::Uuid,
    ) -> Result<bool, AuthLifecycleError> {
        Ok(Self::revoke_admitted_sessions_db(
            ctx.db(),
            tenant_id,
            user_id,
            authority,
            Some(session_id),
        )
        .await?
            != 0)
    }

    /// Revoke all sessions for a user except the proving session.
    pub async fn revoke_all_other_sessions_runtime(
        ctx: &ServerRuntimeContext,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        authority: CredentialAuthority,
    ) -> Result<u64, AuthLifecycleError> {
        Self::revoke_admitted_sessions_db(ctx.db(), tenant_id, user_id, authority, None).await
    }

    /// Both bearer-authorized revocation surfaces share the same admission
    /// transaction. Unlike credential issuance, this security-reducing
    /// operation does not require the tenant to remain active. Logout and
    /// refresh replay cleanup keep their separate protective paths.
    async fn revoke_admitted_sessions_db(
        db: &DatabaseConnection,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        authority: CredentialAuthority,
        target_session_id: Option<uuid::Uuid>,
    ) -> Result<u64, AuthLifecycleError> {
        let CredentialAuthority::DirectSession {
            session_id,
            expires_at,
            recovery_revision,
        } = authority
        else {
            return Err(AuthLifecycleError::InvalidCredentials);
        };
        if session_id.is_nil() || recovery_revision < 0 {
            return Err(AuthLifecycleError::InvalidCredentials);
        }
        if rustok_auth::application_clock::admit_now(db).await? >= expires_at {
            return Err(AuthLifecycleError::SessionExpired);
        }
        let tx = db.begin().await.map_err(AuthLifecycleError::from)?;
        let user = Self::find_user_for_update_in_tx(&tx, tenant_id, user_id)
            .await?
            .ok_or(AuthLifecycleError::UserNotFound)?;
        if !user.is_active() {
            return Err(AuthLifecycleError::UserInactive);
        }
        if user.recovery_revision != recovery_revision {
            return Err(AuthLifecycleError::InvalidCredentials);
        }
        if tx.get_database_backend() == DatabaseBackend::Postgres {
            // Never report successful revocation of a policy-filtered scope.
            tx.execute_unprepared("SET LOCAL row_security = off")
                .await?;
        }
        let (proving_session, now) = Self::lock_admitted_direct_session_in_tx(
            &tx,
            tenant_id,
            user_id,
            session_id,
            expires_at,
            ProvingSessionUse::RevokeSessions,
        )
        .await?;
        let count = if let Some(target_id) = target_session_id {
            if tx.get_database_backend() == DatabaseBackend::Postgres {
                tx.query_all_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT id FROM sessions WHERE tenant_id = $1 AND user_id = $2 AND id = $3 AND revoked_at IS NULL FOR UPDATE NOWAIT",
                    [tenant_id.into(), user_id.into(), target_id.into()],
                )).await?;
            }
            // The user fence and PostgreSQL target probe protect this exact
            // live row. Missing, foreign and already revoked rows remain no-ops.
            let target = sessions::Entity::find_by_id(target_id)
                .filter(sessions::Column::TenantId.eq(tenant_id))
                .filter(sessions::Column::UserId.eq(user_id))
                .filter(sessions::Column::RevokedAt.is_null())
                .one(&tx)
                .await?;
            if let Some(target) = target {
                let expected =
                    Self::write_exact_session_revocation(&tx, target, now, false).await?;
                Self::verify_exact_session_revocation(&tx, &expected).await?;
                1
            } else {
                0
            }
        } else {
            let receipt = Self::revoke_user_sessions_db_with_connection(
                &tx,
                tenant_id,
                user_id,
                Some(session_id),
                now,
            )
            .await?;
            receipt.ensure_preserved(&proving_session)?;
            receipt.count()
        };

        // For an explicit self-revocation, the locked pre-write session is the
        // proof of admission. Its own intentional revocation must not make
        // this check fail, but the original access deadline still applies.
        let final_now = rustok_auth::application_clock::verified_now(&tx).await?;
        Self::ensure_admitted_session_live_at(&proving_session, expires_at, final_now)?;
        crate::services::auth_lifecycle::commit_auth_transaction(tx, "revoke_admitted_sessions_db")
            .await
            .map_err(AuthLifecycleError::from)?;
        Ok(count)
    }

    #[cfg(test)]
    async fn create_session_and_tokens_db(
        db: &DatabaseConnection,
        config: &AuthConfig,
        tenant_id: uuid::Uuid,
        user: &users::Model,
        ip_address: Option<String>,
        user_agent: Option<String>,
    ) -> std::result::Result<AuthTokens, AuthLifecycleError> {
        rustok_auth::application_clock::admit_now(db).await?;
        let tx = db.begin().await.map_err(AuthLifecycleError::from)?;
        if !lock_active_auth_tenant(&tx, tenant_id).await? {
            tx.rollback().await.map_err(AuthLifecycleError::from)?;
            return Err(AuthLifecycleError::TenantInactive);
        }
        let (prepared, expected_session) = Self::create_session_and_tokens_in_tx(
            &tx, config, tenant_id, user, ip_address, user_agent,
        )
        .await?;
        Self::verify_new_session_settlement(&tx, &expected_session).await?;
        prepared.ensure_live(Self::credential_now(&tx, config).await?)?;
        crate::services::auth_lifecycle::commit_auth_transaction(
            tx,
            "create_session_and_tokens_db",
        )
        .await
        .map_err(AuthLifecycleError::from)?;
        prepared.finish_live(config)
    }

    async fn create_session_and_tokens_in_tx(
        db: &DatabaseTransaction,
        config: &AuthConfig,
        tenant_id: uuid::Uuid,
        user: &users::Model,
        ip_address: Option<String>,
        user_agent: Option<String>,
    ) -> std::result::Result<(PreparedSessionTokens, sessions::Model), AuthLifecycleError> {
        let now = Self::credential_now(db, config).await?;
        let refresh_token = generate_refresh_token().map_err(AuthLifecycleError::from)?;
        let token_hash = hash_refresh_token(&refresh_token);
        let absolute_deadline = Self::session_expiration(
            now,
            (sessions::SESSION_ABSOLUTE_LIFETIME_DAYS as u64) * 86_400,
        )?;
        let expires_at =
            Self::session_expiration(now, config.refresh_expiration())?.min(absolute_deadline);
        Self::remaining_refresh_lifetime(expires_at, now)?;
        // Build the expected birth independently of INSERT RETURNING.
        let created_at = recovery_persisted_timestamp(db, now)?;
        let expires_at = recovery_persisted_timestamp(db, expires_at)?;
        let absolute_expires_at = recovery_persisted_timestamp(db, absolute_deadline)?;
        let expected = sessions::Model {
            id: rustok_core::generate_id(),
            tenant_id,
            user_id: user.id,
            token_hash,
            ip_address,
            user_agent,
            last_used_at: None,
            expires_at,
            revoked_at: None,
            previous_token_hash: None,
            previous_token_revoked_at: None,
            absolute_expires_at: Some(absolute_expires_at),
            created_at,
            updated_at: created_at,
        };
        // INSERT all authoritative fields, including the absent predecessor.
        let model = sessions::ActiveModel {
            id: Set(expected.id),
            tenant_id: Set(expected.tenant_id),
            user_id: Set(expected.user_id),
            token_hash: Set(expected.token_hash.clone()),
            ip_address: Set(expected.ip_address.clone()),
            user_agent: Set(expected.user_agent.clone()),
            last_used_at: Set(None),
            expires_at: Set(expected.expires_at),
            revoked_at: Set(None),
            previous_token_hash: Set(None),
            previous_token_revoked_at: Set(None),
            absolute_expires_at: Set(expected.absolute_expires_at),
            created_at: Set(expected.created_at),
            updated_at: Set(expected.updated_at),
        };
        model.insert(db).await?;
        Self::verify_new_session_settlement(db, &expected).await?;

        let effective_role = Self::resolve_effective_role(db, tenant_id, user.id).await?;
        let effective_permissions =
            Self::resolve_effective_permission_strings(db, tenant_id, user.id).await?;
        let refresh_deadline = expected.effective_expires_at();
        Self::remaining_refresh_lifetime(
            refresh_deadline,
            Self::credential_now(db, config).await?,
        )?;
        let issued = rustok_auth::issue_direct_access_token(
            config,
            user.id,
            tenant_id,
            effective_role.clone(),
            expected.id,
            Some(refresh_deadline),
        )?;

        Ok((
            PreparedSessionTokens {
                access_token: issued.token,
                refresh_token,
                access_deadline: issued.expires_at,
                refresh_deadline,
                effective_role,
                permissions: effective_permissions,
            },
            expected,
        ))
    }

    async fn verify_new_session_settlement(
        tx: &DatabaseTransaction,
        expected: &sessions::Model,
    ) -> Result<(), AuthLifecycleError> {
        let actual = sessions::Entity::find_by_id(expected.id)
            .filter(sessions::Column::TenantId.eq(expected.tenant_id))
            .filter(sessions::Column::UserId.eq(expected.user_id))
            .one(tx)
            .await?;
        if actual.as_ref() != Some(expected) {
            return Err(AuthLifecycleError::Internal(Error::Message(
                "new session did not settle".into(),
            )));
        }
        Ok(())
    }

    fn remaining_refresh_lifetime(
        deadline: chrono::DateTime<Utc>,
        now: chrono::DateTime<Utc>,
    ) -> Result<u64, AuthLifecycleError> {
        // Cookie Max-Age uses whole seconds. Never publish a success with
        // a zero-lifetime refresh credential, including subsecond expiry.
        let remaining = deadline.signed_duration_since(now).num_seconds();
        if remaining <= 0 {
            return Err(AuthLifecycleError::SessionExpired);
        }
        Ok(remaining as u64)
    }

    fn session_expiration(
        now: chrono::DateTime<Utc>,
        ttl_seconds: u64,
    ) -> std::result::Result<chrono::DateTime<Utc>, AuthLifecycleError> {
        let ttl_seconds = i64::try_from(ttl_seconds)
            .map_err(|_| AuthLifecycleError::Internal(Error::InternalServerError))?;
        let ttl = Duration::try_seconds(ttl_seconds)
            .ok_or(AuthLifecycleError::Internal(Error::InternalServerError))?;
        // Bound first, then do one checked addition. The previous path added
        // the 90-day cap with unchecked addition, which can panic for a representable time
        // close to chrono's upper boundary even if the requested TTL was small.
        let bounded_ttl = ttl.min(Duration::days(sessions::SESSION_ABSOLUTE_LIFETIME_DAYS));
        now.checked_add_signed(bounded_ttl)
            .ok_or(AuthLifecycleError::Internal(Error::InternalServerError))
    }

    pub(crate) async fn resolve_effective_role<C>(
        db: &C,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
    ) -> std::result::Result<rustok_core::UserRole, AuthLifecycleError>
    where
        C: ConnectionTrait,
    {
        RbacService::get_user_role_authoritative(db, &tenant_id, &user_id)
            .await
            .map_err(AuthLifecycleError::from)
    }

    /// Effective permission snapshot for the user, resolved on the same
    /// connection/transaction that issues the session — never through the
    /// process-local authorization cache, matching the authentication-time
    /// role resolution above. Sorted and deduplicated for a stable payload.
    pub(crate) async fn resolve_effective_permission_strings<C>(
        db: &C,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
    ) -> std::result::Result<Vec<String>, AuthLifecycleError>
    where
        C: ConnectionTrait,
    {
        let permissions = RbacService::get_user_permissions_authoritative(db, &tenant_id, &user_id)
            .await
            .map_err(AuthLifecycleError::from)?;
        let mut values = permissions
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        values.sort();
        values.dedup();
        Ok(values)
    }

    fn clamp_session_list_limit(limit: u64) -> u64 {
        limit.clamp(1, MAX_SESSION_LIST_LIMIT)
    }

    /// Revoke sessions under the caller's user mutation fence. A late
    /// session lock must not wait while the transaction holds other owner
    /// identities (including RBAC roles during administrative changes).
    /// Use the caller's checked transition timestamp for all invalidations.
    pub(crate) async fn revoke_user_sessions_db_with_connection(
        db: &DatabaseTransaction,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        except_session_id: Option<uuid::Uuid>,
        now: chrono::DateTime<Utc>,
    ) -> std::result::Result<BulkSessionRevocation, AuthLifecycleError> {
        match db.get_database_backend() {
            DatabaseBackend::Postgres => {
                // An owner credential change cannot leave hidden sessions
                // alive. Reject policy-filtered reads and writes in this tx.
                db.execute_unprepared("SET LOCAL row_security = off")
                    .await?;
                // Reserve the table mode needed by UPDATE before the row
                // probe: row NOWAIT does not cover implicit relation locks.
                db.execute_unprepared("LOCK TABLE sessions IN ROW EXCLUSIVE MODE NOWAIT")
                    .await?;
                let mut values: Vec<sea_orm::Value> = vec![tenant_id.into(), user_id.into()];
                let exclusion = if let Some(session_id) = except_session_id {
                    values.push(session_id.into());
                    " AND id <> $3"
                } else {
                    ""
                };
                db.query_all_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    format!(
                        "SELECT id FROM sessions WHERE tenant_id = $1 AND user_id = $2 \
                         AND revoked_at IS NULL{exclusion} ORDER BY id FOR UPDATE NOWAIT"
                    ),
                    values,
                ))
                .await?;
            }
            DatabaseBackend::Sqlite => {}
            _ => {
                return Err(sea_orm::DbErr::Custom(
                    "unsupported session revocation database".into(),
                )
                .into());
            }
        }
        let mut targets = sessions::Entity::find()
            .filter(sessions::Column::TenantId.eq(tenant_id))
            .filter(sessions::Column::UserId.eq(user_id))
            .filter(sessions::Column::RevokedAt.is_null());
        if let Some(id) = except_session_id {
            targets = targets.filter(sessions::Column::Id.ne(id));
        }
        let mut expected = targets.order_by_asc(sessions::Column::Id).all(db).await?;
        let revoked_at = recovery_persisted_timestamp(db, now)?;
        for row in &mut expected {
            row.revoked_at = Some(revoked_at);
            row.updated_at = revoked_at;
        }
        let preserved = if let Some(id) = except_session_id {
            sessions::Entity::find_by_id(id)
                .filter(sessions::Column::TenantId.eq(tenant_id))
                .filter(sessions::Column::UserId.eq(user_id))
                .one(db)
                .await?
        } else {
            None
        };
        let receipt = BulkSessionRevocation {
            tenant_id,
            user_id,
            except_session_id,
            expected,
            preserved,
        };
        let mut query = sessions::Entity::update_many()
            .col_expr(sessions::Column::RevokedAt, Expr::value(revoked_at))
            .col_expr(sessions::Column::UpdatedAt, Expr::value(revoked_at))
            .filter(sessions::Column::TenantId.eq(tenant_id))
            .filter(sessions::Column::UserId.eq(user_id))
            .filter(sessions::Column::RevokedAt.is_null());
        if let Some(session_id) = except_session_id {
            query = query.filter(sessions::Column::Id.ne(session_id));
        }
        let result = query.exec(db).await.map_err(AuthLifecycleError::from)?;
        if result.rows_affected != receipt.count() {
            return Err(AuthLifecycleError::Internal(Error::Message(
                "bulk revocation affected an unexpected number of sessions".into(),
            )));
        }
        receipt.verify(db).await?;
        Ok(receipt)
    }

    /// Recheck the previously fenced scope without taking more write locks.
    async fn verify_session_revocation_settlement(
        db: &DatabaseTransaction,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        except_session_id: Option<uuid::Uuid>,
    ) -> Result<(), AuthLifecycleError> {
        let mut remaining = sessions::Entity::find()
            .filter(sessions::Column::TenantId.eq(tenant_id))
            .filter(sessions::Column::UserId.eq(user_id))
            .filter(sessions::Column::RevokedAt.is_null());
        if let Some(session_id) = except_session_id {
            remaining = remaining.filter(sessions::Column::Id.ne(session_id));
        }
        if remaining
            .select_only()
            .column(sessions::Column::Id)
            .into_tuple::<uuid::Uuid>()
            .one(db)
            .await?
            .is_some()
        {
            return Err(AuthLifecycleError::Internal(Error::Message(
                "bulk session revocation left an unrevoked session".into(),
            )));
        }
        Ok(())
    }

    // Exercise the trusted owner bulk primitive from isolated tests; production
    // callers must use their own transaction and appropriate owner authority.
    #[cfg(test)]
    async fn revoke_user_sessions_db(
        db: &DatabaseConnection,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
    ) -> Result<u64, AuthLifecycleError> {
        let tx = db.begin().await.map_err(AuthLifecycleError::from)?;
        Self::find_user_for_update_in_tx(&tx, tenant_id, user_id)
            .await?
            .ok_or(AuthLifecycleError::UserNotFound)?;
        let count = Self::revoke_user_sessions_db_with_connection(
            &tx,
            tenant_id,
            user_id,
            None,
            Utc::now(),
        )
        .await?;
        crate::services::auth_lifecycle::commit_auth_transaction(tx, "revoke_user_sessions_db")
            .await
            .map_err(AuthLifecycleError::from)?;
        Ok(count.count())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AUTH_CHANGE_PASSWORD_SESSIONS_REVOKED_TOTAL, AUTH_FLOW_INCONSISTENCY_TOTAL,
        AUTH_LOGIN_INACTIVE_USER_ATTEMPT_TOTAL, AUTH_PASSWORD_RESET_SESSIONS_REVOKED_TOTAL,
        AuthLifecycleError, AuthLifecycleMetricsSnapshot, AuthLifecycleService, Error,
        PreparedSessionTokens, ProvingSessionUse, REFRESH_REUSE_GRACE_SECONDS,
    };
    use crate::auth::{
        AuthConfig, MAX_PASSWORD_LENGTH_BYTES, decode_access_token, hash_password,
        hash_refresh_token,
    };
    use crate::models::_entities::{session_refresh_history, user_roles};
    use crate::models::{sessions, tenants, users};
    use crate::services::rbac_service::RbacService;
    use crate::services::server_runtime_context::ServerRuntimeContext;
    use chrono::{Duration, TimeZone, Utc};
    use rustok_core::UserStatus;
    use rustok_migrations::SqliteTestMigrator as Migrator;
    use rustok_test_utils::db::setup_test_db_with_migrations;
    use sea_orm::{
        ActiveModelTrait, ColumnTrait, ConnectionTrait, EntityTrait, PaginatorTrait, QueryFilter,
        Set, TransactionTrait,
    };
    use serial_test::serial;
    use std::sync::atomic::Ordering;
    use uuid::Uuid;

    #[test]
    fn unconfirmed_commit_never_escapes_as_a_precommit_database_error() {
        let error = super::unconfirmed_auth_commit(
            "test_settlement",
            sea_orm::DbErr::RecordNotFound("private driver detail".into()),
        );
        assert!(matches!(&error, Error::Message(_)));
        assert_eq!(
            error.to_string(),
            "Auth transaction commit was not confirmed"
        );
        let mapped = AuthLifecycleError::from(error);
        assert!(matches!(
            &mapped,
            AuthLifecycleError::Internal(Error::Message(_))
        ));
        assert!(!mapped.to_string().contains("private driver detail"));
    }

    // These isolated SQLite tests intentionally simulate elapsed time without
    // waiting for the replay grace period. Restore the exact production
    // trigger within the fixture transaction; no runtime bypass exists.
    async fn age_history_fixture(
        db: &sea_orm::DatabaseConnection,
        history: session_refresh_history::ActiveModel,
    ) {
        let tx = db.begin().await.unwrap();
        let trigger = tx.query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DatabaseBackend::Sqlite,
            "SELECT sql FROM sqlite_master WHERE type = 'trigger' AND name = 'trg_session_history_immutable_update'",
        )).await.unwrap().unwrap().try_get::<String>("", "sql").unwrap();
        tx.execute_unprepared("DROP TRIGGER trg_session_history_immutable_update")
            .await
            .unwrap();
        history.update(&tx).await.unwrap();
        tx.execute_unprepared(&trigger).await.unwrap();
        tx.commit().await.unwrap();
    }

    // Fixtures use the same storage rotation effect as production, even
    // when deliberately constructing historical or future clock evidence.
    async fn rotated_session_fixture(
        db: &sea_orm::DatabaseConnection,
        user: &users::Model,
        previous_digest: String,
        current_digest: String,
        at: chrono::DateTime<Utc>,
    ) -> sessions::Model {
        let mut birth = sessions::ActiveModel::new(
            user.tenant_id,
            user.id,
            previous_digest.clone(),
            Utc::now() + Duration::hours(1),
            None,
            None,
        );
        birth.created_at = Set((at.min(Utc::now()) - Duration::minutes(1)).into());
        birth.updated_at = birth.created_at.clone();
        let original = birth.insert(db).await.expect("session birth");
        let mut next: sessions::ActiveModel = original.into();
        next.token_hash = Set(current_digest);
        next.previous_token_hash = Set(Some(previous_digest));
        next.previous_token_revoked_at = Set(Some(at.into()));
        next.last_used_at = Set(Some(at.into()));
        next.updated_at = Set(at.into());
        next.update(db).await.expect("fixture rotation")
    }

    fn test_auth_config(
        secret: &str,
        access_expiration: u64,
        refresh_expiration: u64,
    ) -> AuthConfig {
        // Each isolated test gets independent RSA purpose keys and a distinct
        // independent MAC root; tests sharing a runtime clone this config.
        crate::auth::test_auth_config(format!("{secret}:test-only-secret-padding-for-length"))
            .with_expiration(access_expiration, refresh_expiration)
            .expect("valid test expiration policy")
            .with_issuer("rustok-test")
            .expect("valid test issuer")
            .with_audience("rustok-test")
            .expect("valid test audience")
    }

    fn unleased_test_auth_config(secret: &str) -> AuthConfig {
        let (config, _publisher) = test_auth_config(secret, 3600, 3600)
            .into_cluster_jwt(1)
            .expect("prepare valid RS256 runtime without granting a lease");
        config
    }

    #[test]
    #[serial]
    fn metrics_snapshot_reads_current_auth_lifecycle_counters() {
        AuthLifecycleService::reset_metrics_for_tests();
        let before = AuthLifecycleService::metrics_snapshot();

        AUTH_PASSWORD_RESET_SESSIONS_REVOKED_TOTAL.fetch_add(2, Ordering::Relaxed);
        AUTH_CHANGE_PASSWORD_SESSIONS_REVOKED_TOTAL.fetch_add(3, Ordering::Relaxed);
        AUTH_FLOW_INCONSISTENCY_TOTAL.fetch_add(1, Ordering::Relaxed);
        AUTH_LOGIN_INACTIVE_USER_ATTEMPT_TOTAL.fetch_add(4, Ordering::Relaxed);

        let after = AuthLifecycleService::metrics_snapshot();
        assert!(
            after.password_reset_sessions_revoked_total
                >= before.password_reset_sessions_revoked_total + 2
        );
        assert_eq!(
            after.change_password_sessions_revoked_total,
            before.change_password_sessions_revoked_total + 3
        );
        assert_eq!(
            after.flow_inconsistency_total,
            before.flow_inconsistency_total + 1
        );
        assert!(
            after.login_inactive_user_attempt_total >= before.login_inactive_user_attempt_total + 4
        );
    }

    #[test]
    #[serial]
    fn flow_inconsistency_counter_can_be_incremented() {
        AuthLifecycleService::reset_metrics_for_tests();
        let before = AuthLifecycleService::metrics_snapshot();
        AuthLifecycleService::record_flow_inconsistency();
        let after = AuthLifecycleService::metrics_snapshot();
        assert_eq!(
            after.flow_inconsistency_total,
            before.flow_inconsistency_total + 1
        );
    }

    #[test]
    #[serial]
    fn auth_lifecycle_metrics_snapshot_default_is_zeroed() {
        AuthLifecycleService::reset_metrics_for_tests();
        let snapshot = AuthLifecycleMetricsSnapshot::default();
        assert_eq!(snapshot.password_reset_sessions_revoked_total, 0);
        assert_eq!(snapshot.change_password_sessions_revoked_total, 0);
        assert_eq!(snapshot.flow_inconsistency_total, 0);
        assert_eq!(snapshot.login_inactive_user_attempt_total, 0);
    }

    #[tokio::test]
    async fn inactive_tenant_blocks_registration_and_login_session_issuance() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Inactive auth tenant", "inactive-auth-tenant")
            .insert(&db)
            .await
            .expect("tenant");
        let password_hash = hash_password("Password123!").expect("hash password");
        let user = users::ActiveModel::new(tenant.id, "inactive-login@example.com", &password_hash)
            .insert(&db)
            .await
            .expect("user");
        let mut inactive_tenant: tenants::ActiveModel = tenant.clone().into();
        inactive_tenant.is_active = Set(false);
        inactive_tenant
            .update(&db)
            .await
            .expect("deactivate tenant");

        let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
        let config = test_auth_config("inactive-auth-tenant-secret", 600, 3600);
        let register = AuthLifecycleService::register_runtime(
            &ctx,
            &config,
            tenant.id,
            "new-inactive@example.com",
            "Password123!",
            None,
        )
        .await;
        assert!(matches!(register, Err(AuthLifecycleError::TenantInactive)));

        let login = AuthLifecycleService::login_with_config(
            &ctx,
            &config,
            tenant.id,
            &user.email,
            "Password123!",
            None,
            None,
            false,
        )
        .await;
        assert!(matches!(login, Err(AuthLifecycleError::TenantInactive)));

        let failed_login = AuthLifecycleService::login_with_config(
            &ctx,
            &config,
            tenant.id,
            &user.email,
            "WrongPassword123!",
            None,
            None,
            false,
        )
        .await;
        assert!(matches!(
            failed_login,
            Err(AuthLifecycleError::TenantInactive)
        ));
        let unchanged_user = users::Entity::find_by_id(user.id)
            .one(&db)
            .await
            .expect("reload user")
            .expect("user");
        assert_eq!(
            unchanged_user.failed_login_count, 0,
            "a request that loses tenant admission must not mutate login lockout state"
        );

        assert_eq!(
            users::Entity::find()
                .filter(users::Column::TenantId.eq(tenant.id))
                .count(&db)
                .await
                .expect("count users"),
            1,
            "registration must not create a user after tenant deactivation"
        );
        assert_eq!(
            sessions::Entity::find()
                .filter(sessions::Column::TenantId.eq(tenant.id))
                .count(&db)
                .await
                .expect("count sessions"),
            0,
            "login must not issue a session after tenant deactivation"
        );
    }

    #[tokio::test]
    async fn inactive_tenant_blocks_refresh_but_does_not_suppress_stale_replay_revocation() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Refresh fence tenant", "refresh-fence-tenant")
            .insert(&db)
            .await
            .expect("tenant");
        let password_hash = hash_password("Password123!").expect("hash password");
        let user = users::ActiveModel::new(tenant.id, "refresh-fence@example.com", &password_hash)
            .insert(&db)
            .await
            .expect("user");
        let config = test_auth_config("refresh-fence-tenant-secret", 600, 3600);
        let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
        let (_, first) = AuthLifecycleService::login_with_config(
            &ctx,
            &config,
            tenant.id,
            &user.email,
            "Password123!",
            None,
            None,
            false,
        )
        .await
        .expect("login");
        let first_hash = hash_refresh_token(&first.refresh_token);
        let (_, rotated) = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            &first.refresh_token,
            false,
            None,
            None,
        )
        .await
        .expect("initial refresh rotation");
        let history = session_refresh_history::Entity::find_by_id(first_hash.clone())
            .one(&db)
            .await
            .expect("load refresh history")
            .expect("history row");
        let session_id = history.session_id;

        let mut aged_history: session_refresh_history::ActiveModel = history.into();
        aged_history.rotated_at = Set(Some((Utc::now() - Duration::minutes(2)).into()));
        age_history_fixture(&db, aged_history).await;

        let (_, second) = AuthLifecycleService::login_with_config(
            &ctx,
            &config,
            tenant.id,
            &user.email,
            "Password123!",
            None,
            None,
            false,
        )
        .await
        .expect("second login");
        let second_hash = hash_refresh_token(&second.refresh_token);
        let second_preflight = sessions::Entity::find()
            .filter(sessions::Column::TenantId.eq(tenant.id))
            .filter(sessions::Column::TokenHash.eq(&second_hash))
            .one(&db)
            .await
            .expect("load second preflight session")
            .expect("second preflight session");
        let (_second_rotated, _) = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            &second.refresh_token,
            false,
            None,
            None,
        )
        .await
        .expect("second refresh rotation");
        let second_history = session_refresh_history::Entity::find_by_id(second_hash.clone())
            .one(&db)
            .await
            .expect("load second refresh history")
            .expect("second history row");
        let second_session_id = second_history.session_id;
        let mut aged_second_history: session_refresh_history::ActiveModel = second_history.into();
        aged_second_history.rotated_at = Set(Some((Utc::now() - Duration::minutes(2)).into()));
        age_history_fixture(&db, aged_second_history).await;

        let mut inactive_tenant: tenants::ActiveModel = tenant.clone().into();
        inactive_tenant.is_active = Set(false);
        inactive_tenant
            .update(&db)
            .await
            .expect("deactivate tenant");

        let current_before = sessions::Entity::find_by_id(session_id)
            .one(&db)
            .await
            .expect("load current session")
            .expect("current session");
        let current_attempt = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            &rotated.refresh_token,
            false,
            None,
            Some(session_id),
        )
        .await;
        assert!(matches!(
            current_attempt,
            Err(AuthLifecycleError::TenantInactive)
        ));
        let current_after = sessions::Entity::find_by_id(session_id)
            .one(&db)
            .await
            .expect("reload current session")
            .expect("current session");
        assert_eq!(current_after.token_hash, current_before.token_hash);
        assert!(current_after.revoked_at.is_none());

        AuthLifecycleService::detect_refresh_reuse_after_tenant_deactivation(
            &db,
            &config,
            tenant.id,
            &second_preflight,
            &second_hash,
        )
        .await
        .expect("security-only replay check must re-read the session after tenant deactivation");
        let second_revoked = sessions::Entity::find_by_id(second_session_id)
            .one(&db)
            .await
            .expect("reload second revoked session")
            .expect("second session");
        assert!(second_revoked.revoked_at.is_some());
        assert!(second_revoked.previous_token_hash.is_none());

        let stale_attempt = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            &first.refresh_token,
            false,
            None,
            Some(session_id),
        )
        .await;
        assert!(matches!(
            stale_attempt,
            Err(AuthLifecycleError::TenantInactive)
        ));
        let revoked = sessions::Entity::find_by_id(session_id)
            .one(&db)
            .await
            .expect("reload revoked session")
            .expect("session");
        assert!(revoked.revoked_at.is_some());
        assert!(revoked.previous_token_hash.is_none());
    }

    #[tokio::test]
    async fn publication_refuses_rotated_and_revoked_session_credentials() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Publication tenant", "publication-fence")
            .insert(&db)
            .await
            .expect("tenant");
        let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
        let config = test_auth_config("publication-fence", 600, 3600);
        let (user, mut original) = AuthLifecycleService::register_runtime(
            &ctx,
            &config,
            tenant.id,
            "publish@example.com",
            "Password123!",
            None,
        )
        .await
        .expect("register");
        // Registration does not require the address to be verified.
        original
            .revalidate_persisted_for_publication(&db, &config, &user)
            .await
            .expect("current credential");

        let (user, mut rotated) = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            &original.refresh_token,
            false,
            None,
            None,
        )
        .await
        .expect("rotate");
        assert!(matches!(
            original
                .revalidate_persisted_for_publication(&db, &config, &user)
                .await,
            Err(AuthLifecycleError::RefreshAlreadyRotated)
        ));
        rotated
            .revalidate_persisted_for_publication(&db, &config, &user)
            .await
            .expect("successor remains live");

        AuthLifecycleService::logout_by_refresh_token_runtime(
            &ctx,
            tenant.id,
            &rotated.refresh_token,
            None,
        )
        .await
        .expect("logout");
        assert!(matches!(
            rotated
                .revalidate_persisted_for_publication(&db, &config, &user)
                .await,
            Err(AuthLifecycleError::SessionExpired)
        ));
    }

    #[tokio::test]
    async fn publication_refuses_inactive_tenant_or_user() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Publication tenant", "publication-inactive")
            .insert(&db)
            .await
            .expect("tenant");
        let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
        let config = test_auth_config("publication-inactive", 600, 3600);
        let (user, mut tokens) = AuthLifecycleService::register_runtime(
            &ctx,
            &config,
            tenant.id,
            "publish-inactive@example.com",
            "Password123!",
            None,
        )
        .await
        .expect("register");
        let mut inactive: users::ActiveModel = user.clone().into();
        inactive.status = Set(UserStatus::Banned);
        inactive.update(&db).await.expect("deactivate user");
        assert!(
            tokens
                .revalidate_persisted_for_publication(&db, &config, &user)
                .await
                .is_err()
        );

        // Use another still-active user to isolate the tenant predicate.
        let (other, mut other_tokens) = AuthLifecycleService::register_runtime(
            &ctx,
            &config,
            tenant.id,
            "publish-other@example.com",
            "Password123!",
            None,
        )
        .await
        .expect("register other");
        let mut inactive: tenants::ActiveModel = tenant.into();
        inactive.is_active = Set(false);
        inactive.update(&db).await.expect("deactivate tenant");
        assert!(
            other_tokens
                .revalidate_persisted_for_publication(&db, &config, &other)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn refresh_cookie_lifetime_never_exceeds_the_issued_session_deadline() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Cookie tenant", "cookie-lifetime")
            .insert(&db)
            .await
            .expect("tenant");
        let password_hash = hash_password("Password123!").expect("hash password");
        let user = users::ActiveModel::new(tenant.id, "cookie@example.com", &password_hash)
            .insert(&db)
            .await
            .expect("user");
        let config = test_auth_config("cookie-lifetime-secret", 600, 365 * 24 * 3600);
        let (_user, login_tokens) = AuthLifecycleService::login_with_config(
            &ServerRuntimeContext::new(db.clone(), Default::default()),
            &config,
            tenant.id,
            &user.email,
            "Password123!",
            None,
            None,
            false,
        )
        .await
        .expect("login");

        let maximum = (sessions::SESSION_ABSOLUTE_LIFETIME_DAYS * 24 * 3600) as u64;
        assert!(login_tokens.refresh_expires_in > maximum - 5);
        assert!(login_tokens.refresh_expires_in <= maximum);

        let session = sessions::Entity::find()
            .filter(sessions::Column::TokenHash.eq(hash_refresh_token(&login_tokens.refresh_token)))
            .one(&db)
            .await
            .expect("read session")
            .expect("session should exist");

        assert_eq!(
            session.expires_at.with_timezone(&Utc),
            session.absolute_deadline(),
            "new rows must not persist sliding expiry beyond the absolute cap"
        );

        // Simulate a lineage approaching its absolute deadline; rotation
        // must return only the remaining lifetime, not a fresh 90 days.
        let mut active: sessions::ActiveModel = session.into();
        active.absolute_expires_at = Set(Some((Utc::now() + Duration::days(1)).into()));
        active.update(&db).await.expect("age the session");

        let (_user, rotated) = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            &login_tokens.refresh_token,
            false,
            None,
            None,
        )
        .await
        .expect("refresh");
        assert!(rotated.refresh_expires_in > 0);
        assert!(rotated.refresh_expires_in <= 24 * 3600);
    }

    #[test]
    fn failed_login_timing_mask_covers_short_circuits_and_legacy_hashes() {
        let current_hash = hash_password("valid current password").expect("current hash");
        assert!(AuthLifecycleService::requires_password_timing_mask(
            "",
            &current_hash
        ));
        assert!(AuthLifecycleService::requires_password_timing_mask(
            &"x".repeat(MAX_PASSWORD_LENGTH_BYTES + 1),
            &current_hash,
        ));
        assert!(AuthLifecycleService::requires_password_timing_mask(
            "candidate",
            "malformed-hash",
        ));
        let incomplete = "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHQ";
        let over_budget = format!(
            "$argon2id$v=19$m=65537,t=2,p=1$c29tZXNhbHQ${}",
            "A".repeat(43),
        );
        for rejected in [incomplete, over_budget.as_str()] {
            assert!(AuthLifecycleService::requires_password_timing_mask(
                "candidate",
                rejected,
            ));
        }
        assert!(!AuthLifecycleService::requires_password_timing_mask(
            "candidate",
            &current_hash,
        ));
    }

    #[test]
    fn login_lockout_deadline_uses_subsecond_precision() {
        let now = Utc
            .timestamp_opt(1_800_000_000, 500_000_000)
            .single()
            .expect("fixed timestamp");
        let mut user = users::Model::default_service_user(Uuid::new_v4(), Uuid::new_v4());
        user.locked_until = Some((now.clone() + Duration::nanoseconds(1)).into());
        assert!(AuthLifecycleService::is_login_locked_at(&user, now.clone()));
        user.locked_until = Some(now.clone().into());
        assert!(!AuthLifecycleService::is_login_locked_at(&user, now));
    }

    #[tokio::test]
    async fn unknown_login_still_returns_invalid_credentials_after_dummy_verification() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let config = test_auth_config("unknown-account-secret", 3600, 86400);
        let result = AuthLifecycleService::login_with_config(
            &ServerRuntimeContext::new(db.clone(), Default::default()),
            &config,
            uuid::Uuid::new_v4(),
            "unknown@example.com",
            "NotTheRightPassword123!",
            None,
            None,
            false,
        )
        .await;
        assert!(matches!(
            result,
            Err(AuthLifecycleError::InvalidCredentials)
        ));
    }

    #[tokio::test]
    async fn locked_login_does_not_disclose_password_validity() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Tenant", "locked-login-oracle")
            .insert(&db)
            .await
            .expect("tenant");
        let password = "CorrectPassword123!";
        let password_hash = crate::auth::hash_password_async(password.to_string())
            .await
            .expect("password hash");
        let user = users::ActiveModel::new(tenant.id, "locked-login@example.com", &password_hash)
            .insert(&db)
            .await
            .expect("user");
        let mut locked: users::ActiveModel = user.into();
        locked.locked_until = Set(Some((Utc::now() + Duration::minutes(10)).into()));
        let locked_user = locked.update(&db).await.expect("lock user");
        let config = test_auth_config("locked-login-oracle", 3600, 86400);

        for candidate in [password, "WrongPassword123!"] {
            let result = AuthLifecycleService::login_with_config(
                &ServerRuntimeContext::new(db.clone(), Default::default()),
                &config,
                tenant.id,
                "locked-login@example.com",
                candidate,
                None,
                None,
                false,
            )
            .await;
            assert!(matches!(
                result,
                Err(AuthLifecycleError::InvalidCredentials)
            ));
        }

        let unchanged = users::Entity::find_by_id(locked_user.id)
            .one(&db)
            .await
            .expect("query")
            .expect("locked user");
        assert!(AuthLifecycleService::is_login_locked(&unchanged));
        assert_eq!(unchanged.failed_login_count, locked_user.failed_login_count);
    }

    #[tokio::test]
    async fn failed_attempts_lock_atomically_and_ignore_obsolete_credentials() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Tenant", "failed-login-lock")
            .insert(&db)
            .await
            .expect("tenant");
        let user = users::ActiveModel::new(tenant.id, "lock@example.com", "old-hash")
            .insert(&db)
            .await
            .expect("user");

        for _ in 0..super::MAX_FAILED_LOGIN_ATTEMPTS {
            AuthLifecycleService::register_failed_login_attempt(&db, tenant.id, &user)
                .await
                .expect("record failure");
        }
        let locked = users::Entity::find_by_id(user.id)
            .one(&db)
            .await
            .expect("query")
            .expect("user");
        assert!(AuthLifecycleService::is_login_locked(&locked));
        assert_eq!(locked.failed_login_count, 0);

        users::ActiveModel {
            id: Set(user.id),
            password_hash: Set("new-hash".to_string()),
            locked_until: Set(None),
            ..Default::default()
        }
        .update(&db)
        .await
        .expect("change credentials");
        AuthLifecycleService::register_failed_login_attempt(&db, tenant.id, &user)
            .await
            .expect("ignore stale attempt");
        let changed = users::Entity::find_by_id(user.id)
            .one(&db)
            .await
            .expect("query")
            .expect("user");
        assert_eq!(changed.failed_login_count, 0);
        assert!(changed.locked_until.is_none());
    }

    #[tokio::test]
    async fn failed_attempt_observed_before_mailbox_change_does_not_charge_the_new_identity() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Tenant", "failed-login-mailbox-change")
            .insert(&db)
            .await
            .unwrap();
        let original = users::ActiveModel::new(tenant.id, "prior@example.test", "hash")
            .insert(&db)
            .await
            .unwrap();
        let mut active: users::ActiveModel = original.clone().into();
        active.email = Set("current@example.test".to_string());
        active.update(&db).await.unwrap();

        AuthLifecycleService::register_failed_login_attempt(&db, tenant.id, &original)
            .await
            .unwrap();
        let current = users::Entity::find_by_id(original.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(current.password_hash, original.password_hash);
        assert!(current.recovery_revision > original.recovery_revision);
        assert_eq!(current.failed_login_count, 0);
        AuthLifecycleService::register_failed_login_attempt(&db, tenant.id, &current)
            .await
            .unwrap();
        assert_eq!(
            users::Entity::find_by_id(current.id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .failed_login_count,
            1
        );
    }

    #[tokio::test]
    async fn failed_login_attempt_rejects_rewritten_counter() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Tenant", "failed-login-rewritten-counter")
            .insert(&db)
            .await
            .expect("tenant");
        let user = users::ActiveModel::new(tenant.id, "rewritten-count@example.com", "stored-hash")
            .insert(&db)
            .await
            .expect("user");

        db.execute_unprepared(
            "CREATE TRIGGER rewrite_failed_login_count
             AFTER UPDATE OF failed_login_count ON users
             WHEN NEW.failed_login_count <> OLD.failed_login_count
             BEGIN
                 UPDATE users
                 SET failed_login_count = OLD.failed_login_count
                 WHERE id = NEW.id;
             END;",
        )
        .await
        .expect("install counter rewrite trigger");

        let result =
            AuthLifecycleService::register_failed_login_attempt(&db, tenant.id, &user).await;
        assert!(
            matches!(result, Err(AuthLifecycleError::Internal(_))),
            "a rewritten failure counter must not be reported as a recorded attempt"
        );

        let stored = users::Entity::find_by_id(user.id)
            .one(&db)
            .await
            .expect("reload user")
            .expect("user");
        assert_eq!(stored.failed_login_count, 0);
        assert!(stored.locked_until.is_none());
    }

    #[tokio::test]
    async fn failed_login_clears_expired_lockout_marker() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Tenant", "failed-login-expired-lock")
            .insert(&db)
            .await
            .expect("tenant");
        let user = users::ActiveModel::new(tenant.id, "expired-lock@example.com", "stored-hash")
            .insert(&db)
            .await
            .expect("user");
        let mut expired: users::ActiveModel = user.into();
        expired.locked_until = Set(Some((Utc::now() - Duration::minutes(1)).into()));
        let observed = expired.update(&db).await.expect("expire lockout");

        AuthLifecycleService::register_failed_login_attempt(&db, tenant.id, &observed)
            .await
            .expect("record failure after expired lockout");

        let stored = users::Entity::find_by_id(observed.id)
            .one(&db)
            .await
            .expect("reload user")
            .expect("user");
        assert_eq!(stored.failed_login_count, 1);
        assert!(stored.locked_until.is_none());
    }

    #[test]
    fn session_list_limit_is_bounded() {
        assert_eq!(AuthLifecycleService::clamp_session_list_limit(0), 1);
        assert_eq!(AuthLifecycleService::clamp_session_list_limit(50), 50);
        assert_eq!(AuthLifecycleService::clamp_session_list_limit(100), 100);
        assert_eq!(AuthLifecycleService::clamp_session_list_limit(101), 100);
        assert_eq!(
            AuthLifecycleService::clamp_session_list_limit(u64::MAX),
            100
        );
    }

    #[test]
    fn refresh_lifetime_is_measured_at_finalization_and_rejects_zero_seconds() {
        let issued = Utc::now();
        let deadline = issued + Duration::seconds(10);
        assert_eq!(
            AuthLifecycleService::remaining_refresh_lifetime(
                deadline,
                issued + Duration::milliseconds(3400),
            )
            .unwrap(),
            6
        );
        for now in [
            deadline - Duration::milliseconds(1),
            deadline,
            deadline + Duration::seconds(1),
        ] {
            assert!(matches!(
                AuthLifecycleService::remaining_refresh_lifetime(deadline, now),
                Err(AuthLifecycleError::SessionExpired)
            ));
        }
    }

    #[test]
    fn prepared_session_reports_remaining_signed_and_refresh_lifetimes() {
        let now = Utc::now();
        let make = || PreparedSessionTokens {
            access_token: "access".to_string(),
            refresh_token: "refresh".to_string(),
            access_deadline: now + Duration::seconds(5),
            refresh_deadline: now + Duration::seconds(10),
            effective_role: rustok_core::UserRole::Customer,
            permissions: vec![],
        };
        let tokens = make().finish(now + Duration::milliseconds(2100)).unwrap();
        assert_eq!(tokens.expires_in, 2);
        assert_eq!(tokens.refresh_expires_in, 7);
        assert!(matches!(
            make().finish(now + Duration::seconds(5)),
            Err(AuthLifecycleError::SessionExpired)
        ));
    }

    #[tokio::test]
    async fn expired_new_session_is_not_committed() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Expired issue tenant", "expired-issue")
            .insert(&db)
            .await
            .unwrap();
        let user = users::ActiveModel::new(tenant.id, "expired-issue@example.com", "hash")
            .insert(&db)
            .await
            .unwrap();
        let config = test_auth_config("expired-issue-secret", 600, 0);
        let result = AuthLifecycleService::create_session_and_tokens_db(
            &db, &config, tenant.id, &user, None, None,
        )
        .await;
        assert!(matches!(result, Err(AuthLifecycleError::SessionExpired)));
        assert_eq!(
            sessions::Entity::find()
                .filter(sessions::Column::TenantId.eq(tenant.id))
                .count(&db)
                .await
                .unwrap(),
            0,
            "expired issuance must roll back its session row"
        );
    }

    #[test]
    fn session_expiration_rejects_out_of_range_ttl() {
        let now = Utc::now();

        assert!(AuthLifecycleService::session_expiration(now, u64::MAX).is_err());
        assert!(AuthLifecycleService::session_expiration(now, i64::MAX as u64).is_err());
        assert!(
            AuthLifecycleService::session_expiration(now, 3_600)
                .expect("normal session ttl should be representable")
                > now
        );
        assert_eq!(
            AuthLifecycleService::session_expiration(now, 365 * 24 * 60 * 60)
                .expect("long but valid TTL must be bounded"),
            now + Duration::days(sessions::SESSION_ABSOLUTE_LIFETIME_DAYS)
        );
        // Boundary values must return a typed error rather than panic.
        let extreme = chrono::DateTime::<Utc>::MAX_UTC;
        assert!(AuthLifecycleService::session_expiration(extreme, 1).is_err());
        let almost_extreme = extreme - Duration::days(1);
        assert_eq!(
            AuthLifecycleService::session_expiration(almost_extreme, 60)
                .expect("small TTL near chrono limit is still valid"),
            almost_extreme + Duration::seconds(60)
        );
    }

    #[test]
    fn maps_email_exists_to_bad_request() {
        let err: Error = AuthLifecycleError::EmailAlreadyExists.into();
        match err {
            Error::BadRequest(msg) => assert_eq!(msg, "Email already exists"),
            other => panic!("unexpected error variant: {other:?}"),
        }
    }

    #[test]
    fn maps_invalid_credentials_to_unauthorized() {
        let err: Error = AuthLifecycleError::InvalidCredentials.into();
        match err {
            Error::Unauthorized(msg) => assert_eq!(msg, "Invalid credentials"),
            other => panic!("unexpected error variant: {other:?}"),
        }
    }

    #[test]
    fn maps_user_inactive_to_unauthorized() {
        let err: Error = AuthLifecycleError::UserInactive.into();
        match err {
            Error::Unauthorized(msg) => assert_eq!(msg, "User is inactive"),
            other => panic!("unexpected error variant: {other:?}"),
        }
    }

    #[test]
    fn maps_invalid_reset_token_to_unauthorized() {
        let err: Error = AuthLifecycleError::InvalidResetToken.into();
        match err {
            Error::Unauthorized(msg) => assert_eq!(msg, "Invalid reset token"),
            other => panic!("unexpected error variant: {other:?}"),
        }
    }

    #[test]
    fn maps_user_not_found_to_unauthorized() {
        let err: Error = AuthLifecycleError::UserNotFound.into();
        match err {
            Error::Unauthorized(msg) => assert_eq!(msg, "User not found"),
            other => panic!("unexpected error variant: {other:?}"),
        }
    }

    #[test]
    fn keeps_internal_error_as_is() {
        let err: Error = AuthLifecycleError::Internal(Error::Unauthorized("inner".into())).into();
        match err {
            Error::Unauthorized(msg) => assert_eq!(msg, "inner"),
            other => panic!("unexpected error variant: {other:?}"),
        }
    }

    #[tokio::test]
    async fn create_user_assigns_requested_role_relations() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Test tenant", "test-tenant")
            .insert(&db)
            .await
            .expect("failed to create tenant");

        let user = AuthLifecycleService::create_user_db(
            &db,
            tenant.id,
            "manager@example.com",
            "password123",
            Some("Manager".to_string()),
            rustok_core::UserRole::Manager,
            Some(rustok_core::UserStatus::Active),
            rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
        )
        .await
        .expect("failed to create user via auth lifecycle");

        let relations_count = user_roles::Entity::find()
            .filter(user_roles::Column::UserId.eq(user.id))
            .count(&db)
            .await
            .expect("failed to query user role relations");

        assert!(
            relations_count > 0,
            "expected user_roles relation to be created"
        );

        let resolved_permissions = RbacService::get_user_permissions(&db, &tenant.id, &user.id)
            .await
            .expect("failed to resolve user permissions from rustok-rbac");

        assert!(
            resolved_permissions.contains(&rustok_api::Permission::PRODUCTS_CREATE),
            "manager role permissions should be available"
        );
        assert!(
            !resolved_permissions.contains(&rustok_api::Permission::USERS_MANAGE),
            "manager role should not get admin-only permissions"
        );
    }

    #[tokio::test]
    async fn custom_role_creation_has_one_membership_transition_and_no_customer_role() {
        use crate::models::_entities::roles;
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Custom role tenant", "direct-custom-role")
            .insert(&db)
            .await
            .unwrap();
        let role = roles::ActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(tenant.id),
            name: Set("Content editor".to_string()),
            slug: Set("content_editor".to_string()),
            description: Set(None),
            is_system: Set(false),
            created_at: Set(Utc::now().into()),
            updated_at: Set(Utc::now().into()),
        }
        .insert(&db)
        .await
        .unwrap();

        let prepared = AuthLifecycleService::prepare_new_user(
            "custom@example.com",
            "Password123!",
            None,
            rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
        )
        .await
        .unwrap();
        let tx = db.begin().await.unwrap();
        let user = AuthLifecycleService::create_user_with_custom_role_in_tx(
            &tx,
            tenant.id,
            prepared,
            &role.slug,
            Some(UserStatus::Active),
        )
        .await
        .unwrap();
        let memberships = user_roles::Entity::find()
            .filter(user_roles::Column::UserId.eq(user.id))
            .all(&tx)
            .await
            .unwrap();
        assert_eq!(memberships.len(), 1);
        assert_eq!(memberships[0].role_id, role.id);
        assert_eq!(
            rustok_rbac::read_user_membership_revision_on(&tx, tenant.id, user.id)
                .await
                .unwrap(),
            1
        );
        assert!(
            roles::Entity::find()
                .filter(roles::Column::TenantId.eq(tenant.id))
                .filter(roles::Column::Slug.eq("customer"))
                .one(&tx)
                .await
                .unwrap()
                .is_none()
        );
        tx.commit().await.unwrap();

        let prepared = AuthLifecycleService::prepare_new_user(
            "missing-role@example.com",
            "Password123!",
            None,
            rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
        )
        .await
        .unwrap();
        let tx = db.begin().await.unwrap();
        assert!(
            AuthLifecycleService::create_user_with_custom_role_in_tx(
                &tx,
                tenant.id,
                prepared,
                "missing_role",
                None,
            )
            .await
            .is_err()
        );
        tx.rollback().await.unwrap();
        assert!(
            users::Entity::find_by_email(&db, tenant.id, "missing-role@example.com")
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn deactivating_user_preserves_record_and_marks_it_inactive() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Deactivation tenant", "deactivation-tenant")
            .insert(&db)
            .await
            .expect("failed to create tenant");
        let user = AuthLifecycleService::create_user_db(
            &db,
            tenant.id,
            "deactivate@example.com",
            "Password123!",
            None,
            rustok_core::UserRole::Customer,
            None,
            rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
        )
        .await
        .expect("failed to create user");

        db.execute_unprepared(
            "CREATE TRIGGER suppress_deactivation BEFORE UPDATE OF status ON users
             BEGIN SELECT RAISE(IGNORE); END",
        )
        .await
        .unwrap();
        let tx = db.begin().await.unwrap();
        assert!(
            AuthLifecycleService::deactivate_user_in_tx(&tx, tenant.id, user.id)
                .await
                .is_err()
        );
        tx.rollback().await.unwrap();
        assert_eq!(
            users::Entity::find_by_id(user.id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .status,
            user.status
        );
        db.execute_unprepared("DROP TRIGGER suppress_deactivation")
            .await
            .unwrap();
        let tx = db.begin().await.expect("failed to begin transaction");
        AuthLifecycleService::deactivate_user_in_tx(&tx, tenant.id, user.id)
            .await
            .expect("deactivation should succeed");
        tx.commit().await.expect("failed to commit deactivation");

        let persisted = users::Entity::find_by_id(user.id)
            .one(&db)
            .await
            .expect("failed to load deactivated user")
            .expect("deactivated user record should remain");
        assert_eq!(persisted.status, UserStatus::Inactive);
    }

    async fn profile_authority(
        db: &sea_orm::DatabaseConnection,
        user: &users::Model,
    ) -> rustok_auth::CredentialAuthority {
        let session = sessions::ActiveModel::new(
            user.tenant_id,
            user.id,
            crate::auth::hash_refresh_token(&Uuid::new_v4().to_string()),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(db)
        .await
        .expect("profile session");
        rustok_auth::CredentialAuthority::DirectSession {
            session_id: session.id,
            expires_at: Utc::now() + Duration::minutes(5),
            recovery_revision: user.recovery_revision,
        }
    }

    #[tokio::test]
    async fn update_profile_trims_name_and_allows_clearing_with_blank_value() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Profile tenant", "profile-tenant")
            .insert(&db)
            .await
            .expect("failed to create tenant");

        let user = AuthLifecycleService::create_user_db(
            &db,
            tenant.id,
            "profile@example.com",
            "Password123!",
            Some("Original Name".to_string()),
            rustok_core::UserRole::Customer,
            None,
            rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
        )
        .await
        .expect("failed to create user");

        let authority = profile_authority(&db, &user).await;
        let updated = AuthLifecycleService::update_profile_db(
            &ServerRuntimeContext::new(db.clone(), Default::default()),
            tenant.id,
            user.id,
            authority.clone(),
            Some("   Updated Name   ".to_string()),
        )
        .await
        .expect("update_profile should trim name");

        assert_eq!(updated.name.as_deref(), Some("Updated Name"));

        let cleared = AuthLifecycleService::update_profile_db(
            &ServerRuntimeContext::new(db.clone(), Default::default()),
            tenant.id,
            user.id,
            authority.clone(),
            Some("   ".to_string()),
        )
        .await
        .expect("blank profile name should clear value");

        assert_eq!(cleared.name, None);
        let unchanged = AuthLifecycleService::update_profile_db(
            &ServerRuntimeContext::new(db.clone(), Default::default()),
            tenant.id,
            user.id,
            authority,
            None,
        )
        .await
        .expect("omitted name should succeed without a profile write");
        assert_eq!(unchanged.updated_at, cleared.updated_at);
    }

    #[tokio::test]
    async fn profile_update_rejects_stale_direct_authority_without_mutation() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Profile fence", "profile-fence")
            .insert(&db)
            .await
            .expect("tenant");
        let user = AuthLifecycleService::create_user_db(
            &db,
            tenant.id,
            "profile-fence@example.com",
            "Password123!",
            Some("Original".to_string()),
            rustok_core::UserRole::Customer,
            None,
            rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
        )
        .await
        .expect("user");
        let authority = profile_authority(&db, &user).await;
        let rustok_auth::CredentialAuthority::DirectSession {
            session_id,
            expires_at,
            recovery_revision,
        } = authority.clone()
        else {
            panic!("direct session fixture")
        };
        let ctx = ServerRuntimeContext::new(db.clone(), Default::default());

        for evidence in [
            rustok_auth::CredentialAuthority::TrustedInternal,
            rustok_auth::CredentialAuthority::DirectSession {
                session_id: Uuid::new_v4(),
                expires_at,
                recovery_revision,
            },
            rustok_auth::CredentialAuthority::DirectSession {
                session_id,
                expires_at: Utc::now() - Duration::seconds(1),
                recovery_revision,
            },
            rustok_auth::CredentialAuthority::DirectSession {
                session_id,
                expires_at,
                recovery_revision: recovery_revision + 1,
            },
        ] {
            let result = AuthLifecycleService::update_profile_runtime(
                &ctx,
                tenant.id,
                user.id,
                evidence,
                Some("Denied".to_string()),
            )
            .await;
            assert!(matches!(
                result,
                Err(AuthLifecycleError::InvalidCredentials | AuthLifecycleError::SessionExpired)
            ));
        }

        sessions::Entity::update_many()
            .col_expr(
                sessions::Column::RevokedAt,
                sea_orm::sea_query::Expr::value(Utc::now()),
            )
            .filter(sessions::Column::Id.eq(session_id))
            .exec(&db)
            .await
            .expect("revoke proving session");
        let result = AuthLifecycleService::update_profile_runtime(
            &ctx,
            tenant.id,
            user.id,
            authority,
            Some("Denied".to_string()),
        )
        .await;
        assert!(matches!(result, Err(AuthLifecycleError::SessionExpired)));
        let persisted = users::Entity::find_by_id(user.id)
            .one(&db)
            .await
            .expect("read user")
            .expect("user");
        assert_eq!(persisted.name, user.name);
        assert_eq!(persisted.updated_at, user.updated_at);
    }

    #[tokio::test]
    async fn profile_update_rolls_back_if_name_or_credential_state_does_not_settle() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Profile settlement", "profile-settlement")
            .insert(&db)
            .await
            .unwrap();
        let user = AuthLifecycleService::create_user_db(
            &db,
            tenant.id,
            "profile-settlement@example.test",
            "Password123!",
            Some("Original".to_string()),
            rustok_core::UserRole::Customer,
            None,
            rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
        )
        .await
        .unwrap();
        let authority = profile_authority(&db, &user).await;
        let rustok_auth::CredentialAuthority::DirectSession { session_id, .. } = &authority
        else {
            panic!("direct session fixture");
        };
        let session = sessions::Entity::find_by_id(*session_id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let ctx = ServerRuntimeContext::new(db.clone(), Default::default());

        for effect in [
            "UPDATE users SET name = OLD.name WHERE id = NEW.id;",
            "UPDATE users SET password_hash = 'unexpected-fixture-hash' WHERE id = NEW.id;",
            "UPDATE sessions SET revoked_at = created_at WHERE user_id = NEW.id;",
        ] {
            db.execute_unprepared(&format!(
                "CREATE TRIGGER rewrite_profile AFTER UPDATE OF name ON users
                 WHEN NEW.name = 'Changed' BEGIN {effect} END;"
            ))
            .await
            .unwrap();

            let result = AuthLifecycleService::update_profile_runtime(
                &ctx,
                tenant.id,
                user.id,
                authority.clone(),
                Some("Changed".to_string()),
            )
            .await;
            assert!(matches!(result, Err(AuthLifecycleError::Internal(_))));
            let persisted = users::Entity::find_by_id(user.id)
                .one(&db)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(persisted, user);
            let persisted_session = sessions::Entity::find_by_id(*session_id)
                .one(&db)
                .await
                .unwrap()
                .unwrap();
            assert!(persisted_session == session);

            db.execute_unprepared("DROP TRIGGER rewrite_profile")
                .await
                .unwrap();
        }

        let updated = AuthLifecycleService::update_profile_runtime(
            &ctx,
            tenant.id,
            user.id,
            authority,
            Some("Changed".to_string()),
        )
        .await
        .unwrap();
        assert_eq!(updated.name.as_deref(), Some("Changed"));
    }

    #[tokio::test]
    async fn profile_update_rolls_back_when_registered_event_transport_fails() {
        use rustok_core::events::{EventTransport, ReliabilityLevel};
        use rustok_events::EventEnvelope;
        use std::sync::{Arc, atomic::AtomicUsize};

        #[derive(Default)]
        struct FailingTransport(AtomicUsize);

        #[async_trait::async_trait]
        impl EventTransport for FailingTransport {
            async fn publish(&self, _envelope: EventEnvelope) -> rustok_core::Result<()> {
                panic!("transactional Auth writes must not publish outside the transaction");
            }

            fn supports_transactional_writes(&self) -> bool {
                true
            }

            async fn write_root_in_transaction(
                &self,
                _transaction: &sea_orm::DatabaseTransaction,
                _envelope: EventEnvelope,
            ) -> rustok_core::Result<()> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Err(rustok_core::Error::Validation(
                    "injected outbox failure".to_string(),
                ))
            }

            fn reliability_level(&self) -> ReliabilityLevel {
                ReliabilityLevel::Outbox
            }

            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
        }

        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Transport tenant", "transport-tenant")
            .insert(&db)
            .await
            .expect("tenant");
        let user = AuthLifecycleService::create_user_db(
            &db,
            tenant.id,
            "transport@example.com",
            "Password123!",
            Some("Original".to_string()),
            rustok_core::UserRole::Customer,
            None,
            rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
        )
        .await
        .expect("user");
        let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
        let failing = Arc::new(FailingTransport::default());
        ctx.shared_insert(failing.clone() as Arc<dyn EventTransport>);

        let authority = profile_authority(&db, &user).await;
        let result = AuthLifecycleService::update_profile_runtime(
            &ctx,
            tenant.id,
            user.id,
            authority,
            Some("Changed".to_string()),
        )
        .await;
        assert!(matches!(result, Err(AuthLifecycleError::Internal(_))));
        assert_eq!(failing.0.load(Ordering::SeqCst), 1);
        let persisted = users::Entity::find_by_id(user.id)
            .one(&db)
            .await
            .expect("read user")
            .expect("user");
        assert_eq!(persisted.name.as_deref(), Some("Original"));
    }

    #[tokio::test]
    async fn update_profile_rejects_user_from_another_tenant() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant_a = tenants::ActiveModel::new("Tenant A", "tenant-a")
            .insert(&db)
            .await
            .expect("failed to create tenant A");
        let tenant_b = tenants::ActiveModel::new("Tenant B", "tenant-b")
            .insert(&db)
            .await
            .expect("failed to create tenant B");

        let user = AuthLifecycleService::create_user_db(
            &db,
            tenant_a.id,
            "tenant-a@example.com",
            "Password123!",
            Some("Tenant A User".to_string()),
            rustok_core::UserRole::Customer,
            None,
            rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
        )
        .await
        .expect("failed to create user in tenant A");

        let result = AuthLifecycleService::update_profile_db(
            &ServerRuntimeContext::new(db.clone(), Default::default()),
            tenant_b.id,
            user.id,
            profile_authority(&db, &user).await,
            Some("Should fail".to_string()),
        )
        .await;

        assert!(matches!(result, Err(AuthLifecycleError::UserNotFound)));
    }

    #[tokio::test]
    async fn user_permissions_are_consistent_for_same_role_across_creation_paths() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Permission Parity Tenant", "permission-parity")
            .insert(&db)
            .await
            .expect("failed to create tenant");

        let lifecycle_user = AuthLifecycleService::create_user_db(
            &db,
            tenant.id,
            "lifecycle@example.com",
            "Password123!",
            Some("Lifecycle User".to_string()),
            rustok_core::UserRole::Manager,
            None,
            rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
        )
        .await
        .expect("create_user via lifecycle path should succeed");

        let password_hash = hash_password("Password123!").expect("failed to hash password");
        let legacy_user = users::ActiveModel::new(tenant.id, "legacy@example.com", &password_hash);
        let legacy_user = legacy_user
            .insert(&db)
            .await
            .expect("legacy user insert should succeed");

        RbacService::replace_user_role(
            &db,
            &legacy_user.id,
            &tenant.id,
            rustok_core::UserRole::Manager,
        )
        .await
        .expect("legacy path should assign manager relations");

        let lifecycle_permissions =
            RbacService::get_user_permissions(&db, &tenant.id, &lifecycle_user.id)
                .await
                .expect("failed to fetch permissions for lifecycle user");
        let legacy_permissions =
            RbacService::get_user_permissions(&db, &tenant.id, &legacy_user.id)
                .await
                .expect("failed to fetch permissions for legacy user");

        assert_eq!(
            lifecycle_permissions, legacy_permissions,
            "same role should resolve to identical permissions independent of creation path"
        );
        assert!(
            lifecycle_permissions.contains(&rustok_api::Permission::PRODUCTS_CREATE),
            "manager permission baseline should include PRODUCTS_CREATE"
        );
    }

    #[tokio::test]
    async fn access_token_role_is_derived_from_relations() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Relation Role Tenant", "relation-role-tenant")
            .insert(&db)
            .await
            .expect("failed to create tenant");

        let password_hash = hash_password("Password123!").expect("failed to hash password");
        let user = users::ActiveModel::new(tenant.id, "relation-role@example.com", &password_hash);
        let user = user.insert(&db).await.expect("user insert should succeed");

        RbacService::replace_user_role(&db, &user.id, &tenant.id, rustok_core::UserRole::Manager)
            .await
            .expect("manager relation assignment should succeed");

        let config = test_auth_config("relation-role-secret", 600, 3600);

        let tokens = AuthLifecycleService::create_session_and_tokens_db(
            &db, &config, tenant.id, &user, None, None,
        )
        .await
        .expect("token issuance should succeed");

        let claims =
            decode_access_token(&config, &tokens.access_token).expect("access token should decode");

        assert_eq!(tokens.effective_role, rustok_core::UserRole::Manager);
        assert_eq!(claims.role, rustok_core::UserRole::Manager);
    }

    #[tokio::test]
    async fn create_user_applies_default_active_status_and_respects_explicit_status() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Status Tenant", "status-tenant")
            .insert(&db)
            .await
            .expect("failed to create tenant");

        let default_status_user = AuthLifecycleService::create_user_db(
            &db,
            tenant.id,
            "default-status@example.com",
            "Password123!",
            Some("Default Status".to_string()),
            rustok_core::UserRole::Customer,
            None,
            rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
        )
        .await
        .expect("create_user with default status should succeed");

        assert_eq!(default_status_user.status, rustok_core::UserStatus::Active);

        let explicit_inactive_user = AuthLifecycleService::create_user_db(
            &db,
            tenant.id,
            "explicit-inactive@example.com",
            "Password123!",
            Some("Explicit Inactive".to_string()),
            rustok_core::UserRole::Customer,
            Some(rustok_core::UserStatus::Inactive),
            rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
        )
        .await
        .expect("create_user with explicit inactive status should succeed");

        assert_eq!(
            explicit_inactive_user.status,
            rustok_core::UserStatus::Inactive
        );
    }

    #[tokio::test]
    #[serial]
    async fn create_user_rejects_duplicate_email_with_stable_error_contract() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Duplicate Email Tenant", "duplicate-email-tenant")
            .insert(&db)
            .await
            .expect("failed to create tenant");

        AuthLifecycleService::create_user_db(
            &db,
            tenant.id,
            "dup@example.com",
            "Password123!",
            Some("First User".to_string()),
            rustok_core::UserRole::Customer,
            None,
            rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
        )
        .await
        .expect("first create_user should succeed");

        let result = AuthLifecycleService::create_user_db(
            &db,
            tenant.id,
            "dup@example.com",
            "Password123!",
            Some("Second User".to_string()),
            rustok_core::UserRole::Customer,
            None,
            rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
        )
        .await;

        assert!(matches!(
            result,
            Err(AuthLifecycleError::EmailAlreadyExists)
        ));
    }

    #[tokio::test]
    #[serial]
    async fn login_rejects_inactive_user_and_increments_metric() {
        AuthLifecycleService::reset_metrics_for_tests();
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Inactive tenant", "inactive-tenant")
            .insert(&db)
            .await
            .expect("failed to create tenant");

        let password_hash = hash_password("Password123!").expect("failed to hash password");
        let mut user = users::ActiveModel::new(tenant.id, "inactive@example.com", &password_hash);
        user.status = sea_orm::Set(UserStatus::Inactive);
        user.insert(&db)
            .await
            .expect("failed to create inactive user");

        let config = test_auth_config("test-secret", 3600, 3600);

        let metrics_before = AuthLifecycleService::metrics_snapshot();
        let result = AuthLifecycleService::login_with_config(
            &ServerRuntimeContext::new(db.clone(), Default::default()),
            &config,
            tenant.id,
            "inactive@example.com",
            "Password123!",
            None,
            None,
            false,
        )
        .await;
        assert!(matches!(result, Err(AuthLifecycleError::UserInactive)));

        let metrics_after = AuthLifecycleService::metrics_snapshot();
        assert!(
            metrics_after.login_inactive_user_attempt_total
                > metrics_before.login_inactive_user_attempt_total
        );
    }

    #[tokio::test]
    async fn register_rolls_back_user_and_session_when_token_issuance_fails() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Atomic register tenant", "atomic-register-tenant")
            .insert(&db)
            .await
            .expect("failed to create tenant");
        let ctx = ServerRuntimeContext::new(
            db.clone(),
            crate::common::settings::RustokSettings::default(),
        );
        let config = unleased_test_auth_config("register-atomic-secret-key-for-tests!");

        let result = AuthLifecycleService::register_runtime(
            &ctx,
            &config,
            tenant.id,
            "atomic@example.com",
            "Password123!",
            Some("Atomic Register".to_string()),
        )
        .await;

        assert!(matches!(result, Err(AuthLifecycleError::Internal(_))));

        let users = users::Entity::find()
            .filter(users::Column::TenantId.eq(tenant.id))
            .filter(users::Column::Email.eq("atomic@example.com"))
            .all(&db)
            .await
            .expect("failed to inspect rolled-back users");
        assert!(users.is_empty());

        let session_count = sessions::Entity::find()
            .filter(sessions::Column::TenantId.eq(tenant.id))
            .count(&db)
            .await
            .expect("failed to inspect sessions");
        assert_eq!(session_count, 0);
    }

    #[tokio::test]
    async fn login_and_register_reject_unexpected_session_birth_or_event_effects() {
        use rustok_outbox::entity as sys_events;
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Issuance settlement", "issuance-settlement")
            .insert(&db)
            .await
            .unwrap();
        let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
        let config = test_auth_config("issuance-settlement-secret", 600, 3600);
        let hash = hash_password("Password123!").unwrap();
        let original = users::ActiveModel::new(tenant.id, "login-settlement@example.com", &hash)
            .insert(&db)
            .await
            .unwrap();
        let events =
            || sys_events::Entity::find().filter(sys_events::Column::TenantId.eq(tenant.id));
        let before = events().count(&db).await.unwrap();

        for trigger in [
            "CREATE TRIGGER issuance_fault AFTER INSERT ON sessions
             BEGIN UPDATE sessions SET user_agent = 'unexpected' WHERE id = NEW.id; END;",
            "CREATE TRIGGER issuance_fault AFTER INSERT ON sys_events
             BEGIN UPDATE sessions SET user_agent = 'unexpected'; END;",
            "CREATE TRIGGER issuance_fault AFTER INSERT ON sys_events
             BEGIN UPDATE users SET last_login_at = NULL; END;",
        ] {
            db.execute_unprepared(trigger).await.unwrap();
            let result = AuthLifecycleService::login_with_config(
                &ctx,
                &config,
                tenant.id,
                &original.email,
                "Password123!",
                None,
                None,
                false,
            )
            .await;
            assert!(matches!(result, Err(AuthLifecycleError::Internal(_))));
            db.execute_unprepared("DROP TRIGGER issuance_fault")
                .await
                .unwrap();
            let stored = users::Entity::find_by_id(original.id)
                .one(&db)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(stored.last_login_at, original.last_login_at);
            assert_eq!(stored.password_hash, original.password_hash);
            assert_eq!(stored.recovery_revision, original.recovery_revision);
            assert_eq!(sessions::Entity::find().count(&db).await.unwrap(), 0);
            assert_eq!(events().count(&db).await.unwrap(), before);
        }
        for trigger in [
            "CREATE TRIGGER issuance_fault AFTER INSERT ON sessions
             BEGIN UPDATE sessions SET user_agent = 'unexpected' WHERE id = NEW.id; END;",
            "CREATE TRIGGER issuance_fault AFTER INSERT ON sys_events
             BEGIN UPDATE users SET name = 'unexpected' WHERE email = 'register-settlement@example.com'; END;",
            "CREATE TRIGGER issuance_fault AFTER INSERT ON sys_events
             BEGIN DELETE FROM user_roles WHERE user_id IN
                 (SELECT id FROM users WHERE email = 'register-settlement@example.com'); END;",
        ] {
            db.execute_unprepared(trigger).await.unwrap();
            let result = AuthLifecycleService::register_runtime(
                &ctx, &config, tenant.id, "register-settlement@example.com",
                "Password123!", None,
            ).await;
            assert!(matches!(result, Err(AuthLifecycleError::Internal(_))));
            db.execute_unprepared("DROP TRIGGER issuance_fault").await.unwrap();
            assert!(users::Entity::find()
                .filter(users::Column::Email.eq("register-settlement@example.com"))
                .one(&db).await.unwrap().is_none());
            assert_eq!(sessions::Entity::find().count(&db).await.unwrap(), 0);
            assert_eq!(events().count(&db).await.unwrap(), before);
        }
        AuthLifecycleService::login_with_config(
            &ctx,
            &config,
            tenant.id,
            &original.email,
            "Password123!",
            None,
            None,
            false,
        )
        .await
        .expect("login after fault remediation");
        AuthLifecycleService::register_runtime(
            &ctx,
            &config,
            tenant.id,
            "register-settlement@example.com",
            "Password123!",
            None,
        )
        .await
        .expect("registration after fault remediation");
        assert_eq!(sessions::Entity::find().count(&db).await.unwrap(), 2);
    }

    #[tokio::test]
    async fn login_rolls_back_last_login_and_session_when_token_issuance_fails() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Atomic login tenant", "atomic-login-tenant")
            .insert(&db)
            .await
            .expect("failed to create tenant");
        let password_hash = hash_password("Password123!").expect("failed to hash password");
        let user = users::ActiveModel::new(tenant.id, "atomic-login@example.com", &password_hash)
            .insert(&db)
            .await
            .expect("failed to create user");

        let config = unleased_test_auth_config("login-atomic-secret-key-for-tests-32b!");

        let result = AuthLifecycleService::login_with_config(
            &ServerRuntimeContext::new(db.clone(), Default::default()),
            &config,
            tenant.id,
            "atomic-login@example.com",
            "Password123!",
            None,
            None,
            false,
        )
        .await;

        assert!(matches!(result, Err(AuthLifecycleError::Internal(_))));

        let persisted_user = users::Entity::find_by_id(user.id)
            .one(&db)
            .await
            .expect("failed to inspect rolled-back login user")
            .expect("login user should still exist");
        assert!(
            persisted_user.last_login_at.is_none(),
            "failed token issuance must not persist login timestamp"
        );

        let session_count = sessions::Entity::find()
            .filter(sessions::Column::TenantId.eq(tenant.id))
            .filter(sessions::Column::UserId.eq(user.id))
            .count(&db)
            .await
            .expect("failed to inspect login sessions");
        assert_eq!(session_count, 0);
    }

    #[tokio::test]
    #[serial]
    async fn current_session_fence_rejects_expired_absolute_deadline_with_live_sliding_expiry() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Tenant", "absolute-session-fence")
            .insert(&db)
            .await
            .expect("tenant");
        let user = users::ActiveModel::new(tenant.id, "absolute-fence@example.com", "hash")
            .insert(&db)
            .await
            .expect("user");
        let now = Utc::now();
        let mut active_sliding = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "absolute-expired-refresh-hash".to_string(),
            now + Duration::hours(1),
            None,
            None,
        );
        active_sliding.absolute_expires_at = Set(Some((now - Duration::minutes(1)).into()));
        let session = active_sliding.insert(&db).await.expect("session");

        let tx = db.begin().await.expect("transaction");
        let found = AuthLifecycleService::find_current_session_for_password_change_in_tx(
            &tx,
            tenant.id,
            user.id,
            session.id,
            ProvingSessionUse::ReadOnly,
        )
        .await
        .expect("session fence");
        assert!(
            found.is_none(),
            "an expired absolute deadline must override a live sliding expiry"
        );
        tx.rollback().await.expect("rollback");
    }

    #[tokio::test]
    async fn change_password_rejects_expired_current_session() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Tenant", "password-expired-session")
            .insert(&db)
            .await
            .expect("tenant");
        let old_hash = hash_password("OldPassword123!").expect("password hash");
        let user = users::ActiveModel::new(tenant.id, "expired-session@example.com", &old_hash)
            .insert(&db)
            .await
            .expect("user");
        let session = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "expired-refresh-token-hash".to_string(),
            Utc::now() - Duration::minutes(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("expired session");

        let result = AuthLifecycleService::change_password_db(
            &ServerRuntimeContext::new(db.clone(), Default::default()),
            tenant.id,
            user.id,
            rustok_auth::CredentialAuthority::DirectSession {
                session_id: session.id,
                expires_at: Utc::now() + Duration::minutes(5),
                recovery_revision: user.recovery_revision,
            },
            "OldPassword123!",
            "NewPassword123!",
            8,
        )
        .await;

        assert!(matches!(result, Err(AuthLifecycleError::SessionExpired)));
        let unchanged = users::Entity::find_by_id(user.id)
            .one(&db)
            .await
            .expect("read user")
            .expect("user");
        assert_eq!(unchanged.password_hash, old_hash);
    }

    #[tokio::test]
    async fn change_password_rejects_revoked_current_session() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant =
            tenants::ActiveModel::new("Password session tenant", "password-session-tenant")
                .insert(&db)
                .await
                .expect("failed to create tenant");
        let password_hash = hash_password("OldPassword123!").expect("failed to hash password");
        let user =
            users::ActiveModel::new(tenant.id, "password-session@example.com", &password_hash)
                .insert(&db)
                .await
                .expect("failed to create user");

        let session = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "password-session-token".to_string(),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("failed to create session");

        sessions::Entity::update_many()
            .col_expr(
                sessions::Column::RevokedAt,
                sea_orm::sea_query::Expr::value(Utc::now()),
            )
            .filter(sessions::Column::TenantId.eq(tenant.id))
            .filter(sessions::Column::Id.eq(session.id))
            .exec(&db)
            .await
            .expect("failed to revoke current session");

        let result = AuthLifecycleService::change_password_db(
            &ServerRuntimeContext::new(db.clone(), Default::default()),
            tenant.id,
            user.id,
            rustok_auth::CredentialAuthority::DirectSession {
                session_id: session.id,
                expires_at: Utc::now() + Duration::minutes(5),
                recovery_revision: user.recovery_revision,
            },
            "OldPassword123!",
            "NewPassword123!",
            rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
        )
        .await;

        assert!(matches!(result, Err(AuthLifecycleError::SessionExpired)));
    }

    #[tokio::test]
    async fn password_change_rolls_back_if_the_password_write_is_rewritten() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Tenant", "change-password-settlement")
            .insert(&db)
            .await
            .unwrap();
        let old_hash = hash_password("OldPassword123!").unwrap();
        let user = users::ActiveModel::new(tenant.id, "change-settlement@example.test", &old_hash)
            .insert(&db)
            .await
            .unwrap();
        let authority = profile_authority(&db, &user).await;
        let other = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "change-password-settlement-other-session".to_string(),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .unwrap();
        let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
        db.execute_unprepared(
            "CREATE TRIGGER rewrite_password_change AFTER UPDATE OF password_hash ON users
             WHEN NEW.password_hash <> 'unexpected-fixture-hash'
             BEGIN UPDATE users SET password_hash = 'unexpected-fixture-hash' WHERE id = NEW.id; END;",
        )
        .await
        .unwrap();

        assert!(matches!(
            AuthLifecycleService::change_password_db(
                &ctx,
                tenant.id,
                user.id,
                authority.clone(),
                "OldPassword123!",
                "NewPassword123!",
                8,
            )
            .await,
            Err(AuthLifecycleError::Internal(_))
        ));
        let stored = users::Entity::find_by_id(user.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.password_hash, user.password_hash);
        assert_eq!(stored.recovery_revision, user.recovery_revision);
        let other = sessions::Entity::find_by_id(other.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert!(other.revoked_at.is_none());

        db.execute_unprepared("DROP TRIGGER rewrite_password_change")
            .await
            .unwrap();
        AuthLifecycleService::change_password_db(
            &ctx,
            tenant.id,
            user.id,
            authority,
            "OldPassword123!",
            "NewPassword123!",
            8,
        )
        .await
        .expect("password replacement succeeds after rollback");
    }

    #[tokio::test]
    async fn change_password_requires_original_access_authority_and_active_tenant() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Password authority", "password-authority")
            .insert(&db)
            .await
            .expect("tenant");
        let old_hash = hash_password("OldPassword123!").expect("hash");
        let user = users::ActiveModel::new(tenant.id, "password-authority@example.com", &old_hash)
            .insert(&db)
            .await
            .expect("user");
        let authority = profile_authority(&db, &user).await;
        let rustok_auth::CredentialAuthority::DirectSession {
            session_id,
            expires_at,
            recovery_revision,
        } = authority.clone()
        else {
            panic!("direct session fixture")
        };
        let other = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            hash_refresh_token("other-password-session"),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("other session");
        let ctx = ServerRuntimeContext::new(db.clone(), Default::default());

        let expired = AuthLifecycleService::change_password_db(
            &ctx,
            tenant.id,
            user.id,
            rustok_auth::CredentialAuthority::DirectSession {
                session_id,
                expires_at: Utc::now() - Duration::seconds(1),
                recovery_revision,
            },
            "OldPassword123!",
            "NewPassword123!",
            8,
        )
        .await;
        assert!(matches!(expired, Err(AuthLifecycleError::SessionExpired)));

        // A status ABA changes the DB-owned revision without changing the
        // password hash. The originally admitted request must still fail.
        let mut inactive: users::ActiveModel = user.clone().into();
        inactive.status = Set(UserStatus::Inactive);
        let inactive = inactive.update(&db).await.expect("deactivate");
        let mut active: users::ActiveModel = inactive.into();
        active.status = Set(UserStatus::Active);
        active.update(&db).await.expect("reactivate");
        let current = users::Entity::find_by_id(user.id)
            .one(&db)
            .await
            .expect("read user")
            .expect("user");
        assert!(current.recovery_revision > recovery_revision);
        assert_eq!(current.password_hash, old_hash);
        let stale = AuthLifecycleService::change_password_db(
            &ctx,
            tenant.id,
            user.id,
            authority,
            "OldPassword123!",
            "NewPassword123!",
            8,
        )
        .await;
        assert!(matches!(stale, Err(AuthLifecycleError::InvalidCredentials)));

        let fresh = rustok_auth::CredentialAuthority::DirectSession {
            session_id,
            expires_at,
            recovery_revision: current.recovery_revision,
        };
        let mut inactive_tenant: tenants::ActiveModel = tenant.clone().into();
        inactive_tenant.is_active = Set(false);
        inactive_tenant
            .update(&db)
            .await
            .expect("deactivate tenant");
        let denied = AuthLifecycleService::change_password_db(
            &ctx,
            tenant.id,
            user.id,
            fresh.clone(),
            "OldPassword123!",
            "NewPassword123!",
            8,
        )
        .await;
        assert!(matches!(denied, Err(AuthLifecycleError::TenantInactive)));
        let unchanged = users::Entity::find_by_id(user.id)
            .one(&db)
            .await
            .expect("read user")
            .expect("user");
        assert_eq!(unchanged.password_hash, old_hash);
        assert_eq!(unchanged.recovery_revision, current.recovery_revision);
        let still_live = sessions::Entity::find_by_id(other.id)
            .one(&db)
            .await
            .expect("read other session")
            .expect("other session");
        assert!(still_live.revoked_at.is_none());

        let mut active_tenant: tenants::ActiveModel = tenant.into();
        active_tenant.is_active = Set(true);
        active_tenant.update(&db).await.expect("reactivate tenant");
        AuthLifecycleService::change_password_db(
            &ctx,
            unchanged.tenant_id,
            user.id,
            fresh,
            "OldPassword123!",
            "NewPassword123!",
            8,
        )
        .await
        .expect("valid authority can change password");
        let changed = users::Entity::find_by_id(user.id)
            .one(&db)
            .await
            .expect("read changed user")
            .expect("user");
        assert_ne!(changed.password_hash, old_hash);
        assert!(changed.recovery_revision > current.recovery_revision);
        let other = sessions::Entity::find_by_id(other.id)
            .one(&db)
            .await
            .expect("read other session")
            .expect("other session");
        assert!(other.revoked_at.is_some());
        let proving = sessions::Entity::find_by_id(session_id)
            .one(&db)
            .await
            .expect("read proving session")
            .expect("proving session");
        assert!(proving.is_active_at(Utc::now()));
    }

    #[tokio::test]
    async fn logout_can_find_previous_rotated_token_without_crossing_tenant() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Logout rotation", "logout-rotation")
            .insert(&db)
            .await
            .expect("tenant");
        let user = users::ActiveModel::new(tenant.id, "logout-rotation@example.com", "hash")
            .insert(&db)
            .await
            .expect("user");
        let old_hash = hash_refresh_token("previous-logout-cookie");
        let session = rotated_session_fixture(
            &db,
            &user,
            old_hash.clone(),
            hash_refresh_token("new-active-cookie"),
            Utc::now(),
        )
        .await;

        let tx = db.begin().await.expect("transaction");
        assert!(
            AuthLifecycleService::find_refresh_session_for_update_in_tx(&tx, tenant.id, &old_hash)
                .await
                .expect("current-token query")
                .is_none()
        );
        assert!(
            AuthLifecycleService::find_previous_refresh_session_for_update_in_tx(
                &tx,
                Uuid::new_v4(),
                &old_hash,
            )
            .await
            .expect("other-tenant query")
            .is_none()
        );
        let selected = AuthLifecycleService::find_previous_refresh_session_for_update_in_tx(
            &tx, tenant.id, &old_hash,
        )
        .await
        .expect("previous-token lookup")
        .expect("previous token must resolve the active lineage");
        assert_eq!(selected.id, session.id);
        assert!(selected.is_active());

        let mut active: sessions::ActiveModel = selected.into();
        active.revoked_at = Set(Some(Utc::now().into()));
        active.update(&tx).await.expect("revoke locked session");
        tx.commit().await.expect("commit");

        let stored = sessions::Entity::find_by_id(session.id)
            .one(&db)
            .await
            .expect("read")
            .expect("session");
        assert!(!stored.is_active());
    }

    #[tokio::test]
    async fn refresh_rejects_expired_or_revoked_session() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Expired session tenant", "expired-session-tenant")
            .insert(&db)
            .await
            .expect("failed to create tenant");

        let password_hash = hash_password("Password123!").expect("failed to hash password");
        let user =
            users::ActiveModel::new(tenant.id, "expired-session@example.com", &password_hash)
                .insert(&db)
                .await
                .expect("failed to create user");

        let expired_token = "expired-refresh-token";
        let mut expired_session = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            hash_refresh_token(expired_token),
            Utc::now() - Duration::minutes(5),
            None,
            None,
        );
        expired_session.revoked_at = Set(Some(Utc::now().into()));
        expired_session
            .insert(&db)
            .await
            .expect("failed to create expired/revoked session");

        let config = test_auth_config("refresh-secret", 600, 3600);

        let result = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            expired_token,
            false,
            None,
            None,
        )
        .await;

        assert!(matches!(result, Err(AuthLifecycleError::SessionExpired)));
    }

    #[test]
    fn concurrent_refresh_conflict_maps_to_http_conflict() {
        assert!(matches!(
            Error::from(AuthLifecycleError::RefreshAlreadyRotated),
            Error::Conflict(_)
        ));
    }

    #[tokio::test]
    async fn identical_cookie_envelopes_recover_one_committed_successor() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Cookie recovery", "cookie-recovery")
            .insert(&db)
            .await
            .unwrap();
        let user = users::ActiveModel::new(tenant.id, "cookie@example.com", "hash")
            .insert(&db)
            .await
            .unwrap();
        let token = "a1".repeat(32);
        let cookie = rustok_auth::AuthRefreshCookie::new(&token, "b2".repeat(32)).unwrap();
        let session = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            hash_refresh_token(&token),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .unwrap();
        let config = test_auth_config("cookie-recovery-secret", 600, 3600);
        let proof = cookie.retry_key(tenant.id).unwrap();
        let (_, first) = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            cookie.token(),
            false,
            Some(&proof),
            Some(session.id),
        )
        .await
        .unwrap();
        let persisted = sessions::Entity::find_by_id(session.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let replay = rustok_auth::AuthRefreshCookie::parse(&cookie.cookie_value()).unwrap();
        let proof = replay.retry_key(tenant.id).unwrap();
        let (_, recovered) = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            replay.token(),
            false,
            Some(&proof),
            Some(session.id),
        )
        .await
        .unwrap();
        assert_eq!(first.refresh_token, recovered.refresh_token);
        let after = sessions::Entity::find_by_id(session.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(persisted.token_hash, after.token_hash);
        assert_eq!(persisted.expires_at, after.expires_at);
        assert_eq!(
            persisted.previous_token_revoked_at,
            after.previous_token_revoked_at
        );
    }

    #[tokio::test]
    async fn expected_lineage_refuses_foreign_current_and_historical_credentials_before_mutation() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Lineage tenant", "lineage-tenant")
            .insert(&db)
            .await
            .unwrap();
        let user = users::ActiveModel::new(tenant.id, "lineage@example.com", "hash")
            .insert(&db)
            .await
            .unwrap();
        let current = "a1".repeat(32);
        let previous = "b2".repeat(32);
        let expected = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            hash_refresh_token(&"c3".repeat(32)),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .unwrap();
        let actual = rotated_session_fixture(
            &db,
            &user,
            hash_refresh_token(&previous),
            hash_refresh_token(&current),
            Utc::now() - Duration::seconds(60),
        )
        .await;
        let config = test_auth_config("lineage-secret", 600, 3600);
        let runtime =
            ServerRuntimeContext::new(db.clone(), crate::common::RustokSettings::default());
        for token in [&current, &previous] {
            let result = AuthLifecycleService::refresh_with_config_db(
                &db,
                &config,
                tenant.id,
                token,
                false,
                None,
                Some(expected.id),
            )
            .await;
            assert!(matches!(
                result,
                Err(AuthLifecycleError::SessionLineageMismatch)
            ));
            let result = AuthLifecycleService::logout_by_refresh_token_runtime(
                &runtime,
                tenant.id,
                token,
                Some(expected.id),
            )
            .await;
            assert!(matches!(
                result,
                Err(AuthLifecycleError::SessionLineageMismatch)
            ));
        }
        for row in [&actual, &expected] {
            let after = sessions::Entity::find_by_id(row.id)
                .one(&db)
                .await
                .unwrap()
                .unwrap();
            assert!(after.is_active());
            assert_eq!(after.token_hash, row.token_hash);
            assert_eq!(after.expires_at, row.expires_at);
        }
        AuthLifecycleService::logout_by_refresh_token_runtime(
            &runtime,
            tenant.id,
            &previous,
            Some(actual.id),
        )
        .await
        .unwrap();
        let revoked = sessions::Entity::find_by_id(actual.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert!(revoked.revoked_at.is_some());
        for token in [&current, &previous] {
            assert!(matches!(
                AuthLifecycleService::logout_by_refresh_token_runtime(
                    &runtime,
                    tenant.id,
                    token,
                    Some(actual.id),
                )
                .await,
                Err(AuthLifecycleError::SessionExpired)
            ));
        }
        for (requested_tenant, token) in [
            (tenant.id, "not-a-lineage-credential"),
            (Uuid::new_v4(), current.as_str()),
        ] {
            assert!(matches!(
                AuthLifecycleService::logout_by_refresh_token_runtime(
                    &runtime,
                    requested_tenant,
                    token,
                    Some(actual.id),
                )
                .await,
                Err(AuthLifecycleError::SessionLineageMismatch)
            ));
        }
        let after_retry = sessions::Entity::find_by_id(actual.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(after_retry.revoked_at, revoked.revoked_at);
        assert_eq!(after_retry.token_hash, revoked.token_hash);

        let tx = db.begin().await.unwrap();
        assert!(
            AuthLifecycleService::find_session_by_id_for_update_in_tx(&tx, tenant.id, actual.id,)
                .await
                .unwrap()
                .is_none(),
            "active-only callers must not see revoked session records"
        );
        tx.rollback().await.unwrap();
    }

    #[tokio::test]
    async fn refresh_reuse_inside_grace_is_rejected_without_revoking_live_session() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Refresh grace tenant", "refresh-grace")
            .insert(&db)
            .await
            .expect("tenant");
        let user = users::ActiveModel::new(tenant.id, "refresh-grace@example.com", "hash")
            .insert(&db)
            .await
            .expect("user");
        let previous_token = "refresh-token-inside-grace";
        let current_token = "current-refresh-token-inside-grace";
        let session = rotated_session_fixture(
            &db,
            &user,
            hash_refresh_token(previous_token),
            hash_refresh_token(current_token),
            Utc::now() - Duration::seconds(5),
        )
        .await;
        let config = test_auth_config("refresh-grace-secret", 600, 3600);

        let result = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            previous_token,
            false,
            None,
            None,
        )
        .await;

        assert!(matches!(
            result,
            Err(AuthLifecycleError::RefreshAlreadyRotated)
        ));
        let stored = sessions::Entity::find_by_id(session.id)
            .one(&db)
            .await
            .expect("read session")
            .expect("session remains present");
        assert!(stored.is_active());
        assert_eq!(stored.token_hash, hash_refresh_token(current_token));
        assert_eq!(
            stored.previous_token_hash,
            Some(hash_refresh_token(previous_token))
        );
    }

    #[tokio::test]
    async fn refresh_reuse_after_grace_revokes_live_session_lineage() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Refresh reuse tenant", "refresh-reuse")
            .insert(&db)
            .await
            .expect("tenant");
        let user = users::ActiveModel::new(tenant.id, "refresh-reuse@example.com", "hash")
            .insert(&db)
            .await
            .expect("user");
        let previous_token = "refresh-token-after-grace";
        let current_token = "current-refresh-token-after-grace";
        let session = rotated_session_fixture(
            &db,
            &user,
            hash_refresh_token(previous_token),
            hash_refresh_token(current_token),
            Utc::now() - Duration::seconds(60),
        )
        .await;
        let config = test_auth_config("refresh-reuse-secret", 600, 3600);

        let result = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            previous_token,
            false,
            None,
            None,
        )
        .await;

        assert!(matches!(
            result,
            Err(AuthLifecycleError::InvalidRefreshToken)
        ));
        let stored = sessions::Entity::find_by_id(session.id)
            .one(&db)
            .await
            .expect("read session")
            .expect("session remains as revocation evidence");
        assert!(!stored.is_active());
        assert!(stored.revoked_at.is_some());
        assert!(stored.previous_token_hash.is_none());
        assert_eq!(stored.token_hash, hash_refresh_token(current_token));
        assert_eq!(stored.revoked_at, Some(stored.updated_at));
        assert_eq!(stored.last_used_at, session.last_used_at);
    }

    #[tokio::test]
    async fn refresh_reuse_revocation_failure_is_propagated_without_false_success() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant =
            tenants::ActiveModel::new("Refresh reuse failure tenant", "refresh-reuse-failure")
                .insert(&db)
                .await
                .expect("tenant");
        let user = users::ActiveModel::new(tenant.id, "refresh-reuse-failure@example.com", "hash")
            .insert(&db)
            .await
            .expect("user");
        let previous_token = "refresh-token-revocation-failure";
        let current_token = "current-refresh-token-revocation-failure";
        let session = rotated_session_fixture(
            &db,
            &user,
            hash_refresh_token(previous_token),
            hash_refresh_token(current_token),
            Utc::now() - Duration::seconds(60),
        )
        .await;

        let config = test_auth_config("refresh-reuse-failure-secret", 600, 3600);
        for trigger in [
            "CREATE TRIGGER fail_refresh_reuse_revocation BEFORE UPDATE ON sessions
             WHEN OLD.revoked_at IS NULL AND NEW.revoked_at IS NOT NULL
             BEGIN SELECT RAISE(ABORT, 'simulated refresh-reuse revocation failure'); END;",
            "CREATE TRIGGER fail_refresh_reuse_revocation BEFORE UPDATE ON sessions
             WHEN OLD.revoked_at IS NULL AND NEW.revoked_at IS NOT NULL
             BEGIN SELECT RAISE(IGNORE); END;",
            "CREATE TRIGGER fail_refresh_reuse_revocation AFTER UPDATE ON sessions
             WHEN OLD.revoked_at IS NULL AND NEW.revoked_at IS NOT NULL
             BEGIN UPDATE sessions SET user_agent = 'unexpected mutation'
                   WHERE id = NEW.id; END;",
        ] {
            db.execute_unprepared(trigger).await.expect("install fault");
            let result = AuthLifecycleService::refresh_with_config_db(
                &db,
                &config,
                tenant.id,
                previous_token,
                false,
                None,
                None,
            )
            .await;
            assert!(matches!(result, Err(AuthLifecycleError::Internal(_))));
            db.execute_unprepared("DROP TRIGGER fail_refresh_reuse_revocation")
                .await
                .expect("remove fault");
            let stored = sessions::Entity::find_by_id(session.id)
                .one(&db)
                .await
                .expect("read session")
                .expect("session");
            assert_eq!(stored, session, "failed replay revocation must roll back");
        }
        let result = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            previous_token,
            false,
            None,
            None,
        )
        .await;
        assert!(matches!(
            result,
            Err(AuthLifecycleError::InvalidRefreshToken)
        ));
        let stored = sessions::Entity::find_by_id(session.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert!(stored.revoked_at.is_some());
        assert!(stored.previous_token_hash.is_none());
        assert_eq!(stored.token_hash, session.token_hash);
    }

    #[tokio::test]
    async fn replay_of_an_older_generation_revokes_only_its_session() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("History tenant", "refresh-history")
            .insert(&db)
            .await
            .expect("tenant");
        let other = tenants::ActiveModel::new("Other tenant", "refresh-history-other")
            .insert(&db)
            .await
            .expect("other tenant");
        let user = users::ActiveModel::new(
            tenant.id,
            "history@example.com",
            &hash_password("Password123!").expect("hash"),
        )
        .insert(&db)
        .await
        .expect("user");
        let config = test_auth_config("refresh-history-secret", 600, 3600);
        let (_, first) = AuthLifecycleService::login_with_config(
            &ServerRuntimeContext::new(db.clone(), Default::default()),
            &config,
            tenant.id,
            &user.email,
            "Password123!",
            None,
            None,
            false,
        )
        .await
        .expect("login");
        let (_, second) = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            &first.refresh_token,
            false,
            None,
            None,
        )
        .await
        .expect("first rotation");
        let (_, third) = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            &second.refresh_token,
            false,
            None,
            None,
        )
        .await
        .expect("second rotation");

        let first_hash = hash_refresh_token(&first.refresh_token);
        let history = session_refresh_history::Entity::find_by_id(first_hash.clone())
            .one(&db)
            .await
            .expect("read history")
            .expect("first generation retained");
        let session_id = history.session_id;
        let mut aged: session_refresh_history::ActiveModel = history.into();
        aged.rotated_at = Set(Some((Utc::now() - Duration::seconds(60)).into()));
        age_history_fixture(&db, aged).await;

        let wrong_tenant = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            other.id,
            &first.refresh_token,
            false,
            None,
            None,
        )
        .await;
        assert!(matches!(
            wrong_tenant,
            Err(AuthLifecycleError::InvalidRefreshToken)
        ));
        let session = sessions::Entity::find_by_id(session_id)
            .one(&db)
            .await
            .expect("read session")
            .expect("session");
        assert!(session.is_active());
        assert_eq!(
            session.previous_token_hash,
            Some(hash_refresh_token(&second.refresh_token))
        );

        let replay = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            &first.refresh_token,
            false,
            None,
            None,
        )
        .await;
        assert!(matches!(
            replay,
            Err(AuthLifecycleError::InvalidRefreshToken)
        ));
        let session = sessions::Entity::find_by_id(session_id)
            .one(&db)
            .await
            .expect("read session")
            .expect("session");
        assert!(!session.is_active());
        assert_eq!(session.token_hash, hash_refresh_token(&third.refresh_token));

        sessions::Entity::delete_by_id(session_id)
            .exec(&db)
            .await
            .expect("purge session");
        assert!(
            session_refresh_history::Entity::find_by_id(first_hash)
                .one(&db)
                .await
                .expect("read history after purge")
                .is_none()
        );
    }

    #[tokio::test]
    async fn future_refresh_rotation_evidence_does_not_revoke_lineage() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Future rotation tenant", "future-rotation")
            .insert(&db)
            .await
            .unwrap();
        let user = users::ActiveModel::new(tenant.id, "future-rotation@example.com", "hash")
            .insert(&db)
            .await
            .unwrap();
        let current = "a1".repeat(32);
        let previous = "b2".repeat(32);
        let future = Utc::now() + Duration::minutes(1);
        let session = rotated_session_fixture(
            &db,
            &user,
            hash_refresh_token(&previous),
            hash_refresh_token(&current),
            future,
        )
        .await;
        let config = test_auth_config("future-rotation-secret", 600, 3600);
        let result = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            &previous,
            false,
            None,
            Some(session.id),
        )
        .await;
        assert!(matches!(result, Err(AuthLifecycleError::Internal(_))));
        let persisted = sessions::Entity::find_by_id(session.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(persisted.token_hash, session.token_hash);
        assert_eq!(persisted.previous_token_hash, session.previous_token_hash);
        assert!(persisted.revoked_at.is_none());
    }

    #[test]
    fn refresh_recovery_rechecks_the_exclusive_window_at_completion() {
        let rotated_at = Utc::now();
        let evidence = Some(rotated_at.fixed_offset());
        let cutoff = rotated_at + Duration::seconds(REFRESH_REUSE_GRACE_SECONDS);

        for now in [rotated_at, cutoff - Duration::nanoseconds(1)] {
            assert!(
                AuthLifecycleService::ensure_refresh_recovery_within_grace(evidence, now).is_ok()
            );
        }
        for now in [
            rotated_at - Duration::nanoseconds(1),
            cutoff,
            cutoff + Duration::seconds(1),
        ] {
            assert!(matches!(
                AuthLifecycleService::ensure_refresh_recovery_within_grace(evidence, now),
                Err(AuthLifecycleError::RefreshAlreadyRotated)
            ));
        }
        // A new operation has no recovery window to enforce.
        assert!(AuthLifecycleService::ensure_refresh_recovery_within_grace(None, cutoff).is_ok());
    }

    #[tokio::test]
    async fn refresh_retry_proof_recovers_both_cookie_outcomes_without_rotating_again() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Retry tenant", "refresh-retry")
            .insert(&db)
            .await
            .expect("tenant");
        let user = users::ActiveModel::new(
            tenant.id,
            "retry@example.com",
            &hash_password("Password123!").expect("hash"),
        )
        .insert(&db)
        .await
        .expect("user");
        let config = test_auth_config("refresh-retry-secret", 600, 3600);
        let (_, first) = AuthLifecycleService::login_with_config(
            &ServerRuntimeContext::new(db.clone(), Default::default()),
            &config,
            tenant.id,
            &user.email,
            "Password123!",
            None,
            None,
            false,
        )
        .await
        .expect("login");
        let proof_raw = "a1".repeat(32);
        let proof = rustok_auth::AuthRefreshRetryKey::from_header_values(
            [proof_raw.as_bytes()].into_iter(),
        )
        .unwrap()
        .unwrap();
        let wrong_raw = "b2".repeat(32);
        let wrong = rustok_auth::AuthRefreshRetryKey::from_header_values(
            [wrong_raw.as_bytes()].into_iter(),
        )
        .unwrap()
        .unwrap();
        let (_, rotated) = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            &first.refresh_token,
            false,
            Some(&proof),
            None,
        )
        .await
        .expect("rotate");
        let first_hash = hash_refresh_token(&first.refresh_token);
        let history = session_refresh_history::Entity::find_by_id(first_hash.clone())
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let session_id = history.session_id;
        let before = sessions::Entity::find_by_id(session_id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        for wrong_proof in [None, Some(&wrong)] {
            let result = AuthLifecycleService::refresh_with_config_db(
                &db,
                &config,
                tenant.id,
                &first.refresh_token,
                false,
                wrong_proof,
                None,
            )
            .await;
            assert!(matches!(
                result,
                Err(AuthLifecycleError::RefreshAlreadyRotated)
            ));
        }
        for presented in [&first.refresh_token, &rotated.refresh_token] {
            let (_, recovered) = AuthLifecycleService::refresh_with_config_db(
                &db,
                &config,
                tenant.id,
                presented,
                false,
                Some(&proof),
                None,
            )
            .await
            .expect("recover committed rotation");
            assert_eq!(recovered.refresh_token, rotated.refresh_token);
            assert!(recovered.refresh_expires_in <= rotated.refresh_expires_in);
        }
        let after = sessions::Entity::find_by_id(session_id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(before.token_hash, after.token_hash);
        assert_eq!(before.expires_at, after.expires_at);
        assert_eq!(before.last_used_at, history.rotated_at);
        assert_eq!(Some(before.updated_at), history.rotated_at);
        assert_eq!(
            before, after,
            "recovery must not mutate persisted session metadata"
        );
        assert_eq!(
            before.previous_token_revoked_at,
            after.previous_token_revoked_at
        );
        assert_eq!(
            session_refresh_history::Entity::find()
                .filter(session_refresh_history::Column::SessionId.eq(session_id))
                .count(&db)
                .await
                .unwrap(),
            1
        );

        let (_, next) = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            &rotated.refresh_token,
            false,
            Some(&wrong),
            None,
        )
        .await
        .expect("new operation");
        for (presented, key) in [
            (&next.refresh_token, &proof),
            (&first.refresh_token, &wrong),
        ] {
            let result = AuthLifecycleService::refresh_with_config_db(
                &db,
                &config,
                tenant.id,
                presented,
                false,
                Some(key),
                None,
            )
            .await;
            assert!(matches!(
                result,
                Err(AuthLifecycleError::RefreshAlreadyRotated)
            ));
        }
        let mut aged: session_refresh_history::ActiveModel = history.into();
        aged.rotated_at = Set(Some((Utc::now() - Duration::seconds(60)).into()));
        age_history_fixture(&db, aged).await;
        // The current credential and its used proof must conflict outside
        // grace without revoking the lineage. Age its own history evidence.
        let second_hash = hash_refresh_token(&rotated.refresh_token);
        let mut second_history: session_refresh_history::ActiveModel =
            session_refresh_history::Entity::find_by_id(second_hash)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .into();
        second_history.rotated_at = Set(Some((Utc::now() - Duration::seconds(60)).into()));
        age_history_fixture(&db, second_history).await;
        let result = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            &next.refresh_token,
            false,
            Some(&wrong),
            None,
        )
        .await;
        assert!(matches!(
            result,
            Err(AuthLifecycleError::RefreshAlreadyRotated)
        ));
        let live = sessions::Entity::find_by_id(session_id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert!(live.is_active());
        let result = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            &first.refresh_token,
            false,
            Some(&proof),
            None,
        )
        .await;
        assert!(matches!(
            result,
            Err(AuthLifecycleError::InvalidRefreshToken)
        ));
        let after = sessions::Entity::find_by_id(session_id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert!(!after.is_active());
    }

    #[tokio::test]
    async fn refresh_rejects_unknown_refresh_token() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Unknown refresh tenant", "unknown-refresh-tenant")
            .insert(&db)
            .await
            .expect("failed to create tenant");

        let config = test_auth_config("refresh-secret", 600, 3600);

        let result = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            "unknown-refresh-token",
            false,
            None,
            None,
        )
        .await;

        assert!(matches!(
            result,
            Err(AuthLifecycleError::InvalidRefreshToken)
        ));
    }

    #[tokio::test]
    async fn refresh_never_issues_token_for_user_from_other_tenant() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant_a = tenants::ActiveModel::new("Refresh Tenant A", "refresh-boundary-a")
            .insert(&db)
            .await
            .expect("create tenant A");
        let tenant_b = tenants::ActiveModel::new("Refresh Tenant B", "refresh-boundary-b")
            .insert(&db)
            .await
            .expect("create tenant B");
        let user_b = users::ActiveModel::new(tenant_b.id, "refresh-boundary@example.com", "hash")
            .insert(&db)
            .await
            .expect("create tenant B user");

        let refresh_token = "cross-tenant-refresh-token";
        assert!(
            sessions::ActiveModel::new(
                tenant_a.id,
                user_b.id,
                hash_refresh_token(refresh_token),
                Utc::now() + Duration::hours(1),
                None,
                None,
            )
            .insert(&db)
            .await
            .is_err(),
            "the database must reject a mismatched session"
        );

        let config = test_auth_config("refresh-boundary-secret", 600, 3600);
        let result = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant_a.id,
            refresh_token,
            false,
            None,
            None,
        )
        .await;

        assert!(
            matches!(result, Err(AuthLifecycleError::InvalidRefreshToken)),
            "a refresh session must never authorize a user from another tenant"
        );
    }

    #[tokio::test]
    async fn refresh_rejects_inactive_user() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant =
            tenants::ActiveModel::new("Refresh inactive tenant", "refresh-inactive-tenant")
                .insert(&db)
                .await
                .expect("failed to create tenant");

        let password_hash = hash_password("Password123!").expect("failed to hash password");
        let mut user =
            users::ActiveModel::new(tenant.id, "refresh-inactive@example.com", &password_hash);
        user.status = Set(UserStatus::Inactive);
        let user = user
            .insert(&db)
            .await
            .expect("failed to create inactive user");

        let refresh_token = "inactive-user-refresh-token";
        sessions::ActiveModel::new(
            tenant.id,
            user.id,
            hash_refresh_token(refresh_token),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("failed to create active session for inactive user");

        let config = test_auth_config("refresh-secret", 600, 3600);

        let result = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            refresh_token,
            false,
            None,
            None,
        )
        .await;

        assert!(matches!(result, Err(AuthLifecycleError::UserInactive)));
    }

    #[test]
    fn confirm_password_reset_rejects_invalid_token_payload() {
        let config = test_auth_config("reset-secret", 3600, 7200);

        let err = crate::auth::decode_password_reset_token(&config, "not-a-jwt")
            .expect_err("invalid token payload must be rejected");

        assert!(matches!(err, crate::error::Error::Unauthorized(_)));
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_AUTH_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_session_and_history_relation_admission_does_not_wait() {
        let db = sea_orm::Database::connect(
            std::env::var("RUSTOK_AUTH_TEST_DATABASE_URL").expect("PostgreSQL test URL"),
        )
        .await
        .expect("connect");
        assert_eq!(
            db.get_database_backend(),
            sea_orm::DatabaseBackend::Postgres
        );
        let schema = format!("auth_refresh_relation_{}", Uuid::new_v4().simple());
        db.execute_unprepared(&format!(
            "CREATE SCHEMA {schema};
             CREATE TABLE {schema}.sessions (
                id UUID PRIMARY KEY, tenant_id UUID NOT NULL, user_id UUID NOT NULL,
                token_hash TEXT NOT NULL, ip_address TEXT, user_agent TEXT,
                last_used_at TIMESTAMPTZ, expires_at TIMESTAMPTZ NOT NULL,
                revoked_at TIMESTAMPTZ, previous_token_hash TEXT,
                previous_token_revoked_at TIMESTAMPTZ, absolute_expires_at TIMESTAMPTZ,
                created_at TIMESTAMPTZ NOT NULL, updated_at TIMESTAMPTZ NOT NULL
             );
             CREATE TABLE {schema}.session_refresh_history (token_hash TEXT PRIMARY KEY)"
        ))
        .await
        .expect("fixture schema");

        let blocker = db.begin().await.expect("blocker");
        blocker
            .execute_unprepared(&format!(
                "SET LOCAL search_path TO {schema}; LOCK TABLE sessions IN SHARE MODE; \
             LOCK TABLE session_refresh_history IN SHARE MODE"
            ))
            .await
            .expect("maintenance relation locks");

        let session_tx = db.begin().await.expect("session transaction");
        session_tx
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .expect("search path");
        let denied = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            AuthLifecycleService::find_session_record_for_update_in_tx(
                &session_tx,
                Uuid::new_v4(),
                Uuid::new_v4(),
                true,
            ),
        )
        .await
        .expect("session admission must not wait")
        .unwrap_err();
        let AuthLifecycleError::Internal(Error::Database(error)) = denied else {
            panic!("session relation contention must return a database conflict");
        };
        assert_eq!(
            rustok_core::resilience::retry::PostgresTransactionConflict::classify(
                sea_orm::DatabaseBackend::Postgres,
                &error,
            ),
            Some(rustok_core::resilience::retry::PostgresTransactionConflict::LockUnavailable),
        );
        session_tx
            .rollback()
            .await
            .expect("rollback denied session");

        // A read-only proving session is compatible with SHARE, but password
        // and mailbox replacement must reserve UPDATE's stronger mode before
        // reading time or locking the proving row. This fixture intentionally
        // has no application-clock table: the typed conflict must occur first.
        let proof_read = db.begin().await.expect("proof read");
        proof_read
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .expect("search path");
        AuthLifecycleService::reserve_proving_session_relation(
            &proof_read,
            ProvingSessionUse::ReadOnly,
        )
        .await
        .expect("read-only proof is compatible with SHARE");
        proof_read
            .rollback()
            .await
            .expect("release read-only proof");

        let proof_write = db.begin().await.expect("proof write");
        proof_write
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .expect("search path");
        let denied = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            AuthLifecycleService::find_current_session_for_password_change_in_tx(
                &proof_write,
                Uuid::new_v4(),
                Uuid::new_v4(),
                Uuid::new_v4(),
                ProvingSessionUse::RevokeSessions,
            ),
        )
        .await
        .expect("proving session write admission must not wait")
        .unwrap_err();
        let AuthLifecycleError::Internal(Error::Database(error)) = denied else {
            panic!("proving session relation contention must return a database conflict");
        };
        assert_eq!(
            rustok_core::resilience::retry::PostgresTransactionConflict::classify(
                sea_orm::DatabaseBackend::Postgres,
                &error,
            ),
            Some(rustok_core::resilience::retry::PostgresTransactionConflict::LockUnavailable),
        );
        proof_write.rollback().await.expect("rollback denied proof");

        let history_tx = db.begin().await.expect("history transaction");
        history_tx
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .expect("search path");
        AuthLifecycleService::reserve_refresh_history_relation(&history_tx, false)
            .await
            .expect("history read is compatible with SHARE");
        let denied = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            AuthLifecycleService::reserve_refresh_history_relation(&history_tx, true),
        )
        .await
        .expect("history write admission must not wait")
        .unwrap_err();
        let AuthLifecycleError::Internal(Error::Database(error)) = denied else {
            panic!("history relation contention must return a database conflict");
        };
        assert_eq!(
            rustok_core::resilience::retry::PostgresTransactionConflict::classify(
                sea_orm::DatabaseBackend::Postgres,
                &error,
            ),
            Some(rustok_core::resilience::retry::PostgresTransactionConflict::LockUnavailable),
        );
        history_tx
            .rollback()
            .await
            .expect("rollback denied history");
        blocker.rollback().await.expect("release maintenance locks");

        let available = db.begin().await.expect("fresh transaction");
        available
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .expect("search path");
        assert!(
            AuthLifecycleService::find_session_record_for_update_in_tx(
                &available,
                Uuid::new_v4(),
                Uuid::new_v4(),
                true,
            )
            .await
            .expect("fresh transaction can query sessions")
            .is_none()
        );
        AuthLifecycleService::reserve_refresh_history_relation(&available, true)
            .await
            .expect("fresh transaction can reserve history write");
        available.rollback().await.expect("release");
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .expect("cleanup");
    }

    #[tokio::test]
    async fn refresh_rotation_rejects_changed_row_and_rolls_back_history() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Rotation settlement", "rotation-settlement")
            .insert(&db)
            .await
            .unwrap();
        let user = users::ActiveModel::new(tenant.id, "rotation-settlement@example.com", "hash")
            .insert(&db)
            .await
            .unwrap();
        let raw_token = "rotation-settlement-token";
        let digest = hash_refresh_token(raw_token);
        let original = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            digest.clone(),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .unwrap();
        let config = test_auth_config("rotation-settlement-secret", 600, 3600);
        let key = "a3".repeat(32);
        let proof =
            rustok_auth::AuthRefreshRetryKey::from_header_values([key.as_bytes()].into_iter())
                .unwrap()
                .unwrap();

        // The trigger leaves a structurally valid but unexpected row.
        // Checking only UPDATE RETURNING or the response deadline misses it.
        db.execute_unprepared(
            "CREATE TRIGGER rotation_settlement_fault AFTER UPDATE ON sessions
             WHEN NEW.token_hash IS NOT OLD.token_hash
             BEGIN UPDATE sessions SET user_agent = 'unexpected mutation'
                   WHERE id = NEW.id; END;",
        )
        .await
        .unwrap();
        let failed = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            raw_token,
            false,
            Some(&proof),
            Some(original.id),
        )
        .await;
        assert!(matches!(failed, Err(AuthLifecycleError::Internal(_))));
        db.execute_unprepared("DROP TRIGGER rotation_settlement_fault")
            .await
            .unwrap();
        assert_eq!(
            sessions::Entity::find_by_id(original.id)
                .one(&db)
                .await
                .unwrap(),
            Some(original.clone()),
        );
        assert!(
            session_refresh_history::Entity::find_by_id(digest.clone())
                .one(&db)
                .await
                .unwrap()
                .is_none()
        );

        // Reusing the same proof after a rollback must not collide with
        // a digest witness or history row left by the failed transaction.
        let (_, tokens) = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            raw_token,
            false,
            Some(&proof),
            Some(original.id),
        )
        .await
        .expect("rotate after rollback");
        let persisted = sessions::Entity::find_by_id(original.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let history = session_refresh_history::Entity::find_by_id(digest)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            persisted.token_hash,
            hash_refresh_token(&tokens.refresh_token)
        );
        assert_eq!(persisted.previous_token_revoked_at, history.rotated_at);
        assert_eq!(persisted.absolute_expires_at, original.absolute_expires_at);
        assert_eq!(persisted.user_agent, original.user_agent);
        let (_, recovered) = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            raw_token,
            false,
            Some(&proof),
            Some(original.id),
        )
        .await
        .expect("recover committed successor");
        assert_eq!(recovered.refresh_token, tokens.refresh_token);
        assert_eq!(
            sessions::Entity::find_by_id(original.id)
                .one(&db)
                .await
                .unwrap(),
            Some(persisted),
        );
    }

    #[tokio::test]
    async fn refresh_acquires_user_fence_before_session_rotation() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Fence tenant", "refresh-user-fence")
            .insert(&db)
            .await
            .expect("tenant");
        let user = users::ActiveModel::new(tenant.id, "fence@example.com", "hash")
            .insert(&db)
            .await
            .expect("user");
        let raw_token = "refresh-user-fence-token";
        let digest = hash_refresh_token(raw_token);
        let session = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            digest.clone(),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("session");

        db.execute_unprepared("CREATE TABLE refresh_fence_probe (seen INTEGER NOT NULL)")
            .await
            .expect("create probe");
        db.execute_unprepared(
            "CREATE TRIGGER record_refresh_user_fence AFTER UPDATE ON users \
             BEGIN INSERT INTO refresh_fence_probe VALUES (1); END;",
        )
        .await
        .expect("record user fence");
        db.execute_unprepared(
            "CREATE TRIGGER require_refresh_user_fence BEFORE UPDATE ON sessions \
             WHEN NOT EXISTS (SELECT 1 FROM refresh_fence_probe) \
             BEGIN SELECT RAISE(ABORT, 'session locked before user'); END;",
        )
        .await
        .expect("require user fence");
        let config = test_auth_config("refresh-user-fence", 600, 3600);
        let (_, tokens) = AuthLifecycleService::refresh_with_config_db(
            &db, &config, tenant.id, raw_token, false, None, None,
        )
        .await
        .expect("user fence precedes session lock");
        let persisted = sessions::Entity::find_by_id(session.id)
            .one(&db)
            .await
            .expect("read")
            .expect("session");
        assert_eq!(
            persisted.token_hash,
            hash_refresh_token(&tokens.refresh_token)
        );
        assert_eq!(persisted.previous_token_hash, Some(digest));
    }

    #[tokio::test]
    async fn revoked_current_session_cannot_revoke_remaining_sessions() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Stale tenant", "stale-bulk-revoke")
            .insert(&db)
            .await
            .expect("tenant");
        let user = users::ActiveModel::new(tenant.id, "stale@example.com", "hash")
            .insert(&db)
            .await
            .expect("user");
        let mut stale = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "stale-token".to_string(),
            Utc::now() + Duration::hours(1),
            None,
            None,
        );
        stale.revoked_at = Set(Some(Utc::now().into()));
        let stale = stale.insert(&db).await.expect("revoked session");
        let other = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "other-token".to_string(),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("active session");

        let result = AuthLifecycleService::revoke_admitted_sessions_db(
            &db,
            tenant.id,
            user.id,
            revocation_authority(&user, stale.id),
            None,
        )
        .await;
        assert!(matches!(result, Err(AuthLifecycleError::SessionExpired)));
        let persisted = sessions::Entity::find_by_id(other.id)
            .one(&db)
            .await
            .expect("read")
            .expect("session");
        assert!(persisted.is_active());
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_AUTH_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_bulk_session_revocation_rejects_busy_rows_and_tables() {
        use sea_orm::{Database, DatabaseBackend};
        use std::time::Duration as StdDuration;

        let db = Database::connect(std::env::var("RUSTOK_AUTH_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DatabaseBackend::Postgres);
        let schema = format!("auth_session_bulk_{}", Uuid::new_v4().simple());
        let tenant = Uuid::new_v4();
        let user = Uuid::new_v4();
        let other_user = Uuid::new_v4();
        let target = Uuid::new_v4();
        let excluded = Uuid::new_v4();
        let unrelated = Uuid::new_v4();
        let transition_at = chrono::DateTime::<Utc>::from_timestamp(1_800_000_000, 0).unwrap();
        db.execute_unprepared(&format!(
            "CREATE SCHEMA {schema};
             CREATE TABLE {schema}.sessions (
                 id UUID PRIMARY KEY, tenant_id UUID NOT NULL, user_id UUID NOT NULL,
                 revoked_at TIMESTAMPTZ, updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                 token_hash TEXT NOT NULL DEFAULT 'fixture', ip_address TEXT, user_agent TEXT,
                 last_used_at TIMESTAMPTZ, expires_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                 previous_token_hash TEXT, previous_token_revoked_at TIMESTAMPTZ,
                 absolute_expires_at TIMESTAMPTZ, created_at TIMESTAMPTZ NOT NULL DEFAULT now());
             INSERT INTO {schema}.sessions (id, tenant_id, user_id, revoked_at) VALUES
                 ('{target}', '{tenant}', '{user}', NULL),
                 ('{excluded}', '{tenant}', '{user}', NULL),
                 ('{unrelated}', '{tenant}', '{other_user}', NULL)"
        ))
        .await
        .unwrap();

        db.execute_unprepared(&format!(
            "ALTER TABLE {schema}.sessions ENABLE ROW LEVEL SECURITY;
             ALTER TABLE {schema}.sessions FORCE ROW LEVEL SECURITY;
             CREATE POLICY hidden_session ON {schema}.sessions USING (id <> '{target}')"
        ))
        .await
        .unwrap();
        let active = db
            .query_one_raw(sea_orm::Statement::from_string(
                DatabaseBackend::Postgres,
                format!("SELECT row_security_active('{schema}.sessions'::regclass) AS active"),
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get::<bool>("", "active")
            .unwrap();
        if active {
            let writer = db.begin().await.unwrap();
            writer
                .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
                .await
                .unwrap();
            assert!(
                AuthLifecycleService::revoke_user_sessions_db_with_connection(
                    &writer,
                    tenant,
                    user,
                    Some(excluded),
                    transition_at,
                )
                .await
                .is_err()
            );
            writer.rollback().await.unwrap();
        }
        db.execute_unprepared(&format!(
            "ALTER TABLE {schema}.sessions DISABLE ROW LEVEL SECURITY;
             DROP POLICY hidden_session ON {schema}.sessions"
        ))
        .await
        .unwrap();

        for lock in [
            format!("SELECT id FROM {schema}.sessions WHERE id = '{target}' FOR UPDATE"),
            format!("LOCK TABLE {schema}.sessions IN SHARE MODE"),
        ] {
            let holder = db.begin().await.unwrap();
            holder.execute_unprepared(&lock).await.unwrap();
            let writer = db.begin().await.unwrap();
            writer
                .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
                .await
                .unwrap();
            let error = tokio::time::timeout(
                StdDuration::from_secs(3),
                AuthLifecycleService::revoke_user_sessions_db_with_connection(
                    &writer,
                    tenant,
                    user,
                    Some(excluded),
                    transition_at,
                ),
            )
            .await
            .expect("late session fence must not wait")
            .unwrap_err();
            let AuthLifecycleError::Internal(Error::Database(error)) = error else {
                panic!("expected typed database contention");
            };
            assert_eq!(
                rustok_core::resilience::retry::PostgresTransactionConflict::classify(
                    DatabaseBackend::Postgres,
                    &error,
                ),
                Some(rustok_core::resilience::retry::PostgresTransactionConflict::LockUnavailable),
            );
            writer.rollback().await.unwrap();
            holder.rollback().await.unwrap();
        }

        let holder = db.begin().await.unwrap();
        holder.execute_unprepared(&format!(
            "SELECT id FROM {schema}.sessions WHERE id IN ('{excluded}', '{unrelated}') FOR UPDATE"
        )).await.unwrap();
        let writer = db.begin().await.unwrap();
        writer
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        assert_eq!(
            AuthLifecycleService::revoke_user_sessions_db_with_connection(
                &writer,
                tenant,
                user,
                Some(excluded),
                transition_at,
            )
            .await
            .unwrap()
            .count(),
            1
        );
        writer.commit().await.unwrap();
        holder.rollback().await.unwrap();

        let retry = db.begin().await.unwrap();
        retry
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        assert_eq!(
            AuthLifecycleService::revoke_user_sessions_db_with_connection(
                &retry,
                tenant,
                user,
                Some(excluded),
                transition_at,
            )
            .await
            .unwrap()
            .count(),
            0
        );
        retry.rollback().await.unwrap();
        let row = db
            .query_one_raw(sea_orm::Statement::from_string(
                DatabaseBackend::Postgres,
                format!(
                    "SELECT COUNT(*) AS remaining FROM {schema}.sessions WHERE revoked_at IS NULL"
                ),
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<i64>("", "remaining").unwrap(), 2);
        let persisted = db
            .query_one_raw(sea_orm::Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                format!("SELECT revoked_at, updated_at FROM {schema}.sessions WHERE id = $1"),
                [target.into()],
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            persisted
                .try_get::<chrono::DateTime<Utc>>("", "revoked_at")
                .unwrap(),
            transition_at
        );
        assert_eq!(
            persisted
                .try_get::<chrono::DateTime<Utc>>("", "updated_at")
                .unwrap(),
            transition_at
        );
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn revoke_user_sessions_repeat_call_is_idempotent() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Tenant Revoke", "tenant-revoke-repeat")
            .insert(&db)
            .await
            .expect("failed to create tenant");

        let user = users::ActiveModel::new(tenant.id, "revoke-repeat@example.com", "hash")
            .insert(&db)
            .await
            .expect("failed to create user");

        let now = Utc::now();
        sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "revoke-repeat-token-1".to_string(),
            now + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("failed to create first session");
        sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "revoke-repeat-token-2".to_string(),
            now + Duration::hours(2),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("failed to create second session");

        db.execute_unprepared(
            "CREATE TRIGGER suppress_bulk_revocation BEFORE UPDATE OF revoked_at ON sessions
             BEGIN SELECT RAISE(IGNORE); END",
        )
        .await
        .unwrap();
        let tx = db.begin().await.unwrap();
        assert!(
            AuthLifecycleService::revoke_user_sessions_db_with_connection(
                &tx, tenant.id, user.id, None, now,
            )
            .await
            .is_err()
        );
        tx.rollback().await.unwrap();
        db.execute_unprepared("DROP TRIGGER suppress_bulk_revocation")
            .await
            .unwrap();
        let first = AuthLifecycleService::revoke_user_sessions_db(&db, tenant.id, user.id)
            .await
            .expect("first revoke should succeed");
        let read_sessions = || {
            use sea_orm::QueryOrder;

            sessions::Entity::find()
                .filter(sessions::Column::TenantId.eq(tenant.id))
                .filter(sessions::Column::UserId.eq(user.id))
                .order_by_asc(sessions::Column::Id)
        };
        let revoked = read_sessions().all(&db).await.expect("revoked sessions");
        assert_eq!(revoked.len(), 2);
        for session in &revoked {
            assert_eq!(session.revoked_at, Some(session.updated_at));
        }
        let second = AuthLifecycleService::revoke_user_sessions_db(&db, tenant.id, user.id)
            .await
            .expect("second revoke should succeed");

        assert_eq!(first, 2);
        assert_eq!(second, 0);
        assert_eq!(
            read_sessions().all(&db).await.expect("unchanged sessions"),
            revoked
        );
    }

    #[tokio::test]
    #[serial]
    async fn revoke_user_sessions_is_strictly_scoped_by_tenant_and_user() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant_a = tenants::ActiveModel::new("Tenant A", "tenant-a-revoke")
            .insert(&db)
            .await
            .expect("failed to create tenant A");
        let tenant_b = tenants::ActiveModel::new("Tenant B", "tenant-b-revoke")
            .insert(&db)
            .await
            .expect("failed to create tenant B");

        let user_a = users::ActiveModel::new(tenant_a.id, "user-a@example.com", "hash-a")
            .insert(&db)
            .await
            .expect("failed to create user A");
        let user_b = users::ActiveModel::new(tenant_b.id, "user-b@example.com", "hash-b")
            .insert(&db)
            .await
            .expect("failed to create user B");

        let now = Utc::now();
        sessions::ActiveModel::new(
            tenant_a.id,
            user_a.id,
            "tenant-a-token".to_string(),
            now + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("failed to create tenant A session");
        sessions::ActiveModel::new(
            tenant_b.id,
            user_b.id,
            "tenant-b-token".to_string(),
            now + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("failed to create tenant B session");

        let revoked_for_a =
            AuthLifecycleService::revoke_user_sessions_db(&db, tenant_a.id, user_a.id)
                .await
                .expect("revoke for tenant A should succeed");

        assert_eq!(revoked_for_a, 1);

        let tenant_a_active_sessions = sessions::Entity::find()
            .filter(sessions::Column::TenantId.eq(tenant_a.id))
            .filter(sessions::Column::UserId.eq(user_a.id))
            .filter(sessions::Column::RevokedAt.is_null())
            .count(&db)
            .await
            .expect("failed to query tenant A active sessions");
        assert_eq!(tenant_a_active_sessions, 0);

        let tenant_b_active_sessions = sessions::Entity::find()
            .filter(sessions::Column::TenantId.eq(tenant_b.id))
            .filter(sessions::Column::UserId.eq(user_b.id))
            .filter(sessions::Column::RevokedAt.is_null())
            .count(&db)
            .await
            .expect("failed to query tenant B active sessions");
        assert_eq!(tenant_b_active_sessions, 1);
    }

    #[tokio::test]
    async fn bulk_revocation_rejects_changed_targets_and_preserved_session() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Bulk settlement", "bulk-settlement")
            .insert(&db)
            .await
            .unwrap();
        let user = users::ActiveModel::new(tenant.id, "bulk-settlement@example.com", "hash")
            .insert(&db)
            .await
            .unwrap();
        let keep = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "bulk-keep".into(),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .unwrap();
        let target = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "bulk-target".into(),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .unwrap();
        for effect in [
            "UPDATE sessions SET user_agent = 'unexpected' WHERE token_hash = 'bulk-target'",
            "UPDATE sessions SET user_agent = 'unexpected' WHERE token_hash = 'bulk-keep'",
            "DELETE FROM sessions WHERE token_hash = 'bulk-target'",
        ] {
            db.execute_unprepared(&format!(
                "CREATE TRIGGER bulk_settlement_fault AFTER UPDATE OF revoked_at ON sessions
                 WHEN OLD.token_hash = 'bulk-target' AND NEW.revoked_at IS NOT NULL
                 BEGIN {effect}; END;"
            ))
            .await
            .unwrap();
            let result = AuthLifecycleService::revoke_admitted_sessions_db(
                &db,
                tenant.id,
                user.id,
                revocation_authority(&user, keep.id),
                None,
            )
            .await;
            assert!(matches!(result, Err(AuthLifecycleError::Internal(_))));
            db.execute_unprepared("DROP TRIGGER bulk_settlement_fault")
                .await
                .unwrap();
            for row in [&keep, &target] {
                assert_eq!(
                    sessions::Entity::find_by_id(row.id)
                        .one(&db)
                        .await
                        .unwrap()
                        .as_ref(),
                    Some(row),
                );
            }
        }
        let count = AuthLifecycleService::revoke_admitted_sessions_db(
            &db,
            tenant.id,
            user.id,
            revocation_authority(&user, keep.id),
            None,
        )
        .await
        .unwrap();
        assert_eq!(count, 1);
        assert_eq!(
            sessions::Entity::find_by_id(keep.id)
                .one(&db)
                .await
                .unwrap(),
            Some(keep)
        );
        assert!(
            sessions::Entity::find_by_id(target.id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .revoked_at
                .is_some()
        );
    }

    #[tokio::test]
    async fn password_change_rolls_back_if_event_changes_preserved_session() {
        use rustok_outbox::entity as sys_events;
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Password settlement", "password-settlement")
            .insert(&db)
            .await
            .unwrap();
        let hash = hash_password("Password123!").unwrap();
        let user = users::ActiveModel::new(tenant.id, "password-settlement@example.com", &hash)
            .insert(&db)
            .await
            .unwrap();
        let keep = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "password-keep".into(),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .unwrap();
        let target = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "password-target".into(),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .unwrap();
        let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
        let before = sys_events::Entity::find()
            .filter(sys_events::Column::TenantId.eq(tenant.id))
            .count(&db)
            .await
            .unwrap();
        db.execute_unprepared(
            "CREATE TRIGGER password_settlement_fault AFTER INSERT ON sys_events
             BEGIN UPDATE sessions SET user_agent = 'unexpected'
                   WHERE token_hash = 'password-keep'; END;",
        )
        .await
        .unwrap();
        let result = AuthLifecycleService::change_password_db(
            &ctx,
            tenant.id,
            user.id,
            revocation_authority(&user, keep.id),
            "Password123!",
            "NewPassword456!",
            rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
        )
        .await;
        assert!(matches!(result, Err(AuthLifecycleError::Internal(_))));
        let retained = users::Entity::find_by_id(user.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(retained.password_hash, user.password_hash);
        assert_eq!(retained.recovery_revision, user.recovery_revision);
        for row in [&keep, &target] {
            assert_eq!(
                sessions::Entity::find_by_id(row.id)
                    .one(&db)
                    .await
                    .unwrap()
                    .as_ref(),
                Some(row)
            );
        }
        assert_eq!(
            sys_events::Entity::find()
                .filter(sys_events::Column::TenantId.eq(tenant.id))
                .count(&db)
                .await
                .unwrap(),
            before
        );
        db.execute_unprepared("DROP TRIGGER password_settlement_fault")
            .await
            .unwrap();
        AuthLifecycleService::change_password_db(
            &ctx,
            tenant.id,
            user.id,
            revocation_authority(&user, keep.id),
            "Password123!",
            "NewPassword456!",
            rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
        )
        .await
        .expect("password change after fault remediation");
        assert_eq!(
            sessions::Entity::find_by_id(keep.id)
                .one(&db)
                .await
                .unwrap(),
            Some(keep)
        );
        assert!(
            sessions::Entity::find_by_id(target.id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .revoked_at
                .is_some()
        );
    }

    #[tokio::test]
    async fn revoke_user_sessions_with_except_session_id_keeps_only_requested_session_active() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Except Session Tenant", "except-session-tenant")
            .insert(&db)
            .await
            .expect("failed to create tenant");

        let user = users::ActiveModel::new(tenant.id, "user@example.com", "hash")
            .insert(&db)
            .await
            .expect("failed to create user");

        let now = Utc::now();
        let keep_session = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "keep-token".to_string(),
            now + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("failed to create keep session");

        sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "revoke-token".to_string(),
            now + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("failed to create revoke session");

        let revoked = AuthLifecycleService::revoke_admitted_sessions_db(
            &db,
            tenant.id,
            user.id,
            revocation_authority(&user, keep_session.id),
            None,
        )
        .await
        .expect("revoke_user_sessions should succeed");

        assert_eq!(revoked, 1);

        let active_sessions = sessions::Entity::find()
            .filter(sessions::Column::TenantId.eq(tenant.id))
            .filter(sessions::Column::UserId.eq(user.id))
            .filter(sessions::Column::RevokedAt.is_null())
            .all(&db)
            .await
            .expect("failed to query active sessions");

        assert_eq!(active_sessions.len(), 1);
        assert_eq!(active_sessions[0].id, keep_session.id);
    }

    #[tokio::test]
    async fn create_user_scopes_duplicate_email_check_per_tenant() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant_a = tenants::ActiveModel::new("Tenant A", "tenant-a-scope")
            .insert(&db)
            .await
            .expect("failed to create tenant A");
        let tenant_b = tenants::ActiveModel::new("Tenant B", "tenant-b-scope")
            .insert(&db)
            .await
            .expect("failed to create tenant B");

        AuthLifecycleService::create_user_db(
            &db,
            tenant_a.id,
            "shared@example.com",
            "Password123!",
            Some("Tenant A User".to_string()),
            rustok_core::UserRole::Customer,
            None,
            rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
        )
        .await
        .expect("create_user in tenant A should succeed");

        AuthLifecycleService::create_user_db(
            &db,
            tenant_b.id,
            "shared@example.com",
            "Password123!",
            Some("Tenant B User".to_string()),
            rustok_core::UserRole::Manager,
            None,
            rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
        )
        .await
        .expect("same email in another tenant should be allowed");

        let tenant_a_users = users::Entity::find()
            .filter(users::Column::TenantId.eq(tenant_a.id))
            .filter(users::Column::Email.eq("shared@example.com"))
            .count(&db)
            .await
            .expect("failed to query users in tenant A");
        assert_eq!(tenant_a_users, 1);

        let tenant_b_users = users::Entity::find()
            .filter(users::Column::TenantId.eq(tenant_b.id))
            .filter(users::Column::Email.eq("shared@example.com"))
            .count(&db)
            .await
            .expect("failed to query users in tenant B");
        assert_eq!(tenant_b_users, 1);
    }

    // ── Phase 1.5: logout / list_sessions / revoke_session / revoke_all_other_sessions ──

    #[tokio::test]
    #[serial]
    async fn logout_marks_session_revoked() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Logout Tenant", "logout-tenant")
            .insert(&db)
            .await
            .expect("create tenant");
        let user = users::ActiveModel::new(tenant.id, "logout@example.com", "hash")
            .insert(&db)
            .await
            .expect("create user");
        let now = Utc::now();
        let session = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "tok-logout".to_string(),
            now + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("create session");

        let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
        let authority = revocation_authority(&user, session.id);
        AuthLifecycleService::logout_runtime(&ctx, tenant.id, user.id, authority.clone())
            .await
            .expect("logout");
        let revoked = sessions::Entity::find_by_id(session.id)
            .one(&db)
            .await
            .expect("read revoked")
            .expect("session");
        assert_eq!(revoked.revoked_at, Some(revoked.updated_at));
        assert!(revoked.revoked_at.is_some());
        AuthLifecycleService::logout_runtime(&ctx, tenant.id, user.id, authority)
            .await
            .expect("repeated logout");
        assert_eq!(
            sessions::Entity::find_by_id(session.id)
                .one(&db)
                .await
                .expect("read repeat")
                .expect("session"),
            revoked,
        );
    }

    #[tokio::test]
    #[serial]
    async fn logout_rolls_back_if_event_write_changes_revoked_session() {
        use rustok_outbox::entity as sys_events;

        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Logout settlement", "logout-settlement")
            .insert(&db)
            .await
            .unwrap();
        let user = users::ActiveModel::new(tenant.id, "logout-settlement@example.com", "hash")
            .insert(&db)
            .await
            .unwrap();
        let token = "logout-settlement-token";
        let session = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            hash_refresh_token(token),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .unwrap();
        let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
        let count_before = sys_events::Entity::find()
            .filter(sys_events::Column::TenantId.eq(tenant.id))
            .count(&db)
            .await
            .unwrap();

        db.execute_unprepared(&format!(
            "CREATE TRIGGER logout_settlement_fault AFTER INSERT ON sys_events
             BEGIN UPDATE sessions SET user_agent = 'unexpected mutation'
             WHERE token_hash = '{}'; END;",
            hash_refresh_token(token),
        ))
        .await
        .unwrap();

        // Both admitted ID logout and token logout share the event boundary.
        for by_token in [false, true] {
            let result = if by_token {
                AuthLifecycleService::logout_by_refresh_token_runtime(&ctx, tenant.id, token, None)
                    .await
            } else {
                AuthLifecycleService::logout_db(&ctx, tenant.id, user.id, session.id).await
            };
            assert!(matches!(result, Err(AuthLifecycleError::Internal(_))));
            assert_eq!(
                sessions::Entity::find_by_id(session.id)
                    .one(&db)
                    .await
                    .unwrap(),
                Some(session.clone()),
            );
            assert_eq!(
                sys_events::Entity::find()
                    .filter(sys_events::Column::TenantId.eq(tenant.id))
                    .count(&db)
                    .await
                    .unwrap(),
                count_before,
            );
        }
        db.execute_unprepared("DROP TRIGGER logout_settlement_fault")
            .await
            .unwrap();
        AuthLifecycleService::logout_by_refresh_token_runtime(&ctx, tenant.id, token, None)
            .await
            .expect("logout after fault remediation");
        let revoked = sessions::Entity::find_by_id(session.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert!(revoked.revoked_at.is_some());
        assert_eq!(revoked.user_agent, session.user_agent);
        assert_eq!(
            sys_events::Entity::find()
                .filter(sys_events::Column::TenantId.eq(tenant.id))
                .count(&db)
                .await
                .unwrap(),
            count_before + 1,
        );
    }

    #[tokio::test]
    #[serial]
    async fn logout_by_session_id_revokes_under_lock_and_is_idempotent() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Logout by session id", "logout-by-session-id")
            .insert(&db)
            .await
            .expect("tenant");
        let user = users::ActiveModel::new(tenant.id, "logout-by-id@example.com", "hash")
            .insert(&db)
            .await
            .expect("user");
        let session = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            hash_refresh_token("logout-by-id-refresh-token"),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("session");

        AuthLifecycleService::logout_db(
            &ServerRuntimeContext::new(db.clone(), Default::default()),
            tenant.id,
            user.id,
            session.id,
        )
        .await
        .expect("logout active session");

        let revoked = sessions::Entity::find_by_id(session.id)
            .one(&db)
            .await
            .expect("read revoked session")
            .expect("session remains as revocation evidence");
        let revoked_at = revoked.revoked_at.expect("session was revoked");
        assert_eq!(
            revoked.token_hash,
            hash_refresh_token("logout-by-id-refresh-token"),
            "logout must not overwrite the current token digest"
        );

        AuthLifecycleService::logout_db(
            &ServerRuntimeContext::new(db.clone(), Default::default()),
            tenant.id,
            user.id,
            session.id,
        )
        .await
        .expect("repeated logout is idempotent");
        let after_repeat = sessions::Entity::find_by_id(session.id)
            .one(&db)
            .await
            .expect("read session after repeated logout")
            .expect("session remains present");
        assert_eq!(after_repeat.revoked_at, Some(revoked_at));
    }

    #[tokio::test]
    async fn logout_binds_actor_and_remains_protective_after_admission() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Logout authority", "logout-authority")
            .insert(&db)
            .await
            .expect("tenant");
        let owner = users::ActiveModel::new(tenant.id, "logout-owner@example.com", "hash")
            .insert(&db)
            .await
            .expect("owner");
        let other = users::ActiveModel::new(tenant.id, "logout-other@example.com", "hash")
            .insert(&db)
            .await
            .expect("other user");
        let session = sessions::ActiveModel::new(
            tenant.id,
            owner.id,
            hash_refresh_token("logout-authority-token"),
            Utc::now() - Duration::minutes(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("expired session");
        let ctx = ServerRuntimeContext::new(db.clone(), Default::default());

        let wrong_actor = AuthLifecycleService::logout_runtime(
            &ctx,
            tenant.id,
            other.id,
            revocation_authority(&other, session.id),
        )
        .await;
        assert!(matches!(
            wrong_actor,
            Err(AuthLifecycleError::InvalidCredentials)
        ));
        let internal = AuthLifecycleService::logout_runtime(
            &ctx,
            tenant.id,
            owner.id,
            rustok_auth::CredentialAuthority::TrustedInternal,
        )
        .await;
        assert!(matches!(
            internal,
            Err(AuthLifecycleError::InvalidCredentials)
        ));
        let unchanged = sessions::Entity::find_by_id(session.id)
            .one(&db)
            .await
            .expect("read session")
            .expect("session");
        assert_eq!(unchanged, session);

        let mut inactive: tenants::ActiveModel = tenant.clone().into();
        inactive.is_active = Set(false);
        inactive.update(&db).await.expect("disable tenant");
        let mut inactive_owner: users::ActiveModel = owner.clone().into();
        inactive_owner.status = Set(UserStatus::Inactive);
        inactive_owner.update(&db).await.expect("disable owner");
        // Simulate time passing and account state changing after admission.
        let admitted = rustok_auth::CredentialAuthority::DirectSession {
            session_id: session.id,
            expires_at: Utc::now() - Duration::seconds(1),
            recovery_revision: owner.recovery_revision,
        };
        AuthLifecycleService::logout_runtime(&ctx, tenant.id, owner.id, admitted.clone())
            .await
            .expect("protective logout");
        let revoked = sessions::Entity::find_by_id(session.id)
            .one(&db)
            .await
            .expect("read revoked")
            .expect("session");
        assert!(revoked.revoked_at.is_some());
        assert_eq!(revoked.revoked_at, Some(revoked.updated_at));
        AuthLifecycleService::logout_runtime(&ctx, tenant.id, owner.id, admitted)
            .await
            .expect("idempotent logout");
        assert_eq!(
            sessions::Entity::find_by_id(session.id)
                .one(&db)
                .await
                .expect("read repeat")
                .expect("session"),
            revoked,
        );
    }

    #[tokio::test]
    #[serial]
    async fn logout_with_previous_cookie_revokes_the_rotated_active_session() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Lost refresh response", "lost-refresh-response")
            .insert(&db)
            .await
            .expect("tenant");
        let user = users::ActiveModel::new(tenant.id, "lost-response@example.com", "hash")
            .insert(&db)
            .await
            .expect("user");

        let old_cookie = "cookie-before-rotation";
        let session = rotated_session_fixture(
            &db,
            &user,
            hash_refresh_token(old_cookie),
            hash_refresh_token("new-cookie-not-yet-received"),
            Utc::now(),
        )
        .await;

        let runtime =
            ServerRuntimeContext::new(db.clone(), crate::common::RustokSettings::default());
        AuthLifecycleService::logout_by_refresh_token_runtime(
            &runtime, tenant.id, old_cookie, None,
        )
        .await
        .expect("previous cookie still revokes the current session");

        let stored = sessions::Entity::find_by_id(session.id)
            .one(&db)
            .await
            .expect("read session")
            .expect("session exists");
        assert!(stored.revoked_at.is_some());

        assert!(matches!(
            AuthLifecycleService::logout_by_refresh_token_runtime(
                &runtime, tenant.id, old_cookie, None
            )
            .await,
            Err(AuthLifecycleError::InvalidRefreshToken)
        ));
    }

    #[tokio::test]
    #[serial]
    async fn token_only_logout_revalidates_preflight_digest_after_concurrent_rotation() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Logout race", "logout-race")
            .insert(&db)
            .await
            .expect("tenant");
        let user = users::ActiveModel::new(tenant.id, "logout-race@example.com", "hash")
            .insert(&db)
            .await
            .expect("user");
        let original = "logout-race-original";
        let original_hash = hash_refresh_token(original);
        let at = Utc::now() - Duration::seconds(5);
        let observed = rotated_session_fixture(
            &db,
            &user,
            original_hash.clone(),
            hash_refresh_token("logout-race-successor"),
            at,
        )
        .await;

        // Interleave a committed rotation between routing and locking.
        let mut next: sessions::ActiveModel = observed.clone().into();
        let rotated_at = at + Duration::seconds(1);
        next.token_hash = Set(hash_refresh_token("logout-race-latest"));
        next.previous_token_hash = Set(Some(observed.token_hash.clone()));
        next.previous_token_revoked_at = Set(Some(rotated_at.into()));
        next.last_used_at = Set(Some(rotated_at.into()));
        next.updated_at = Set(rotated_at.into());
        let latest = next.update(&db).await.expect("concurrent rotation");

        let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
        assert!(matches!(
            AuthLifecycleService::logout_by_refresh_token_runtime(&ctx, tenant.id, original, None,)
                .await,
            Err(AuthLifecycleError::InvalidRefreshToken)
        ));
        assert_eq!(
            sessions::Entity::find_by_id(latest.id)
                .one(&db)
                .await
                .unwrap()
                .unwrap(),
            latest,
        );
        AuthLifecycleService::logout_observed_session(
            &ctx,
            tenant.id,
            &original_hash,
            None,
            observed,
        )
        .await
        .expect("in-flight logout follows exact lineage");
        let revoked = sessions::Entity::find_by_id(latest.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert!(revoked.revoked_at.is_some());
        assert_eq!(revoked.token_hash, latest.token_hash);
        assert_eq!(revoked.previous_token_hash, latest.previous_token_hash);
    }

    #[tokio::test]
    #[serial]
    async fn logout_by_refresh_token_revokes_expired_unrevoked_sessions() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Expired Logout Tenant", "expired-logout-tenant")
            .insert(&db)
            .await
            .expect("tenant");
        let user = users::ActiveModel::new(tenant.id, "expired-logout@example.com", "hash")
            .insert(&db)
            .await
            .expect("user");
        let now = Utc::now();

        let sliding_token = "expired-sliding-refresh-token";
        let sliding = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            hash_refresh_token(sliding_token),
            now - Duration::minutes(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("expired sliding session");

        let absolute_token = "expired-absolute-refresh-token";
        let mut absolute_model = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            hash_refresh_token(absolute_token),
            now + Duration::hours(1),
            None,
            None,
        );
        absolute_model.absolute_expires_at = Set(Some((now - Duration::minutes(1)).into()));
        let absolute = absolute_model
            .insert(&db)
            .await
            .expect("absolute-expired session");

        let runtime =
            ServerRuntimeContext::new(db.clone(), crate::common::RustokSettings::default());
        AuthLifecycleService::logout_by_refresh_token_runtime(
            &runtime,
            tenant.id,
            sliding_token,
            None,
        )
        .await
        .expect("expired sliding session remains revocable");

        AuthLifecycleService::logout_by_refresh_token_runtime(
            &runtime,
            tenant.id,
            absolute_token,
            Some(absolute.id),
        )
        .await
        .expect("expired absolute session remains revocable");

        for session_id in [sliding.id, absolute.id] {
            let stored = sessions::Entity::find_by_id(session_id)
                .one(&db)
                .await
                .expect("read session")
                .expect("session");
            assert!(
                stored.revoked_at.is_some(),
                "expired session must be revoked"
            );
        }
    }

    #[tokio::test]
    #[serial]
    async fn logout_by_refresh_token_is_tenant_scoped_and_single_transaction() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant_a = tenants::ActiveModel::new("Logout Token Tenant A", "logout-token-a")
            .insert(&db)
            .await
            .expect("create tenant A");
        let tenant_b = tenants::ActiveModel::new("Logout Token Tenant B", "logout-token-b")
            .insert(&db)
            .await
            .expect("create tenant B");

        let user_a = users::ActiveModel::new(tenant_a.id, "logout-token-a@example.com", "hash")
            .insert(&db)
            .await
            .expect("create user A");
        let user_b = users::ActiveModel::new(tenant_b.id, "logout-token-b@example.com", "hash")
            .insert(&db)
            .await
            .expect("create user B");

        let refresh_token = "logout-refresh-token";
        let token_hash = hash_refresh_token(refresh_token);
        let now = Utc::now();

        let session_a = sessions::ActiveModel::new(
            tenant_a.id,
            user_a.id,
            token_hash.clone(),
            now + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("create tenant A session");
        // Permanent digest witnesses are global, not tenant-local.
        assert!(
            sessions::ActiveModel::new(
                tenant_b.id,
                user_b.id,
                token_hash,
                now + Duration::hours(1),
                None,
                None,
            )
            .insert(&db)
            .await
            .is_err()
        );
        let session_b = sessions::ActiveModel::new(
            tenant_b.id,
            user_b.id,
            hash_refresh_token("logout-refresh-token-b"),
            now + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("create tenant B session");

        db.execute_unprepared("CREATE TABLE logout_fence_probe (seen INTEGER NOT NULL)")
            .await
            .expect("create probe");
        db.execute_unprepared(
            "CREATE TRIGGER record_logout_user_fence AFTER UPDATE ON users
             BEGIN INSERT INTO logout_fence_probe VALUES (1); END;",
        )
        .await
        .expect("record user fence");
        db.execute_unprepared(
            "CREATE TRIGGER require_logout_user_fence BEFORE UPDATE ON sessions
             WHEN NOT EXISTS (SELECT 1 FROM logout_fence_probe)
             BEGIN SELECT RAISE(ABORT, 'session locked before user'); END;",
        )
        .await
        .expect("require user fence");

        let runtime =
            ServerRuntimeContext::new(db.clone(), crate::common::RustokSettings::default());

        AuthLifecycleService::logout_by_refresh_token_runtime(
            &runtime,
            tenant_a.id,
            refresh_token,
            None,
        )
        .await
        .expect("tenant A logout should succeed");
        assert!(matches!(
            AuthLifecycleService::logout_by_refresh_token_runtime(
                &runtime,
                tenant_b.id,
                refresh_token,
                None,
            )
            .await,
            Err(AuthLifecycleError::InvalidRefreshToken)
        ));

        let session_a = sessions::Entity::find_by_id(session_a.id)
            .one(&db)
            .await
            .expect("read tenant A session")
            .expect("tenant A session should exist");
        let session_b = sessions::Entity::find_by_id(session_b.id)
            .one(&db)
            .await
            .expect("read tenant B session")
            .expect("tenant B session should exist");

        assert!(session_a.revoked_at.is_some());
        assert!(session_b.revoked_at.is_none());

        assert!(matches!(
            AuthLifecycleService::logout_by_refresh_token_runtime(
                &runtime,
                tenant_a.id,
                refresh_token,
                None,
            )
            .await,
            Err(AuthLifecycleError::InvalidRefreshToken)
        ));
    }

    #[tokio::test]
    #[serial]
    async fn list_sessions_returns_only_active_non_expired() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("List Sessions Tenant", "list-sessions-tenant")
            .insert(&db)
            .await
            .expect("create tenant");
        let user = users::ActiveModel::new(tenant.id, "sessions@example.com", "hash")
            .insert(&db)
            .await
            .expect("create user");
        let now = Utc::now();

        // Active session (future expiry, not revoked)
        let active = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "tok-active".to_string(),
            now + Duration::hours(2),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("create active session");

        // Expired session (past expiry)
        sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "tok-expired".to_string(),
            now - Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("create expired session");

        // Revoked session
        let revoked_session = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "tok-revoked".to_string(),
            now + Duration::hours(3),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("create to-be-revoked session");
        sessions::Entity::update_many()
            .col_expr(
                sessions::Column::RevokedAt,
                sea_orm::sea_query::Expr::value(now),
            )
            .filter(sessions::Column::Id.eq(revoked_session.id))
            .exec(&db)
            .await
            .expect("revoke session");

        // An explicitly expired absolute lineage must not appear as active,
        // even if its sliding expiry is still in the future.
        let mut expired_absolute = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "tok-expired-absolute".to_string(),
            now + Duration::hours(2),
            None,
            None,
        );
        expired_absolute.absolute_expires_at = Set(Some((now - Duration::days(1)).into()));
        expired_absolute
            .insert(&db)
            .await
            .expect("create absolute-expired session");

        // Future-created rows are not active, even when their sliding and
        // persisted absolute deadlines are both in the future.
        let future_created_at = now + Duration::minutes(1);
        let mut future_created = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "tok-future-created".to_string(),
            now + Duration::hours(2),
            None,
            None,
        );
        future_created.created_at = Set(future_created_at.clone().into());
        future_created.updated_at = Set(future_created_at.into());
        future_created
            .insert(&db)
            .await
            .expect("create future-dated session");

        // Pre-migration rows had no absolute deadline column; they still
        // expire 90 days after their original creation.
        let created_at = now - Duration::days(sessions::SESSION_ABSOLUTE_LIFETIME_DAYS + 1);
        let mut expired_legacy = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "tok-expired-legacy".to_string(),
            now + Duration::hours(2),
            None,
            None,
        );
        expired_legacy.absolute_expires_at = Set(None);
        expired_legacy.created_at = Set(created_at.into());
        expired_legacy.updated_at = Set(created_at.into());
        expired_legacy
            .insert(&db)
            .await
            .expect("create legacy expired session");

        // The test must exercise the actual service, not duplicate its SQL
        // filters: otherwise newly introduced validity fences go untested.
        let rows = AuthLifecycleService::list_sessions_db(&db, tenant.id, user.id, 50)
            .await
            .expect("list sessions");

        assert_eq!(rows.len(), 1, "only the active session should be returned");
        assert_eq!(rows[0].id, active.id);
    }

    #[tokio::test]
    #[serial]
    async fn sqlite_session_reads_compare_offset_instants_before_limiting() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Offset sessions", "offset-sessions")
            .insert(&db)
            .await
            .expect("tenant");
        let user = users::ActiveModel::new(tenant.id, "offset@example.com", "hash")
            .insert(&db)
            .await
            .expect("user");
        let now = Utc::now();
        let east = chrono::FixedOffset::east_opt(14 * 3600).unwrap();
        let west = chrono::FixedOffset::west_opt(12 * 3600).unwrap();
        let mut ids = Vec::new();

        for (digest, birth, expiry, offset) in [
            (
                "offset-older",
                now - Duration::hours(2),
                now + Duration::hours(2),
                east,
            ),
            (
                "offset-newer",
                now - Duration::hours(1),
                now + Duration::hours(2),
                west,
            ),
            (
                "offset-expired",
                now - Duration::minutes(30),
                now - Duration::minutes(10),
                east,
            ),
            (
                "offset-future",
                now + Duration::hours(1),
                now + Duration::hours(2),
                west,
            ),
        ] {
            let mut session = sessions::ActiveModel::new(
                tenant.id,
                user.id,
                hash_refresh_token(digest),
                expiry,
                None,
                None,
            );
            session.created_at = Set(birth.with_timezone(&offset));
            session.updated_at = Set(birth.with_timezone(&offset));
            session.expires_at = Set(expiry.with_timezone(&offset));
            session.absolute_expires_at = Set(Some(
                (birth + Duration::days(sessions::SESSION_ABSOLUTE_LIFETIME_DAYS))
                    .with_timezone(&offset),
            ));
            ids.push(session.insert(&db).await.expect("session").id);
        }

        let rows = AuthLifecycleService::list_sessions_db(&db, tenant.id, user.id, 1)
            .await
            .expect("active sessions");
        assert_eq!(
            rows.iter().map(|row| row.id).collect::<Vec<_>>(),
            vec![ids[1]]
        );
        let rows = AuthLifecycleService::list_sessions_db(&db, tenant.id, user.id, 100)
            .await
            .expect("active sessions");
        assert_eq!(
            rows.iter().map(|row| row.id).collect::<Vec<_>>(),
            vec![ids[1], ids[0]]
        );

        let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
        let authority = rustok_auth::CredentialAuthority::DirectSession {
            session_id: ids[1],
            expires_at: now + Duration::minutes(5),
            recovery_revision: user.recovery_revision,
        };
        let history =
            AuthLifecycleService::login_history_runtime(&ctx, tenant.id, user.id, authority, 4)
                .await
                .expect("retained history");
        assert_eq!(
            history.iter().map(|row| row.id).collect::<Vec<_>>(),
            vec![ids[3], ids[2], ids[1], ids[0]],
        );
    }

    #[tokio::test]
    #[serial]
    async fn self_service_session_reads_reject_stale_or_revoked_authority() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Session view", "session-view")
            .insert(&db)
            .await
            .unwrap();
        let user = users::ActiveModel::new(tenant.id, "session-view@example.test", "hash")
            .insert(&db)
            .await
            .unwrap();
        let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
        let authority = profile_authority(&db, &user).await;
        let rustok_auth::CredentialAuthority::DirectSession {
            session_id,
            expires_at,
            recovery_revision,
        } = authority.clone()
        else {
            panic!("direct session fixture");
        };
        let rows = AuthLifecycleService::list_sessions_runtime(
            &ctx,
            tenant.id,
            user.id,
            authority.clone(),
            50,
        )
        .await
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, session_id);
        for evidence in [
            rustok_auth::CredentialAuthority::TrustedInternal,
            rustok_auth::CredentialAuthority::DirectSession {
                session_id,
                expires_at,
                recovery_revision: recovery_revision + 1,
            },
            rustok_auth::CredentialAuthority::DirectSession {
                session_id,
                expires_at: Utc::now() - Duration::seconds(1),
                recovery_revision,
            },
        ] {
            let rows =
                AuthLifecycleService::login_history_runtime(&ctx, tenant.id, user.id, evidence, 50)
                    .await;
            assert!(matches!(
                rows,
                Err(AuthLifecycleError::InvalidCredentials | AuthLifecycleError::SessionExpired)
            ));
        }

        let mut active: sessions::ActiveModel = rows.into_iter().next().unwrap().into();
        active.revoked_at = Set(Some(Utc::now().into()));
        active.update(&db).await.unwrap();
        let list = AuthLifecycleService::list_sessions_runtime(
            &ctx,
            tenant.id,
            user.id,
            authority.clone(),
            50,
        )
        .await;
        let history =
            AuthLifecycleService::login_history_runtime(&ctx, tenant.id, user.id, authority, 50)
                .await;
        assert!(matches!(list, Err(AuthLifecycleError::SessionExpired)));
        assert!(matches!(history, Err(AuthLifecycleError::SessionExpired)));
    }

    #[tokio::test]
    #[serial]
    async fn list_sessions_enforces_limit() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Limit Tenant", "list-sessions-limit-tenant")
            .insert(&db)
            .await
            .expect("create tenant");
        let user = users::ActiveModel::new(tenant.id, "limit@example.com", "hash")
            .insert(&db)
            .await
            .expect("create user");
        let now = Utc::now();

        for i in 0..5u32 {
            sessions::ActiveModel::new(
                tenant.id,
                user.id,
                format!("tok-{i}"),
                now + Duration::hours(i as i64 + 1),
                None,
                None,
            )
            .insert(&db)
            .await
            .unwrap_or_else(|_| panic!("create session {i}"));
        }

        let rows = AuthLifecycleService::list_sessions_db(&db, tenant.id, user.id, 3)
            .await
            .expect("list sessions with limit");

        assert_eq!(rows.len(), 3, "limit=3 should return at most 3 rows");
    }

    fn revocation_authority(
        user: &users::Model,
        session_id: Uuid,
    ) -> rustok_auth::CredentialAuthority {
        rustok_auth::CredentialAuthority::DirectSession {
            session_id,
            expires_at: Utc::now() + Duration::minutes(5),
            recovery_revision: user.recovery_revision,
        }
    }

    #[tokio::test]
    async fn session_revocation_requires_live_admitted_authority_but_not_active_tenant() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Revocation authority", "revocation-authority")
            .insert(&db)
            .await
            .expect("tenant");
        let user = users::ActiveModel::new(tenant.id, "revocation@example.com", "hash")
            .insert(&db)
            .await
            .expect("user");
        let authority = profile_authority(&db, &user).await;
        let rustok_auth::CredentialAuthority::DirectSession {
            session_id,
            expires_at,
            recovery_revision,
        } = authority.clone()
        else {
            panic!("direct session fixture")
        };
        let other = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            hash_refresh_token("revocation-other"),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("other session");
        let ctx = ServerRuntimeContext::new(db.clone(), Default::default());

        for evidence in [
            rustok_auth::CredentialAuthority::TrustedInternal,
            rustok_auth::CredentialAuthority::DirectSession {
                session_id: Uuid::new_v4(),
                expires_at,
                recovery_revision,
            },
            rustok_auth::CredentialAuthority::DirectSession {
                session_id,
                expires_at: Utc::now() - Duration::seconds(1),
                recovery_revision,
            },
            rustok_auth::CredentialAuthority::DirectSession {
                session_id,
                expires_at,
                recovery_revision: recovery_revision + 1,
            },
        ] {
            let single = AuthLifecycleService::revoke_session_runtime(
                &ctx,
                tenant.id,
                user.id,
                evidence.clone(),
                other.id,
            )
            .await;
            let bulk = AuthLifecycleService::revoke_all_other_sessions_runtime(
                &ctx, tenant.id, user.id, evidence,
            )
            .await;
            assert!(matches!(
                single,
                Err(AuthLifecycleError::InvalidCredentials | AuthLifecycleError::SessionExpired)
            ));
            assert!(matches!(
                bulk,
                Err(AuthLifecycleError::InvalidCredentials | AuthLifecycleError::SessionExpired)
            ));
        }
        let unchanged = sessions::Entity::find_by_id(other.id)
            .one(&db)
            .await
            .expect("read other session")
            .expect("other session");
        assert_eq!(unchanged, other);

        let mut inactive: tenants::ActiveModel = tenant.clone().into();
        inactive.is_active = Set(false);
        inactive.update(&db).await.expect("deactivate tenant");
        assert_eq!(
            AuthLifecycleService::revoke_all_other_sessions_runtime(
                &ctx,
                tenant.id,
                user.id,
                authority.clone(),
            )
            .await
            .expect("protective revocation after tenant deactivation"),
            1
        );
        assert!(
            AuthLifecycleService::revoke_session_runtime(
                &ctx,
                tenant.id,
                user.id,
                authority.clone(),
                session_id,
            )
            .await
            .expect("explicit self-revocation")
        );
        let second = AuthLifecycleService::revoke_all_other_sessions_runtime(
            &ctx, tenant.id, user.id, authority,
        )
        .await;
        assert!(matches!(second, Err(AuthLifecycleError::SessionExpired)));
        let persisted = sessions::Entity::find_by_id(session_id)
            .one(&db)
            .await
            .expect("read proving session")
            .expect("session");
        assert!(persisted.revoked_at.is_some());
    }

    #[tokio::test]
    #[serial]
    async fn revoke_session_returns_true_when_found_and_false_when_not() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Revoke Session Tenant", "revoke-session-tenant")
            .insert(&db)
            .await
            .expect("create tenant");
        let user = users::ActiveModel::new(tenant.id, "revoke@example.com", "hash")
            .insert(&db)
            .await
            .expect("create user");
        let now = Utc::now();
        let session = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "tok-revoke".to_string(),
            now + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("create session");

        let authority = profile_authority(&db, &user).await;
        let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
        assert!(
            AuthLifecycleService::revoke_session_runtime(
                &ctx,
                tenant.id,
                user.id,
                authority.clone(),
                session.id,
            )
            .await
            .expect("first revocation")
        );
        let revoked = sessions::Entity::find_by_id(session.id)
            .one(&db)
            .await
            .expect("read session")
            .expect("session");
        assert_eq!(revoked.revoked_at, Some(revoked.updated_at));
        assert!(
            !AuthLifecycleService::revoke_session_runtime(
                &ctx, tenant.id, user.id, authority, session.id,
            )
            .await
            .expect("repeat revocation")
        );
        assert_eq!(
            sessions::Entity::find_by_id(session.id)
                .one(&db)
                .await
                .expect("read repeated revocation")
                .expect("session"),
            revoked,
        );
    }

    #[tokio::test]
    #[serial]
    async fn revoke_session_rejects_suppressed_or_changed_settlement() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Revocation settlement", "revoke-settlement")
            .insert(&db)
            .await
            .expect("tenant");
        let user = users::ActiveModel::new(tenant.id, "revoke-settlement@example.com", "hash")
            .insert(&db)
            .await
            .expect("user");
        let target = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "revoke-settlement-token".to_string(),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("target");
        let authority = profile_authority(&db, &user).await;
        let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
        for trigger in [
            "CREATE TRIGGER revoke_settlement_fault BEFORE UPDATE ON sessions
             WHEN OLD.token_hash = 'revoke-settlement-token'
               AND OLD.revoked_at IS NULL AND NEW.revoked_at IS NOT NULL
             BEGIN SELECT RAISE(IGNORE); END;",
            "CREATE TRIGGER revoke_settlement_fault AFTER UPDATE ON sessions
             WHEN OLD.token_hash = 'revoke-settlement-token'
               AND OLD.revoked_at IS NULL AND NEW.revoked_at IS NOT NULL
             BEGIN UPDATE sessions SET user_agent = 'unexpected mutation'
                   WHERE id = NEW.id; END;",
        ] {
            db.execute_unprepared(trigger).await.expect("inject fault");
            let result = AuthLifecycleService::revoke_session_runtime(
                &ctx,
                tenant.id,
                user.id,
                authority.clone(),
                target.id,
            )
            .await;
            assert!(matches!(result, Err(AuthLifecycleError::Internal(_))));
            db.execute_unprepared("DROP TRIGGER revoke_settlement_fault")
                .await
                .expect("remove fault");
            assert_eq!(
                sessions::Entity::find_by_id(target.id)
                    .one(&db)
                    .await
                    .unwrap(),
                Some(target.clone()),
                "failed settlement must roll back the exact target"
            );
        }
        assert!(
            AuthLifecycleService::revoke_session_runtime(
                &ctx,
                tenant.id,
                user.id,
                authority.clone(),
                target.id,
            )
            .await
            .expect("retry after fault remediation")
        );
        assert!(
            !AuthLifecycleService::revoke_session_runtime(
                &ctx, tenant.id, user.id, authority, target.id,
            )
            .await
            .expect("already revoked")
        );
    }

    #[tokio::test]
    #[serial]
    async fn revoke_session_cross_user_ownership_check() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Xuser Tenant", "revoke-xuser-tenant")
            .insert(&db)
            .await
            .expect("create tenant");
        let owner = users::ActiveModel::new(tenant.id, "owner@example.com", "hash")
            .insert(&db)
            .await
            .expect("create owner");
        let attacker = users::ActiveModel::new(tenant.id, "attacker@example.com", "hash2")
            .insert(&db)
            .await
            .expect("create attacker");
        let now = Utc::now();
        let session = sessions::ActiveModel::new(
            tenant.id,
            owner.id,
            "tok-owner".to_string(),
            now + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("create session");

        let authority = profile_authority(&db, &attacker).await;
        let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
        assert!(
            !AuthLifecycleService::revoke_session_runtime(
                &ctx,
                tenant.id,
                attacker.id,
                authority,
                session.id,
            )
            .await
            .expect("cross-user revoke attempt")
        );

        // Owner's session should still be active
        let still_active = sessions::Entity::find()
            .filter(sessions::Column::Id.eq(session.id))
            .filter(sessions::Column::RevokedAt.is_null())
            .one(&db)
            .await
            .expect("query session");
        assert!(
            still_active.is_some(),
            "session should remain active after failed cross-user revocation"
        );
    }

    #[tokio::test]
    #[serial]
    async fn revoke_all_other_sessions_preserves_current_session() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Revoke All Tenant", "revoke-all-sessions-tenant")
            .insert(&db)
            .await
            .expect("create tenant");
        let user = users::ActiveModel::new(tenant.id, "revoke-all@example.com", "hash")
            .insert(&db)
            .await
            .expect("create user");
        let now = Utc::now();

        let current = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "tok-current".to_string(),
            now + Duration::hours(3),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("create current session");

        let other1 = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "tok-other-1".to_string(),
            now + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("create other session 1");

        sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "tok-other-2".to_string(),
            now + Duration::hours(2),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("create other session 2");

        let revoked = AuthLifecycleService::revoke_admitted_sessions_db(
            &db,
            tenant.id,
            user.id,
            revocation_authority(&user, current.id),
            None,
        )
        .await
        .expect("revoke all other sessions through service");
        assert_eq!(revoked, 2, "both other sessions should be revoked");

        // Current session must still be active
        let still_active = sessions::Entity::find()
            .filter(sessions::Column::Id.eq(current.id))
            .filter(sessions::Column::RevokedAt.is_null())
            .one(&db)
            .await
            .expect("query current session");
        assert!(
            still_active.is_some(),
            "current session must survive revoke_all_other_sessions"
        );

        // other1 must be revoked
        let revoked = sessions::Entity::find()
            .filter(sessions::Column::Id.eq(other1.id))
            .filter(sessions::Column::RevokedAt.is_not_null())
            .one(&db)
            .await
            .expect("query revoked session");
        assert!(revoked.is_some(), "other sessions must be revoked");
    }

    #[tokio::test]
    #[serial]
    async fn revoke_all_other_sessions_isolates_across_tenants() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant_a = tenants::ActiveModel::new("Tenant A Sessions", "revoke-all-tenant-a")
            .insert(&db)
            .await
            .expect("create tenant A");
        let tenant_b = tenants::ActiveModel::new("Tenant B Sessions", "revoke-all-tenant-b")
            .insert(&db)
            .await
            .expect("create tenant B");
        let user_a = users::ActiveModel::new(tenant_a.id, "usera@example.com", "hash")
            .insert(&db)
            .await
            .expect("create user A");
        let user_b = users::ActiveModel::new(tenant_b.id, "userb@example.com", "hash")
            .insert(&db)
            .await
            .expect("create user B");
        let now = Utc::now();

        let session_a = sessions::ActiveModel::new(
            tenant_a.id,
            user_a.id,
            "tok-a".to_string(),
            now + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("create session A");

        let session_b = sessions::ActiveModel::new(
            tenant_b.id,
            user_b.id,
            "tok-b".to_string(),
            now + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("create session B");

        // Exercise the tenant-scoped service rather than duplicating its SQL.
        let revoked = AuthLifecycleService::revoke_user_sessions_db(&db, tenant_a.id, user_a.id)
            .await
            .expect("revoke tenant A sessions through service");
        assert_eq!(revoked, 1);

        let a_revoked = sessions::Entity::find_by_id(session_a.id)
            .one(&db)
            .await
            .expect("query session A")
            .expect("session A");
        assert!(a_revoked.revoked_at.is_some());

        // session_b must still be active
        let b_still_active = sessions::Entity::find()
            .filter(sessions::Column::Id.eq(session_b.id))
            .filter(sessions::Column::RevokedAt.is_null())
            .one(&db)
            .await
            .expect("query session B");
        assert!(
            b_still_active.is_some(),
            "tenant B session must not be affected"
        );

        // session_a should be revoked
        let a_revoked = sessions::Entity::find()
            .filter(sessions::Column::Id.eq(session_a.id))
            .filter(sessions::Column::RevokedAt.is_not_null())
            .one(&db)
            .await
            .expect("query session A");
        assert!(a_revoked.is_some(), "tenant A session should be revoked");
    }
}
