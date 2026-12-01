//! Make outgoing refresh history a required effect of session rotation.
//! The previous structural rotation checks stay in force; only history
//! creation moves from a separate application INSERT to the database UPDATE.
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE OR REPLACE FUNCTION auth_guard_session_rotation_effect() RETURNS trigger LANGUAGE plpgsql AS $$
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
        LOCK TABLE session_refresh_history IN ROW EXCLUSIVE MODE NOWAIT;
        IF row_security_active('session_refresh_history'::regclass) THEN
            RAISE EXCEPTION 'Session history visibility incomplete' USING ERRCODE = '42501';
        END IF;
        IF EXISTS (SELECT 1 FROM session_refresh_history WHERE token_hash = OLD.token_hash) THEN
            RAISE EXCEPTION 'Outgoing session digest already has history' USING ERRCODE = '23514';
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

CREATE FUNCTION auth_guard_session_birth_projection() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.previous_token_hash IS NOT NULL OR NEW.previous_token_revoked_at IS NOT NULL THEN
        RAISE EXCEPTION 'New session cannot claim rotation history' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER auth_session_birth_projection_guard BEFORE INSERT ON sessions
FOR EACH ROW EXECUTE FUNCTION auth_guard_session_birth_projection();

CREATE FUNCTION auth_guard_session_history_birth() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    LOCK TABLE sessions IN ROW SHARE MODE NOWAIT;
    IF row_security_active('sessions'::regclass)
       OR row_security_active('session_refresh_history'::regclass) THEN
        RAISE EXCEPTION 'Session history visibility incomplete' USING ERRCODE = '42501';
    END IF;
    -- The rotation UPDATE has already installed this exact projection.
    -- Independent INSERT must not invent a predecessor, attach a current
    -- digest, or replay an existing history birth.
    PERFORM 1 FROM sessions s
      WHERE s.id = NEW.session_id AND s.revoked_at IS NULL
        AND s.token_hash <> NEW.token_hash
        AND s.previous_token_hash = NEW.token_hash
        AND s.previous_token_revoked_at = NEW.rotated_at
      FOR KEY SHARE NOWAIT;
    IF NOT FOUND OR NEW.rotated_at IS NULL OR EXISTS (
        SELECT 1 FROM session_refresh_history WHERE token_hash = NEW.token_hash
    ) THEN
        RAISE EXCEPTION 'Session history requires a fresh rotation effect' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER auth_session_history_birth_guard BEFORE INSERT ON session_refresh_history
FOR EACH ROW EXECUTE FUNCTION auth_guard_session_history_birth();

CREATE FUNCTION auth_emit_session_rotation_history() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO session_refresh_history (token_hash, session_id, rotated_at)
    VALUES (OLD.token_hash, NEW.id, NEW.previous_token_revoked_at);
    RETURN NULL;
END $$;
CREATE TRIGGER auth_session_history_emit AFTER UPDATE ON sessions
FOR EACH ROW WHEN (NEW.token_hash IS DISTINCT FROM OLD.token_hash)
EXECUTE FUNCTION auth_emit_session_rotation_history();
"#;
const SQLITE: &str = r#"DROP TRIGGER auth_session_rotation_effect_guard;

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
    OR EXISTS (SELECT 1 FROM session_refresh_history WHERE token_hash = OLD.token_hash)
)
BEGIN SELECT RAISE(ABORT, 'Invalid session rotation effect or outgoing history'); END;

CREATE TRIGGER auth_session_birth_projection_guard BEFORE INSERT ON sessions
WHEN NEW.previous_token_hash IS NOT NULL OR NEW.previous_token_revoked_at IS NOT NULL
BEGIN SELECT RAISE(ABORT, 'New session cannot claim rotation history'); END;

CREATE TRIGGER auth_session_history_birth_guard BEFORE INSERT ON session_refresh_history
WHEN NEW.rotated_at IS NULL OR EXISTS (
    SELECT 1 FROM session_refresh_history WHERE token_hash = NEW.token_hash
) OR NOT EXISTS (
    SELECT 1 FROM sessions s
    WHERE s.id = NEW.session_id AND s.revoked_at IS NULL
      AND s.token_hash <> NEW.token_hash
      AND s.previous_token_hash = NEW.token_hash
      AND s.previous_token_revoked_at = NEW.rotated_at
)
BEGIN SELECT RAISE(ABORT, 'Session history requires a fresh rotation effect'); END;

