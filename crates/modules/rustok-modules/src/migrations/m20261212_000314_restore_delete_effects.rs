//! Permanent one-attempt logical restore DELETE journal.
use crate::backend::SupportedBackend;
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const SCOPE: &str = "a.tenant_id=NEW.tenant_id AND a.data_owner_id=NEW.data_owner_id
    AND a.namespace_instance_id=NEW.namespace_instance_id AND a.restore_id=NEW.restore_id";
const ACTIVE: &str = "EXISTS (SELECT 1 FROM module_artifact_data_restore_cleanup_authorizations a
    JOIN module_artifact_data_snapshot_holds h ON h.tenant_id=a.tenant_id AND h.snapshot_id=a.snapshot_id
      AND h.data_owner_id=a.data_owner_id AND h.namespace_instance_id=a.namespace_instance_id
      AND h.holder_kind='restore' AND h.holder_id=a.restore_id AND h.drain_cancel_id=a.cancel_id
      AND h.released_at IS NULL
    JOIN module_artifact_data_physical_keys k ON k.tenant_id=a.tenant_id AND k.data_owner_id=a.data_owner_id
      AND k.namespace_instance_id=a.namespace_instance_id AND k.storage_key=NEW.storage_key
      AND k.abandoned_at IS NOT NULL AND k.state='reserved' AND k.retired_at IS NULL
    WHERE a.tenant_id=NEW.tenant_id AND a.data_owner_id=NEW.data_owner_id
      AND a.namespace_instance_id=NEW.namespace_instance_id AND a.restore_id=NEW.restore_id
      AND NOT EXISTS (SELECT 1 FROM module_artifact_data_restore_cleanup_absences x
        WHERE x.tenant_id=a.tenant_id AND x.data_owner_id=a.data_owner_id
          AND x.namespace_instance_id=a.namespace_instance_id AND x.restore_id=a.restore_id))";
const PENDING: &str = "EXISTS (SELECT 1 FROM module_artifact_data_restore_delete_effects e
    WHERE e.tenant_id=NEW.tenant_id AND e.data_owner_id=NEW.data_owner_id
      AND e.namespace_instance_id=NEW.namespace_instance_id AND e.restore_id=NEW.restore_id
      AND e.returned_at IS NULL)";
const SAME: &str = "NEW.tenant_id=OLD.tenant_id AND NEW.data_owner_id=OLD.data_owner_id
    AND NEW.namespace_instance_id=OLD.namespace_instance_id AND NEW.restore_id=OLD.restore_id
    AND NEW.storage_key=OLD.storage_key AND NEW.started_at=OLD.started_at";
