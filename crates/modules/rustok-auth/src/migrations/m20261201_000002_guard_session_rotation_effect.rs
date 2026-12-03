//! Storage-level coupling of session digest changes to outgoing history.
//! The application clock and credential admission remain owner responsibilities.
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend};

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE FUNCTION auth_guard_session_rotation_effect() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.token_hash IS DISTINCT FROM OLD.token_hash THEN
        IF OLD.revoked_at IS NOT NULL OR NEW.revoked_at IS NOT NULL
           OR NEW.previous_token_hash IS DISTINCT FROM OLD.token_hash
           OR NEW.previous_token_revoked_at IS NULL
           OR NEW.previous_token_revoked_at < OLD.created_at
           OR NEW.previous_token_revoked_at >= OLD.expires_at
           OR (OLD.absolute_expires_at IS NOT NULL AND
               NEW.previous_token_revoked_at >= OLD.absolute_expires_at)
           OR NEW.previous_token_revoked_at >= OLD.created_at + interval '2160 hours'
           OR NEW.expires_at <= NEW.previous_token_revoked_at
           OR NEW.expires_at > OLD.created_at + interval '2160 hours'
           OR (NEW.absolute_expires_at IS NOT NULL AND NEW.expires_at > NEW.absolute_expires_at)
           OR NEW.last_used_at IS DISTINCT FROM NEW.previous_token_revoked_at
           OR NEW.updated_at IS DISTINCT FROM NEW.previous_token_revoked_at THEN
            RAISE EXCEPTION 'Invalid session rotation effect' USING ERRCODE = '23514';
        END IF;
        LOCK TABLE session_refresh_history IN ACCESS SHARE MODE NOWAIT;
        IF NOT EXISTS (
            SELECT 1 FROM session_refresh_history h
            WHERE h.session_id = OLD.id AND h.token_hash = OLD.token_hash
              AND h.rotated_at = NEW.previous_token_revoked_at
        ) THEN
            RAISE EXCEPTION 'Session rotation requires matching outgoing history' USING ERRCODE = '23514';
        END IF;
    ELSE
        IF NEW.expires_at IS DISTINCT FROM OLD.expires_at AND
           (OLD.revoked_at IS NOT NULL OR NEW.expires_at > OLD.expires_at) THEN
            RAISE EXCEPTION 'Session expiry cannot extend without rotation' USING ERRCODE = '23514';
        END IF;
        IF NEW.previous_token_revoked_at IS DISTINCT FROM OLD.previous_token_revoked_at
           OR (NEW.previous_token_hash IS DISTINCT FROM OLD.previous_token_hash AND NOT (
               OLD.revoked_at IS NULL AND NEW.revoked_at IS NOT NULL
               AND NEW.previous_token_hash IS NULL
           )) THEN
            RAISE EXCEPTION 'Session predecessor cannot change without rotation' USING ERRCODE = '23514';
        END IF;
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER auth_session_rotation_effect_guard
BEFORE UPDATE ON sessions FOR EACH ROW EXECUTE FUNCTION auth_guard_session_rotation_effect();
"#;

// SQLite uses its date parser rather than lexical comparison of offset
// timestamps. Ambiguous changed expiry values fail closed at its available
// precision. The exact predecessor timestamp is the same bound value written
// to both history and the session by the canonical rotation transaction.
const SQLITE: &str = r#"
CREATE TRIGGER auth_session_rotation_effect_guard
BEFORE UPDATE ON sessions
WHEN NEW.token_hash IS NOT OLD.token_hash AND (
    OLD.revoked_at IS NOT NULL OR NEW.revoked_at IS NOT NULL
    OR NEW.previous_token_hash IS NOT OLD.token_hash
    OR julianday(NEW.previous_token_revoked_at) IS NULL
    OR julianday(OLD.created_at) IS NULL
    OR julianday(OLD.expires_at) IS NULL
    OR julianday(NEW.expires_at) IS NULL
    OR julianday(NEW.previous_token_revoked_at) < julianday(OLD.created_at)
    OR julianday(NEW.previous_token_revoked_at) >= julianday(OLD.expires_at)
    OR (OLD.absolute_expires_at IS NOT NULL AND (
        julianday(OLD.absolute_expires_at) IS NULL OR
        julianday(NEW.previous_token_revoked_at) >= julianday(OLD.absolute_expires_at)))
    OR julianday(NEW.previous_token_revoked_at) >= julianday(OLD.created_at) + 90
    OR julianday(NEW.expires_at) <= julianday(NEW.previous_token_revoked_at)
    OR julianday(NEW.expires_at) > julianday(OLD.created_at) + 90
    OR (NEW.absolute_expires_at IS NOT NULL AND (
        julianday(NEW.absolute_expires_at) IS NULL OR
        julianday(NEW.expires_at) > julianday(NEW.absolute_expires_at)))
    OR NEW.last_used_at IS NOT NEW.previous_token_revoked_at
    OR NEW.updated_at IS NOT NEW.previous_token_revoked_at
    OR NOT EXISTS (
        SELECT 1 FROM session_refresh_history h
        WHERE h.session_id = OLD.id AND h.token_hash = OLD.token_hash
          AND h.rotated_at = NEW.previous_token_revoked_at
    )
)
BEGIN SELECT RAISE(ABORT, 'Invalid session rotation effect or outgoing history'); END;

