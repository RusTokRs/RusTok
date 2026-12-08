use chrono::{Duration, Utc};
use rustok_auth::{AuthRefreshRetryKey, lock_active_auth_tenant, verify_sqlite_lock_observation};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseConnection,
    DatabaseTransaction, EntityTrait, QueryFilter, QuerySelect, Set, Statement, TransactionTrait,
};

use crate::auth::{AuthConfig, generate_refresh_token, hash_refresh_token};
use crate::error::Error;
use crate::models::{_entities::session_refresh_history, sessions, users};
use crate::services::server_runtime_context::ServerRuntimeContext;

use super::AuthLifecycleService;
use super::metrics::REFRESH_REUSE_GRACE_SECONDS;
use super::recovery::recovery_persisted_timestamp;
use super::types::{AuthLifecycleError, AuthTokens, PreparedSessionTokens};

/// Report the failing stage without logging SQL, driver messages, or session data.
pub(crate) fn report_refresh_storage_error(stage: &'static str, error: &AuthLifecycleError) {
    use sea_orm::{DbErr, RuntimeErr};

    let AuthLifecycleError::Internal(Error::Database(error)) = error else {
        return;
    };
    let (kind, sqlstate) = match error {
        DbErr::Conn(RuntimeErr::SqlxError(error))
        | DbErr::Exec(RuntimeErr::SqlxError(error))
        | DbErr::Query(RuntimeErr::SqlxError(error)) => match error.as_database_error() {
            Some(error) => ("database_response", error.code()),
            None => ("driver", None),
        },
        DbErr::ConnectionAcquire(_) => ("pool", None),
        DbErr::Type(_) | DbErr::TryIntoErr { .. } => ("decode", None),
        DbErr::RecordNotUpdated => ("no_update", None),
        _ => ("storage", None),
    };
    tracing::error!(
        stage,
        kind,
        sqlstate = sqlstate.as_deref().unwrap_or(""),
        error_code = "auth_refresh_storage_failure",
        "Session refresh storage operation failed"
    );
}

impl AuthLifecycleService {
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

