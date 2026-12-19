//! Immutable logical absence observation for exact authorized restore cleanup.
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

// SQL binds the observation to the exact decision and active drain. It does
// not pretend to have observed the external object store itself.
const ELIGIBLE: &str = r#"EXISTS (
    SELECT 1 FROM module_artifact_data_restore_cleanup_authorizations a
    JOIN module_artifact_data_snapshot_holds h ON h.tenant_id=a.tenant_id
      AND h.snapshot_id=a.snapshot_id AND h.holder_kind='restore'
      AND h.holder_id=a.restore_id AND h.data_owner_id=a.data_owner_id
      AND h.namespace_instance_id=a.namespace_instance_id
      AND h.request_digest=a.restore_request_digest
      AND h.drain_cancel_id=a.cancel_id AND h.drain_request_digest=a.cancel_request_digest
    WHERE a.tenant_id=NEW.tenant_id AND a.data_owner_id=NEW.data_owner_id
      AND a.namespace_instance_id=NEW.namespace_instance_id AND a.restore_id=NEW.restore_id
      AND a.cancel_id=NEW.cancel_id AND a.evidence_id=NEW.evidence_id
      AND a.inventory_digest=NEW.inventory_digest AND a.reserved_objects=NEW.object_count
      AND h.released_at IS NULL)"#;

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
            "CREATE TABLE module_artifact_data_restore_cleanup_absences (
                tenant_id {id} NOT NULL, data_owner_id {id} NOT NULL,
                namespace_instance_id {id} NOT NULL, restore_id {id} NOT NULL,
                cancel_id {id} NOT NULL, evidence_id {id} NOT NULL,
                inventory_digest TEXT NOT NULL CHECK (length(inventory_digest)=71),
                object_count BIGINT NOT NULL CHECK (object_count BETWEEN 0 AND 64),
                observed_at {time} NOT NULL,
                PRIMARY KEY (tenant_id,data_owner_id,namespace_instance_id,restore_id),
                FOREIGN KEY (tenant_id,data_owner_id,namespace_instance_id,restore_id)
                    REFERENCES module_artifact_data_restore_cleanup_authorizations
                    (tenant_id,data_owner_id,namespace_instance_id,restore_id)
            )"
        ))
        .await?;
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(&format!(
                    "ALTER TABLE module_artifact_data_restore_cleanup_absences ENABLE ROW LEVEL SECURITY;
                     CREATE POLICY module_restore_cleanup_absence_scope
                       ON module_artifact_data_restore_cleanup_absences
                       USING (tenant_id::text=current_setting('rustok.tenant_id',true))
                       WITH CHECK (tenant_id::text=current_setting('rustok.tenant_id',true));
                     CREATE FUNCTION module_restore_cleanup_absence_guard() RETURNS trigger
                       LANGUAGE plpgsql VOLATILE AS $$ BEGIN
                         IF TG_OP='INSERT' THEN
                           IF current_setting('transaction_isolation')='read committed' AND ({ELIGIBLE})
                           THEN RETURN NEW; END IF;
                         END IF;
                         RAISE EXCEPTION 'Restore cleanup absence must be exact and immutable' USING ERRCODE='23514';
                       END $$;
                     CREATE TRIGGER module_restore_cleanup_absence_guard
                       BEFORE INSERT OR UPDATE OR DELETE ON module_artifact_data_restore_cleanup_absences
                       FOR EACH ROW EXECUTE FUNCTION module_restore_cleanup_absence_guard();
                     CREATE TRIGGER module_restore_cleanup_absence_no_truncate
                       BEFORE TRUNCATE ON module_artifact_data_restore_cleanup_absences
                       FOR EACH STATEMENT EXECUTE FUNCTION module_restore_cleanup_absence_guard()"
                )).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(&format!(
                    "CREATE TRIGGER module_restore_cleanup_absence_insert
                       BEFORE INSERT ON module_artifact_data_restore_cleanup_absences
                       WHEN NOT ({ELIGIBLE}) OR EXISTS (
                         SELECT 1 FROM module_artifact_data_restore_cleanup_absences a
                         WHERE a.tenant_id=NEW.tenant_id AND a.data_owner_id=NEW.data_owner_id
                           AND a.namespace_instance_id=NEW.namespace_instance_id AND a.restore_id=NEW.restore_id)
                       BEGIN SELECT RAISE(ABORT,'Restore cleanup absence must be exact and immutable'); END;
                     CREATE TRIGGER module_restore_cleanup_absence_update
                       BEFORE UPDATE ON module_artifact_data_restore_cleanup_absences
                       BEGIN SELECT RAISE(ABORT,'Restore cleanup absence is immutable'); END;
                     CREATE TRIGGER module_restore_cleanup_absence_delete
                       BEFORE DELETE ON module_artifact_data_restore_cleanup_absences
                       BEGIN SELECT RAISE(ABORT,'Restore cleanup absence is immutable'); END"
                )).await?;
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "Restore cleanup absence observations cannot be discarded safely".into(),
        ))
    }
}
