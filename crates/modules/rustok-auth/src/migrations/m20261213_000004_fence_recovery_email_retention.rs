//! Preserve recovery delivery evidence across physical parent deletion.
//! Owner retention additionally corroborates the application/database clock.
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE FUNCTION auth_fence_recovery_email_parent_delete() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    -- DELETE already owns its parent row. Do not wait for an intent whose
    -- owner may still need a later lock. Native RESTRICT remains in place.
    LOCK TABLE auth_recovery_email_intents IN ROW SHARE MODE NOWAIT;
    IF row_security_active('auth_recovery_email_intents'::regclass) THEN
        RAISE EXCEPTION 'Auth recovery email deletion requires complete visibility' USING ERRCODE = '42501';
    END IF;
    IF TG_TABLE_NAME = 'users' THEN
        PERFORM 1 FROM auth_recovery_email_intents
            WHERE tenant_id = OLD.tenant_id AND user_id = OLD.id
            ORDER BY id FOR UPDATE NOWAIT;
    ELSIF TG_TABLE_NAME = 'tenants' THEN
        PERFORM 1 FROM auth_recovery_email_intents WHERE tenant_id = OLD.id
            ORDER BY id FOR UPDATE NOWAIT;
    ELSE
        RAISE EXCEPTION 'Unknown Auth recovery email parent' USING ERRCODE = '23514';
    END IF;
    IF FOUND THEN
        RAISE EXCEPTION 'Auth recovery email evidence retained; deactivate and await owner retention' USING ERRCODE = '23503';
    END IF;
    RETURN OLD;
EXCEPTION WHEN lock_not_available THEN
    RAISE EXCEPTION 'Auth recovery email parent fence busy' USING ERRCODE = '55P03';
END; $$;
CREATE TRIGGER auth_recovery_email_user_delete_fence BEFORE DELETE ON users
FOR EACH ROW EXECUTE FUNCTION auth_fence_recovery_email_parent_delete();
CREATE TRIGGER auth_recovery_email_tenant_delete_fence BEFORE DELETE ON tenants
FOR EACH ROW EXECUTE FUNCTION auth_fence_recovery_email_parent_delete();

CREATE FUNCTION auth_fence_recovery_email_retention_delete() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE cutoff BIGINT;
BEGIN
    -- Database time is only an additional lower bound on retention.
    -- The owner sweep separately verifies host/database observations.
    cutoff := floor(EXTRACT(EPOCH FROM statement_timestamp()))::bigint - 2592000 - 2;
    IF NOT COALESCE(OLD.status IN ('accepted', 'cancelled', 'terminal_refusal')
        AND OLD.expires_at < cutoff AND OLD.settled_at < cutoff
        AND (OLD.reconciled_at IS NULL OR OLD.reconciled_at < cutoff), FALSE) THEN
        RAISE EXCEPTION 'Auth recovery email retention window is open' USING ERRCODE = '23514';
    END IF;
    RETURN OLD;
END; $$;
CREATE TRIGGER auth_recovery_email_retention_delete_fence BEFORE DELETE ON auth_recovery_email_intents
FOR EACH ROW EXECUTE FUNCTION auth_fence_recovery_email_retention_delete();
"#;

const SQLITE: &[&str] = &[
    r#"CREATE TRIGGER auth_recovery_email_user_delete_fence BEFORE DELETE ON users
    WHEN EXISTS (SELECT 1 FROM auth_recovery_email_intents WHERE tenant_id = OLD.tenant_id AND user_id = OLD.id)
    BEGIN SELECT RAISE(ABORT, 'Auth recovery email evidence retained'); END"#,
    r#"CREATE TRIGGER auth_recovery_email_tenant_delete_fence BEFORE DELETE ON tenants
    WHEN EXISTS (SELECT 1 FROM auth_recovery_email_intents WHERE tenant_id = OLD.id)
    BEGIN SELECT RAISE(ABORT, 'Auth recovery email evidence retained'); END"#,
    r#"CREATE TRIGGER auth_recovery_email_retention_delete_fence BEFORE DELETE ON auth_recovery_email_intents
    WHEN NOT COALESCE(OLD.status IN ('accepted', 'cancelled', 'terminal_refusal')
        AND OLD.expires_at < CAST(strftime('%s', 'now') AS INTEGER) - 2592000 - 2
        AND OLD.settled_at < CAST(strftime('%s', 'now') AS INTEGER) - 2592000 - 2
        AND (OLD.reconciled_at IS NULL OR OLD.reconciled_at < CAST(strftime('%s', 'now') AS INTEGER) - 2592000 - 2), 0)
    BEGIN SELECT RAISE(ABORT, 'Auth recovery email retention window is open'); END"#,
];

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        match manager.get_database_backend() {
            DatabaseBackend::Postgres => {
                db.execute_unprepared(POSTGRES).await?;
            }
            DatabaseBackend::Sqlite => {
                for sql in SQLITE {
                    db.execute_unprepared(sql).await?;
                }
            }
            _ => {
                return Err(DbErr::Migration(
                    "unsupported Auth recovery email retention database".into(),
                ));
            }
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = manager.get_database_backend();
        if db
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT 1 FROM auth_recovery_email_intents LIMIT 1".to_owned(),
            ))
            .await?
            .is_some()
        {
            return Err(DbErr::Migration(
                "Auth recovery email retention rollback requires an empty ledger".into(),
            ));
        }
        match backend {
            DatabaseBackend::Postgres => {
                db.execute_unprepared(
                    "DROP TRIGGER auth_recovery_email_retention_delete_fence ON auth_recovery_email_intents;
                     DROP TRIGGER auth_recovery_email_user_delete_fence ON users;
                     DROP TRIGGER auth_recovery_email_tenant_delete_fence ON tenants;
                     DROP FUNCTION auth_fence_recovery_email_parent_delete();
                     DROP FUNCTION auth_fence_recovery_email_retention_delete();"
                ).await?;
            }
            DatabaseBackend::Sqlite => {
                for trigger in [
                    "auth_recovery_email_retention_delete_fence",
                    "auth_recovery_email_user_delete_fence",
                    "auth_recovery_email_tenant_delete_fence",
                ] {
                    db.execute_unprepared(&format!("DROP TRIGGER {trigger}"))
                        .await?;
                }
            }
            _ => {
                return Err(DbErr::Migration(
                    "unsupported Auth recovery email retention database".into(),
                ));
            }
        }
        Ok(())
    }
}
