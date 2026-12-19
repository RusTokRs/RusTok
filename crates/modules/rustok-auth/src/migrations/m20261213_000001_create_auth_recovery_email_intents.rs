//! Auth-owned durable intent metadata; never stores credentials or mail content.
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = manager.get_database_backend();
        let extra_checks = match backend {
            DatabaseBackend::Postgres => "",
            DatabaseBackend::Sqlite => {
                r#",
                CHECK (typeof(recovery_revision) = 'integer'
                    AND typeof(created_at) = 'integer'
                    AND typeof(expires_at) = 'integer'
                    AND typeof(attempt) = 'integer'
                    AND (attempt_started_at IS NULL OR typeof(attempt_started_at) = 'integer')
                    AND (settled_at IS NULL OR typeof(settled_at) = 'integer')
                    AND (next_attempt_at IS NULL OR typeof(next_attempt_at) = 'integer')),
                CHECK (id <> X'00000000000000000000000000000000')"#
            }
            _ => {
                return Err(DbErr::Custom(
                    "unsupported recovery email intent backend".into(),
                ));
            }
        };
        // PostgreSQL already has the composite parent index from Auth's
        // tenant integrity migration; SQLite needs an equivalent unique key.
        if backend == DatabaseBackend::Sqlite {
            db.execute_unprepared(
                "CREATE UNIQUE INDEX uq_auth_recovery_email_users_tenant_id ON users (tenant_id, id)",
            )
            .await?;
        }
        db.execute_unprepared(&format!(
            r#"CREATE TABLE auth_recovery_email_intents (
                id UUID NOT NULL PRIMARY KEY
                    CHECK (id <> '00000000-0000-0000-0000-000000000000'),
                tenant_id UUID NOT NULL,
                user_id UUID NOT NULL,
                purpose VARCHAR(32) NOT NULL
                    CHECK (purpose IN ('password_reset', 'email_verification')),
                recovery_revision BIGINT NOT NULL CHECK (recovery_revision >= 0),
                locale VARCHAR(35) NOT NULL CHECK (length(locale) BETWEEN 1 AND 35),
                created_at BIGINT NOT NULL CHECK (created_at >= 0),
                expires_at BIGINT NOT NULL CHECK (expires_at > created_at),
                status VARCHAR(32) NOT NULL DEFAULT 'pending'
                    CHECK (status IN ('pending', 'admitted', 'accepted', 'cancelled',
                        'retryable_refusal', 'terminal_refusal', 'reconciliation_required')),
                attempt INTEGER NOT NULL DEFAULT 0 CHECK (attempt BETWEEN 0 AND 5),
                attempt_started_at BIGINT,
                settled_at BIGINT,
                next_attempt_at BIGINT,
                FOREIGN KEY (tenant_id, user_id) REFERENCES users (tenant_id, id)
                    ON DELETE RESTRICT,
                CHECK ((attempt = 0 AND attempt_started_at IS NULL)
                    OR (attempt > 0 AND attempt_started_at IS NOT NULL
                        AND attempt_started_at >= created_at AND attempt_started_at < expires_at)),
                CHECK ((status = 'pending' AND attempt = 0)
                    OR status = 'cancelled'
                    OR (status NOT IN ('pending', 'cancelled') AND attempt > 0)),
                CHECK ((status IN ('pending', 'admitted') AND settled_at IS NULL)
                    OR (status NOT IN ('pending', 'admitted') AND settled_at IS NOT NULL
                        AND settled_at >= COALESCE(attempt_started_at, created_at))),
                CHECK ((status = 'retryable_refusal' AND attempt < 5
                        AND next_attempt_at IS NOT NULL
                        AND next_attempt_at > settled_at AND next_attempt_at < expires_at)
                    OR (status <> 'retryable_refusal' AND next_attempt_at IS NULL))
                {extra_checks}
            )"#,
        ))
        .await?;
        db.execute_unprepared(
            "CREATE INDEX idx_auth_recovery_email_intents_subject ON auth_recovery_email_intents (tenant_id, user_id)",
        )
        .await?;
        db.execute_unprepared(
            "CREATE INDEX idx_auth_recovery_email_intents_deadline ON auth_recovery_email_intents (status, expires_at)",
        )
        .await?;
        match backend {
            DatabaseBackend::Postgres => {
                db.execute_unprepared(
                    r#"
CREATE FUNCTION auth_guard_recovery_email_intent_identity() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF ROW(NEW.id, NEW.tenant_id, NEW.user_id, NEW.purpose,
           NEW.recovery_revision, NEW.locale, NEW.created_at, NEW.expires_at)
       IS DISTINCT FROM
       ROW(OLD.id, OLD.tenant_id, OLD.user_id, OLD.purpose,
           OLD.recovery_revision, OLD.locale, OLD.created_at, OLD.expires_at) THEN
        RAISE EXCEPTION 'Auth recovery email intent identity is immutable' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END; $$;
CREATE TRIGGER auth_recovery_email_intent_identity_guard
BEFORE UPDATE ON auth_recovery_email_intents
FOR EACH ROW EXECUTE FUNCTION auth_guard_recovery_email_intent_identity();
"#,
                )
                .await?;
            }
            DatabaseBackend::Sqlite => {
                db.execute_unprepared(
                    r#"
CREATE TRIGGER auth_recovery_email_intent_identity_guard
BEFORE UPDATE ON auth_recovery_email_intents
WHEN NEW.id IS NOT OLD.id OR NEW.tenant_id IS NOT OLD.tenant_id
    OR NEW.user_id IS NOT OLD.user_id OR NEW.purpose IS NOT OLD.purpose
    OR NEW.recovery_revision IS NOT OLD.recovery_revision
    OR NEW.locale IS NOT OLD.locale OR NEW.created_at IS NOT OLD.created_at
    OR NEW.expires_at IS NOT OLD.expires_at
BEGIN SELECT RAISE(ABORT, 'Auth recovery email intent identity is immutable'); END
"#,
                )
                .await?;
            }
            _ => {
                return Err(DbErr::Custom(
                    "unsupported recovery email intent backend".into(),
                ));
            }
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = manager.get_database_backend();
        // Never silently discard possibly unresolved external effects.
        if db
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT 1 FROM auth_recovery_email_intents LIMIT 1".to_owned(),
            ))
            .await?
            .is_some()
        {
            return Err(DbErr::Custom(
                "recovery email intent rollback requires an empty ledger".into(),
            ));
        }
        db.execute_unprepared("DROP TABLE auth_recovery_email_intents")
            .await?;
        match backend {
            DatabaseBackend::Postgres => {
                db.execute_unprepared("DROP FUNCTION auth_guard_recovery_email_intent_identity()")
                    .await?;
            }
            DatabaseBackend::Sqlite => {
                db.execute_unprepared("DROP INDEX uq_auth_recovery_email_users_tenant_id")
                    .await?;
            }
            _ => {
                return Err(DbErr::Custom(
                    "unsupported recovery email intent backend".into(),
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
    async fn sqlite_intent_preserves_scope_and_original_deadline() {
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
        Migration.up(&manager).await.unwrap();

        let insert = "INSERT INTO auth_recovery_email_intents (id, tenant_id, user_id, purpose, recovery_revision, locale, created_at, expires_at) VALUES";
        let valid = "('12345678-1234-1234-1234-123456789abc', 'tenant', 'user', 'password_reset', 2, 'en', 100, 200)";
        db.execute_unprepared(&format!("{insert} {valid}"))
            .await
            .unwrap();
        for invalid in [
            "('12345678-1234-1234-1234-123456789abd', 'other', 'user', 'password_reset', 2, 'en', 100, 200)",
            "('00000000-0000-0000-0000-000000000000', 'tenant', 'user', 'password_reset', 2, 'en', 100, 200)",
            "('12345678-1234-1234-1234-123456789abd', 'tenant', 'user', 'email_change', 2, 'en', 100, 200)",
            "('12345678-1234-1234-1234-123456789abd', 'tenant', 'user', 'password_reset', -1, 'en', 100, 200)",
            "('12345678-1234-1234-1234-123456789abd', 'tenant', 'user', 'password_reset', 2, 'en', 100, 100)",
        ] {
            assert!(
                db.execute_unprepared(&format!("{insert} {invalid}"))
                    .await
                    .is_err()
            );
        }
        for invalid in [
            "UPDATE auth_recovery_email_intents SET expires_at = 201",
            "UPDATE auth_recovery_email_intents SET recovery_revision = 3",
            "UPDATE auth_recovery_email_intents SET status = 'admitted'",
            "UPDATE auth_recovery_email_intents SET status = 'accepted', settled_at = 110",
            "DELETE FROM users WHERE id = 'user'",
        ] {
            assert!(db.execute_unprepared(invalid).await.is_err());
        }
        assert!(Migration.down(&manager).await.is_err());
        db.execute_unprepared("DELETE FROM auth_recovery_email_intents")
            .await
            .unwrap();
        Migration.down(&manager).await.unwrap();
    }
}
