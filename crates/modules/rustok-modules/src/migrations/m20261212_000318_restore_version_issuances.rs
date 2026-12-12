//! Immutable request commitment for the one-shot exact-version STS issuance.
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
        let (id, time) = match backend {
            SupportedBackend::Postgres => ("UUID", "TIMESTAMPTZ"),
            SupportedBackend::Sqlite => ("TEXT", "TEXT"),
        };
        db.execute_unprepared(&format!(
            "CREATE TABLE module_artifact_data_restore_version_issuances (
                attempt_id {id} PRIMARY KEY NOT NULL REFERENCES module_artifact_data_restore_version_attempts(attempt_id),
                tenant_id {id} NOT NULL, issuance_digest TEXT NOT NULL UNIQUE CHECK(length(issuance_digest)=71),
                recorded_at {time} NOT NULL
            )"
        )).await?;
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(
                    "ALTER TABLE module_artifact_data_restore_version_issuances ENABLE ROW LEVEL SECURITY;
                     CREATE POLICY module_restore_version_issuance_scope ON module_artifact_data_restore_version_issuances
                       USING (tenant_id::text=current_setting('rustok.tenant_id',true))
                       WITH CHECK (tenant_id::text=current_setting('rustok.tenant_id',true));
                     CREATE FUNCTION module_restore_version_issuance_guard() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
                       IF TG_OP='INSERT' THEN
                         IF EXISTS (SELECT 1 FROM module_artifact_data_restore_version_attempts a
                           WHERE a.attempt_id=NEW.attempt_id AND a.tenant_id=NEW.tenant_id AND a.settled_at IS NULL)
                         THEN RETURN NEW; END IF;
                       END IF;
                       RAISE EXCEPTION 'Restore version issuance is permanent and must bind active admission' USING ERRCODE='23514';
                     END $$;
                     CREATE TRIGGER module_restore_version_issuance_guard BEFORE INSERT OR UPDATE OR DELETE
                       ON module_artifact_data_restore_version_issuances FOR EACH ROW EXECUTE FUNCTION module_restore_version_issuance_guard();
                     CREATE TRIGGER module_restore_version_issuance_no_truncate BEFORE TRUNCATE
                       ON module_artifact_data_restore_version_issuances FOR EACH STATEMENT EXECUTE FUNCTION module_restore_version_issuance_guard()"
                ).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(
                    "CREATE TRIGGER module_restore_version_issuance_insert BEFORE INSERT
                       ON module_artifact_data_restore_version_issuances WHEN
                       EXISTS (SELECT 1 FROM module_artifact_data_restore_version_issuances
                         WHERE attempt_id=NEW.attempt_id OR issuance_digest=NEW.issuance_digest)
                       OR NOT EXISTS (SELECT 1 FROM module_artifact_data_restore_version_attempts a
                         WHERE a.attempt_id=NEW.attempt_id AND a.tenant_id=NEW.tenant_id AND a.settled_at IS NULL)
                       BEGIN SELECT RAISE(ABORT,'Invalid restore version issuance'); END;
                     CREATE TRIGGER module_restore_version_issuance_no_update BEFORE UPDATE
                       ON module_artifact_data_restore_version_issuances
                       BEGIN SELECT RAISE(ABORT,'Restore version issuance is permanent'); END;
                     CREATE TRIGGER module_restore_version_issuance_no_delete BEFORE DELETE
                       ON module_artifact_data_restore_version_issuances
                       BEGIN SELECT RAISE(ABORT,'Restore version issuance is permanent'); END"
                ).await?;
            }
        }
        Ok(())
    }
    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "Restore version issuance history cannot be discarded safely".into(),
        ))
    }
}
