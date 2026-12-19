//! Atomic permanent import of consumed offline physical identities.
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
        let (time, checks) = match backend {
            SupportedBackend::Postgres => ("TIMESTAMPTZ",
                "CHECK(jsonb_typeof(manifest_json::jsonb)='object'),
                 CHECK(jsonb_typeof(identity_digests_json::jsonb)='array')"),
            SupportedBackend::Sqlite => ("TEXT",
                "CHECK(json_valid(manifest_json) AND json_type(manifest_json)='object'),
                 CHECK(json_valid(identity_digests_json) AND json_type(identity_digests_json)='array')"),
        };
        // Platform-wide security history, not tenant-owned data. Owner-only
        // database permissions and host attestation must protect INSERT.
        db.execute_unprepared(&format!(
            "CREATE TABLE module_artifact_data_restore_version_history (
                singleton INTEGER PRIMARY KEY NOT NULL CHECK(singleton=1),
                manifest_json TEXT NOT NULL,
                identity_digests_json TEXT NOT NULL,
                recorded_at {time} NOT NULL,
                {checks}
            )"
        ))
        .await?;
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(
                    "CREATE FUNCTION module_restore_version_history_immutable() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
                        RAISE EXCEPTION 'Restore version history is permanent' USING ERRCODE='23514';
                     END $$;
                     CREATE TRIGGER module_restore_version_history_immutable BEFORE UPDATE OR DELETE
                       ON module_artifact_data_restore_version_history FOR EACH ROW
                       EXECUTE FUNCTION module_restore_version_history_immutable();
                     CREATE TRIGGER module_restore_version_history_no_truncate BEFORE TRUNCATE
                       ON module_artifact_data_restore_version_history FOR EACH STATEMENT
                       EXECUTE FUNCTION module_restore_version_history_immutable()"
                ).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(
                    "CREATE TRIGGER module_restore_version_history_no_replace BEFORE INSERT
                       ON module_artifact_data_restore_version_history
                       WHEN EXISTS (SELECT 1 FROM module_artifact_data_restore_version_history)
                       BEGIN SELECT RAISE(ABORT,'Restore version history already sealed'); END;
                     CREATE TRIGGER module_restore_version_history_no_update BEFORE UPDATE
                       ON module_artifact_data_restore_version_history
                       BEGIN SELECT RAISE(ABORT,'Restore version history is permanent'); END;
                     CREATE TRIGGER module_restore_version_history_no_delete BEFORE DELETE
                       ON module_artifact_data_restore_version_history
                       BEGIN SELECT RAISE(ABORT,'Restore version history is permanent'); END",
                )
                .await?;
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "Restore version history cannot be discarded safely".into(),
        ))
    }
}
