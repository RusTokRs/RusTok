//! Terminal non-published reservations for drained restores.
use crate::backend::SupportedBackend;
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

// SQL-side minimum conditions only. The owner must independently establish
// external quiescence and a durable cleanup claim before destructive work.
pub(super) const ELIGIBLE: &str = r#"EXISTS (
    SELECT 1 FROM module_artifact_data_snapshot_copy_intents i
    JOIN module_artifact_data_snapshot_holds h ON h.tenant_id=i.tenant_id AND h.snapshot_id=i.snapshot_id
       AND h.holder_kind='restore' AND h.holder_id=i.operation_id AND h.data_owner_id=i.data_owner_id
       AND h.namespace_instance_id=i.namespace_instance_id AND h.request_digest=i.operation_request_digest
    WHERE i.tenant_id=OLD.tenant_id AND i.data_owner_id=OLD.data_owner_id
       AND i.namespace_instance_id=OLD.namespace_instance_id AND i.target_storage_key=OLD.storage_key
       AND i.operation_kind='restore' AND i.status IN ('intent','staging')
       AND h.drain_cancel_id IS NOT NULL AND h.released_at IS NULL
       AND NOT EXISTS (SELECT 1 FROM module_artifact_data_snapshot_put_effects e
          WHERE e.tenant_id=i.tenant_id AND e.intent_id=i.intent_id
             AND e.returned_at IS NULL AND e.reconciled_at IS NULL)
       AND NOT EXISTS (SELECT 1 FROM module_artifact_data_snapshot_copy_intents other
          WHERE other.tenant_id=i.tenant_id AND other.target_storage_key=i.target_storage_key
             AND other.intent_id<>i.intent_id))
    AND NOT EXISTS (SELECT 1 FROM module_artifact_data_objects r WHERE r.tenant_id=OLD.tenant_id AND r.storage_key=OLD.storage_key)
    AND NOT EXISTS (SELECT 1 FROM module_artifact_data_object_operations r WHERE r.tenant_id=OLD.tenant_id AND r.storage_key=OLD.storage_key)
    AND NOT EXISTS (SELECT 1 FROM module_artifact_data_object_upload_chunks r WHERE r.tenant_id=OLD.tenant_id AND r.storage_key=OLD.storage_key)
    AND NOT EXISTS (SELECT 1 FROM module_artifact_data_object_gc_candidates r WHERE r.tenant_id=OLD.tenant_id AND r.storage_key=OLD.storage_key)
    AND NOT EXISTS (SELECT 1 FROM module_artifact_data_snapshot_objects r WHERE r.tenant_id=OLD.tenant_id AND r.source_storage_key=OLD.storage_key)
    AND NOT EXISTS (SELECT 1 FROM module_artifact_data_snapshot_objects r WHERE r.tenant_id=OLD.tenant_id AND r.snapshot_storage_key=OLD.storage_key)
    AND NOT EXISTS (SELECT 1 FROM module_artifact_data_object_copy_operations r WHERE r.tenant_id=OLD.tenant_id AND r.source_storage_key=OLD.storage_key)
    AND NOT EXISTS (SELECT 1 FROM module_artifact_data_object_copy_operations r WHERE r.tenant_id=OLD.tenant_id AND r.target_storage_key=OLD.storage_key)
    AND NOT EXISTS (SELECT 1 FROM module_artifact_data_snapshot_copy_intents r WHERE r.tenant_id=OLD.tenant_id AND r.source_storage_key=OLD.storage_key)"#;
const COPY_REFERENCE: &str = r#"EXISTS (SELECT 1 FROM module_artifact_data_physical_keys k
    WHERE k.tenant_id=NEW.tenant_id AND k.abandoned_at IS NOT NULL
      AND (k.storage_key=NEW.source_storage_key OR k.storage_key=NEW.target_storage_key))"#;
