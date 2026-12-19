/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 * You may not remove or alter this copyright notice or license header.
 */

//! Authentication artifact retention shared by the host worker and operator CLI.
//! Destructive expiry decisions need corroborated time, not signing authority.
use chrono::{DateTime, Duration, Utc};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, DbErr, IsolationLevel,
    Statement, TransactionTrait,
};

use crate::application_clock::{
    admit_with_clock, application_clock, clock_unavailable, observe_with_floor,
};
use crate::jwt_clock::ClockGuard;
use uuid::Uuid;

pub const AUTH_ARTIFACT_RETENTION_DAYS: i64 = 30;
pub const OAUTH_TOKEN_RETENTION_DAYS: i64 = 120;
pub const OAUTH_AUTHORIZATION_CODE_RETENTION_DAYS: i64 = OAUTH_TOKEN_RETENTION_DAYS;

// Do not delete at the edge of the documented host/DB skew and sample
// uncertainty. A small delay is safer than losing replay evidence.
const RETENTION_CLOCK_MARGIN_MS: i64 = 2_000;

#[derive(Debug, Default, Clone, Copy)]
pub struct AuthRetentionPurge {
    pub sessions: u64,
    pub invite_consumptions: u64,
    pub invites: u64,
    pub email_change_requests: u64,
    pub recovery_email_intents: u64,
    pub recovery_email_cancelled: u64,
    pub oauth_tokens: u64,
    pub oauth_authorization_codes: u64,
}

fn parameter(backend: DbBackend) -> Result<&'static str, DbErr> {
    match backend {
        DbBackend::Postgres => Ok("$1"),
        DbBackend::Sqlite => Ok("?"),
        _ => Err(DbErr::Custom("Unsupported auth retention database".into())),
    }
}

async fn verified_now(
    tx: &DatabaseTransaction,
    clock: &ClockGuard,
) -> Result<DateTime<Utc>, DbErr> {
    let sample = observe_with_floor(tx, clock).await?;
    conservative_now(sample.host_before, sample.database_now)
}

fn conservative_now(
    host_before: DateTime<Utc>,
    db_now: DateTime<Utc>,
) -> Result<DateTime<Utc>, DbErr> {
    host_before
        .min(db_now)
        .checked_sub_signed(Duration::milliseconds(RETENTION_CLOCK_MARGIN_MS))
        .ok_or_else(clock_unavailable)
}

fn cutoff(now: DateTime<Utc>, days: i64) -> Result<DateTime<Utc>, DbErr> {
    now.checked_sub_signed(Duration::days(days))
        .ok_or_else(clock_unavailable)
}

async fn delete_before(
    tx: &DatabaseTransaction,
    table: &'static str,
    now: DateTime<Utc>,
    inclusive: bool,
) -> Result<u64, DbErr> {
    let backend = tx.get_database_backend();
    let param = parameter(backend)?;
    let comparison = if inclusive { "<=" } else { "<" };
    // Row NOWAIT does not cover the implicit DELETE relation lock.
    if backend == DbBackend::Postgres {
        tx.execute_unprepared(&format!("LOCK TABLE {table} IN ROW EXCLUSIVE MODE NOWAIT"))
            .await?;
    }
    // Table identifiers are fixed owner constants, never user input.
    // Do not block on an earlier owner's child row while retaining other
    // expired artifacts from this sweep. A busy candidate aborts the sweep.
    let sql = match backend {
        DbBackend::Postgres => format!(
            "WITH candidates AS MATERIALIZED (
                 SELECT id FROM {table} WHERE isfinite(expires_at) AND expires_at {comparison} {param}
                 ORDER BY id FOR UPDATE NOWAIT
             )
             DELETE FROM {table} target USING candidates
             WHERE target.id = candidates.id"
        ),
        DbBackend::Sqlite => format!(
            "DELETE FROM {table} WHERE julianday(expires_at) {comparison} julianday({param})"
        ),
        _ => return Err(DbErr::Custom("Unsupported auth retention database".into())),
    };
    Ok(tx
        .execute_raw(Statement::from_sql_and_values(backend, sql, [now.into()]))
        .await?
        .rows_affected())
}

/// Legacy receipts can have a different expiry from the issuance ledger.
/// Leave them alone until the ledger's own retention horizon is reached.
async fn delete_expired_invite_receipts(
    tx: &DatabaseTransaction,
    cutoff: DateTime<Utc>,
) -> Result<u64, DbErr> {
    let backend = tx.get_database_backend();
    let param = parameter(backend)?;
    if backend == DbBackend::Postgres {
        tx.execute_unprepared("LOCK TABLE auth_invite_consumptions IN ROW EXCLUSIVE MODE NOWAIT")
            .await?;
    }
    let expiry = match backend {
        DbBackend::Postgres => format!("isfinite(c.expires_at) AND c.expires_at < {param}"),
        DbBackend::Sqlite => format!("julianday(c.expires_at) < julianday({param})"),
        _ => return Err(DbErr::Custom("Unsupported auth retention database".into())),
    };
    let predicate = format!(
        "{expiry} AND NOT EXISTS (
             SELECT 1 FROM auth_invites i WHERE i.token_hash = c.token_hash)"
    );
    let sql = match backend {
        DbBackend::Postgres => format!(
            "WITH candidates AS MATERIALIZED (
                SELECT c.id FROM auth_invite_consumptions c WHERE {predicate}
                ORDER BY c.id FOR UPDATE OF c NOWAIT
             ) DELETE FROM auth_invite_consumptions c USING candidates
             WHERE c.id = candidates.id"
        ),
        _ => format!("DELETE FROM auth_invite_consumptions AS c WHERE {predicate}"),
    };
    Ok(tx
        .execute_raw(Statement::from_sql_and_values(
            backend,
            sql,
            [cutoff.into()],
        ))
        .await?
        .rows_affected())
}

// A session's authority ends at the earliest of its sliding deadline,
// explicit absolute deadline and original birth cap. Retention also
// preserves any more recent terminal or rotation evidence.
fn postgres_session_retention_predicate(cutoff: &str, birth_cutoff: &str) -> String {
    format!(
        "(s.expires_at < {cutoff} OR s.absolute_expires_at < {cutoff}
          OR s.created_at < {birth_cutoff})
         AND isfinite(s.created_at) AND isfinite(s.expires_at)
         AND (s.absolute_expires_at IS NULL OR isfinite(s.absolute_expires_at))
         AND (s.revoked_at IS NULL OR (isfinite(s.revoked_at) AND s.revoked_at < {cutoff}))
         AND (s.previous_token_revoked_at IS NULL OR
             (isfinite(s.previous_token_revoked_at) AND s.previous_token_revoked_at < {cutoff}))
         AND NOT EXISTS (
             SELECT 1 FROM session_refresh_history h WHERE h.session_id = s.id
               AND h.rotated_at IS NOT NULL AND
                   (NOT isfinite(h.rotated_at) OR h.rotated_at >= {cutoff})
         )"
    )
}

