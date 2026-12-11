//! Permanent node claim to physical CAS generation binding.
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
        let backend = SupportedBackend::new(manager.get_database_backend())?;
        if backend == SupportedBackend::Postgres {
            db.execute_unprepared(
                "LOCK TABLE module_artifact_node_reconciliation_assignments,
                            module_artifact_blob_generations IN SHARE ROW EXCLUSIVE MODE NOWAIT",
            )
            .await?;
        }
        let uuid = if backend == SupportedBackend::Postgres {
            "UUID"
        } else {
            "TEXT"
        };
        db.execute_unprepared(&format!(
            "CREATE TABLE module_artifact_node_claim_payloads (
                claim_id {uuid} PRIMARY KEY NOT NULL,
                reconciliation_id {uuid} NOT NULL,
                node_id {uuid} NOT NULL,
                installation_id {uuid} NOT NULL,
                release_digest TEXT NOT NULL,
                payload_digest TEXT NOT NULL,
                generation_id {uuid} NULL REFERENCES module_artifact_blob_generations(generation_id)
            )"
        ))
        .await?;
        // Previously issued claims knew only the legacy path; never infer a
        // physical generation for them from the current active mapping.
        db.execute_unprepared(
            "INSERT INTO module_artifact_node_claim_payloads
             (claim_id,reconciliation_id,node_id,installation_id,release_digest,payload_digest,generation_id)
             SELECT active_claim_id,reconciliation_id,node_id,installation_id,release_digest,payload_digest,NULL
             FROM module_artifact_node_reconciliation_assignments WHERE active_claim_id IS NOT NULL"
        ).await?;
        match backend {
            SupportedBackend::Postgres => db.execute_unprepared(r#"
CREATE FUNCTION module_artifact_node_claim_payload_guard() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
    RAISE EXCEPTION 'node claim payload identity is immutable' USING ERRCODE='23514';
END $$;
CREATE TRIGGER module_artifact_node_claim_payload_guard BEFORE UPDATE OR DELETE
ON module_artifact_node_claim_payloads FOR EACH ROW EXECUTE FUNCTION module_artifact_node_claim_payload_guard();
CREATE TRIGGER module_artifact_node_claim_payload_truncate_guard BEFORE TRUNCATE
ON module_artifact_node_claim_payloads FOR EACH STATEMENT EXECUTE FUNCTION module_artifact_node_claim_payload_guard();
"#).await?,
            SupportedBackend::Sqlite => db.execute_unprepared(r#"
CREATE TRIGGER module_artifact_node_claim_payload_insert_guard BEFORE INSERT
ON module_artifact_node_claim_payloads WHEN EXISTS (
    SELECT 1 FROM module_artifact_node_claim_payloads WHERE claim_id=NEW.claim_id
) BEGIN SELECT RAISE(ABORT,'node claim payload identity is immutable'); END;
CREATE TRIGGER module_artifact_node_claim_payload_update_guard BEFORE UPDATE
ON module_artifact_node_claim_payloads
BEGIN SELECT RAISE(ABORT,'node claim payload identity is immutable'); END;
CREATE TRIGGER module_artifact_node_claim_payload_delete_guard BEFORE DELETE
ON module_artifact_node_claim_payloads
BEGIN SELECT RAISE(ABORT,'node claim payload identity is immutable'); END;
"#).await?,
        };
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "node claim payload authority cannot be removed safely".into(),
        ))
    }
}