const PUT_REFERENCE: &str = r#"EXISTS (SELECT 1 FROM module_artifact_data_snapshot_copy_intents i
    JOIN module_artifact_data_physical_keys k ON k.tenant_id=i.tenant_id
     AND k.storage_key=i.target_storage_key
    WHERE i.tenant_id=NEW.tenant_id AND i.intent_id=NEW.intent_id AND k.abandoned_at IS NOT NULL)"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = SupportedBackend::new(manager.get_database_backend())?;
        let time = match backend {
            SupportedBackend::Postgres => "TIMESTAMPTZ",
            SupportedBackend::Sqlite => "TEXT",
        };
        if backend == SupportedBackend::Postgres {
            db.execute_unprepared(
                "LOCK TABLE module_artifact_data_physical_keys IN ACCESS EXCLUSIVE MODE NOWAIT",
            )
            .await?;
        }
        db.execute_unprepared(&format!(
            "ALTER TABLE module_artifact_data_physical_keys ADD COLUMN abandoned_at {time} NULL
             CHECK (abandoned_at IS NULL OR (state='reserved' AND retired_at IS NULL))"
        ))
        .await?;
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(&format!(
                    "CREATE OR REPLACE FUNCTION module_artifact_data_physical_key_guard()
                     RETURNS TRIGGER LANGUAGE plpgsql VOLATILE AS $$ BEGIN
                       IF TG_OP='INSERT' THEN
                         IF NEW.state='reserved' AND NEW.retired_at IS NULL AND NEW.abandoned_at IS NULL THEN RETURN NEW; END IF;
                       ELSIF TG_OP='UPDATE' THEN
                         IF ROW(NEW.storage_key,NEW.tenant_id,NEW.data_owner_id,NEW.namespace_instance_id)
                            IS NOT DISTINCT FROM ROW(OLD.storage_key,OLD.tenant_id,OLD.data_owner_id,OLD.namespace_instance_id)
                            AND OLD.abandoned_at IS NULL AND OLD.retired_at IS NULL THEN
                           IF NEW.abandoned_at IS NULL AND (
                               (OLD.state='reserved' AND NEW.state='published' AND NEW.retired_at IS NULL)
                               OR (OLD.state='published' AND NEW.state='published' AND NEW.retired_at IS NOT NULL))
                             THEN RETURN NEW;
                           ELSIF OLD.state='reserved' AND NEW.state='reserved' AND NEW.abandoned_at IS NOT NULL
                             AND NEW.retired_at IS NULL AND current_setting('transaction_isolation')='read committed'
                             AND ({ELIGIBLE}) THEN RETURN NEW;
                           END IF;
                         END IF;
                       END IF;
                       RAISE EXCEPTION 'Physical object allocation is permanent' USING ERRCODE='23514';
                     END $$;
                     CREATE FUNCTION module_abandoned_copy_reference_guard() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
                       IF {COPY_REFERENCE} THEN RAISE EXCEPTION 'Abandoned key cannot be copied' USING ERRCODE='23514'; END IF;
                       RETURN NEW;
                     END $$;
                     CREATE TRIGGER aa_module_abandoned_snapshot_copy_guard BEFORE INSERT
                       ON module_artifact_data_snapshot_copy_intents FOR EACH ROW EXECUTE FUNCTION module_abandoned_copy_reference_guard();
                     CREATE TRIGGER aa_module_abandoned_migration_copy_guard BEFORE INSERT
                       ON module_artifact_data_object_copy_operations FOR EACH ROW EXECUTE FUNCTION module_abandoned_copy_reference_guard();
                     CREATE FUNCTION module_abandoned_put_guard() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
                       IF {PUT_REFERENCE} THEN RAISE EXCEPTION 'Abandoned key cannot accept PUT' USING ERRCODE='23514'; END IF;
                       RETURN NEW;
                     END $$;
                     CREATE TRIGGER aa_module_abandoned_put_guard BEFORE INSERT
                       ON module_artifact_data_snapshot_put_effects FOR EACH ROW EXECUTE FUNCTION module_abandoned_put_guard()"
                )).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(&format!(
                    "CREATE TRIGGER module_abandoned_key_insert_guard BEFORE INSERT ON module_artifact_data_physical_keys
                     WHEN NEW.abandoned_at IS NOT NULL OR NEW.retired_at IS NOT NULL
                     BEGIN SELECT RAISE(ABORT,'Physical key must begin reserved'); END;
                     DROP TRIGGER module_artifact_data_physical_key_update_guard;
                     CREATE TRIGGER module_artifact_data_physical_key_update_guard BEFORE UPDATE ON module_artifact_data_physical_keys
                     WHEN NEW.storage_key IS NOT OLD.storage_key OR NEW.tenant_id IS NOT OLD.tenant_id
                       OR NEW.data_owner_id IS NOT OLD.data_owner_id OR NEW.namespace_instance_id IS NOT OLD.namespace_instance_id
                       OR OLD.abandoned_at IS NOT NULL OR OLD.retired_at IS NOT NULL
                       OR NOT (
                         (NEW.abandoned_at IS NULL AND (
                            (OLD.state='reserved' AND NEW.state='published' AND NEW.retired_at IS NULL)
                            OR (OLD.state='published' AND NEW.state='published' AND NEW.retired_at IS NOT NULL)))
                         OR (OLD.state='reserved' AND NEW.state='reserved' AND NEW.retired_at IS NULL
                            AND NEW.abandoned_at IS NOT NULL AND ({ELIGIBLE})))
                     BEGIN SELECT RAISE(ABORT,'Physical object allocation is permanent'); END;
                     CREATE TRIGGER module_abandoned_snapshot_copy_guard BEFORE INSERT ON module_artifact_data_snapshot_copy_intents
                     WHEN {COPY_REFERENCE} BEGIN SELECT RAISE(ABORT,'Abandoned key cannot be copied'); END;
                     CREATE TRIGGER module_abandoned_migration_copy_guard BEFORE INSERT ON module_artifact_data_object_copy_operations
                     WHEN {COPY_REFERENCE} BEGIN SELECT RAISE(ABORT,'Abandoned key cannot be copied'); END;
                     CREATE TRIGGER module_abandoned_put_guard BEFORE INSERT ON module_artifact_data_snapshot_put_effects
                     WHEN {PUT_REFERENCE} BEGIN SELECT RAISE(ABORT,'Abandoned key cannot accept PUT'); END"
                )).await?;
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "Abandoned physical key identities cannot be reopened safely".into(),
        ))
    }
}