CREATE TRIGGER auth_session_history_emit AFTER UPDATE ON sessions
WHEN NEW.token_hash IS NOT OLD.token_hash
BEGIN
    INSERT INTO session_refresh_history (token_hash, session_id, rotated_at)
    VALUES (OLD.token_hash, NEW.id, NEW.previous_token_revoked_at);
    -- A caller's outer conflict policy must not suppress the required
    -- history effect. RAISE(ABORT) also defeats UPDATE OR IGNORE.
    SELECT CASE WHEN NOT EXISTS (
        SELECT 1 FROM session_refresh_history h
        WHERE h.token_hash = OLD.token_hash AND h.session_id = NEW.id
          AND h.rotated_at = NEW.previous_token_revoked_at
    ) THEN RAISE(ABORT, 'Session rotation history effect missing') END;
END;
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = manager.get_database_backend();
        let equality = match backend {
            DatabaseBackend::Postgres => {
                db.execute_unprepared(
                    "LOCK TABLE sessions, session_refresh_history IN SHARE ROW EXCLUSIVE MODE;
                     DO $$ BEGIN
                        IF row_security_active('sessions'::regclass)
                           OR row_security_active('session_refresh_history'::regclass) THEN
                            RAISE EXCEPTION 'Session history cutover requires complete visibility' USING ERRCODE = '42501';
                        END IF;
                     END $$;"
                ).await?;
                "IS NOT DISTINCT FROM"
            }
            DatabaseBackend::Sqlite => {
                db.execute_unprepared("UPDATE sessions SET id = id WHERE 0")
                    .await?;
                "IS"
            }
            _ => {
                return Err(DbErr::Migration(
                    "unsupported session history backend".into(),
                ));
            }
        };
        // A missing projection row would otherwise allow a standalone INSERT
        // to satisfy the birth guard after cutover. Do not invent evidence.
        let invalid = db
            .query_one_raw(Statement::from_string(
                backend,
                format!(
                    "SELECT 1 FROM sessions s WHERE
                EXISTS (SELECT 1 FROM session_refresh_history h WHERE h.token_hash = s.token_hash)
                OR (s.previous_token_hash IS NOT NULL AND NOT EXISTS (
                    SELECT 1 FROM session_refresh_history h
                    WHERE h.token_hash = s.previous_token_hash AND h.session_id = s.id
                      AND h.rotated_at {equality} s.previous_token_revoked_at
                )) LIMIT 1"
                ),
            ))
            .await?;
        if invalid.is_some() {
            return Err(DbErr::Migration(
                "inconsistent session rotation evidence; offline review required".into(),
            ));
        }
        db.execute_unprepared(match backend {
            DatabaseBackend::Postgres => POSTGRES,
            _ => SQLITE,
        })
        .await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "Session history birth authority cannot be downgraded safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm_migration::sea_orm::{
        Database, DatabaseConnection, DatabaseTransaction, TransactionTrait,
    };

    const ID: &str = "10000000-0000-0000-0000-000000000001";
    const AT: &str = "2026-01-01 12:00:00+00:00";

    async fn tx(db: &DatabaseConnection, schema: Option<&str>) -> DatabaseTransaction {
        let tx = db.begin().await.unwrap();
        if let Some(schema) = schema {
            tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
                .await
                .unwrap();
        }
        tx
    }

    async fn fixture(tx: &DatabaseTransaction) {
        tx.execute_unprepared(&format!(
            "CREATE TABLE sessions (
                id UUID PRIMARY KEY, token_hash TEXT NOT NULL, revoked_at TIMESTAMPTZ,
                previous_token_hash TEXT, previous_token_revoked_at TIMESTAMPTZ,
                created_at TIMESTAMPTZ NOT NULL, expires_at TIMESTAMPTZ NOT NULL,
                absolute_expires_at TIMESTAMPTZ, last_used_at TIMESTAMPTZ, updated_at TIMESTAMPTZ NOT NULL
             );
             CREATE TABLE session_refresh_history (
                token_hash TEXT PRIMARY KEY, session_id UUID NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                rotated_at TIMESTAMPTZ, CHECK (token_hash <> 'blocked')
             );
             INSERT INTO sessions (id, token_hash, created_at, expires_at, absolute_expires_at, updated_at)
             VALUES ('{ID}', 'current', '2026-01-01 00:00:00+00:00',
               '2026-01-02 00:00:00+00:00', '2026-02-01 00:00:00+00:00', '2026-01-01 00:00:00+00:00')"
        )).await.unwrap();
        let manager = SchemaManager::new(tx);
        super::super::m20261201_000002_guard_session_rotation_effect::Migration
            .up(&manager)
            .await
            .unwrap();
        Migration.up(&manager).await.unwrap();
    }

    fn rotate(from: &str, to: &str) -> String {
        format!("UPDATE sessions SET token_hash = '{to}', previous_token_hash = '{from}',
            previous_token_revoked_at = '{AT}', last_used_at = '{AT}', updated_at = '{AT}' WHERE id = '{ID}'")
    }

    async fn assert_state(tx: &DatabaseTransaction, digest: &str, count: i64) {
        let row = tx.query_one_raw(Statement::from_string(tx.get_database_backend(),
            format!("SELECT token_hash, (SELECT COUNT(*) FROM session_refresh_history) AS history_count FROM sessions WHERE id = '{ID}'"),
        )).await.unwrap().unwrap();
        assert_eq!(row.try_get::<String>("", "token_hash").unwrap(), digest);
        assert_eq!(row.try_get::<i64>("", "history_count").unwrap(), count);
    }

    async fn exercise(db: &DatabaseConnection, schema: Option<&str>) {
        let setup = tx(db, schema).await;
        fixture(&setup).await;
        setup.commit().await.unwrap();

        for digest in ["current", "invented"] {
            let t = tx(db, schema).await;
            assert!(
                t.execute_unprepared(&format!(
                    "INSERT INTO session_refresh_history VALUES ('{digest}', '{ID}', '{AT}')"
                ))
                .await
                .is_err()
            );
            t.rollback().await.unwrap();
        }

        let t = tx(db, schema).await;
        t.execute_unprepared(&rotate("current", "successor"))
            .await
            .unwrap();
        assert_state(&t, "successor", 1).await;
        t.rollback().await.unwrap();
        let t = tx(db, schema).await;
        assert_state(&t, "current", 0).await;
        t.execute_unprepared(&rotate("current", "successor"))
            .await
            .unwrap();
        t.commit().await.unwrap();

        let t = tx(db, schema).await;
        assert_state(&t, "successor", 1).await;
        assert!(
            t.execute_unprepared(&format!(
                "INSERT INTO session_refresh_history VALUES ('current', '{ID}', '{AT}')"
            ))
            .await
            .is_err()
        );
        t.rollback().await.unwrap();

        let t = tx(db, schema).await;
        t.execute_unprepared(&rotate("successor", "blocked"))
            .await
            .unwrap();
        t.commit().await.unwrap();
        // The next outgoing digest violates the history table's CHECK.
        // The successor UPDATE must not survive that failed history effect.
        let t = tx(db, schema).await;
        assert!(
            t.execute_unprepared(&rotate("blocked", "next"))
                .await
                .is_err()
        );
        t.rollback().await.unwrap();
        let t = tx(db, schema).await;
        assert_state(&t, "blocked", 2).await;
        t.execute_unprepared("UPDATE sessions SET token_hash = token_hash")
            .await
            .unwrap();
        assert_state(&t, "blocked", 2).await;
        t.rollback().await.unwrap();

        let t = tx(db, schema).await;
        assert!(t.execute_unprepared(
            "INSERT INTO sessions (id, token_hash, previous_token_hash, previous_token_revoked_at, created_at, expires_at, updated_at)
             VALUES ('10000000-0000-0000-0000-000000000002', 'fresh', 'fabricated',
                     '2026-01-01', '2026-01-01', '2026-02-01', '2026-01-01')"
        ).await.is_err());
        t.rollback().await.unwrap();
    }

    #[tokio::test]
    async fn sqlite_history_is_an_atomic_rotation_effect() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        exercise(&db, None).await;
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_AUTH_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_history_is_an_atomic_rotation_effect() {
        let db = Database::connect(std::env::var("RUSTOK_AUTH_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DatabaseBackend::Postgres);
        let schema = format!("auth_history_birth_{}", uuid::Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        exercise(&db, Some(&schema)).await;
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }
}
