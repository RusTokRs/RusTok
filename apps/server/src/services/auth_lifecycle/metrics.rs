use chrono::Utc;
use rustok_auth::lock_active_auth_tenant;
use rustok_events::DomainEvent;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseTransaction, EntityTrait, QueryFilter,
    QuerySelect, Statement, sea_query::Expr,
};
use std::sync::atomic::{AtomicU64, Ordering};
use tracing::instrument;

use crate::auth::AuthConfig;
use crate::models::users;
use crate::services::event_bus::transactional_event_bus_from_context;
use crate::services::server_runtime_context::ServerRuntimeContext;

use super::AuthLifecycleService;
use super::types::AuthLifecycleError;

#[derive(Clone, Copy, Debug, Default)]
pub struct AuthLifecycleMetricsSnapshot {
    pub password_reset_sessions_revoked_total: u64,
    pub change_password_sessions_revoked_total: u64,
    pub flow_inconsistency_total: u64,
    pub login_inactive_user_attempt_total: u64,
}

pub(super) static AUTH_PASSWORD_RESET_SESSIONS_REVOKED_TOTAL: AtomicU64 = AtomicU64::new(0);
pub(super) static AUTH_CHANGE_PASSWORD_SESSIONS_REVOKED_TOTAL: AtomicU64 = AtomicU64::new(0);
pub(super) static AUTH_FLOW_INCONSISTENCY_TOTAL: AtomicU64 = AtomicU64::new(0);
pub(super) static AUTH_LOGIN_INACTIVE_USER_ATTEMPT_TOTAL: AtomicU64 = AtomicU64::new(0);

pub(super) const MAX_SESSION_LIST_LIMIT: u64 = 100;

/// Consecutive failed credential checks after which an account locks.
/// Combined with Argon2 cost and IP rate limiting, this bounds online
/// guessing per account across every transport and source address.
pub(super) const MAX_FAILED_LOGIN_ATTEMPTS: i32 = 10;

/// How long an account stays locked once the failure threshold is hit.
/// A successful password reset or password change clears the lock early.
pub(super) const LOGIN_LOCKOUT_MINUTES: i64 = 15;

/// Only a retry proving the original operation can recover its still-current
/// successor in this window. Other duplicates conflict without revocation;
/// historical credentials replayed outside the window revoke the lineage.
pub(super) const REFRESH_REUSE_GRACE_SECONDS: i64 = 30;

impl AuthLifecycleService {
    /// Fresh DB corroboration on the same connection, then the live JWT gate.
    pub(super) async fn credential_now(
        db: &impl ConnectionTrait,
        config: &AuthConfig,
    ) -> Result<chrono::DateTime<Utc>, AuthLifecycleError> {
        let verified = rustok_auth::application_clock::verified_now(db).await?;
        let live = config.credential_now()?;
        Ok(rustok_auth::application_clock::decision_time(
            verified, live,
        )?)
    }

    pub(super) fn response_now(
        config: &AuthConfig,
    ) -> Result<chrono::DateTime<Utc>, AuthLifecycleError> {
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
    pub(super) fn reset_metrics_for_tests() {
        AUTH_PASSWORD_RESET_SESSIONS_REVOKED_TOTAL.store(0, Ordering::Relaxed);
        AUTH_CHANGE_PASSWORD_SESSIONS_REVOKED_TOTAL.store(0, Ordering::Relaxed);
        AUTH_FLOW_INCONSISTENCY_TOTAL.store(0, Ordering::Relaxed);
        AUTH_LOGIN_INACTIVE_USER_ATTEMPT_TOTAL.store(0, Ordering::Relaxed);
    }
}
