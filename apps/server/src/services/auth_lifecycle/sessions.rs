use chrono::{Duration, Utc};
use rustok_auth::CredentialAuthority;
use rustok_events::DomainEvent;
use sea_orm::{
    AccessMode, ActiveModelTrait, ColumnTrait, Condition, ConnectionTrait, DatabaseBackend,
    DatabaseConnection, DatabaseTransaction, EntityTrait, IsolationLevel, QueryFilter, QueryOrder,
    QuerySelect, Set, Statement, TransactionTrait, sea_query::Expr,
};

use crate::auth::{AuthConfig, generate_refresh_token, hash_refresh_token};
use crate::error::Error;
use crate::models::{_entities::session_refresh_history, sessions, users};
use crate::services::rbac_service::RbacService;
use crate::services::server_runtime_context::ServerRuntimeContext;

use super::AuthLifecycleService;
use super::metrics::MAX_SESSION_LIST_LIMIT;
use super::recovery::recovery_persisted_timestamp;
use super::types::{
    AuthLifecycleError, BulkSessionRevocation, PreparedSessionTokens, ProvingSessionUse,
};

enum SessionView {
    Active { after: Option<uuid::Uuid> },
    History,
}

fn invalid_session_cursor() -> AuthLifecycleError {
    AuthLifecycleError::Validation(
        "Invalid active session cursor; start from the first page".into(),
    )
}

impl AuthLifecycleService {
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
        let token_hash =
            rustok_auth::hash_presented_refresh_token(refresh_token).ok_or_else(|| {
                if expected_session_id.is_some() {
                    AuthLifecycleError::SessionLineageMismatch
                } else {
                    AuthLifecycleError::InvalidRefreshToken
                }
            })?;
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

