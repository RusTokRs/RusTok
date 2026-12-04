use chrono::{Duration, Utc};
use rustok_auth::{AuthRefreshRetryKey, CredentialAuthority, lock_active_auth_tenant};
use rustok_events::DomainEvent;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, ConnectionTrait, DatabaseBackend, DatabaseConnection,
    DatabaseTransaction, EntityTrait, QueryFilter, QueryOrder, QuerySelect, Set, Statement,
    TransactionTrait, sea_query::Expr,
};
use std::sync::atomic::Ordering;
use tracing::instrument;

use crate::auth::{
    AuthConfig, MAX_PASSWORD_LENGTH_BYTES, generate_refresh_token, hash_password_async,
    hash_refresh_token, normalize_display_name, normalize_email, password_hash_needs_rehash,
    validate_password_policy, verify_password_async,
};
use crate::error::Error;
use crate::models::{
    _entities::{session_refresh_history, tenants},
    sessions, users,
};
use crate::services::event_bus::transactional_event_bus_from_context;
use crate::services::rbac_service::RbacService;
use crate::services::server_runtime_context::ServerRuntimeContext;

use super::AuthLifecycleService;
use super::metrics::{
    AUTH_CHANGE_PASSWORD_SESSIONS_REVOKED_TOTAL, AUTH_FLOW_INCONSISTENCY_TOTAL,
    AUTH_LOGIN_INACTIVE_USER_ATTEMPT_TOTAL, AUTH_PASSWORD_RESET_SESSIONS_REVOKED_TOTAL,
    LOGIN_LOCKOUT_MINUTES, MAX_FAILED_LOGIN_ATTEMPTS, MAX_SESSION_LIST_LIMIT,
    REFRESH_REUSE_GRACE_SECONDS,
};
use super::recovery::{
    commit_auth_transaction, expected_password_replacement, recovery_persisted_timestamp,
    verify_exact_role_settlement, verify_recovery_credential_retirement,
    verify_recovery_user_settlement,
};
use super::types::{
    AuthLifecycleError, AuthTokens, BulkSessionRevocation, PreparedNewUser, PreparedSessionTokens,
    ProvingSessionUse,
};

impl AuthLifecycleService {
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

    pub(super) async fn login_with_config(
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

        let upgraded_password_hash = Self::verify_login_password_and_rehash(
            db,
            tenant_id,
            &user,
            password,
            admitted_at,
            require_email_verification,
        )
        .await?;

        Self::complete_login_in_tx(
            ctx,
            config,
            tenant_id,
            &email,
            &user,
            ip_address,
            user_agent,
            require_email_verification,
            upgraded_password_hash,
        )
        .await
    }

    async fn verify_login_password_and_rehash(
        db: &DatabaseConnection,
        tenant_id: uuid::Uuid,
        user: &users::Model,
        password: &str,
        admitted_at: chrono::DateTime<Utc>,
        require_email_verification: bool,
    ) -> Result<Option<String>, AuthLifecycleError> {
        // A locked account must not expose whether a submitted password is
        // correct. Failed attempts are no longer counted during the lockout,
        // so verifying the real hash here would create an unlimited password
        // oracle (InvalidCredentials vs AccountLocked). Match the unknown-user
        // path with the same dummy hash and generic failure.
        if Self::is_login_locked_at(user, admitted_at) {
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
            Self::register_failed_login_attempt(db, tenant_id, user).await?;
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
        if password_hash_needs_rehash(&user.password_hash) {
            let hash = hash_password_async(password.to_string())
                .await
                .map_err(AuthLifecycleError::from)?;
            Ok(Some(hash))
        } else {
            Ok(None)
        }
    }

    async fn complete_login_in_tx(
        ctx: &ServerRuntimeContext,
        config: &AuthConfig,
        tenant_id: uuid::Uuid,
        email: &str,
        observed_user: &users::Model,
        ip_address: Option<String>,
        user_agent: Option<String>,
        require_email_verification: bool,
        upgraded_password_hash: Option<String>,
    ) -> Result<(users::Model, AuthTokens), AuthLifecycleError> {
        let txn = ctx.db().begin().await.map_err(AuthLifecycleError::from)?;
        if !lock_active_auth_tenant(&txn, tenant_id).await? {
            txn.rollback().await.map_err(AuthLifecycleError::from)?;
            return Err(AuthLifecycleError::TenantInactive);
        }
        let locked_user = Self::find_user_for_login_in_tx(&txn, tenant_id, email)
            .await?
            .ok_or(AuthLifecycleError::InvalidCredentials)?;

        if locked_user.id != observed_user.id
            || locked_user.recovery_revision != observed_user.recovery_revision
            || locked_user.password_hash != observed_user.password_hash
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

        let (user, expected_user) =
            Self::apply_login_user_update_in_tx(&txn, locked_user, now, upgraded_password_hash)
                .await?;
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

    async fn apply_login_user_update_in_tx(
        txn: &DatabaseTransaction,
        locked_user: users::Model,
        now: chrono::DateTime<Utc>,
        upgraded_password_hash: Option<String>,
    ) -> Result<(users::Model, users::Model), AuthLifecycleError> {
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
        let login_at = recovery_persisted_timestamp(txn, now)?;
        expected_user.last_login_at = Some(login_at);
        expected_user.failed_login_count = 0;
        expected_user.locked_until = None;
        user_active.last_login_at = Set(Some(login_at));
        user_active.failed_login_count = Set(0);
        user_active.locked_until = Set(None);
        user_active.update(txn).await?;
        let user = Self::verify_login_settlement(txn, &expected_user).await?;
        Ok((user, expected_user))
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
    pub(super) fn is_login_locked(user: &users::Model) -> bool {
        Self::is_login_locked_at(user, Utc::now())
    }

    pub(super) fn requires_password_timing_mask(password: &str, password_hash: &str) -> bool {
        password.is_empty()
            || password.len() > MAX_PASSWORD_LENGTH_BYTES
            || password_hash_needs_rehash(password_hash)
    }

    pub(super) fn is_login_locked_at(user: &users::Model, now: chrono::DateTime<Utc>) -> bool {
        user.locked_until
            .as_ref()
            .is_some_and(|locked_until| locked_until.with_timezone(&Utc) > now)
    }

    /// Serialize failed attempts with successful login and credential changes.
    /// A failure verified against an old password must not lock the new owner.
    pub(super) async fn register_failed_login_attempt(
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
}
