//! The installation binds one active tenant permanently.
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend};

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE TABLE root_tenant (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT
);
CREATE FUNCTION tenant_guard_root_binding() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP <> 'INSERT' THEN
        RAISE EXCEPTION 'Root Tenant binding is immutable' USING ERRCODE = '23514';
    END IF;
    IF NEW.tenant_id = '00000000-0000-0000-0000-000000000000'::uuid THEN
        RAISE EXCEPTION 'Root Tenant must have a non-nil identity' USING ERRCODE = '23514';
    END IF;
    PERFORM 1 FROM tenants WHERE id = NEW.tenant_id AND is_active FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'Root Tenant must be active' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER root_tenant_immutable BEFORE INSERT OR UPDATE OR DELETE ON root_tenant
FOR EACH ROW EXECUTE FUNCTION tenant_guard_root_binding();
CREATE TRIGGER root_tenant_no_truncate BEFORE TRUNCATE ON root_tenant
FOR EACH STATEMENT EXECUTE FUNCTION tenant_guard_root_binding();
CREATE FUNCTION tenant_guard_root_activity() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NOT NEW.is_active AND EXISTS (SELECT FROM root_tenant WHERE tenant_id = OLD.id) THEN
        RAISE EXCEPTION 'Root Tenant must remain active' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER tenant_root_activity BEFORE UPDATE OF is_active ON tenants
FOR EACH ROW EXECUTE FUNCTION tenant_guard_root_activity();
"#;

const SQLITE: &str = r#"
CREATE TABLE root_tenant (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    tenant_id BLOB NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT
);
CREATE TRIGGER root_tenant_no_replace BEFORE INSERT ON root_tenant
WHEN EXISTS (SELECT 1 FROM root_tenant)
BEGIN SELECT RAISE(ABORT, 'Root Tenant binding is immutable'); END;
CREATE TRIGGER root_tenant_require_active BEFORE INSERT ON root_tenant
WHEN NOT EXISTS (SELECT 1 FROM tenants WHERE id = NEW.tenant_id AND is_active = 1)
    OR replace(lower(CASE typeof(NEW.tenant_id) WHEN 'blob' THEN hex(NEW.tenant_id)
        ELSE NEW.tenant_id END), '-', '') = '00000000000000000000000000000000'
BEGIN SELECT RAISE(ABORT, 'Root Tenant must identify an active tenant'); END;
CREATE TRIGGER root_tenant_no_update BEFORE UPDATE ON root_tenant
BEGIN SELECT RAISE(ABORT, 'Root Tenant binding is immutable'); END;
CREATE TRIGGER root_tenant_no_delete BEFORE DELETE ON root_tenant
BEGIN SELECT RAISE(ABORT, 'Root Tenant binding is immutable'); END;
CREATE TRIGGER tenant_root_activity BEFORE UPDATE OF is_active ON tenants
WHEN NEW.is_active = 0 AND EXISTS (SELECT 1 FROM root_tenant WHERE tenant_id = OLD.id)
BEGIN SELECT RAISE(ABORT, 'Root Tenant must remain active'); END;
CREATE TRIGGER tenant_root_no_delete BEFORE DELETE ON tenants
WHEN EXISTS (SELECT 1 FROM root_tenant WHERE tenant_id = OLD.id)
BEGIN SELECT RAISE(ABORT, 'Root Tenant cannot be deleted'); END;
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let sql = match manager.get_database_backend() {
            DatabaseBackend::Postgres => POSTGRES,
            DatabaseBackend::Sqlite => SQLITE,
            _ => return Err(DbErr::Migration("unsupported Root Tenant backend".into())),
        };
        manager.get_connection().execute_unprepared(sql).await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration("Root Tenant binding is permanent".into()))
    }
}
