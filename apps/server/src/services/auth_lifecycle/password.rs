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

    pub(super) async fn find_user_for_update_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
    ) -> std::result::Result<Option<users::Model>, AuthLifecycleError> {
        Self::lock_user_for_mutation(txn, tenant_id, user_id)
            .await
            .map_err(AuthLifecycleError::from)
    }

    pub(super) async fn reserve_proving_session_relation(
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
    pub(crate) async fn lock_admitted_direct_session_in_tx(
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

    pub(crate) fn ensure_admitted_session_live_at(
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

    pub(super) async fn change_password_db(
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

        let (initial_user, new_password_hash) = Self::verify_and_hash_password_change(
            db,
            tenant_id,
            user_id,
            recovery_revision,
            current_password,
            new_password,
        )
        .await?;

        Self::execute_password_change_in_tx(
            ctx,
            tenant_id,
            user_id,
            current_session_id,
            expires_at,
            &initial_user,
            new_password_hash,
        )
        .await
    }

    async fn verify_and_hash_password_change(
        db: &DatabaseConnection,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        recovery_revision: i64,
        current_password: &str,
        new_password: &str,
    ) -> Result<(users::Model, String), AuthLifecycleError> {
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
        Ok((initial_user, new_password_hash))
    }

    async fn execute_password_change_in_tx(
        ctx: &ServerRuntimeContext,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        current_session_id: uuid::Uuid,
        expires_at: chrono::DateTime<Utc>,
        initial_user: &users::Model,
        new_password_hash: String,
    ) -> Result<(), AuthLifecycleError> {
        let db = ctx.db();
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
            || user.recovery_revision != initial_user.recovery_revision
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
}
