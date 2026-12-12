//! Preserve the original snapshot command identity in its existing collection receipt.
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let backend = SupportedBackend::new(manager.get_database_backend())?;
        let db = manager.get_connection();
        let id_type = match backend {
            SupportedBackend::Postgres => "UUID",
            SupportedBackend::Sqlite => "TEXT",
        };
        db.execute_unprepared(&format!(
            "ALTER TABLE module_artifact_data_snapshot_collections
             ADD COLUMN create_idempotency_key {id_type} NULL"
        ))
        .await?;
        db.execute_unprepared(
            "ALTER TABLE module_artifact_data_snapshot_collections
             ADD COLUMN create_request_digest TEXT NULL
             CHECK ((create_idempotency_key IS NULL AND create_request_digest IS NULL)
                 OR (create_idempotency_key IS NOT NULL AND create_request_digest IS NOT NULL
                     AND length(create_request_digest)=71 AND completed_at IS NOT NULL))",
        )
        .await?;
        db.execute_unprepared(
            "CREATE UNIQUE INDEX idx_snapshot_collection_create_identity
             ON module_artifact_data_snapshot_collections
             (tenant_id,data_owner_id,namespace_instance_id,create_idempotency_key)
             WHERE create_idempotency_key IS NOT NULL",
        )
        .await?;
        // Historical completed receipts have already lost the create key.
        // Do not guess it from the unrelated collection command identity.
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(
                    "CREATE FUNCTION module_artifact_snapshot_collection_create_guard()
                     RETURNS TRIGGER LANGUAGE plpgsql AS $$ BEGIN
                       IF OLD.create_idempotency_key IS NOT NULL THEN
                         IF TG_OP='DELETE' THEN
                           RAISE EXCEPTION 'Collected snapshot identity is immutable' USING ERRCODE='23514';
                         ELSIF NEW IS DISTINCT FROM OLD THEN
                           RAISE EXCEPTION 'Collected snapshot identity is immutable' USING ERRCODE='23514';
                         END IF;
                       END IF;
                       IF TG_OP='DELETE' THEN RETURN OLD; ELSE RETURN NEW; END IF;
                     END $$;
                     CREATE TRIGGER module_artifact_snapshot_collection_create_guard
                     BEFORE UPDATE OR DELETE ON module_artifact_data_snapshot_collections
                     FOR EACH ROW EXECUTE FUNCTION module_artifact_snapshot_collection_create_guard()"
                ).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(
                    "CREATE TRIGGER module_artifact_snapshot_collection_create_update
                     BEFORE UPDATE ON module_artifact_data_snapshot_collections
                     WHEN OLD.create_idempotency_key IS NOT NULL
                     BEGIN SELECT RAISE(ABORT, 'Collected snapshot identity is immutable'); END",
                )
                .await?;
                db.execute_unprepared(
                    "CREATE TRIGGER module_artifact_snapshot_collection_create_delete
                     BEFORE DELETE ON module_artifact_data_snapshot_collections
                     WHEN OLD.create_idempotency_key IS NOT NULL
                     BEGIN SELECT RAISE(ABORT, 'Collected snapshot identity is immutable'); END",
                )
                .await?;
            }
        }
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "Collected snapshot command identity cannot be discarded safely".into(),
        ))
    }
}