const SQLITE_SESSION_RETENTION_PREDICATE: &str =
    "(julianday(s.expires_at) < julianday(?1)
      OR julianday(s.absolute_expires_at) < julianday(?1)
      OR julianday(s.created_at) < julianday(?2))
     AND julianday(s.created_at) IS NOT NULL
     AND julianday(s.expires_at) IS NOT NULL
     AND (s.absolute_expires_at IS NULL OR julianday(s.absolute_expires_at) IS NOT NULL)
     AND (s.revoked_at IS NULL OR julianday(s.revoked_at) < julianday(?1))
     AND (s.previous_token_revoked_at IS NULL OR julianday(s.previous_token_revoked_at) < julianday(?1))
     AND NOT EXISTS (
         SELECT 1 FROM session_refresh_history h WHERE h.session_id = s.id
           AND h.rotated_at IS NOT NULL AND
               (julianday(h.rotated_at) IS NULL OR julianday(h.rotated_at) >= julianday(?1))
     )";

/// The session DELETE cascades to history. Pin exact parent IDs first,
/// then use a fresh READ COMMITTED statement to fence their history: a
/// child committed before the parent lock may not be visible to the first
/// snapshot. The parent FOR UPDATE prevents new FK children until commit.
async fn delete_expired_sessions(
    tx: &DatabaseTransaction,
    cutoff: DateTime<Utc>,
) -> Result<u64, DbErr> {
    let birth_cutoff = cutoff
        .checked_sub_signed(Duration::days(crate::SESSION_ABSOLUTE_LIFETIME_DAYS))
        .ok_or_else(clock_unavailable)?;
    match tx.get_database_backend() {
        DbBackend::Sqlite => {
            // SQLite stores offset timestamps as text. Compare normalized
            // instants and retain ambiguous/invalid dates rather than deleting.
            return Ok(tx
                .execute_raw(Statement::from_sql_and_values(
                    DbBackend::Sqlite,
                    format!("DELETE FROM sessions AS s WHERE {SQLITE_SESSION_RETENTION_PREDICATE}"),
                    [cutoff.into(), birth_cutoff.into()],
                ))
                .await?
                .rows_affected());
        }
        DbBackend::Postgres => {}
        _ => return Err(DbErr::Custom("Unsupported auth retention database".into())),
    }
    tx.execute_unprepared("LOCK TABLE sessions IN ROW EXCLUSIVE MODE NOWAIT")
        .await?;
    tx.execute_unprepared("LOCK TABLE session_refresh_history IN ROW EXCLUSIVE MODE NOWAIT")
        .await?;
    tx.execute_unprepared(
        "DO $$ BEGIN
            IF row_security_active('sessions'::regclass)
               OR row_security_active('session_refresh_history'::regclass) THEN
                RAISE EXCEPTION 'Session retention requires complete evidence visibility'
                    USING ERRCODE = '42501';
            END IF;
        END $$;",
    )
    .await?;
    let predicate = postgres_session_retention_predicate("$1", "$2");
    let rows = tx
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            format!(
                "SELECT s.id FROM sessions s WHERE {predicate}
                 ORDER BY s.id FOR UPDATE OF s NOWAIT"
            ),
            [cutoff.into(), birth_cutoff.into()],
        ))
        .await?;
    let ids = rows
        .into_iter()
        .map(|row| row.try_get::<Uuid>("", "id"))
        .collect::<Result<Vec<_>, DbErr>>()?;
    if ids.is_empty() {
        return Ok(0);
    }
    // One bound value avoids one query per session or a variable-sized
    // parameter list. Both subsequent statements use exactly the pinned IDs.
    let keys = serde_json::to_string(&ids).map_err(|e| DbErr::Custom(e.to_string()))?;
    tx.query_all_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT h.token_hash FROM session_refresh_history h
         JOIN jsonb_array_elements_text(CAST(CAST($1 AS text) AS jsonb)) AS candidate(id)
           ON h.session_id = candidate.id::uuid
         ORDER BY h.session_id, h.token_hash FOR UPDATE OF h NOWAIT",
        [keys.clone().into()],
    ))
    .await?;
    // A rotation may have committed between candidate observation and row
    // locking. Re-evaluate the exact same fixed cutoff against fresh history
    // after locking both parent and child rows; never delete from a stale hint.
    let predicate = postgres_session_retention_predicate("$2", "$3");
    let result = tx
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            format!(
                "DELETE FROM sessions s
         USING jsonb_array_elements_text(CAST(CAST($1 AS text) AS jsonb)) AS candidate(id)
         WHERE s.id = candidate.id::uuid AND {predicate}"
            ),
            [keys.into(), cutoff.into(), birth_cutoff.into()],
        ))
        .await?;
    Ok(result.rows_affected())
}

/// Lock OAuth owner applications before any child deletion in the sweep.
/// The candidate query is only a hint: all subsequent OAuth deletion is
/// restricted to these exact application IDs. A new candidate on another
/// application is left for the next sweep.
async fn lock_oauth_retention_apps(
    tx: &DatabaseTransaction,
    token_cutoff: DateTime<Utc>,
    code_cutoff: DateTime<Utc>,
) -> Result<Vec<Uuid>, DbErr> {
    tx.execute_unprepared("LOCK TABLE oauth_apps IN ROW SHARE MODE NOWAIT")
        .await?;
    tx.execute_unprepared(
        "LOCK TABLE oauth_tokens, oauth_authorization_codes IN ROW EXCLUSIVE MODE NOWAIT",
    )
    .await?;
    let rows = tx
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT app.id FROM oauth_apps app
         WHERE EXISTS (SELECT 1 FROM oauth_tokens t WHERE t.app_id = app.id
                       AND isfinite(t.expires_at) AND t.expires_at < $1)
            OR EXISTS (SELECT 1 FROM oauth_authorization_codes c WHERE c.app_id = app.id
                       AND isfinite(c.expires_at) AND c.expires_at < $2)
         ORDER BY app.id FOR UPDATE OF app NOWAIT",
            [token_cutoff.into(), code_cutoff.into()],
        ))
        .await?;
    rows.into_iter().map(|row| row.try_get("", "id")).collect()
}

