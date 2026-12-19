//! Immutable authorization for a drained restore's exact abandoned inventory.
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

// Database-side minimums. Authenticating evidence and hashing the full
// manifest-bound inventory remain owner/host responsibilities.
const ELIGIBLE: &str = r#"EXISTS (
    SELECT 1 FROM module_artifact_data_snapshot_holds h
    WHERE h.tenant_id=NEW.tenant_id AND h.data_owner_id=NEW.data_owner_id
      AND h.namespace_instance_id=NEW.namespace_instance_id
      AND h.snapshot_id=NEW.snapshot_id AND h.holder_kind='restore'
      AND h.holder_id=NEW.restore_id AND h.request_digest=NEW.restore_request_digest
      AND h.drain_cancel_id=NEW.cancel_id AND h.drain_request_digest=NEW.cancel_request_digest
      AND h.drain_started_at=NEW.drain_started_at AND h.released_at IS NULL)
    AND NEW.reserved_objects=(SELECT COUNT(*) FROM module_artifact_data_snapshot_copy_intents i
      WHERE i.tenant_id=NEW.tenant_id AND i.data_owner_id=NEW.data_owner_id
        AND i.namespace_instance_id=NEW.namespace_instance_id
        AND i.operation_id=NEW.restore_id AND i.operation_kind='restore')
    AND NOT EXISTS (
      SELECT 1 FROM module_artifact_data_snapshot_copy_intents i
      WHERE i.tenant_id=NEW.tenant_id AND i.data_owner_id=NEW.data_owner_id
        AND i.namespace_instance_id=NEW.namespace_instance_id
        AND i.operation_id=NEW.restore_id AND i.operation_kind='restore'
        AND (i.snapshot_id<>NEW.snapshot_id OR i.operation_request_digest<>NEW.restore_request_digest
          OR i.status NOT IN ('intent','staging')
          OR NOT EXISTS (SELECT 1 FROM module_artifact_data_physical_keys k
            WHERE k.tenant_id=i.tenant_id AND k.data_owner_id=i.data_owner_id
              AND k.namespace_instance_id=i.namespace_instance_id AND k.storage_key=i.target_storage_key
              AND k.state='reserved' AND k.retired_at IS NULL AND k.abandoned_at IS NOT NULL)
          OR EXISTS (SELECT 1 FROM module_artifact_data_snapshot_put_effects e
            WHERE e.tenant_id=i.tenant_id AND e.intent_id=i.intent_id
              AND e.returned_at IS NULL AND e.reconciled_at IS NULL)))"#;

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
            "CREATE TABLE module_artifact_data_restore_cleanup_authorizations (
                tenant_id {id} NOT NULL, data_owner_id {id} NOT NULL,
                namespace_instance_id {id} NOT NULL, restore_id {id} NOT NULL,
                snapshot_id {id} NOT NULL, cancel_id {id} NOT NULL,
                restore_request_digest TEXT NOT NULL CHECK (length(restore_request_digest)=71),
                cancel_request_digest TEXT NOT NULL CHECK (length(cancel_request_digest)=71),
                inventory_digest TEXT NOT NULL CHECK (length(inventory_digest)=71),
                reserved_objects BIGINT NOT NULL CHECK (reserved_objects BETWEEN 0 AND 64),
                evidence_id {id} NOT NULL,
                evidence_digest TEXT NOT NULL CHECK (length(evidence_digest)=71),
                target_keys_json TEXT NOT NULL CHECK (length(target_keys_json) BETWEEN 2 AND 32768),
                drain_started_at {time} NOT NULL, authorized_at {time} NOT NULL,
                PRIMARY KEY (tenant_id,data_owner_id,namespace_instance_id,restore_id),
                UNIQUE (tenant_id,data_owner_id,namespace_instance_id,cancel_id),
                UNIQUE (tenant_id,evidence_id)
            )"
        ))
        .await?;
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(&format!(
                    "ALTER TABLE module_artifact_data_restore_cleanup_authorizations ENABLE ROW LEVEL SECURITY;
                     CREATE POLICY module_restore_cleanup_authorization_scope
                       ON module_artifact_data_restore_cleanup_authorizations
                       USING (tenant_id::text=current_setting('rustok.tenant_id',true))
                       WITH CHECK (tenant_id::text=current_setting('rustok.tenant_id',true));
                     CREATE FUNCTION module_restore_cleanup_authorization_guard() RETURNS trigger
                       LANGUAGE plpgsql VOLATILE AS $$ BEGIN
                         IF TG_OP='INSERT' THEN
                           IF current_setting('transaction_isolation')='read committed' AND ({ELIGIBLE})
                           THEN RETURN NEW; END IF;
                         END IF;
                         RAISE EXCEPTION 'Restore cleanup authorization must be exact and immutable' USING ERRCODE='23514';
                       END $$;
                     CREATE TRIGGER module_restore_cleanup_authorization_guard
                       BEFORE INSERT OR UPDATE OR DELETE ON module_artifact_data_restore_cleanup_authorizations
                       FOR EACH ROW EXECUTE FUNCTION module_restore_cleanup_authorization_guard();
                     CREATE TRIGGER module_restore_cleanup_authorization_no_truncate
                       BEFORE TRUNCATE ON module_artifact_data_restore_cleanup_authorizations
                       FOR EACH STATEMENT EXECUTE FUNCTION module_restore_cleanup_authorization_guard()"
                )).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(&format!(
                    "CREATE TRIGGER module_restore_cleanup_authorization_insert
                       BEFORE INSERT ON module_artifact_data_restore_cleanup_authorizations
                       WHEN NOT ({ELIGIBLE}) OR EXISTS (
                         SELECT 1 FROM module_artifact_data_restore_cleanup_authorizations a
                         WHERE a.tenant_id=NEW.tenant_id AND (
                           a.evidence_id=NEW.evidence_id OR (
                             a.data_owner_id=NEW.data_owner_id AND a.namespace_instance_id=NEW.namespace_instance_id
                             AND (a.restore_id=NEW.restore_id OR a.cancel_id=NEW.cancel_id))))
                       BEGIN SELECT RAISE(ABORT,'Restore cleanup authorization must be exact and immutable'); END;
                     CREATE TRIGGER module_restore_cleanup_authorization_update
                       BEFORE UPDATE ON module_artifact_data_restore_cleanup_authorizations
                       BEGIN SELECT RAISE(ABORT,'Restore cleanup authorization is immutable'); END;
                     CREATE TRIGGER module_restore_cleanup_authorization_delete
                       BEFORE DELETE ON module_artifact_data_restore_cleanup_authorizations
                       BEGIN SELECT RAISE(ABORT,'Restore cleanup authorization is immutable'); END"
                )).await?;
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "Restore cleanup authorization evidence cannot be discarded safely".into(),
        ))
    }
}
