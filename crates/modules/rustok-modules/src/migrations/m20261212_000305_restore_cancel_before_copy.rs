//! Durable no-copy cancellation and serialization with the first copy intent.
//! A cancellation is not evidence that a previously reserved PUT has stopped.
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
        let (id, time) = match backend {
            SupportedBackend::Postgres => ("UUID", "TIMESTAMPTZ"),
            SupportedBackend::Sqlite => ("TEXT", "TEXT"),
        };
        db.execute_unprepared(&format!(
            "CREATE TABLE module_artifact_data_restore_cancellations (
                tenant_id {id} NOT NULL, data_owner_id {id} NOT NULL,
                namespace_instance_id {id} NOT NULL, restore_id {id} NOT NULL,
                snapshot_id {id} NOT NULL,
                restore_request_digest TEXT NOT NULL CHECK (length(restore_request_digest) = 71),
                cancel_id {id} NOT NULL,
                cancel_request_digest TEXT NOT NULL CHECK (length(cancel_request_digest) = 71),
                actor_id {id} NOT NULL, trace_id TEXT NOT NULL,
                correlation_id {id} NOT NULL, reason TEXT NOT NULL,
                cancelled_at {time} NOT NULL,
                PRIMARY KEY (tenant_id, data_owner_id, namespace_instance_id, restore_id),
                UNIQUE (tenant_id, data_owner_id, namespace_instance_id, cancel_id)
            )"
        ))
        .await?;
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(
                    "ALTER TABLE module_artifact_data_restore_cancellations ENABLE ROW LEVEL SECURITY;
                     CREATE POLICY module_artifact_data_restore_cancellations_scope
                       ON module_artifact_data_restore_cancellations
                       USING (tenant_id::text = current_setting('rustok.tenant_id', true))
                       WITH CHECK (tenant_id::text = current_setting('rustok.tenant_id', true));
                     CREATE FUNCTION module_restore_cancellation_immutable() RETURNS trigger
                       LANGUAGE plpgsql AS $$ BEGIN
                         RAISE EXCEPTION 'Restore cancellation evidence is immutable' USING ERRCODE='23514';
                       END $$;
                     CREATE TRIGGER module_restore_cancellation_immutable
                       BEFORE UPDATE OR DELETE ON module_artifact_data_restore_cancellations
                       FOR EACH ROW EXECUTE FUNCTION module_restore_cancellation_immutable();
                     CREATE TRIGGER module_restore_cancellation_no_truncate
                       BEFORE TRUNCATE ON module_artifact_data_restore_cancellations
                       FOR EACH STATEMENT EXECUTE FUNCTION module_restore_cancellation_immutable();
                     CREATE FUNCTION module_restore_copy_hold_guard() RETURNS trigger
                       LANGUAGE plpgsql AS $$ BEGIN
                         IF NEW.operation_kind = 'restore' THEN
                           PERFORM 1 FROM module_artifact_data_snapshot_holds
                            WHERE tenant_id=NEW.tenant_id AND snapshot_id=NEW.snapshot_id
                              AND holder_kind='restore' AND holder_id=NEW.operation_id
                              AND data_owner_id=NEW.data_owner_id
                              AND namespace_instance_id=NEW.namespace_instance_id
                              AND request_digest=NEW.operation_request_digest
                              AND released_at IS NULL FOR UPDATE;
                           IF NOT FOUND THEN
                             RAISE EXCEPTION 'Restore copy requires an active exact hold' USING ERRCODE='23514';
                           END IF;
                         END IF;
                         RETURN NEW;
                       END $$;
                     CREATE TRIGGER module_restore_copy_hold_guard
                       BEFORE INSERT ON module_artifact_data_snapshot_copy_intents
                       FOR EACH ROW EXECUTE FUNCTION module_restore_copy_hold_guard();
                     CREATE FUNCTION module_restore_cancelled_hold_guard() RETURNS trigger
                       LANGUAGE plpgsql AS $$ BEGIN
                         IF NEW.holder_kind='restore' AND EXISTS (
                           SELECT 1 FROM module_artifact_data_restore_cancellations c
                            WHERE c.tenant_id=NEW.tenant_id AND c.data_owner_id=NEW.data_owner_id
                              AND c.namespace_instance_id=NEW.namespace_instance_id AND c.restore_id=NEW.holder_id
                         ) THEN
                           RAISE EXCEPTION 'Cancelled restore cannot reserve a hold' USING ERRCODE='23514';
                         END IF;
                         RETURN NEW;
                       END $$;
                     CREATE TRIGGER module_restore_cancelled_hold_guard
                       BEFORE INSERT ON module_artifact_data_snapshot_holds
                       FOR EACH ROW EXECUTE FUNCTION module_restore_cancelled_hold_guard()"
                ).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(
                    "CREATE TRIGGER module_restore_cancellation_no_update
                       BEFORE UPDATE ON module_artifact_data_restore_cancellations
                       BEGIN SELECT RAISE(ABORT,'Restore cancellation evidence is immutable'); END;
                     CREATE TRIGGER module_restore_cancellation_no_delete
                       BEFORE DELETE ON module_artifact_data_restore_cancellations
                       BEGIN SELECT RAISE(ABORT,'Restore cancellation evidence is immutable'); END;
                     CREATE TRIGGER module_restore_copy_hold_guard
                       BEFORE INSERT ON module_artifact_data_snapshot_copy_intents
                       WHEN NEW.operation_kind='restore' AND NOT EXISTS (
                         SELECT 1 FROM module_artifact_data_snapshot_holds
                          WHERE tenant_id=NEW.tenant_id AND snapshot_id=NEW.snapshot_id
                            AND holder_kind='restore' AND holder_id=NEW.operation_id
                            AND data_owner_id=NEW.data_owner_id
                            AND namespace_instance_id=NEW.namespace_instance_id
                            AND request_digest=NEW.operation_request_digest
                            AND released_at IS NULL
                       )
                       BEGIN SELECT RAISE(ABORT,'Restore copy requires an active exact hold'); END;
                     CREATE TRIGGER module_restore_cancelled_hold_guard
                       BEFORE INSERT ON module_artifact_data_snapshot_holds
                       WHEN NEW.holder_kind='restore' AND EXISTS (
                         SELECT 1 FROM module_artifact_data_restore_cancellations c
                          WHERE c.tenant_id=NEW.tenant_id AND c.data_owner_id=NEW.data_owner_id
                            AND c.namespace_instance_id=NEW.namespace_instance_id AND c.restore_id=NEW.holder_id
                       )
                       BEGIN SELECT RAISE(ABORT,'Cancelled restore cannot reserve a hold'); END"
                ).await?;
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "restore cancellation fences cannot be downgraded safely".into(),
        ))
    }
}
