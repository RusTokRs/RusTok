//! Durable physical identity allocation for private artifact uploads.
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[::async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        match SupportedBackend::new(manager.get_database_backend())? {
            SupportedBackend::Postgres => {
                db.execute_unprepared(
                    "CREATE TABLE module_artifact_data_physical_keys (
                       storage_key TEXT PRIMARY KEY,
                       tenant_id UUID NOT NULL,
                       data_owner_id UUID NOT NULL,
                       namespace_instance_id UUID NOT NULL,
                       state TEXT NOT NULL CHECK (state IN ('reserved', 'published'))
                     );
                     ALTER TABLE module_artifact_data_physical_keys ENABLE ROW LEVEL SECURITY;
                     CREATE POLICY module_artifact_data_physical_keys_scope
                       ON module_artifact_data_physical_keys
                       USING (tenant_id::text = current_setting('rustok.tenant_id', true))
                       WITH CHECK (tenant_id::text = current_setting('rustok.tenant_id', true));
                     CREATE FUNCTION module_artifact_data_physical_key_guard()
                       RETURNS TRIGGER LANGUAGE plpgsql AS $$ BEGIN
                         IF TG_OP = 'INSERT' THEN
                           IF NEW.state = 'reserved' THEN RETURN NEW; END IF;
                         ELSIF TG_OP = 'UPDATE' THEN
                           IF ROW(NEW.storage_key, NEW.tenant_id, NEW.data_owner_id, NEW.namespace_instance_id)
                             IS NOT DISTINCT FROM ROW(OLD.storage_key, OLD.tenant_id, OLD.data_owner_id, OLD.namespace_instance_id)
                             AND OLD.state = 'reserved' AND NEW.state = 'published'
                           THEN RETURN NEW; END IF;
                         END IF;
                         RAISE EXCEPTION 'Physical object allocation is permanent' USING ERRCODE = '23514';
                       END $$;
                     CREATE TRIGGER module_artifact_data_physical_key_guard
                       BEFORE INSERT OR UPDATE OR DELETE ON module_artifact_data_physical_keys
                       FOR EACH ROW EXECUTE FUNCTION module_artifact_data_physical_key_guard();
                     CREATE TRIGGER module_artifact_data_physical_key_truncate_guard
                       BEFORE TRUNCATE ON module_artifact_data_physical_keys
                       FOR EACH STATEMENT EXECUTE FUNCTION module_artifact_data_physical_key_guard()"
                ).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(
                    "CREATE TABLE module_artifact_data_physical_keys (
                       storage_key TEXT PRIMARY KEY NOT NULL,
                       tenant_id BLOB NOT NULL,
                       data_owner_id BLOB NOT NULL,
                       namespace_instance_id BLOB NOT NULL,
                       state TEXT NOT NULL CHECK (state IN ('reserved', 'published'))
                     );
                     CREATE TRIGGER module_artifact_data_physical_key_insert_guard
                       BEFORE INSERT ON module_artifact_data_physical_keys
                       WHEN NEW.state <> 'reserved' OR EXISTS (
                         SELECT 1 FROM module_artifact_data_physical_keys WHERE storage_key = NEW.storage_key
                       )
                       BEGIN SELECT RAISE(ABORT, 'Physical object allocation is permanent'); END;
                     CREATE TRIGGER module_artifact_data_physical_key_update_guard
                       BEFORE UPDATE ON module_artifact_data_physical_keys
                       WHEN NEW.storage_key IS NOT OLD.storage_key
                         OR NEW.tenant_id IS NOT OLD.tenant_id
                         OR NEW.data_owner_id IS NOT OLD.data_owner_id
                         OR NEW.namespace_instance_id IS NOT OLD.namespace_instance_id
                         OR OLD.state <> 'reserved' OR NEW.state <> 'published'
                       BEGIN SELECT RAISE(ABORT, 'Physical object allocation is permanent'); END;
                     CREATE TRIGGER module_artifact_data_physical_key_delete_guard
                       BEFORE DELETE ON module_artifact_data_physical_keys
                       BEGIN SELECT RAISE(ABORT, 'Physical object allocation is permanent'); END"
                ).await?;
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "physical object allocation history cannot be removed safely".into(),
        ))
    }
}