    pub(super) async fn logout_observed_session(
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

    pub(super) async fn logout_db(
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
    pub(super) async fn write_exact_session_revocation(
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

    pub(super) async fn verify_exact_session_revocation(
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

    /// List the proving session first, then the newest other active sessions, within the limit.
    pub async fn list_sessions_runtime(
        ctx: &ServerRuntimeContext,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        authority: CredentialAuthority,
        limit: u64,
        after: Option<uuid::Uuid>,
    ) -> Result<Vec<sessions::Model>, AuthLifecycleError> {
        Self::read_session_view(
            ctx,
            tenant_id,
            user_id,
            authority,
            limit,
            SessionView::Active { after },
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
            SessionView::Active { after } => {
                let boundary = match after {
                    None => None,
                    Some(id) if !id.is_nil() && id != session.id => Some(
                        sessions::Entity::find_by_id(id)
                            .filter(sessions::Column::TenantId.eq(tenant_id))
                            .filter(sessions::Column::UserId.eq(user_id))
                            .one(&tx)
                            .await?
                            .ok_or_else(invalid_session_cursor)?,
                    ),
                    Some(_) => return Err(invalid_session_cursor()),
                };
                // A retained cursor remains usable after revocation or expiry.
                // Reserve one slot for the already proven row from this same
                // snapshot, rather than hoping it is among the newest rows.
                let cap = Self::clamp_session_list_limit(limit);
                let mut rows = vec![session.clone()];
                if cap > 1 {
                    rows.extend(
                        Self::list_active_sessions_at(
                            &tx,
                            tenant_id,
                            user_id,
                            cap - 1,
                            now,
                            Some(session.id),
                            boundary.as_ref(),
                        )
                        .await?,
                    );
                }
                rows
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
    pub(super) async fn list_sessions_db(
        db: &DatabaseConnection,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        limit: u64,
    ) -> Result<Vec<sessions::Model>, AuthLifecycleError> {
        let now = rustok_auth::application_clock::verified_now(db).await?;
        Self::list_active_sessions_at(db, tenant_id, user_id, limit, now, None, None).await
    }

    async fn list_active_sessions_at(
        db: &impl ConnectionTrait,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        limit: u64,
        now: chrono::DateTime<Utc>,
        except_session_id: Option<uuid::Uuid>,
        after: Option<&sessions::Model>,
    ) -> Result<Vec<sessions::Model>, AuthLifecycleError> {
        let limit = Self::clamp_session_list_limit(limit);
        let original_cutoff = now
            .checked_sub_signed(Duration::days(sessions::SESSION_ABSOLUTE_LIFETIME_DAYS))
            .ok_or(AuthLifecycleError::Internal(Error::InternalServerError))?;
        let query = Self::session_read_query(db, tenant_id, user_id)?
            .filter(sessions::Column::RevokedAt.is_null());
        let query = if let Some(id) = except_session_id {
            query.filter(sessions::Column::Id.ne(id))
        } else {
            query
        };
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
        // Match the exact ORDER BY on both backends. In particular, SQLite
        // normalizes offset-bearing timestamps (and their precision) first.
        let query = if let Some(after) = after {
            let at = after.created_at;
            let (earlier, same_instant) = match db.get_database_backend() {
                DatabaseBackend::Sqlite => (
                    Expr::cust_with_values("julianday(created_at) < julianday(?)", [at]),
                    Expr::cust_with_values("julianday(created_at) = julianday(?)", [at]),
                ),
                _ => (
                    sessions::Column::CreatedAt.lt(at),
                    sessions::Column::CreatedAt.eq(at),
                ),
            };
            query.filter(
                Condition::any().add(earlier).add(
                    Condition::all()
                        .add(same_instant)
                        .add(sessions::Column::Id.lt(after.id)),
                ),
            )
        } else {
            query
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

    /// Retire the other sessions, preserving the proving session. Report only
    /// the sessions that were active at the checked transition time.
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
    pub(super) async fn revoke_admitted_sessions_db(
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
            Self::revoke_single_target_session_in_tx(&tx, tenant_id, user_id, target_id, now)
                .await?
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
            receipt.active_count()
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

    async fn revoke_single_target_session_in_tx(
        tx: &DatabaseTransaction,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        target_id: uuid::Uuid,
        now: chrono::DateTime<Utc>,
    ) -> Result<u64, AuthLifecycleError> {
        if tx.get_database_backend() == DatabaseBackend::Postgres {
            tx.query_all_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT id FROM sessions WHERE tenant_id = $1 AND user_id = $2 AND id = $3 AND revoked_at IS NULL FOR UPDATE NOWAIT",
                [tenant_id.into(), user_id.into(), target_id.into()],
            ))
            .await?;
        }
        // The user fence and PostgreSQL target probe protect this exact
        // live row. Missing, foreign and already revoked rows remain no-ops.
        let target = sessions::Entity::find_by_id(target_id)
            .filter(sessions::Column::TenantId.eq(tenant_id))
            .filter(sessions::Column::UserId.eq(user_id))
            .filter(sessions::Column::RevokedAt.is_null())
            .one(tx)
            .await?;
        if let Some(target) = target {
            let expected = Self::write_exact_session_revocation(tx, target, now, false).await?;
            Self::verify_exact_session_revocation(tx, &expected).await?;
            Ok(1)
        } else {
            Ok(0)
        }
    }

    #[cfg(test)]
    pub(super) async fn create_session_and_tokens_db(
        db: &DatabaseConnection,
        config: &AuthConfig,
        tenant_id: uuid::Uuid,
        user: &users::Model,
        ip_address: Option<String>,
        user_agent: Option<String>,
    ) -> std::result::Result<super::types::AuthTokens, AuthLifecycleError> {
        rustok_auth::application_clock::admit_now(db).await?;
        let tx = db.begin().await.map_err(AuthLifecycleError::from)?;
        if !rustok_auth::lock_active_auth_tenant(&tx, tenant_id).await? {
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

    pub(super) async fn create_session_and_tokens_in_tx(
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
        let expected = Self::insert_new_session_in_tx(
            db, config, tenant_id, user.id, token_hash, ip_address, user_agent, now,
        )
        .await?;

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

    #[allow(clippy::too_many_arguments)]
    async fn insert_new_session_in_tx(
        db: &DatabaseTransaction,
        config: &AuthConfig,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        token_hash: String,
        ip_address: Option<String>,
        user_agent: Option<String>,
        now: chrono::DateTime<Utc>,
    ) -> Result<sessions::Model, AuthLifecycleError> {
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
            user_id,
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
        Ok(expected)
    }

    pub(super) async fn verify_new_session_settlement(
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

    pub(super) fn remaining_refresh_lifetime(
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

    pub(super) fn session_expiration(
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

    pub(super) fn clamp_session_list_limit(limit: u64) -> u64 {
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
        Self::lock_user_sessions_for_bulk_revocation(db, tenant_id, user_id, except_session_id)
            .await?;
        let mut targets = sessions::Entity::find()
            .filter(sessions::Column::TenantId.eq(tenant_id))
            .filter(sessions::Column::UserId.eq(user_id))
            .filter(sessions::Column::RevokedAt.is_null());
        if let Some(id) = except_session_id {
            targets = targets.filter(sessions::Column::Id.ne(id));
        }
        let mut expected = targets.order_by_asc(sessions::Column::Id).all(db).await?;
        // Use the canonical effective expiry (sliding and absolute) before
        // applying revocation. Keep expired unrevoked rows in the write set
        // and in the settlement receipt, but not in the live-session count.
        let mut active_before_revocation = 0;
        let revoked_at = recovery_persisted_timestamp(db, now)?;
        for row in &mut expected {
            active_before_revocation += u64::from(row.is_active_at(now));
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
            active_before_revocation,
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

    async fn lock_user_sessions_for_bulk_revocation(
        db: &DatabaseTransaction,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        except_session_id: Option<uuid::Uuid>,
    ) -> Result<(), AuthLifecycleError> {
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
                Ok(())
            }
            DatabaseBackend::Sqlite => Ok(()),
            _ => {
                Err(sea_orm::DbErr::Custom("unsupported session revocation database".into()).into())
            }
        }
    }

    /// Recheck the previously fenced scope without taking more write locks.
    pub(super) async fn verify_session_revocation_settlement(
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
    pub(super) async fn revoke_user_sessions_db(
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