    pub(super) async fn find_user_for_login_in_tx(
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
                verify_sqlite_lock_observation(result.rows_affected(), query.one(txn).await?)
                    .map_err(AuthLifecycleError::from)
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
    pub(super) async fn find_session_record_for_update_in_tx(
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
                verify_sqlite_lock_observation(result.rows_affected(), query().one(txn).await?)
                    .map_err(AuthLifecycleError::from)
            }
            _ => Err(AuthLifecycleError::Internal(Error::InternalServerError)),
        }
    }

    /// History is read under the exact session fence. Reserve only the mode
    /// actually needed: recovery and replay cleanup never insert history.
    /// The PostgreSQL FK parent guard is nonwaiting in the reverse direction.
    pub(super) async fn reserve_refresh_history_relation(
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
    pub(super) async fn find_refresh_session_for_update_in_tx(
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
    pub(super) async fn find_previous_refresh_session_for_update_in_tx(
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
                verify_sqlite_lock_observation(result.rows_affected(), query.one(txn).await?)
                    .map_err(AuthLifecycleError::from)?
            }
            _ => return Err(AuthLifecycleError::Internal(Error::InternalServerError)),
        };

        Ok(session)
    }

    pub(super) async fn refresh_with_config_db(
        db: &DatabaseConnection,
        config: &AuthConfig,
        tenant_id: uuid::Uuid,
        refresh_token: &str,
        require_email_verification: bool,
        retry_key: Option<&AuthRefreshRetryKey>,
        expected_session_id: Option<uuid::Uuid>,
    ) -> std::result::Result<(users::Model, AuthTokens), AuthLifecycleError> {
        rustok_auth::application_clock::admit_now(db)
            .await
            .map_err(AuthLifecycleError::from)
            .inspect_err(|error| report_refresh_storage_error("database_clock_admission", error))?;
        Self::credential_now(db, config)
            .await
            .inspect_err(|error| report_refresh_storage_error("preflight_clock", error))?;
        let token_hash = hash_refresh_token(refresh_token);
        let observed =
            Self::find_observed_refresh_session(db, tenant_id, &token_hash, expected_session_id)
                .await
                .inspect_err(|error| report_refresh_storage_error("observe_session", error))?;

        let txn = db
            .begin()
            .await
            .map_err(AuthLifecycleError::from)
            .inspect_err(|error| report_refresh_storage_error("begin", error))?;
        if !lock_active_auth_tenant(&txn, tenant_id)
            .await
            .map_err(AuthLifecycleError::from)
            .inspect_err(|error| report_refresh_storage_error("lock_tenant", error))?
        {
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

        let (txn, user, session, historical_rotation) =
            Self::lock_and_verify_refresh_session_in_tx(
                txn,
                config,
                tenant_id,
                &observed,
                &token_hash,
                expected_session_id,
                require_email_verification,
            )
            .await
            .inspect_err(|error| report_refresh_storage_error("lock_session", error))?;

        let absolute_deadline = session.absolute_deadline();
        let new_refresh_token = Self::derive_or_generate_refresh_token(
            config,
            tenant_id,
            session.id,
            retry_key,
            historical_rotation,
        )?;
        let new_token_hash = hash_refresh_token(&new_refresh_token);
        let recovery_rotation = Self::resolve_refresh_recovery_rotation(
            &txn,
            &token_hash,
            &new_token_hash,
            &session,
            historical_rotation,
            retry_key,
        )
        .await
        .inspect_err(|error| report_refresh_storage_error("observe_history", error))?;

        // History lookups can outlast the observed session or retry window.
        // Recheck at the transition, not at a timestamp taken before IO.
        let now = Self::credential_now(&txn, config).await?;
        if now >= absolute_deadline || now >= session.expires_at {
            return Err(AuthLifecycleError::SessionExpired);
        }
        Self::ensure_refresh_recovery_within_grace(recovery_rotation, now)?;

        let session_id = session.id;
        let (expected_session, expected_history) = Self::persist_or_recover_refresh_rotation(
            &txn,
            config,
            session,
            new_token_hash,
            recovery_rotation,
        )
        .await
        .inspect_err(|error| report_refresh_storage_error("persist_rotation", error))?;
        let expires_at = expected_session.effective_expires_at();

        Self::finalize_refresh_transaction(
            txn,
            config,
            tenant_id,
            user,
            session_id,
            expires_at,
            new_refresh_token,
            recovery_rotation,
            expected_session,
            expected_history,
        )
        .await
        .inspect_err(|error| report_refresh_storage_error("settle_rotation", error))
    }

    async fn find_observed_refresh_session(
        db: &DatabaseConnection,
        tenant_id: uuid::Uuid,
        token_hash: &str,
        expected_session_id: Option<uuid::Uuid>,
    ) -> Result<sessions::Model, AuthLifecycleError> {
        // Current and historical digests are only routing hints until the
        // tenant-scoped subject and session have been reloaded under locks.
        let observed = sessions::Entity::find()
            .filter(sessions::Column::TenantId.eq(tenant_id))
            .filter(sessions::Column::TokenHash.eq(token_hash))
            .one(db)
            .await
            .map_err(AuthLifecycleError::from)?;
        let observed = match observed {
            Some(session) => session,
            None => {
                let history = session_refresh_history::Entity::find_by_id(token_hash.to_owned())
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
        Ok(observed)
    }

    async fn lock_and_verify_refresh_session_in_tx(
        txn: DatabaseTransaction,
        config: &AuthConfig,
        tenant_id: uuid::Uuid,
        observed: &sessions::Model,
        token_hash: &str,
        expected_session_id: Option<uuid::Uuid>,
        require_email_verification: bool,
    ) -> Result<
        (
            DatabaseTransaction,
            users::Model,
            sessions::Model,
            Option<chrono::DateTime<chrono::FixedOffset>>,
        ),
        AuthLifecycleError,
    > {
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
            match Self::detect_refresh_reuse_in_tx(&txn, config, session, token_hash).await? {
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
        if now >= session.absolute_deadline() || now >= session.expires_at {
            return Err(AuthLifecycleError::SessionExpired);
        }
        Ok((txn, user, session, historical_rotation))
    }

    fn derive_or_generate_refresh_token(
        config: &AuthConfig,
        tenant_id: uuid::Uuid,
        session_id: uuid::Uuid,
        retry_key: Option<&AuthRefreshRetryKey>,
        historical_rotation: Option<chrono::DateTime<chrono::FixedOffset>>,
    ) -> Result<String, AuthLifecycleError> {
        match retry_key {
            Some(key) => key
                .derive_token(config, tenant_id, session_id)
                .map_err(AuthLifecycleError::from),
            None if historical_rotation.is_some() => Err(AuthLifecycleError::RefreshAlreadyRotated),
            None => generate_refresh_token().map_err(AuthLifecycleError::from),
        }
    }

    async fn resolve_refresh_recovery_rotation(
        txn: &DatabaseTransaction,
        token_hash: &str,
        new_token_hash: &str,
        session: &sessions::Model,
        historical_rotation: Option<chrono::DateTime<chrono::FixedOffset>>,
        retry_key: Option<&AuthRefreshRetryKey>,
    ) -> Result<Option<chrono::DateTime<chrono::FixedOffset>>, AuthLifecycleError> {
        if let Some(rotated_at) = historical_rotation {
            // A correct proof alone does not authorize an older generation.
            // Only the exact immediately preceding digest may recover the
            // current successor; history is the grace authority.
            if session.previous_token_hash.as_deref() != Some(token_hash)
                || new_token_hash != session.token_hash
            {
                return Err(AuthLifecycleError::RefreshAlreadyRotated);
            }
            Ok(Some(rotated_at))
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
                .one(txn)
                .await
                .map_err(AuthLifecycleError::from)?;
            let rotated_at = history
                .and_then(|history| history.rotated_at)
                .ok_or(AuthLifecycleError::RefreshAlreadyRotated)?;
            Ok(Some(rotated_at))
        } else {
            // Reusing an operation key must never resurrect a historical
            // digest as a new active credential.
            if session_refresh_history::Entity::find_by_id(new_token_hash.to_owned())
                .one(txn)
                .await
                .map_err(AuthLifecycleError::from)?
                .is_some()
            {
                return Err(AuthLifecycleError::RefreshAlreadyRotated);
            }
            Ok(None)
        }
    }

    async fn persist_or_recover_refresh_rotation(
        txn: &DatabaseTransaction,
        config: &AuthConfig,
        session: sessions::Model,
        new_token_hash: String,
        recovery_rotation: Option<chrono::DateTime<chrono::FixedOffset>>,
    ) -> Result<(sessions::Model, session_refresh_history::Model), AuthLifecycleError> {
        let session_id = session.id;
        if let Some(rotated_at) = recovery_rotation {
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
            return Ok((session, history));
        }

        Self::reserve_refresh_history_relation(txn, true).await?;
        // Relation admission must precede the fresh mutation timestamp.
        let now = Self::credential_now(txn, config).await?;
        if !session.is_active_at(now) {
            return Err(AuthLifecycleError::SessionExpired);
        }
        let absolute_deadline = session.absolute_deadline();
        let expires_at =
            Self::session_expiration(now, config.refresh_expiration())?.min(absolute_deadline);
        let rotated_at = recovery_persisted_timestamp(txn, now)?;
        let persisted_expiry = recovery_persisted_timestamp(txn, expires_at)?;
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
            let cap = recovery_persisted_timestamp(txn, absolute_deadline)?;
            expected.absolute_expires_at = Some(cap);
            session_model.absolute_expires_at = Set(Some(cap));
        }
        session_model.expires_at = Set(persisted_expiry);
        session_model.last_used_at = Set(Some(rotated_at));
        session_model.updated_at = Set(rotated_at);
        // The UPDATE owns outgoing history creation through the Auth
        // rotation-effect trigger. RETURNING is not the final row.
        session_model.update(txn).await?;
        let history = session_refresh_history::Model {
            token_hash: replaced_token_hash,
            session_id,
            rotated_at: Some(rotated_at),
        };
        Ok((expected, history))
    }

    #[allow(clippy::too_many_arguments)]
    async fn finalize_refresh_transaction(
        txn: DatabaseTransaction,
        config: &AuthConfig,
        tenant_id: uuid::Uuid,
        user: users::Model,
        session_id: uuid::Uuid,
        expires_at: chrono::DateTime<Utc>,
        new_refresh_token: String,
        recovery_rotation: Option<chrono::DateTime<chrono::FixedOffset>>,
        expected_session: sessions::Model,
        expected_history: session_refresh_history::Model,
    ) -> Result<(users::Model, AuthTokens), AuthLifecycleError> {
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

    pub(super) fn ensure_refresh_recovery_within_grace(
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
    pub(super) async fn detect_refresh_reuse_after_tenant_deactivation(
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
}
