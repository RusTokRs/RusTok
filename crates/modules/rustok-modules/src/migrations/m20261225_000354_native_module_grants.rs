//! Tenant allowance is independent of the recorded enablement choice.
use crate::backend::SupportedBackend;
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
ALTER TABLE tenant_modules ADD COLUMN allowed BOOLEAN NOT NULL DEFAULT TRUE;
CREATE FUNCTION module_static_grant_observe_write() RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO module_static_intent_generations (tenant_id, generation) VALUES (NEW.tenant_id, 0)
        ON CONFLICT (tenant_id) DO NOTHING;
    UPDATE module_static_intent_generations SET generation = generation + 1 WHERE tenant_id = NEW.tenant_id;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'Static grant generation unavailable' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER module_static_grant_update AFTER UPDATE OF allowed ON tenant_modules
    FOR EACH ROW WHEN (OLD.allowed IS DISTINCT FROM NEW.allowed AND OLD.enabled IS NOT DISTINCT FROM NEW.enabled)
    EXECUTE FUNCTION module_static_grant_observe_write();
"#;

const SQLITE: &str = r#"
ALTER TABLE tenant_modules ADD COLUMN allowed BOOLEAN NOT NULL DEFAULT TRUE CHECK (allowed IN (0, 1));
CREATE TRIGGER module_static_grant_update AFTER UPDATE OF allowed ON tenant_modules
WHEN NEW.allowed IS NOT OLD.allowed AND NEW.enabled IS OLD.enabled AND NEW.id IS OLD.id
BEGIN
    INSERT INTO module_static_intent_generations (tenant_key, generation)
    SELECT tenant_key, 0 FROM (
        SELECT replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.tenant_id) = 'blob'
            THEN hex(NEW.tenant_id) ELSE CAST(NEW.tenant_id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '') AS tenant_key
    ) AS identity WHERE NOT EXISTS (
        SELECT 1 FROM module_static_intent_generations g WHERE g.tenant_key = identity.tenant_key
    );
    UPDATE module_static_intent_generations SET generation = generation + 1
    WHERE tenant_key = replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.tenant_id) = 'blob'
        THEN hex(NEW.tenant_id) ELSE CAST(NEW.tenant_id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '');
END;
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let sql = match SupportedBackend::new(manager.get_database_backend())? {
            SupportedBackend::Postgres => POSTGRES,
            SupportedBackend::Sqlite => SQLITE,
        };
        manager.get_connection().execute_unprepared(sql).await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "native module grants require forward migration".into(),
        ))
    }
}
