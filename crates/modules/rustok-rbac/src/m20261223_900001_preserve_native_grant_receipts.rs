//! Preserve the original native-grant command and its receipt for a live tenant.
//! Tenant retirement retains the pre-existing cascade policy.
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

pub(crate) const NAME: &str = "m20261223_900001_preserve_native_grant_receipts";
const TABLE: &str = "rbac_native_role_permission_operations";

const POSTGRES_UP: &str = r#"
CREATE FUNCTION rbac_preserve_native_grant_receipt() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    -- The existing tenant FK cascade is allowed only after the parent is
    -- gone. An ordinary receipt deletion or rewrite would authorize replay.
    IF TG_OP = 'DELETE' THEN
        IF row_security_active('tenants'::regclass) THEN
            RAISE EXCEPTION 'RBAC native grant tenant visibility incomplete' USING ERRCODE = '42501';
        END IF;
        IF NOT EXISTS (SELECT 1 FROM tenants WHERE id = OLD.tenant_id) THEN
            RETURN OLD;
        END IF;
    END IF;
    RAISE EXCEPTION 'RBAC native grant receipts are immutable for a live tenant' USING ERRCODE = '23514';
END; $$;
CREATE TRIGGER rbac_native_grant_receipt_no_rewrite
BEFORE UPDATE OR DELETE ON rbac_native_role_permission_operations
FOR EACH ROW EXECUTE FUNCTION rbac_preserve_native_grant_receipt();
CREATE TRIGGER rbac_native_grant_receipt_no_truncate
BEFORE TRUNCATE ON rbac_native_role_permission_operations
FOR EACH STATEMENT EXECUTE FUNCTION rbac_preserve_native_grant_receipt();
"#;

const SQLITE_UP: &str = r#"
CREATE TRIGGER rbac_native_grant_receipt_no_rewrite
BEFORE UPDATE ON rbac_native_role_permission_operations
BEGIN SELECT RAISE(ABORT, 'RBAC native grant receipts are immutable'); END;
CREATE TRIGGER rbac_native_grant_receipt_no_delete
BEFORE DELETE ON rbac_native_role_permission_operations
WHEN EXISTS (SELECT 1 FROM tenants WHERE id = OLD.tenant_id)
BEGIN SELECT RAISE(ABORT, 'RBAC native grant receipts are immutable for a live tenant'); END;
-- REPLACE may bypass DELETE triggers when recursive_triggers is off.
CREATE TRIGGER rbac_native_grant_receipt_no_replace
BEFORE INSERT ON rbac_native_role_permission_operations
WHEN EXISTS (SELECT 1 FROM rbac_native_role_permission_operations
             WHERE tenant_id = NEW.tenant_id AND request_id = NEW.request_id)