async fn delete_postgres_oauth_artifacts(
    tx: &DatabaseTransaction,
    apps: Vec<Uuid>,
    token_cutoff: DateTime<Utc>,
    code_cutoff: DateTime<Utc>,
    report: &mut AuthRetentionPurge,
) -> Result<(), DbErr> {
    for app in apps {
        // Root first. The credential FK guard retains the app and family
        // root on insertion; a cooperating exchange cannot append here.
        let roots = tx
            .query_all_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT root.id FROM oauth_tokens root
             WHERE root.app_id = $1 AND root.id = root.family_id
               AND isfinite(root.expires_at) AND root.expires_at < $2
               AND NOT EXISTS (SELECT 1 FROM oauth_tokens member
                   WHERE member.family_id = root.id
                     AND (member.expires_at IS NULL OR NOT isfinite(member.expires_at)
                          OR member.expires_at >= $2))
             ORDER BY root.id FOR UPDATE OF root NOWAIT",
                [app.into(), token_cutoff.into()],
            ))
            .await?;
        for root in roots {
            let family: Uuid = root.try_get("", "id")?;
            // Do not rely on the earlier MAX/NOT EXISTS snapshot. Lock every
            // member, including a member that became ineligible meanwhile.
            tx.query_all_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT id FROM oauth_tokens WHERE family_id = $1
                 ORDER BY id FOR UPDATE NOWAIT",
                [family.into()],
            ))
            .await?;
            let descendants = tx
                .execute_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "DELETE FROM oauth_tokens t WHERE t.family_id = $1 AND t.id <> t.family_id
                   AND NOT EXISTS (SELECT 1 FROM oauth_tokens member
                       WHERE member.family_id = $1
                         AND (member.expires_at IS NULL OR NOT isfinite(member.expires_at)
                              OR member.expires_at >= $2))",
                    [family.into(), token_cutoff.into()],
                ))
                .await?;
            let root = tx
                .execute_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "DELETE FROM oauth_tokens t WHERE t.id = $1 AND t.family_id = $1
                   AND isfinite(t.expires_at) AND t.expires_at < $2
                   AND NOT EXISTS (SELECT 1 FROM oauth_tokens member
                       WHERE member.family_id = $1 AND member.id <> $1)",
                    [family.into(), token_cutoff.into()],
                ))
                .await?;
            report.oauth_tokens += descendants.rows_affected() + root.rows_affected();
        }
        // Authorization-code replay evidence is kept until its last
        // registered token disappears. The app fence spans both operations.
        report.oauth_authorization_codes += tx.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "WITH candidates AS MATERIALIZED (
                 SELECT c.id FROM oauth_authorization_codes c
                 WHERE c.app_id = $1 AND isfinite(c.expires_at) AND c.expires_at < $2
                   AND NOT EXISTS (SELECT 1 FROM oauth_tokens t WHERE t.authorization_code_id = c.id)
                 ORDER BY c.id FOR UPDATE OF c NOWAIT
             )
             DELETE FROM oauth_authorization_codes c USING candidates WHERE c.id = candidates.id",
            [app.into(), code_cutoff.into()],
        )).await?.rows_affected();
    }
    Ok(())
}

// Recovery evidence is retained at least 30 days after all relevant
// deadlines/outcomes. In particular, a recent operator decision is never
// pruned by the older quarantine timestamp. Keep expiry cancellation in
// the same owner sweep even if the delivery worker is unavailable.
async fn retain_recovery_email_intents(
    tx: &DatabaseTransaction,
    now: DateTime<Utc>,
    common_cutoff: DateTime<Utc>,
    report: &mut AuthRetentionPurge,
) -> Result<(), DbErr> {
    let backend = tx.get_database_backend();
    let now = now.timestamp();
    let cutoff = common_cutoff.timestamp();
    let (cancel, delete) = match backend {
        DbBackend::Postgres => {
            tx.execute_unprepared("LOCK TABLE auth_recovery_email_intents IN ROW EXCLUSIVE MODE NOWAIT").await?;
            (
                "WITH candidates AS MATERIALIZED (
                    SELECT id FROM auth_recovery_email_intents
                    WHERE status IN ('pending', 'retryable_refusal') AND expires_at <= $1
                        AND (settled_at IS NULL OR settled_at <= $1)
                    ORDER BY id FOR UPDATE NOWAIT
                 ) UPDATE auth_recovery_email_intents i SET status = 'cancelled',
                    settled_at = $1, next_attempt_at = NULL
                 FROM candidates c WHERE i.id = c.id",
                "WITH candidates AS MATERIALIZED (
                    SELECT id FROM auth_recovery_email_intents
                    WHERE status IN ('accepted', 'cancelled', 'terminal_refusal')
                        AND expires_at < $1 AND settled_at < $1
                        AND (reconciled_at IS NULL OR reconciled_at < $1)
                    ORDER BY id FOR UPDATE NOWAIT
                 ) DELETE FROM auth_recovery_email_intents i USING candidates c WHERE i.id = c.id",
            )
        }
        DbBackend::Sqlite => (
            "UPDATE auth_recovery_email_intents SET status = 'cancelled', settled_at = ?1, next_attempt_at = NULL
             WHERE status IN ('pending', 'retryable_refusal') AND expires_at <= ?1
                AND (settled_at IS NULL OR settled_at <= ?1)",
            "DELETE FROM auth_recovery_email_intents
             WHERE status IN ('accepted', 'cancelled', 'terminal_refusal')
                AND expires_at < ?1 AND settled_at < ?1 AND (reconciled_at IS NULL OR reconciled_at < ?1)",
        ),
        _ => return Err(DbErr::Custom("Unsupported Auth recovery email retention database".into())),
    };
    report.recovery_email_cancelled = tx
        .execute_raw(Statement::from_sql_and_values(
            backend,
            cancel,
            [now.into()],
        ))
        .await?
        .rows_affected();
    report.recovery_email_intents = tx
        .execute_raw(Statement::from_sql_and_values(
            backend,
            delete,
            [cutoff.into()],
        ))
        .await?
        .rows_affected();
    Ok(())
}

async fn delete_artifacts(
    tx: &DatabaseTransaction,
    now: DateTime<Utc>,
    sessions_only: bool,
) -> Result<AuthRetentionPurge, DbErr> {
    let common_cutoff = cutoff(now, AUTH_ARTIFACT_RETENTION_DAYS)?;
    let backend = tx.get_database_backend();
    if backend == DbBackend::Postgres {
        // A global destructive sweep must see every member and linked row.
        // PostgreSQL row_security=off raises an error if a query would be
        // subject to RLS; it does not bypass policies. Keep it transaction-local.
        tx.execute_unprepared("SET LOCAL row_security = off")
            .await?;
    }
    let oauth_cutoff = cutoff(now, OAUTH_TOKEN_RETENTION_DAYS)?;
    let code_cutoff = cutoff(now, OAUTH_AUTHORIZATION_CODE_RETENTION_DAYS)?;
    let apps = if !sessions_only && backend == DbBackend::Postgres {
        lock_oauth_retention_apps(tx, oauth_cutoff, code_cutoff).await?
    } else {
        Vec::new()
    };
    let mut report = AuthRetentionPurge {
        sessions: delete_expired_sessions(tx, common_cutoff).await?,
        ..Default::default()
    };
    if sessions_only {
        return Ok(report);
    }
    // A receipt may be pruned only after its issuance ledger is gone.
    report.invites = delete_before(tx, "auth_invites", common_cutoff, false).await?;
    report.invite_consumptions = delete_expired_invite_receipts(tx, common_cutoff).await?;
    report.email_change_requests =
        delete_before(tx, "auth_email_change_requests", now, true).await?;
    retain_recovery_email_intents(tx, now, common_cutoff, &mut report).await?;

    if backend == DbBackend::Postgres {
        delete_postgres_oauth_artifacts(tx, apps, oauth_cutoff, code_cutoff, &mut report).await?;
        return Ok(report);
    }

    // SQLite serializes writers. Compare instants, not offset-bearing text.
    // MAX(julianday(...)) alone would ignore unparseable member deadlines.
    // A family is eligible only when every member has a known, old expiry.
    // Descendants precede the root; linked code evidence remains protected.
    if backend != DbBackend::Sqlite {
        return Err(DbErr::Custom("Unsupported auth retention database".into()));
    }
    let descendants = tx
        .execute_raw(Statement::from_sql_and_values(
            backend,
            "DELETE FROM oauth_tokens WHERE id <> family_id
           AND family_id IN (
               SELECT family_id FROM oauth_tokens GROUP BY family_id
               HAVING COUNT(*) = COUNT(julianday(expires_at))
                  AND MAX(julianday(expires_at)) < julianday(?1)
           )",
            [oauth_cutoff.into()],
        ))
        .await?;
    let roots = tx
        .execute_raw(Statement::from_sql_and_values(
            backend,
            "DELETE FROM oauth_tokens WHERE id = family_id
           AND julianday(expires_at) < julianday(?1)
           AND NOT EXISTS (SELECT 1 FROM oauth_tokens member
               WHERE member.family_id = oauth_tokens.id AND member.id <> oauth_tokens.id)",
            [oauth_cutoff.into()],
        ))
        .await?;
    report.oauth_tokens = descendants.rows_affected() + roots.rows_affected();
    report.oauth_authorization_codes = tx
        .execute_raw(Statement::from_sql_and_values(
            backend,
            "DELETE FROM oauth_authorization_codes
           WHERE julianday(expires_at) < julianday(?1)
           AND NOT EXISTS (SELECT 1 FROM oauth_tokens token
               WHERE token.authorization_code_id = oauth_authorization_codes.id)",
            [code_cutoff.into()],
        ))
        .await?
        .rows_affected();
    Ok(report)
}

