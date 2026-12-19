//! Permanent dispatch evidence for snapshot/restore create-only object writes.
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

const ADMISSION: &str = r#"SELECT 1 FROM module_artifact_data_snapshot_copy_intents i
JOIN module_artifact_data_snapshots s ON s.tenant_id=i.tenant_id AND s.snapshot_id=i.snapshot_id
JOIN module_artifact_data_physical_keys k ON k.tenant_id=i.tenant_id AND k.data_owner_id=i.data_owner_id
 AND k.namespace_instance_id=i.namespace_instance_id AND k.storage_key=i.target_storage_key
WHERE i.tenant_id=NEW.tenant_id AND i.intent_id=NEW.intent_id
 AND i.status IN ('intent','staging') AND k.state='reserved' AND k.retired_at IS NULL
 AND ((i.operation_kind='snapshot' AND s.status='staging')
 OR (i.operation_kind='restore' AND s.status='ready' AND EXISTS (
 SELECT 1 FROM module_artifact_data_snapshot_holds h
 WHERE h.tenant_id=i.tenant_id AND h.snapshot_id=i.snapshot_id
 AND h.holder_kind='restore' AND h.holder_id=i.operation_id AND h.data_owner_id=i.data_owner_id
 AND h.namespace_instance_id=i.namespace_instance_id AND h.request_digest=i.operation_request_digest
 AND h.released_at IS NULL)))"#;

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
            "CREATE TABLE module_artifact_data_snapshot_put_effects (
                effect_id {id} PRIMARY KEY NOT NULL,
                tenant_id {id} NOT NULL,
                intent_id {id} NOT NULL REFERENCES module_artifact_data_snapshot_copy_intents(intent_id),
                started_at {time} NOT NULL, returned_at {time} NULL, outcome TEXT NULL,
                CHECK ((returned_at IS NULL AND outcome IS NULL)
                    OR (returned_at IS NOT NULL AND outcome IS NOT NULL
                    AND outcome IN ('success','already_exists','precondition')))
            );
            CREATE UNIQUE INDEX idx_snapshot_put_unresolved
              ON module_artifact_data_snapshot_put_effects(tenant_id,intent_id)
              WHERE returned_at IS NULL"
        )).await?;
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(&format!(
                    "ALTER TABLE module_artifact_data_snapshot_put_effects ENABLE ROW LEVEL SECURITY;
                     CREATE POLICY module_snapshot_put_scope ON module_artifact_data_snapshot_put_effects
                       USING (tenant_id::text=current_setting('rustok.tenant_id',true))
                       WITH CHECK (tenant_id::text=current_setting('rustok.tenant_id',true));
                     CREATE FUNCTION module_snapshot_put_guard() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
                       IF TG_OP='INSERT' THEN
                         PERFORM 1 FROM module_artifact_data_snapshots s
                           JOIN module_artifact_data_snapshot_copy_intents i
                             ON i.tenant_id=s.tenant_id AND i.snapshot_id=s.snapshot_id
                           WHERE i.tenant_id=NEW.tenant_id AND i.intent_id=NEW.intent_id FOR UPDATE OF s;
                         IF FOUND AND NEW.returned_at IS NULL AND NEW.outcome IS NULL
                             AND EXISTS ({ADMISSION}) THEN RETURN NEW; END IF;
                       ELSIF TG_OP='UPDATE' THEN
                         IF ROW(NEW.effect_id,NEW.tenant_id,NEW.intent_id,NEW.started_at)
                            IS NOT DISTINCT FROM ROW(OLD.effect_id,OLD.tenant_id,OLD.intent_id,OLD.started_at)
                            AND OLD.returned_at IS NULL AND NEW.returned_at IS NOT NULL
                         THEN RETURN NEW; END IF;
                       END IF;
                       RAISE EXCEPTION 'Snapshot PUT admission or settlement is invalid' USING ERRCODE='23514';
                     END $$;
                     CREATE TRIGGER module_snapshot_put_guard BEFORE INSERT OR UPDATE OR DELETE
                       ON module_artifact_data_snapshot_put_effects FOR EACH ROW EXECUTE FUNCTION module_snapshot_put_guard();
                     CREATE TRIGGER module_snapshot_put_no_truncate BEFORE TRUNCATE
                       ON module_artifact_data_snapshot_put_effects FOR EACH STATEMENT EXECUTE FUNCTION module_snapshot_put_guard()"
                )).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(&format!(
                    "CREATE TRIGGER module_snapshot_put_insert BEFORE INSERT ON module_artifact_data_snapshot_put_effects
                     WHEN NEW.returned_at IS NOT NULL OR NEW.outcome IS NOT NULL
                       OR EXISTS (SELECT 1 FROM module_artifact_data_snapshot_put_effects WHERE effect_id=NEW.effect_id)
                       OR NOT EXISTS ({ADMISSION})
                     BEGIN SELECT RAISE(ABORT,'Snapshot PUT admission is invalid'); END;
                     CREATE TRIGGER module_snapshot_put_update BEFORE UPDATE ON module_artifact_data_snapshot_put_effects
                     WHEN NEW.effect_id IS NOT OLD.effect_id OR NEW.tenant_id IS NOT OLD.tenant_id
                       OR NEW.intent_id IS NOT OLD.intent_id OR NEW.started_at IS NOT OLD.started_at
                       OR OLD.returned_at IS NOT NULL OR NEW.returned_at IS NULL
                     BEGIN SELECT RAISE(ABORT,'Snapshot PUT evidence is immutable'); END;
                     CREATE TRIGGER module_snapshot_put_delete BEFORE DELETE ON module_artifact_data_snapshot_put_effects
                     BEGIN SELECT RAISE(ABORT,'Snapshot PUT evidence is permanent'); END"
                )).await?;
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "Snapshot PUT evidence cannot be discarded safely".into(),
        ))
    }
}