BEGIN SELECT RAISE(ABORT, 'RBAC native grant request already has a receipt'); END;
"#;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let sql = match manager.get_database_backend() {
            DatabaseBackend::Postgres => POSTGRES_UP,
            DatabaseBackend::Sqlite => SQLITE_UP,
            _ => return Err(DbErr::Migration("unsupported native RBAC database".into())),
        };
        manager.get_connection().execute_unprepared(sql).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = manager.get_database_backend();
        let drop_sql = match backend {
            DatabaseBackend::Postgres => {
                db.execute_unprepared(&format!(
                    "LOCK TABLE {TABLE} IN ACCESS EXCLUSIVE MODE NOWAIT"
                ))
                .await?;
                let visible = db
                    .query_one_raw(Statement::from_string(
                        backend,
                        format!("SELECT NOT row_security_active('{TABLE}'::regclass) AS complete"),
                    ))
                    .await?
                    .ok_or_else(|| {
                        DbErr::Migration("native grant receipt visibility unavailable".into())
                    })?;
                if !visible.try_get::<bool>("", "complete")? {
                    return Err(DbErr::Migration(
                        "native grant receipt visibility incomplete".into(),
                    ));
                }
                "DROP TRIGGER rbac_native_grant_receipt_no_rewrite ON rbac_native_role_permission_operations;
                 DROP TRIGGER rbac_native_grant_receipt_no_truncate ON rbac_native_role_permission_operations;
                 DROP FUNCTION rbac_preserve_native_grant_receipt();"
            }
            DatabaseBackend::Sqlite => {
                db.execute_unprepared(&format!("UPDATE {TABLE} SET granted = granted WHERE 1 = 0"))
                    .await?;
                "DROP TRIGGER rbac_native_grant_receipt_no_rewrite;
                 DROP TRIGGER rbac_native_grant_receipt_no_delete;
                 DROP TRIGGER rbac_native_grant_receipt_no_replace;"
            }
            _ => return Err(DbErr::Migration("unsupported native RBAC database".into())),
        };
        if db
            .query_one_raw(Statement::from_string(
                backend,
                format!("SELECT 1 FROM {TABLE} LIMIT 1"),
            ))
            .await?
            .is_some()
        {
            return Err(DbErr::Migration(
                "native grant receipts prevent removing replay protection".into(),
            ));
        }
        db.execute_unprepared(drop_sql).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm_migration::sea_orm::{Database, TransactionTrait};

    #[tokio::test]
    async fn sqlite_receipts_cannot_be_rewritten_replaced_or_deleted_while_tenant_exists() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("PRAGMA foreign_keys = ON; PRAGMA recursive_triggers = OFF; CREATE TABLE tenants (id TEXT PRIMARY KEY);").await.unwrap();
        let tx = db.begin().await.unwrap();
        crate::m20261214_900002_create_rbac_native_grant_operations::Migration
            .up(&SchemaManager::new(&tx))
            .await
            .unwrap();
        tx.execute_unprepared("INSERT INTO tenants VALUES ('tenant'); INSERT INTO rbac_native_role_permission_operations (tenant_id, request_id, actor_id, role_id, permission_key, granted, changed) VALUES ('tenant', 'request', 'actor', 'role', 'native:reports:view', TRUE, TRUE)").await.unwrap();
        Migration.up(&SchemaManager::new(&tx)).await.unwrap();
        for sql in [
            "UPDATE rbac_native_role_permission_operations SET granted = FALSE",
            "DELETE FROM rbac_native_role_permission_operations",
            "INSERT OR REPLACE INTO rbac_native_role_permission_operations (tenant_id, request_id, actor_id, role_id, permission_key, granted, changed) VALUES ('tenant', 'request', 'actor', 'role', 'native:reports:view', FALSE, TRUE)",
        ] {
            assert!(tx.execute_unprepared(sql).await.is_err(), "{sql}");
        }
        assert!(Migration.down(&SchemaManager::new(&tx)).await.is_err());
        assert!(
            tx.query_one_raw(Statement::from_string(
                DatabaseBackend::Sqlite,
                "SELECT 1 FROM rbac_native_role_permission_operations WHERE granted = TRUE"
            ))
            .await
            .unwrap()
            .is_some()
        );
        tx.execute_unprepared("DELETE FROM tenants WHERE id = 'tenant'")
            .await
            .unwrap();
        assert!(
            tx.query_one_raw(Statement::from_string(
                DatabaseBackend::Sqlite,
                "SELECT 1 FROM rbac_native_role_permission_operations"
            ))
            .await
            .unwrap()
            .is_none()
        );
        Migration.down(&SchemaManager::new(&tx)).await.unwrap();
        tx.rollback().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires a disposable PostgreSQL database"]
    async fn postgres_receipts_cannot_be_rewritten_or_deleted_while_tenant_exists() {
        let db = Database::connect(std::env::var("RUSTOK_NATIVE_GRANT_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        let tx = db.begin().await.unwrap();
        let schema = format!("native_receipt_{}", uuid::Uuid::new_v4().simple());
        tx.execute_unprepared(&format!("CREATE SCHEMA {schema}; SET LOCAL search_path TO {schema}; CREATE TABLE tenants (id UUID PRIMARY KEY)")).await.unwrap();
        crate::m20261214_900002_create_rbac_native_grant_operations::Migration
            .up(&SchemaManager::new(&tx))
            .await
            .unwrap();
        let tenant = uuid::Uuid::new_v4();
        let request = uuid::Uuid::new_v4();
        let actor = uuid::Uuid::new_v4();
        let role = uuid::Uuid::new_v4();
        tx.execute_unprepared(&format!("INSERT INTO tenants VALUES ('{tenant}'); INSERT INTO rbac_native_role_permission_operations (tenant_id, request_id, actor_id, role_id, permission_key, granted, changed) VALUES ('{tenant}', '{request}', '{actor}', '{role}', 'native:reports:view', TRUE, TRUE)")).await.unwrap();
        Migration.up(&SchemaManager::new(&tx)).await.unwrap();
        for sql in [
            "UPDATE rbac_native_role_permission_operations SET granted = FALSE",
            "DELETE FROM rbac_native_role_permission_operations",
            "TRUNCATE rbac_native_role_permission_operations",
        ] {
            let savepoint = tx.begin().await.unwrap();
            assert!(savepoint.execute_unprepared(sql).await.is_err(), "{sql}");
            savepoint.rollback().await.unwrap();
        }
        let savepoint = tx.begin().await.unwrap();
        assert!(
            Migration
                .down(&SchemaManager::new(&savepoint))
                .await
                .is_err()
        );
        savepoint.rollback().await.unwrap();
        tx.execute_unprepared(&format!("DELETE FROM tenants WHERE id = '{tenant}'"))
            .await
            .unwrap();
        assert!(
            tx.query_one_raw(Statement::from_string(
                DatabaseBackend::Postgres,
                "SELECT 1 FROM rbac_native_role_permission_operations"
            ))
            .await
            .unwrap()
            .is_none()
        );
        Migration.down(&SchemaManager::new(&tx)).await.unwrap();
        tx.rollback().await.unwrap();
    }
}
