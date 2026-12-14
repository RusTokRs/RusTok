//! Durable idempotency and audit records for native role grant commands.
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

pub(crate) const NAME: &str = "m20261214_900002_create_rbac_native_grant_operations";
const TABLE: &str = "rbac_native_role_permission_operations";

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = manager.get_database_backend();
        let (id, timestamp) = match backend {
            DatabaseBackend::Postgres => ("UUID", "TIMESTAMPTZ"),
            DatabaseBackend::Sqlite => ("TEXT", "TEXT"),
            _ => return Err(DbErr::Migration("unsupported native RBAC database".into())),
        };
        db.execute_unprepared(&format!(
            "CREATE TABLE {TABLE} (
                tenant_id {id} NOT NULL REFERENCES tenants (id) ON UPDATE RESTRICT ON DELETE CASCADE,
                request_id {id} NOT NULL,
                actor_id {id} NOT NULL,
                role_id {id} NOT NULL,
                permission_key VARCHAR(120) NOT NULL,
                granted BOOLEAN NOT NULL,
                changed BOOLEAN NOT NULL,
                recorded_at {timestamp} NOT NULL DEFAULT CURRENT_TIMESTAMP,
                PRIMARY KEY (tenant_id, request_id),
                CHECK (substr(permission_key, 1, 7) = 'native:' AND length(permission_key) BETWEEN 10 AND 120)
            )"
        )).await?;
        if backend == DatabaseBackend::Postgres {
            db.execute_unprepared(
                "CREATE FUNCTION rbac_fence_native_permission_operations_cascade() RETURNS trigger LANGUAGE plpgsql AS $$
                 BEGIN
                     LOCK TABLE rbac_native_role_permission_operations IN ROW EXCLUSIVE MODE NOWAIT;
                     IF row_security_active('rbac_native_role_permission_operations'::regclass) THEN
                         RAISE EXCEPTION 'RBAC native permission operations cascade visibility incomplete' USING ERRCODE = '42501';
                     END IF;
                     PERFORM 1 FROM rbac_native_role_permission_operations WHERE tenant_id = OLD.id
                         ORDER BY request_id FOR UPDATE NOWAIT;
                     RETURN OLD;
                 END; $$;
                 CREATE TRIGGER rbac_tenant_native_permission_operations_fence BEFORE DELETE ON tenants
                 FOR EACH ROW EXECUTE FUNCTION rbac_fence_native_permission_operations_cascade();",
            ).await?;
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = manager.get_database_backend();
        match backend {
            DatabaseBackend::Postgres => {
                db.execute_unprepared(&format!(
                    "LOCK TABLE {TABLE} IN ACCESS EXCLUSIVE MODE NOWAIT"
                ))
                .await?;
                let row = db
                    .query_one_raw(Statement::from_string(
                        backend,
                        format!("SELECT NOT row_security_active('{TABLE}'::regclass) AS complete"),
                    ))
                    .await?
                    .ok_or_else(|| {
                        DbErr::Migration("native grant audit visibility unavailable".into())
                    })?;
                if !row.try_get::<bool>("", "complete")? {
                    return Err(DbErr::Migration(
                        "native grant audit visibility incomplete".into(),
                    ));
                }
            }
            DatabaseBackend::Sqlite => {
                db.execute_unprepared(&format!("DELETE FROM {TABLE} WHERE 1 = 0"))
                    .await?;
            }
            _ => return Err(DbErr::Migration("unsupported native RBAC database".into())),
        }
        if db
            .query_one_raw(Statement::from_string(
                backend,
                format!("SELECT 1 FROM {TABLE} LIMIT 1"),
            ))
            .await?
            .is_some()
        {
            return Err(DbErr::Migration(
                "native grant audit records prevent downgrade".into(),
            ));
        }
        if backend == DatabaseBackend::Postgres {
            db.execute_unprepared(
                "DROP TRIGGER rbac_tenant_native_permission_operations_fence ON tenants;
                 DROP FUNCTION rbac_fence_native_permission_operations_cascade();",
            )
            .await?;
        }
        manager
            .drop_table(Table::drop().table(Alias::new(TABLE)).to_owned())
            .await
    }
}
