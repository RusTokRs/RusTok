//! Complete authenticated historical IAM inventory, immutable after import.
use crate::backend::SupportedBackend;
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        match SupportedBackend::new(manager.get_database_backend())? {
            SupportedBackend::Postgres => {
                db.execute_unprepared("CREATE TABLE module_artifact_storage_principal_history(
                    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                    manifest_json TEXT NOT NULL CHECK(octet_length(manifest_json)<=2097152 AND jsonb_typeof(manifest_json::jsonb)='object'),
                    allowed_json TEXT NOT NULL CHECK(octet_length(allowed_json)<=2097152 AND jsonb_typeof(allowed_json::jsonb)='object'),
                    recorded_at TIMESTAMPTZ NOT NULL);
                    CREATE TRIGGER module_storage_principal_history_immutable BEFORE UPDATE OR DELETE
                    ON module_artifact_storage_principal_history FOR EACH ROW EXECUTE FUNCTION module_storage_principal_purpose_immutable();
                    CREATE TRIGGER module_storage_principal_history_no_truncate BEFORE TRUNCATE
                    ON module_artifact_storage_principal_history FOR EACH STATEMENT EXECUTE FUNCTION module_storage_principal_purpose_immutable()").await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared("CREATE TABLE module_artifact_storage_principal_history(
                    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                    manifest_json TEXT NOT NULL CHECK(length(CAST(manifest_json AS BLOB))<=2097152 AND json_valid(manifest_json) AND json_type(manifest_json)='object'),
                    allowed_json TEXT NOT NULL CHECK(length(CAST(allowed_json AS BLOB))<=2097152 AND json_valid(allowed_json) AND json_type(allowed_json)='object'),
                    recorded_at TEXT NOT NULL) WITHOUT ROWID;
                    CREATE TRIGGER module_storage_principal_history_no_replace BEFORE INSERT ON module_artifact_storage_principal_history
                    WHEN EXISTS(SELECT 1 FROM module_artifact_storage_principal_history)
                    BEGIN SELECT RAISE(ABORT,'storage principal history is permanent'); END;
                    CREATE TRIGGER module_storage_principal_history_no_update BEFORE UPDATE ON module_artifact_storage_principal_history
                    BEGIN SELECT RAISE(ABORT,'storage principal history is permanent'); END;
                    CREATE TRIGGER module_storage_principal_history_no_delete BEFORE DELETE ON module_artifact_storage_principal_history
                    BEGIN SELECT RAISE(ABORT,'storage principal history is permanent'); END").await?;
            }
        }
        Ok(())
    }
    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "authenticated storage principal history cannot be discarded".into(),
        ))
    }
}
