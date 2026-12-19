//! Defense in depth for the Auth-owned delivery state machine.
//! SQL enforces progression; only the trusted owner can classify SMTP evidence.
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

#[derive(DeriveMigrationName)]
pub struct Migration;

// Shared by PostgreSQL and SQLite. COALESCE in each trigger makes NULL
// comparisons deny, rather than accidentally admitting an invalid update.
pub(super) const TRANSITION: &str = r#"
    (OLD.status IN ('pending', 'retryable_refusal')
        AND NEW.status = 'admitted'
        AND NEW.attempt = OLD.attempt + 1
        AND (OLD.status = 'pending'
             OR NEW.attempt_started_at >= OLD.next_attempt_at))
    OR
    (NEW.attempt = OLD.attempt
        AND (NEW.attempt_started_at = OLD.attempt_started_at
             OR (NEW.attempt_started_at IS NULL AND OLD.attempt_started_at IS NULL))
        AND (
            (OLD.status = 'pending' AND NEW.status = 'cancelled')
            OR (OLD.status = 'retryable_refusal' AND NEW.status = 'cancelled'
                AND NEW.settled_at >= OLD.settled_at)
            OR (OLD.status = 'admitted'
                AND NEW.status IN ('accepted', 'cancelled', 'terminal_refusal',
                                   'retryable_refusal', 'reconciliation_required')
                AND (NEW.status <> 'retryable_refusal'
                     OR NEW.next_attempt_at = NEW.settled_at + CASE OLD.attempt
                         WHEN 1 THEN 30 WHEN 2 THEN 60 WHEN 3 THEN 120 WHEN 4 THEN 240
                         ELSE NULL END))
        ))
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        match manager.get_database_backend() {
            DatabaseBackend::Postgres => {
                db.execute_unprepared(&format!(r#"
CREATE FUNCTION auth_guard_recovery_email_attempts() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'TRUNCATE' THEN
        RAISE EXCEPTION 'Auth recovery email evidence cannot be truncated' USING ERRCODE = '23514';
    ELSIF TG_OP = 'DELETE' THEN
        IF OLD.status NOT IN ('accepted', 'cancelled', 'terminal_refusal') THEN
            RAISE EXCEPTION 'Auth recovery email unresolved evidence cannot be deleted' USING ERRCODE = '23514';
        END IF;
        RETURN OLD;
    ELSIF TG_OP = 'INSERT' THEN
        IF NEW.status <> 'pending' OR NEW.attempt <> 0 THEN
            RAISE EXCEPTION 'Auth recovery email intent must begin pending' USING ERRCODE = '23514';
        END IF;
    ELSIF TG_OP = 'UPDATE' THEN
        IF NOT COALESCE(({TRANSITION}), FALSE) THEN
            RAISE EXCEPTION 'Auth recovery email attempt transition denied' USING ERRCODE = '23514';
        END IF;
    END IF;
    RETURN NEW;
END; $$;
CREATE TRIGGER auth_recovery_email_attempt_guard
BEFORE INSERT OR UPDATE OR DELETE ON auth_recovery_email_intents
FOR EACH ROW EXECUTE FUNCTION auth_guard_recovery_email_attempts();
CREATE TRIGGER auth_recovery_email_no_truncate
BEFORE TRUNCATE ON auth_recovery_email_intents
FOR EACH STATEMENT EXECUTE FUNCTION auth_guard_recovery_email_attempts();
"#)).await?;
            }
            DatabaseBackend::Sqlite => {
                // REPLACE can otherwise delete a conflicting row without
                // firing ordinary delete triggers when recursive triggers are off.
                db.execute_unprepared(
                    r#"
CREATE TRIGGER auth_recovery_email_attempt_insert_guard
BEFORE INSERT ON auth_recovery_email_intents
WHEN NEW.status <> 'pending' OR NEW.attempt <> 0
    OR EXISTS (SELECT 1 FROM auth_recovery_email_intents WHERE id = NEW.id)
BEGIN SELECT RAISE(ABORT, 'Auth recovery email intent must begin pending and unique'); END
"#,
                )
                .await?;
                db.execute_unprepared(&format!(
                    r#"
CREATE TRIGGER auth_recovery_email_attempt_update_guard
BEFORE UPDATE ON auth_recovery_email_intents
WHEN NOT COALESCE(({TRANSITION}), 0)
BEGIN SELECT RAISE(ABORT, 'Auth recovery email attempt transition denied'); END
"#
                ))
                .await?;
                db.execute_unprepared(
                    r#"
CREATE TRIGGER auth_recovery_email_attempt_delete_guard
BEFORE DELETE ON auth_recovery_email_intents
WHEN OLD.status NOT IN ('accepted', 'cancelled', 'terminal_refusal')
BEGIN SELECT RAISE(ABORT, 'Auth recovery email unresolved evidence cannot be deleted'); END
"#,
                )
                .await?;
            }
            _ => {
                return Err(DbErr::Custom(
                    "unsupported recovery email attempt guard backend".into(),
                ));
            }
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = manager.get_database_backend();
        // Disabling state protection on a populated ledger is not rollback.
        if db
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT 1 FROM auth_recovery_email_intents LIMIT 1".to_owned(),
            ))
            .await?
            .is_some()
        {
            return Err(DbErr::Custom(
                "recovery email attempt guard rollback requires an empty ledger".into(),
            ));
        }
        match backend {
            DatabaseBackend::Postgres => {
                db.execute_unprepared(
                    "DROP TRIGGER auth_recovery_email_no_truncate ON auth_recovery_email_intents;
                     DROP TRIGGER auth_recovery_email_attempt_guard ON auth_recovery_email_intents;
                     DROP FUNCTION auth_guard_recovery_email_attempts();",
                )
                .await?;
            }
            DatabaseBackend::Sqlite => {
                for name in [
                    "auth_recovery_email_attempt_insert_guard",
                    "auth_recovery_email_attempt_update_guard",
                    "auth_recovery_email_attempt_delete_guard",
                ] {
                    db.execute_unprepared(&format!("DROP TRIGGER {name}"))
                        .await?;
                }
            }
            _ => {
                return Err(DbErr::Custom(
                    "unsupported recovery email attempt guard backend".into(),
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm_migration::sea_orm::Database;

    #[tokio::test]
    async fn sqlite_guards_monotonic_attempts_and_retains_uncertain_evidence() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("PRAGMA foreign_keys = ON")
            .await
            .unwrap();
        db.execute_unprepared(
            "CREATE TABLE users (id UUID NOT NULL PRIMARY KEY, tenant_id UUID NOT NULL)",
        )
        .await
        .unwrap();
        db.execute_unprepared("INSERT INTO users (id, tenant_id) VALUES ('user', 'tenant')")
            .await
            .unwrap();
        let manager = SchemaManager::new(&db);
        super::super::m20261213_000001_create_auth_recovery_email_intents::Migration
            .up(&manager)
            .await
            .unwrap();
        Migration.up(&manager).await.unwrap();

        let insert = "INSERT INTO auth_recovery_email_intents
            (id, tenant_id, user_id, purpose, recovery_revision, locale, created_at, expires_at)
            VALUES ('12345678-1234-1234-1234-123456789abc', 'tenant', 'user', 'password_reset', 2, 'en', 100, 1000)";
        db.execute_unprepared(insert).await.unwrap();
        assert!(
            db.execute_unprepared("DELETE FROM auth_recovery_email_intents")
                .await
                .is_err()
        );
        assert!(db.execute_unprepared("UPDATE auth_recovery_email_intents SET status = 'admitted', attempt = 2, attempt_started_at = 101").await.is_err());
        db.execute_unprepared("UPDATE auth_recovery_email_intents SET status = 'admitted', attempt = 1, attempt_started_at = 101").await.unwrap();
        assert!(db.execute_unprepared("UPDATE auth_recovery_email_intents SET status = 'retryable_refusal', settled_at = 102, next_attempt_at = 103").await.is_err());
        db.execute_unprepared("UPDATE auth_recovery_email_intents SET status = 'retryable_refusal', settled_at = 102, next_attempt_at = 132").await.unwrap();
        assert!(db.execute_unprepared("UPDATE auth_recovery_email_intents SET status = 'admitted', attempt = 2, attempt_started_at = 131, settled_at = NULL, next_attempt_at = NULL").await.is_err());
        db.execute_unprepared("UPDATE auth_recovery_email_intents SET status = 'admitted', attempt = 2, attempt_started_at = 132, settled_at = NULL, next_attempt_at = NULL").await.unwrap();
        db.execute_unprepared("UPDATE auth_recovery_email_intents SET status = 'reconciliation_required', settled_at = 133").await.unwrap();
        for sql in [
            "UPDATE auth_recovery_email_intents SET status = 'pending', attempt = 0, attempt_started_at = NULL, settled_at = NULL",
            "UPDATE auth_recovery_email_intents SET status = 'accepted'",
            "DELETE FROM auth_recovery_email_intents",
        ] {
            assert!(db.execute_unprepared(sql).await.is_err());
        }
        assert!(
            db.execute_unprepared(&insert.replacen("INSERT", "INSERT OR REPLACE", 1))
                .await
                .is_err()
        );
        assert!(Migration.down(&manager).await.is_err());

        let row = db
            .query_one_raw(Statement::from_string(
                DatabaseBackend::Sqlite,
                "SELECT status, attempt FROM auth_recovery_email_intents".to_owned(),
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            row.try_get::<String>("", "status").unwrap(),
            "reconciliation_required"
        );
        assert_eq!(row.try_get::<i32>("", "attempt").unwrap(), 2);
    }
}
