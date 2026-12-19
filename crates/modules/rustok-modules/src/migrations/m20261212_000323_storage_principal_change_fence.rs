//! Serialize IAM changes with all CAS registry writers, including direct SQL.
use crate::backend::SupportedBackend;
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const PG: &str = r#"
LOCK TABLE module_artifact_storage_principal_changes IN SHARE ROW EXCLUSIVE MODE NOWAIT;
CREATE FUNCTION module_storage_principal_change_registry_fence() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
    LOCK TABLE module_artifact_storage_principal_changes IN SHARE ROW EXCLUSIVE MODE NOWAIT;
    LOCK TABLE module_artifact_storage_principals, module_artifact_storage_principal_retirements,
        module_artifact_storage_principal_purposes IN SHARE ROW EXCLUSIVE MODE NOWAIT;
    IF row_security_active('module_artifact_storage_principals'::regclass)
       OR row_security_active('module_artifact_storage_principal_retirements'::regclass)
       OR row_security_active('module_artifact_storage_principal_purposes'::regclass)
       OR row_security_active('module_artifact_storage_principal_history'::regclass)
       OR row_security_active('module_artifact_storage_principal_changes'::regclass) THEN
        RAISE EXCEPTION 'storage principal change registry visibility incomplete' USING ERRCODE='42501';
    END IF;
    IF EXISTS(SELECT 1 FROM module_artifact_storage_principal_history h
        WHERE h.manifest_json::jsonb->>'evidence_id'=NEW.evidence_id::text)
       OR EXISTS(SELECT 1 FROM module_artifact_storage_principals p
            JOIN module_artifact_storage_principal_retirements r ON r.principal_id=p.principal_id
            WHERE p.identity_digest=NEW.identity_digest) THEN
        RAISE EXCEPTION 'storage principal change conflicts with historical evidence or retirement' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_storage_principal_change_0_registry_fence BEFORE INSERT
    ON module_artifact_storage_principal_changes FOR EACH ROW EXECUTE FUNCTION module_storage_principal_change_registry_fence();
"#;

const SQLITE: &str = r#"
CREATE TRIGGER module_storage_principal_change_registry_fence BEFORE INSERT
    ON module_artifact_storage_principal_changes
WHEN EXISTS(SELECT 1 FROM module_artifact_storage_principal_history h
    WHERE json_extract(h.manifest_json,'$.evidence_id')=NEW.evidence_id)
 OR EXISTS(SELECT 1 FROM module_artifact_storage_principals p
        JOIN module_artifact_storage_principal_retirements r ON r.principal_id=p.principal_id
        WHERE p.identity_digest=NEW.identity_digest)
BEGIN SELECT RAISE(ABORT,'storage principal change conflicts with historical evidence or retirement'); END;
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        match SupportedBackend::new(manager.get_database_backend())? {
            SupportedBackend::Postgres => {
                db.execute_unprepared(PG).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(SQLITE).await?;
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "storage principal change fencing cannot be removed safely".into(),
        ))
    }
}