async fn finish_purge(
    tx: DatabaseTransaction,
    result: Result<AuthRetentionPurge, DbErr>,
) -> Result<AuthRetentionPurge, DbErr> {
    match result {
        Ok(report) => {
            tx.commit().await?;
            Ok(report)
        }
        Err(error) => {
            tx.rollback().await?;
            Err(error)
        }
    }
}

async fn purge(
    db: &DatabaseConnection,
    clock: &ClockGuard,
    sessions_only: bool,
) -> Result<AuthRetentionPurge, DbErr> {
    admit_with_clock(db, clock).await?;
    let tx = match db.get_database_backend() {
        DbBackend::Postgres => {
            db.begin_with_config(Some(IsolationLevel::ReadCommitted), None)
                .await?
        }
        DbBackend::Sqlite => db.begin().await?,
        _ => return Err(DbErr::Custom("Unsupported auth retention database".into())),
    };
    let result = async {
        let now = verified_now(&tx, clock).await?;
        let report = delete_artifacts(&tx, now, sessions_only).await?;
        // Never advance deletion cutoffs during a sweep. Require another
        // bounded observation on the same transaction before committing.
        let final_now = verified_now(&tx, clock).await?;
        if final_now < now {
            clock.trip();
            return Err(clock_unavailable());
        }
        Ok(report)
    }
    .await;
    finish_purge(tx, result).await
}

/// Complete transactional worker sweep, with a process-lifetime clock latch.
pub async fn purge_expired_auth_artifacts(
    db: &DatabaseConnection,
) -> Result<AuthRetentionPurge, DbErr> {
    purge(db, application_clock(), false).await
}