const DUP: &str = "EXISTS (SELECT 1 FROM module_artifact_data_restore_delete_effects e
    WHERE e.tenant_id=NEW.tenant_id AND e.data_owner_id=NEW.data_owner_id
      AND e.namespace_instance_id=NEW.namespace_instance_id AND e.restore_id=NEW.restore_id
      AND e.storage_key=NEW.storage_key)";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = SupportedBackend::new(manager.get_database_backend())?;
        let (id, time, suffix) = match backend {
            SupportedBackend::Postgres => ("UUID", "TIMESTAMPTZ", ""),
            SupportedBackend::Sqlite => ("TEXT", "TEXT", " WITHOUT ROWID"),
        };
        db.execute_unprepared(&format!(
            "CREATE TABLE module_artifact_data_restore_delete_effects (
                tenant_id {id} NOT NULL, data_owner_id {id} NOT NULL,
                namespace_instance_id {id} NOT NULL, restore_id {id} NOT NULL,
                storage_key TEXT NOT NULL CHECK (length(storage_key) BETWEEN 1 AND 512),
                started_at {time} NOT NULL, returned_at {time} NULL,
                PRIMARY KEY (tenant_id,data_owner_id,namespace_instance_id,restore_id,storage_key),
                FOREIGN KEY (tenant_id,data_owner_id,namespace_instance_id,restore_id)
                    REFERENCES module_artifact_data_restore_cleanup_authorizations
                    (tenant_id,data_owner_id,namespace_instance_id,restore_id)
            ){suffix}"
        ))
        .await?;
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(&format!(
                    "ALTER TABLE module_artifact_data_restore_delete_effects ENABLE ROW LEVEL SECURITY;
                     CREATE POLICY module_restore_delete_scope ON module_artifact_data_restore_delete_effects
                       USING (tenant_id::text=current_setting('rustok.tenant_id',true))
                       WITH CHECK (tenant_id::text=current_setting('rustok.tenant_id',true));
                     CREATE FUNCTION module_restore_delete_guard() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$ BEGIN
                       IF TG_OP IN ('INSERT','UPDATE') AND current_setting('transaction_isolation')='read committed' THEN
                         PERFORM 1 FROM module_artifact_data_restore_cleanup_authorizations a
                           JOIN module_artifact_data_snapshot_holds h ON h.tenant_id=a.tenant_id
                             AND h.snapshot_id=a.snapshot_id AND h.holder_kind='restore' AND h.holder_id=a.restore_id
                           WHERE {SCOPE} FOR UPDATE OF h NOWAIT;
                         IF FOUND AND ({ACTIVE}) AND EXISTS (
                           SELECT 1 FROM module_artifact_data_restore_cleanup_authorizations a
                           WHERE {SCOPE} AND a.target_keys_json::jsonb ? NEW.storage_key)
                         THEN
                           IF TG_OP='INSERT' AND NEW.returned_at IS NULL THEN RETURN NEW; END IF;
                           IF TG_OP='UPDATE' AND ({SAME}) AND OLD.returned_at IS NULL
                             AND NEW.returned_at IS NOT NULL THEN RETURN NEW; END IF;
                         END IF;
                       END IF;
                       RAISE EXCEPTION 'Restore DELETE evidence is invalid or immutable' USING ERRCODE='23514';
                     END $$;
                     CREATE TRIGGER module_restore_delete_guard BEFORE INSERT OR UPDATE OR DELETE
                       ON module_artifact_data_restore_delete_effects FOR EACH ROW EXECUTE FUNCTION module_restore_delete_guard();
                     CREATE TRIGGER module_restore_delete_no_truncate BEFORE TRUNCATE
                       ON module_artifact_data_restore_delete_effects FOR EACH STATEMENT EXECUTE FUNCTION module_restore_delete_guard();
                     CREATE FUNCTION module_restore_delete_completion_guard() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$ BEGIN
                       PERFORM 1 FROM module_artifact_data_restore_cleanup_authorizations a
                         JOIN module_artifact_data_snapshot_holds h ON h.tenant_id=a.tenant_id
                           AND h.snapshot_id=a.snapshot_id AND h.holder_kind='restore' AND h.holder_id=a.restore_id
                         WHERE {SCOPE} FOR UPDATE OF h NOWAIT;
                       IF ({PENDING}) THEN
                         RAISE EXCEPTION 'Restore DELETE outcome remains unresolved' USING ERRCODE='23514';
                       END IF;
                       RETURN NEW;
                     END $$;
                     CREATE TRIGGER module_restore_delete_completion_guard BEFORE INSERT
                       ON module_artifact_data_restore_cleanup_absences FOR EACH ROW EXECUTE FUNCTION module_restore_delete_completion_guard();
                     CREATE TRIGGER module_restore_delete_completion_guard BEFORE INSERT
                       ON module_artifact_data_restore_cancellations FOR EACH ROW EXECUTE FUNCTION module_restore_delete_completion_guard()"
                )).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(&format!(
                    "CREATE TRIGGER module_restore_delete_insert BEFORE INSERT ON module_artifact_data_restore_delete_effects
                       WHEN NEW.returned_at IS NOT NULL OR ({DUP}) OR NOT ({ACTIVE})
                         OR NOT EXISTS (SELECT 1 FROM module_artifact_data_restore_cleanup_authorizations a,
                           json_each(a.target_keys_json) j WHERE {SCOPE} AND j.type='text' AND j.value=NEW.storage_key)
                       BEGIN SELECT RAISE(ABORT,'Restore DELETE admission invalid'); END;
                     CREATE TRIGGER module_restore_delete_update BEFORE UPDATE ON module_artifact_data_restore_delete_effects
                       WHEN NOT ({SAME}) OR OLD.returned_at IS NOT NULL OR NEW.returned_at IS NULL OR NOT ({ACTIVE})
                       BEGIN SELECT RAISE(ABORT,'Restore DELETE evidence immutable'); END;
                     CREATE TRIGGER module_restore_delete_delete BEFORE DELETE ON module_artifact_data_restore_delete_effects
                       BEGIN SELECT RAISE(ABORT,'Restore DELETE evidence permanent'); END;
                     CREATE TRIGGER module_restore_delete_absence_guard BEFORE INSERT ON module_artifact_data_restore_cleanup_absences
                       WHEN ({PENDING}) BEGIN SELECT RAISE(ABORT,'Restore DELETE outcome unresolved'); END;
                     CREATE TRIGGER module_restore_delete_finalization_guard BEFORE INSERT ON module_artifact_data_restore_cancellations
                       WHEN ({PENDING}) BEGIN SELECT RAISE(ABORT,'Restore DELETE outcome unresolved'); END"
                )).await?;
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "Restore DELETE evidence cannot be discarded safely".into(),
        ))
    }
}