CREATE TRIGGER auth_session_no_rotation_effect_guard
BEFORE UPDATE ON sessions
WHEN NEW.token_hash IS OLD.token_hash AND (
    (NEW.expires_at IS NOT OLD.expires_at AND (
        OLD.revoked_at IS NOT NULL OR julianday(OLD.expires_at) IS NULL
        OR julianday(NEW.expires_at) IS NULL
        OR julianday(NEW.expires_at) >= julianday(OLD.expires_at)))
    OR NEW.previous_token_revoked_at IS NOT OLD.previous_token_revoked_at
    OR (NEW.previous_token_hash IS NOT OLD.previous_token_hash AND NOT (
        OLD.revoked_at IS NULL AND NEW.revoked_at IS NOT NULL
        AND NEW.previous_token_hash IS NULL))
)
BEGIN SELECT RAISE(ABORT, 'Session expiry or predecessor cannot advance without rotation'); END;
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        match manager.get_database_backend() {
            DatabaseBackend::Postgres => {
                db.execute_unprepared(
                    "LOCK TABLE sessions, session_refresh_history IN SHARE ROW EXCLUSIVE MODE",
                )
                .await?;
                db.execute_unprepared(POSTGRES).await?;
            }
            DatabaseBackend::Sqlite => {
                db.execute_unprepared("UPDATE sessions SET id = id WHERE 0")
                    .await?;
                db.execute_unprepared(SQLITE).await?;
            }
            _ => {
                return Err(DbErr::Migration(
                    "unsupported session rotation guard backend".into(),
                ));
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "Session rotation evidence guard cannot be downgraded safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm_migration::sea_orm::{
        Database, DatabaseConnection, DatabaseTransaction, TransactionTrait,
    };

    const SESSION: &str = "10000000-0000-0000-0000-000000000001";
    const OTHER: &str = "10000000-0000-0000-0000-000000000002";

    async fn fixture(tx: &DatabaseTransaction) {
        tx.execute_unprepared(&format!(
            "CREATE TABLE sessions (
                id UUID PRIMARY KEY, token_hash TEXT NOT NULL, revoked_at TIMESTAMPTZ,
                previous_token_hash TEXT, previous_token_revoked_at TIMESTAMPTZ,
                created_at TIMESTAMPTZ NOT NULL, expires_at TIMESTAMPTZ NOT NULL,
                absolute_expires_at TIMESTAMPTZ, last_used_at TIMESTAMPTZ, updated_at TIMESTAMPTZ NOT NULL
             );
             CREATE TABLE session_refresh_history (
                token_hash TEXT PRIMARY KEY, session_id UUID NOT NULL, rotated_at TIMESTAMPTZ
             );
             INSERT INTO sessions (id, token_hash, created_at, expires_at, absolute_expires_at, updated_at)
             VALUES ('{SESSION}', 'current', '2026-01-01 00:00:00+00:00',
               '2026-01-02 00:00:00+00:00', '2026-02-01 00:00:00+00:00', '2026-01-01 00:00:00+00:00')"
        )).await.unwrap();
        Migration.up(&SchemaManager::new(tx)).await.unwrap();
    }

    fn rotation(at: &str, expiry: &str) -> String {
        format!(
            "UPDATE sessions SET token_hash = 'successor', previous_token_hash = 'current',
            previous_token_revoked_at = '{at}', expires_at = '{expiry}',
            last_used_at = '{at}', updated_at = '{at}' WHERE id = '{SESSION}'"
        )
    }

    async fn transaction(db: &DatabaseConnection, schema: Option<&str>) -> DatabaseTransaction {
        let tx = db.begin().await.unwrap();
        if let Some(schema) = schema {
            tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
                .await
                .unwrap();
        }
        tx
    }

    async fn reject(db: &DatabaseConnection, schema: Option<&str>, setup: &str, sql: &str) {
        let tx = transaction(db, schema).await;
        if !setup.is_empty() {
            tx.execute_unprepared(setup).await.unwrap();
        }
        assert!(tx.execute_unprepared(sql).await.is_err(), "{sql}");
        tx.rollback().await.unwrap();
    }

    async fn exercise(db: &DatabaseConnection, schema: Option<&str>) {
        let tx = transaction(db, schema).await;
        fixture(&tx).await;
        tx.commit().await.unwrap();

        let at = "2026-01-01 12:00:00+00:00";
        let expiry = "2026-01-03 00:00:00+00:00";
        let valid = rotation(at, expiry);
        reject(
            db,
            schema,
            "",
            "UPDATE sessions SET expires_at = '2026-01-03 00:00:00+00:00'",
        )
        .await;
        reject(
            db,
            schema,
            "",
            "UPDATE sessions SET previous_token_hash = 'forged'",
        )
        .await;
        reject(
            db,
            schema,
            "",
            "UPDATE sessions SET previous_token_revoked_at = '2026-01-01 12:00:00+00:00'",
        )
        .await;
        reject(db, schema, "", &valid).await;
        reject(
            db,
            schema,
            &format!("INSERT INTO session_refresh_history VALUES ('current', '{OTHER}', '{at}')"),
            &valid,
        )
        .await;
        reject(db, schema, &format!(
            "INSERT INTO session_refresh_history VALUES ('current', '{SESSION}', '2026-01-01 11:00:00+00:00')"
        ), &valid).await;
        let history =
            format!("INSERT INTO session_refresh_history VALUES ('current', '{SESSION}', '{at}')");
        reject(
            db,
            schema,
            &history,
            &rotation(at, "2026-02-02 00:00:00+00:00"),
        )
        .await;
        let late = "2026-01-02 00:00:00+00:00";
        reject(
            db,
            schema,
            &format!(
                "INSERT INTO session_refresh_history VALUES ('current', '{SESSION}', '{late}')"
            ),
            &rotation(late, expiry),
        )
        .await;
        reject(
            db,
            schema,
            &format!("{history}; UPDATE sessions SET revoked_at = '{at}'"),
            &valid,
        )
        .await;

        let tx = transaction(db, schema).await;
        tx.execute_unprepared("UPDATE sessions SET last_used_at = last_used_at")
            .await
            .unwrap();
        tx.execute_unprepared(&history).await.unwrap();
        tx.execute_unprepared(&valid).await.unwrap();
        tx.commit().await.unwrap();

        // Recovery is a no-op; a shorter live deadline is allowed.
        let tx = transaction(db, schema).await;
        tx.execute_unprepared(
            "UPDATE sessions SET token_hash = token_hash, expires_at = expires_at",
        )
        .await
        .unwrap();
        tx.execute_unprepared("UPDATE sessions SET expires_at = '2026-01-02 12:00:00+00:00'")
            .await
            .unwrap();
        tx.execute_unprepared(
            "UPDATE sessions SET revoked_at = '2026-01-02 00:00:00+00:00', previous_token_hash = NULL"
        ).await.unwrap();
        tx.commit().await.unwrap();
        reject(
            db,
            schema,
            "",
            "UPDATE sessions SET expires_at = '2026-01-02 13:00:00+00:00'",
        )
        .await;
        reject(
            db,
            schema,
            "",
            "UPDATE sessions SET previous_token_hash = 'current'",
        )
        .await;
    }

    #[tokio::test]
    async fn sqlite_rotation_requires_matching_history_and_preserves_terminal_state() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        exercise(&db, None).await;
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_AUTH_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_rotation_requires_matching_history_and_preserves_terminal_state() {
        let db = Database::connect(std::env::var("RUSTOK_AUTH_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DatabaseBackend::Postgres);
        let schema = format!("auth_rotation_effect_{}", uuid::Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        exercise(&db, Some(&schema)).await;
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }
}