/// Operator session-only cleanup. Uses the same replay-evidence retention
/// horizon and time checks as the worker; does not sweep unrelated tables.
pub async fn purge_expired_sessions(db: &DatabaseConnection) -> Result<u64, DbErr> {
    Ok(purge(db, application_clock(), true).await?.sessions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn recovery_email_retention_preserves_uncertainty_and_recent_operator_evidence() {
        use sea_orm_migration::SchemaManager;
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("PRAGMA foreign_keys = ON")
            .await
            .unwrap();
        db.execute_unprepared(
            "CREATE TABLE tenants (id UUID PRIMARY KEY);
             CREATE TABLE users (id UUID PRIMARY KEY, tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE);"
        ).await.unwrap();
        let manager = SchemaManager::new(&db);
        for name in [
            "m20261213_000001_create_auth_recovery_email_intents",
            "m20261213_000002_guard_auth_recovery_email_attempts",
            "m20261213_000003_reconcile_auth_recovery_email_attempts",
            "m20261213_000004_fence_recovery_email_retention",
        ] {
            crate::migrations::migrations()
                .into_iter()
                .find(|migration| migration.name() == name)
                .unwrap()
                .up(&manager)
                .await
                .unwrap();
        }
        let tenant = Uuid::new_v4();
        let user = Uuid::new_v4();
        let other_tenant = Uuid::new_v4();
        let other_user = Uuid::new_v4();
        for (t, u) in [(tenant, user), (other_tenant, other_user)] {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO tenants (id) VALUES (?1)",
                [t.into()],
            ))
            .await
            .unwrap();
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO users (id, tenant_id) VALUES (?1, ?2)",
                [u.into(), t.into()],
            ))
            .await
            .unwrap();
        }
        let now = Utc::now() - Duration::seconds(5);
        let old = now.timestamp() - 40 * 86400;
        let recent = now.timestamp() - 86400;
        let [
            old_accepted,
            old_reconciled,
            recent_reconciled,
            uncertain,
            pending,
            recent_accepted,
        ] = std::array::from_fn::<_, 6, _>(|_| Uuid::new_v4());
        for (id, t, u, created) in [
            (old_accepted, other_tenant, other_user, old),
            (old_reconciled, other_tenant, other_user, old),
            (recent_reconciled, tenant, user, old),
            (uncertain, tenant, user, old),
            (pending, tenant, user, old),
            (recent_accepted, tenant, user, recent),
        ] {
            db.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
                "INSERT INTO auth_recovery_email_intents
                 (id, tenant_id, user_id, purpose, recovery_revision, locale, created_at, expires_at)
                 VALUES (?1, ?2, ?3, 'password_reset', 1, 'en', ?4, ?5)",
                [id.into(), t.into(), u.into(), created.into(), (created + 900).into()]
            )).await.unwrap();
            if id == pending {
                continue;
            }
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "UPDATE auth_recovery_email_intents SET status = 'admitted', attempt = 1,
                 attempt_started_at = ?1 WHERE id = ?2",
                [(created + 1).into(), id.into()],
            ))
            .await
            .unwrap();
            let status = if id == old_accepted || id == recent_accepted {
                "accepted"
            } else {
                "reconciliation_required"
            };
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "UPDATE auth_recovery_email_intents SET status = ?1, settled_at = ?2 WHERE id = ?3",
                [status.into(), (created + 2).into(), id.into()],
            ))
            .await
            .unwrap();
        }
        for (id, reconciled) in [(old_reconciled, old + 901), (recent_reconciled, recent)] {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "UPDATE auth_recovery_email_intents SET status = 'accepted', reconciled_at = ?1,
                 reconciliation_operator_id = ?2, reconciliation_evidence_id = ?3,
                 reconciliation_decision = 'smtp_accepted' WHERE id = ?4",
                [
                    reconciled.into(),
                    Uuid::new_v4().into(),
                    Uuid::new_v4().into(),
                    id.into(),
                ],
            ))
            .await
            .unwrap();
        }
        for id in [recent_reconciled, uncertain, pending, recent_accepted] {
            assert!(
                db.execute_raw(Statement::from_sql_and_values(
                    DbBackend::Sqlite,
                    "DELETE FROM auth_recovery_email_intents WHERE id = ?1",
                    [id.into()]
                ))
                .await
                .is_err()
            );
        }
        for (table, id) in [
            ("users", user),
            ("tenants", tenant),
            ("users", other_user),
            ("tenants", other_tenant),
        ] {
            assert!(
                db.execute_raw(Statement::from_sql_and_values(
                    DbBackend::Sqlite,
                    format!("DELETE FROM {table} WHERE id = ?1"),
                    [id.into()]
                ))
                .await
                .is_err()
            );
        }
        let tx = db.begin().await.unwrap();
        let mut report = AuthRetentionPurge::default();
        retain_recovery_email_intents(
            &tx,
            now,
            cutoff(now, AUTH_ARTIFACT_RETENTION_DAYS).unwrap(),
            &mut report,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(report.recovery_email_intents, 2);
        assert_eq!(report.recovery_email_cancelled, 1);
        for (id, status) in [
            (recent_reconciled, "accepted"),
            (uncertain, "reconciliation_required"),
            (pending, "cancelled"),
            (recent_accepted, "accepted"),
        ] {
            let row = db
                .query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Sqlite,
                    "SELECT status FROM auth_recovery_email_intents WHERE id = ?1",
                    [id.into()],
                ))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(row.try_get::<String>("", "status").unwrap(), status);
        }
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "DELETE FROM tenants WHERE id = ?1",
            [other_tenant.into()],
        ))
        .await
        .unwrap();
        assert!(
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "DELETE FROM tenants WHERE id = ?1",
                [tenant.into()]
            ))
            .await
            .is_err()
        );
    }

    #[test]
    fn retention_uses_earliest_observation_with_margin() {
        let now = DateTime::<Utc>::from_timestamp(1_800_000_000, 0).unwrap();
        let later = now + Duration::milliseconds(500);
        let expected = now - Duration::seconds(2);
        assert_eq!(conservative_now(now, later).unwrap(), expected);
        assert_eq!(conservative_now(later, now).unwrap(), expected);
    }

    #[tokio::test]
    async fn session_cleanup_preserves_recent_expiry_and_rolls_back_fault() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE sessions (id INTEGER PRIMARY KEY, expires_at TEXT NOT NULL,
                created_at TEXT NOT NULL DEFAULT '2020-01-01',
                absolute_expires_at TEXT, revoked_at TEXT, previous_token_revoked_at TEXT);
             CREATE TABLE session_refresh_history (
                token_hash TEXT PRIMARY KEY, session_id INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                rotated_at TEXT
             )",
        )
        .await
        .unwrap();
        db.execute_unprepared("CREATE TABLE auth_application_clock (id INTEGER PRIMARY KEY, host_ms BIGINT NOT NULL, database_ms BIGINT NOT NULL)").await.unwrap();
        db.execute_unprepared("INSERT INTO auth_application_clock VALUES (1, 0, 0)")
            .await
            .unwrap();
        let now = Utc::now();
        for (id, expiry) in [
            (
                1_i32,
                now - Duration::days(AUTH_ARTIFACT_RETENTION_DAYS + 1),
            ),
            (2_i32, now - Duration::days(1)),
            (3_i32, now + Duration::days(1)),
        ] {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO sessions (id, expires_at, created_at) VALUES (?, ?, ?)",
                [id.into(), expiry.into(), (now - Duration::days(1)).into()],
            ))
            .await
            .unwrap();
        }
        let count = || async {
            db.query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT COUNT(*) AS count FROM sessions".to_string(),
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get::<i64>("", "count")
            .unwrap()
        };
        let clock = ClockGuard::new();
        let tx = db.begin().await.unwrap();
        let verified = verified_now(&tx, &clock).await.unwrap();
        let report = delete_artifacts(&tx, verified, true).await.unwrap();
        assert_eq!(report.sessions, 1);
        clock.trip();
        let final_sample = verified_now(&tx, &clock).await.map(|_| report);
        assert!(finish_purge(tx, final_sample).await.is_err());
        assert_eq!(count().await, 3);
        assert!(purge(&db, &clock, true).await.is_err());
        assert_eq!(count().await, 3);
        assert_eq!(purge_expired_sessions(&db).await.unwrap(), 1);
        assert_eq!(count().await, 2);
        assert_eq!(purge_expired_sessions(&db).await.unwrap(), 0);
    }

    async fn session_retention_evidence_fixture(tx: &DatabaseTransaction) {
        let backend = tx.get_database_backend();
        let id_type = if backend == DbBackend::Postgres {
            "UUID"
        } else {
            "TEXT"
        };
        let time_type = if backend == DbBackend::Postgres {
            "TIMESTAMPTZ"
        } else {
            "TEXT"
        };
        tx.execute_unprepared(&format!(
            "CREATE TABLE sessions (id {id_type} PRIMARY KEY, created_at {time_type} NOT NULL,
                expires_at {time_type} NOT NULL, absolute_expires_at {time_type},
                revoked_at {time_type}, previous_token_revoked_at {time_type});
             CREATE TABLE session_refresh_history (token_hash TEXT PRIMARY KEY,
                session_id {id_type} NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                rotated_at {time_type});
             CREATE TABLE auth_credential_witnesses (kind TEXT, identity_key TEXT);
             INSERT INTO auth_credential_witnesses VALUES ('session_digest', 'old-history')"
        ))
        .await
        .unwrap();
        // Fixed cutoff 2026-06-01T00:00Z. Rows 1-3 and 10 are eligible;
        // the others retain recent evidence, a live deadline or the boundary.
        for (i, created, sliding, absolute, revoked, previous) in [
            (1, "2026-05-01", "2026-05-02", None, None, None),
            (2, "2026-01-01", "2027-01-01", None, None, None),
            (
                3,
                "2026-05-01",
                "2027-01-01",
                Some("2026-05-20"),
                None,
                None,
            ),
            (
                4,
                "2026-01-01",
                "2026-05-01",
                None,
                Some("2026-06-01"),
                None,
            ),
            (
                5,
                "2026-01-01",
                "2026-05-01",
                None,
                None,
                Some("2026-06-02"),
            ),
            (6, "2026-01-01", "2026-05-01", None, None, None),
            (7, "2026-05-15", "2026-06-02", None, None, None),
            (
                8,
                "2026-05-15",
                "2026-05-31 23:30:00-01:00",
                None,
                None,
                None,
            ),
            (
                9,
                "2026-05-15",
                "2026-06-01 01:00:00+01:00",
                None,
                None,
                None,
            ),
            (
                10,
                "2026-05-15",
                "2026-06-01 01:00:00+02:00",
                None,
                None,
                None,
            ),
        ] {
            let quote =
                |v: Option<&str>| v.map(|v| format!("'{v}'")).unwrap_or_else(|| "NULL".into());
            tx.execute_unprepared(&format!(
                "INSERT INTO sessions VALUES ('10000000-0000-0000-0000-{i:012}',
                  '{created}', '{sliding}', {}, {}, {})",
                quote(absolute),
                quote(revoked),
                quote(previous)
            ))
            .await
            .unwrap();
        }
        tx.execute_unprepared(
            "INSERT INTO session_refresh_history VALUES
                ('old-history', '10000000-0000-0000-0000-000000000001', '2026-05-01'),
                ('recent-history', '10000000-0000-0000-0000-000000000006', '2026-06-01')",
        )
        .await
        .unwrap();
        if backend == DbBackend::Sqlite {
            tx.execute_unprepared(
                "INSERT INTO sessions VALUES
                    ('10000000-0000-0000-0000-000000000011', '2026-01-01', 'invalid', NULL, NULL, NULL),
                    ('10000000-0000-0000-0000-000000000012', '2026-01-01', '2026-05-01', NULL, NULL, NULL);
                 INSERT INTO session_refresh_history VALUES
                    ('invalid-time', '10000000-0000-0000-0000-000000000012', 'invalid')"
            ).await.unwrap();
        }
    }

    async fn assert_retention_evidence(tx: &DatabaseTransaction) {
        let cutoff = DateTime::parse_from_rfc3339("2026-06-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(delete_expired_sessions(tx, cutoff).await.unwrap(), 4);
        let row = tx
            .query_one_raw(Statement::from_string(
                tx.get_database_backend(),
                "SELECT (SELECT COUNT(*) FROM sessions) AS sessions,
                    (SELECT COUNT(*) FROM session_refresh_history) AS history,
                    (SELECT COUNT(*) FROM auth_credential_witnesses) AS witnesses",
            ))
            .await
            .unwrap()
            .unwrap();
        let sqlite = tx.get_database_backend() == DbBackend::Sqlite;
        assert_eq!(
            row.try_get::<i64>("", "sessions").unwrap(),
            if sqlite { 8 } else { 6 }
        );
        assert_eq!(
            row.try_get::<i64>("", "history").unwrap(),
            if sqlite { 2 } else { 1 }
        );
        assert_eq!(row.try_get::<i64>("", "witnesses").unwrap(), 1);
        assert_eq!(delete_expired_sessions(tx, cutoff).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn sqlite_session_retention_uses_effective_deadlines_and_retains_recent_evidence() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("PRAGMA foreign_keys = ON")
            .await
            .unwrap();
        let tx = db.begin().await.unwrap();
        session_retention_evidence_fixture(&tx).await;
        assert_retention_evidence(&tx).await;
        tx.commit().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_AUTH_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_session_retention_uses_effective_deadlines_and_retains_recent_evidence() {
        let db =
            sea_orm::Database::connect(std::env::var("RUSTOK_AUTH_TEST_DATABASE_URL").unwrap())
                .await
                .unwrap();
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        let schema = format!(
            "auth_session_retention_evidence_{}",
            Uuid::new_v4().simple()
        );
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        let tx = postgres_tx(&db, &schema).await;
        // Date-only fixture values are deliberately interpreted as UTC.
        tx.execute_unprepared("SET LOCAL TIME ZONE 'UTC'")
            .await
            .unwrap();
        session_retention_evidence_fixture(&tx).await;
        assert_retention_evidence(&tx).await;
        tx.commit().await.unwrap();
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn invite_receipt_retention_waits_for_the_ledger_horizon() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE auth_invites (id INTEGER PRIMARY KEY, token_hash TEXT UNIQUE, expires_at TEXT NOT NULL);
             CREATE TABLE auth_invite_consumptions (id INTEGER PRIMARY KEY, token_hash TEXT UNIQUE, expires_at TEXT NOT NULL);
             INSERT INTO auth_invites VALUES (1, 'still-retained', '2099-01-01'), (2, 'expired', '2000-01-01');
             INSERT INTO auth_invite_consumptions VALUES (1, 'still-retained', '2000-01-01'), (2, 'expired', '2000-01-01');"
        ).await.unwrap();
        let cutoff = DateTime::<Utc>::from_timestamp(1_800_000_000, 0).unwrap();
        let tx = db.begin().await.unwrap();
        assert_eq!(
            delete_before(&tx, "auth_invites", cutoff, false)
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            delete_expired_invite_receipts(&tx, cutoff).await.unwrap(),
            1
        );
        let row = tx
            .query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT token_hash FROM auth_invite_consumptions",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            row.try_get::<String>("", "token_hash").unwrap(),
            "still-retained"
        );
        tx.commit().await.unwrap();
    }

    #[tokio::test]
    async fn sqlite_retention_compares_instants_and_preserves_ambiguous_lineage() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let tx = db.begin().await.unwrap();
        tx.execute_unprepared(
            "CREATE TABLE sessions (id INTEGER PRIMARY KEY, created_at TEXT NOT NULL,
                expires_at TEXT NOT NULL, absolute_expires_at TEXT, revoked_at TEXT,
                previous_token_revoked_at TEXT);
             CREATE TABLE session_refresh_history (session_id INTEGER, rotated_at TEXT);
             CREATE TABLE auth_invites (id INTEGER PRIMARY KEY, token_hash TEXT UNIQUE, expires_at TEXT NOT NULL);
             CREATE TABLE auth_invite_consumptions (id INTEGER PRIMARY KEY, token_hash TEXT UNIQUE, expires_at TEXT NOT NULL);
             CREATE TABLE auth_email_change_requests (id INTEGER PRIMARY KEY, expires_at TEXT NOT NULL);
             CREATE TABLE auth_recovery_email_intents (id INTEGER PRIMARY KEY, status TEXT, expires_at BIGINT, settled_at BIGINT, reconciled_at BIGINT, next_attempt_at BIGINT);
             CREATE TABLE oauth_authorization_codes (id INTEGER PRIMARY KEY, expires_at TEXT NOT NULL);
             CREATE TABLE oauth_tokens (id INTEGER PRIMARY KEY, family_id INTEGER NOT NULL,
                authorization_code_id INTEGER, expires_at TEXT NOT NULL);
             INSERT INTO auth_invites VALUES
                (1, 'expired', '2026-05-02 01:00:00+02:00'),
                (2, 'live', '2026-05-01 23:30:00-01:00'),
                (3, 'boundary', '2026-05-02 01:00:00+01:00'),
                (4, 'invalid', '!');
             INSERT INTO auth_invite_consumptions VALUES
                (1, 'expired', '2026-05-02 01:00:00+02:00'),
                (2, 'live', '2000-01-01'),
                (3, 'orphan-live', '2026-05-01 23:30:00-01:00'),
                (4, 'orphan-boundary', '2026-05-02 01:00:00+01:00'),
                (5, 'orphan-invalid', '!');
             INSERT INTO auth_email_change_requests VALUES
                (1, '2026-06-01 01:00:00+02:00'),
                (2, '2026-05-31 23:30:00-01:00'),
                (3, '2026-06-01 01:00:00+01:00'),
                (4, '!');
             INSERT INTO oauth_authorization_codes VALUES
                (1, '2026-02-01 01:00:00+02:00'),
                (2, '2000-01-01'),
                (3, '2000-01-01'),
                (4, '2000-01-01'),
                (5, '2026-01-31 23:30:00-01:00'),
                (6, '2026-02-01 01:00:00+01:00'),
                (7, '!');
             INSERT INTO oauth_tokens VALUES
                (1, 1, 1, '2000-01-01'),
                (2, 1, 1, '2026-02-01 01:00:00+02:00'),
                (3, 3, 2, '2000-01-01'),
                (4, 3, 2, '2026-01-31 23:30:00-01:00'),
                (5, 5, 3, '2000-01-01'),
                (6, 5, 3, '!'),
                (7, 7, 4, '2000-01-01'),
                (8, 7, 4, '2026-02-01 01:00:00+01:00');"
        ).await.unwrap();
        let now = DateTime::parse_from_rfc3339("2026-06-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let report = delete_artifacts(&tx, now, false).await.unwrap();
        assert_eq!(report.invites, 1);
        assert_eq!(report.invite_consumptions, 1);
        assert_eq!(report.email_change_requests, 2);
        assert_eq!(report.oauth_tokens, 2);
        assert_eq!(report.oauth_authorization_codes, 1);
        for (table, expected) in [
            ("auth_invites", vec![2, 3, 4]),
            ("auth_invite_consumptions", vec![2, 3, 4, 5]),
            ("auth_email_change_requests", vec![2, 4]),
            ("oauth_tokens", vec![3, 4, 5, 6, 7, 8]),
            ("oauth_authorization_codes", vec![2, 3, 4, 5, 6, 7]),
        ] {
            let ids = tx
                .query_all_raw(Statement::from_string(
                    DbBackend::Sqlite,
                    format!("SELECT id FROM {table} ORDER BY id"),
                ))
                .await
                .unwrap()
                .into_iter()
                .map(|row| row.try_get::<i32>("", "id").unwrap())
                .collect::<Vec<_>>();
            assert_eq!(ids, expected, "{table}");
        }
        let repeat = delete_artifacts(&tx, now, false).await.unwrap();
        assert_eq!(
            repeat.invites
                + repeat.invite_consumptions
                + repeat.email_change_requests
                + repeat.oauth_tokens
                + repeat.oauth_authorization_codes,
            0
        );
        tx.commit().await.unwrap();
    }

    async fn postgres_tx(db: &DatabaseConnection, schema: &str) -> DatabaseTransaction {
        let tx = db
            .begin_with_config(Some(IsolationLevel::ReadCommitted), None)
            .await
            .unwrap();
        tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        tx
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_AUTH_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_retention_fences_apps_and_whole_families_before_deleting() {
        let db =
            sea_orm::Database::connect(std::env::var("RUSTOK_AUTH_TEST_DATABASE_URL").unwrap())
                .await
                .unwrap();
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        let schema = format!("auth_retention_fence_{}", Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        let setup = postgres_tx(&db, &schema).await;
        for table in [
            "sessions",
            "auth_invite_consumptions",
            "auth_invites",
            "auth_email_change_requests",
        ] {
            let digest = if matches!(table, "auth_invites" | "auth_invite_consumptions") {
                ", token_hash TEXT NOT NULL UNIQUE"
            } else if table == "sessions" {
                ", created_at TIMESTAMPTZ NOT NULL DEFAULT '2027-01-01 UTC',
                   absolute_expires_at TIMESTAMPTZ, revoked_at TIMESTAMPTZ,
                   previous_token_revoked_at TIMESTAMPTZ"
            } else {
                ""
            };
            setup.execute_unprepared(&format!("CREATE TABLE {table} (id UUID PRIMARY KEY, expires_at TIMESTAMPTZ NOT NULL{digest})")).await.unwrap();
        }
        setup.execute_unprepared(
            "CREATE TABLE session_refresh_history (
                 token_hash TEXT PRIMARY KEY, session_id UUID NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                 rotated_at TIMESTAMPTZ);
             CREATE TABLE oauth_apps (id UUID PRIMARY KEY);
             CREATE TABLE auth_recovery_email_intents (id UUID PRIMARY KEY, status TEXT, expires_at BIGINT, settled_at BIGINT, reconciled_at BIGINT, next_attempt_at BIGINT);
             CREATE TABLE oauth_authorization_codes (id UUID PRIMARY KEY, app_id UUID NOT NULL REFERENCES oauth_apps(id), expires_at TIMESTAMPTZ NOT NULL);
             CREATE TABLE oauth_tokens (id UUID PRIMARY KEY, app_id UUID NOT NULL REFERENCES oauth_apps(id),
                 family_id UUID NOT NULL REFERENCES oauth_tokens(id) DEFERRABLE INITIALLY DEFERRED,
                 authorization_code_id UUID, expires_at TIMESTAMPTZ NOT NULL);
             INSERT INTO sessions (id, expires_at, created_at) VALUES
                ('10000000-0000-0000-0000-000000000001', '2000-01-01 UTC', '1999-12-01 UTC'),
                ('10000000-0000-0000-0000-000000000002', '2099-01-01 UTC', '2027-01-01 UTC');
             INSERT INTO session_refresh_history VALUES
                ('expired-session-history', '10000000-0000-0000-0000-000000000001', '1999-12-02 UTC'),
                ('live-session-history', '10000000-0000-0000-0000-000000000002', '2027-01-02 UTC');
             INSERT INTO oauth_apps VALUES ('20000000-0000-0000-0000-000000000001');
             INSERT INTO oauth_authorization_codes VALUES
                ('30000000-0000-0000-0000-000000000001', '20000000-0000-0000-0000-000000000001', '2000-01-01 UTC'),
                ('30000000-0000-0000-0000-000000000002', '20000000-0000-0000-0000-000000000001', '2000-01-01 UTC');
             INSERT INTO oauth_tokens VALUES
                ('40000000-0000-0000-0000-000000000001','20000000-0000-0000-0000-000000000001','40000000-0000-0000-0000-000000000001','30000000-0000-0000-0000-000000000001','2000-01-01 UTC'),
                ('40000000-0000-0000-0000-000000000002','20000000-0000-0000-0000-000000000001','40000000-0000-0000-0000-000000000001','30000000-0000-0000-0000-000000000001','2000-01-01 UTC'),
                ('40000000-0000-0000-0000-000000000003','20000000-0000-0000-0000-000000000001','40000000-0000-0000-0000-000000000003','30000000-0000-0000-0000-000000000002','2000-01-01 UTC'),
                ('40000000-0000-0000-0000-000000000004','20000000-0000-0000-0000-000000000001','40000000-0000-0000-0000-000000000003','30000000-0000-0000-0000-000000000002','2099-01-01 UTC');"
        ).await.unwrap();
        setup.commit().await.unwrap();
        let now = DateTime::<Utc>::from_timestamp(1_800_000_000, 0).unwrap();

        // FORCE RLS applies to owners without superuser/BYPASSRLS privileges.
        let policy = postgres_tx(&db, &schema).await;
        policy
            .execute_unprepared(
                "ALTER TABLE oauth_tokens ENABLE ROW LEVEL SECURITY;
             ALTER TABLE oauth_tokens FORCE ROW LEVEL SECURITY;
             CREATE POLICY retention_hidden_member ON oauth_tokens
             USING (id <> '40000000-0000-0000-0000-000000000004')",
            )
            .await
            .unwrap();
        let active = policy
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT row_security_active('oauth_tokens'::regclass) AS active",
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get::<bool>("", "active")
            .unwrap();
        policy.commit().await.unwrap();
        if active {
            let writer = postgres_tx(&db, &schema).await;
            let result = delete_artifacts(&writer, now, false).await;
            assert!(
                result.is_err(),
                "partial OAuth family visibility must deny retention"
            );
            assert!(finish_purge(writer, result).await.is_err());
        }
        let policy = postgres_tx(&db, &schema).await;
        policy
            .execute_unprepared(
                "ALTER TABLE oauth_tokens DISABLE ROW LEVEL SECURITY;
             DROP POLICY retention_hidden_member ON oauth_tokens",
            )
            .await
            .unwrap();
        policy.commit().await.unwrap();

        for lock in [
            "LOCK TABLE oauth_apps IN EXCLUSIVE MODE",
            "LOCK TABLE oauth_tokens IN SHARE MODE",
            "LOCK TABLE oauth_authorization_codes IN SHARE MODE",
            "LOCK TABLE sessions IN SHARE MODE",
            "LOCK TABLE session_refresh_history IN SHARE MODE",
            "SELECT token_hash FROM session_refresh_history WHERE token_hash = 'expired-session-history' FOR UPDATE",
            "LOCK TABLE auth_invite_consumptions IN SHARE MODE",
            "LOCK TABLE auth_invites IN SHARE MODE",
            "LOCK TABLE auth_email_change_requests IN SHARE MODE",
            "SELECT id FROM oauth_apps FOR UPDATE",
            "SELECT id FROM sessions FOR UPDATE",
            "SELECT id FROM oauth_tokens WHERE id = '40000000-0000-0000-0000-000000000002' FOR UPDATE",
            "SELECT id FROM oauth_authorization_codes WHERE id = '30000000-0000-0000-0000-000000000001' FOR UPDATE",
        ] {
            let owner = postgres_tx(&db, &schema).await;
            owner.execute_unprepared(lock).await.unwrap();
            let writer = postgres_tx(&db, &schema).await;
            let result = tokio::time::timeout(
                std::time::Duration::from_secs(3),
                delete_artifacts(&writer, now, false),
            )
            .await
            .expect("retention must reject a busy candidate rather than wait");
            assert!(result.is_err(), "{lock}");
            assert!(finish_purge(writer, result).await.is_err());
            owner.rollback().await.unwrap();
            let check = postgres_tx(&db, &schema).await;
            let row = check
                .query_one_raw(Statement::from_string(
                    DbBackend::Postgres,
                    "SELECT (SELECT COUNT(*) FROM sessions) AS sessions,
                        (SELECT COUNT(*) FROM session_refresh_history) AS history,
                        (SELECT COUNT(*) FROM oauth_tokens) AS tokens,
                        (SELECT COUNT(*) FROM oauth_authorization_codes) AS codes",
                ))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(row.try_get::<i64>("", "sessions").unwrap(), 2);
            assert_eq!(row.try_get::<i64>("", "history").unwrap(), 2);
            assert_eq!(row.try_get::<i64>("", "tokens").unwrap(), 4);
            assert_eq!(row.try_get::<i64>("", "codes").unwrap(), 2);
            check.rollback().await.unwrap();
        }
        let owner = postgres_tx(&db, &schema).await;
        owner.execute_unprepared("SELECT token_hash FROM session_refresh_history WHERE token_hash = 'live-session-history' FOR UPDATE").await.unwrap();
        let writer = postgres_tx(&db, &schema).await;
        let report = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            delete_artifacts(&writer, now, false),
        )
        .await
        .expect("unrelated history must not block retention")
        .unwrap();
        assert_eq!(report.sessions, 1);
        assert_eq!(report.oauth_tokens, 2);
        assert_eq!(report.oauth_authorization_codes, 1);
        writer.commit().await.unwrap();
        owner.rollback().await.unwrap();

        let writer = postgres_tx(&db, &schema).await;
        let report = delete_artifacts(&writer, now, false).await.unwrap();
        assert_eq!(report.oauth_tokens, 0);
        assert_eq!(report.oauth_authorization_codes, 0);
        assert_eq!(report.sessions, 0);
        let history = writer
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT token_hash FROM session_refresh_history",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            history.try_get::<String>("", "token_hash").unwrap(),
            "live-session-history"
        );
        writer.commit().await.unwrap();

        // -infinity sorts before every legitimate cutoff but is not a
        // usable credential instant. Preserve linked evidence as well.
        let writer = postgres_tx(&db, &schema).await;
        writer.execute_unprepared(
            "INSERT INTO auth_invites (id, expires_at, token_hash) VALUES
                ('50000000-0000-0000-0000-000000000001', '-infinity', 'invalid-ledger');
             INSERT INTO auth_invite_consumptions (id, expires_at, token_hash) VALUES
                ('60000000-0000-0000-0000-000000000001', '2000-01-01 UTC', 'invalid-ledger'),
                ('60000000-0000-0000-0000-000000000002', '-infinity', 'invalid-receipt');
             INSERT INTO auth_email_change_requests VALUES
                ('70000000-0000-0000-0000-000000000001', '-infinity');
             INSERT INTO oauth_authorization_codes VALUES
                ('30000000-0000-0000-0000-000000000003', '20000000-0000-0000-0000-000000000001', '-infinity'),
                ('30000000-0000-0000-0000-000000000004', '20000000-0000-0000-0000-000000000001', '2000-01-01 UTC'),
                ('30000000-0000-0000-0000-000000000005', '20000000-0000-0000-0000-000000000001', '2000-01-01 UTC');
             INSERT INTO oauth_tokens VALUES
                ('40000000-0000-0000-0000-000000000005','20000000-0000-0000-0000-000000000001','40000000-0000-0000-0000-000000000005','30000000-0000-0000-0000-000000000004','2000-01-01 UTC'),
                ('40000000-0000-0000-0000-000000000006','20000000-0000-0000-0000-000000000001','40000000-0000-0000-0000-000000000005','30000000-0000-0000-0000-000000000004','-infinity'),
                ('40000000-0000-0000-0000-000000000007','20000000-0000-0000-0000-000000000001','40000000-0000-0000-0000-000000000007',NULL,'-infinity'),
                ('40000000-0000-0000-0000-000000000008','20000000-0000-0000-0000-000000000001','40000000-0000-0000-0000-000000000008',NULL,'infinity')"
        ).await.unwrap();
        let report = delete_artifacts(&writer, now, false).await.unwrap();
        assert_eq!(report.invites, 0);
        assert_eq!(report.invite_consumptions, 0);
        assert_eq!(report.email_change_requests, 0);
        assert_eq!(report.oauth_tokens, 0);
        assert_eq!(report.oauth_authorization_codes, 1);
        for (table, expected) in [
            ("auth_invites", 1_i64),
            ("auth_invite_consumptions", 2),
            ("auth_email_change_requests", 1),
            ("oauth_tokens", 6),
            ("oauth_authorization_codes", 3),
        ] {
            let count = writer
                .query_one_raw(Statement::from_string(
                    DbBackend::Postgres,
                    format!("SELECT COUNT(*) AS count FROM {table}"),
                ))
                .await
                .unwrap()
                .unwrap()
                .try_get::<i64>("", "count")
                .unwrap();
            assert_eq!(count, expected, "{table}");
        }
        let repeat = delete_artifacts(&writer, now, false).await.unwrap();
        assert_eq!(repeat.oauth_tokens + repeat.oauth_authorization_codes, 0);
        writer.commit().await.unwrap();
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }
}
