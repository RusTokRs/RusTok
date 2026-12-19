//! Irreversible restore admission closure; retain holds until a future cleanup receipt.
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
        if backend == SupportedBackend::Postgres {
            db.execute_unprepared(
                "LOCK TABLE module_artifact_data_snapshot_holds IN ACCESS EXCLUSIVE MODE NOWAIT",
            )
            .await?;
        }
        db.execute_unprepared(&format!(
            "ALTER TABLE module_artifact_data_snapshot_holds ADD COLUMN drain_cancel_id {id} NULL;
             ALTER TABLE module_artifact_data_snapshot_holds ADD COLUMN drain_request_digest TEXT NULL;
             ALTER TABLE module_artifact_data_snapshot_holds ADD COLUMN drain_actor_id {id} NULL;
             ALTER TABLE module_artifact_data_snapshot_holds ADD COLUMN drain_trace_id TEXT NULL;
             ALTER TABLE module_artifact_data_snapshot_holds ADD COLUMN drain_correlation_id {id} NULL;
             ALTER TABLE module_artifact_data_snapshot_holds ADD COLUMN drain_reason TEXT NULL;
             ALTER TABLE module_artifact_data_snapshot_holds ADD COLUMN drain_started_at {time} NULL
                CHECK ((drain_started_at IS NULL AND drain_cancel_id IS NULL AND drain_request_digest IS NULL
                    AND drain_actor_id IS NULL AND drain_trace_id IS NULL AND drain_correlation_id IS NULL AND drain_reason IS NULL)
                  OR (drain_started_at IS NOT NULL AND holder_kind='restore' AND released_at IS NULL
                    AND drain_cancel_id IS NOT NULL AND drain_request_digest IS NOT NULL
                    AND length(drain_request_digest)=71 AND drain_actor_id IS NOT NULL
                    AND drain_trace_id IS NOT NULL AND drain_correlation_id IS NOT NULL AND drain_reason IS NOT NULL));
             CREATE UNIQUE INDEX idx_restore_drain_cancel_id
                ON module_artifact_data_snapshot_holds(tenant_id,data_owner_id,namespace_instance_id,drain_cancel_id)
                WHERE drain_cancel_id IS NOT NULL"
        )).await?;
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(
                    "CREATE FUNCTION module_restore_drain_hold_guard() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
                       IF TG_OP='INSERT' THEN
                         IF NEW.drain_cancel_id IS NULL THEN RETURN NEW; END IF;
                       ELSIF TG_OP='UPDATE' THEN
                         IF OLD.drain_cancel_id IS NULL THEN
                           IF NEW.drain_cancel_id IS NULL THEN RETURN NEW; END IF;
                           IF OLD.released_at IS NULL AND ROW(NEW.tenant_id,NEW.snapshot_id,NEW.holder_kind,
                              NEW.holder_id,NEW.data_owner_id,NEW.namespace_instance_id,NEW.request_digest,NEW.created_at)
                              IS NOT DISTINCT FROM ROW(OLD.tenant_id,OLD.snapshot_id,OLD.holder_kind,
                              OLD.holder_id,OLD.data_owner_id,OLD.namespace_instance_id,OLD.request_digest,OLD.created_at)
                           THEN RETURN NEW; END IF;
                         END IF;
                       ELSIF TG_OP='DELETE' THEN
                         IF OLD.drain_cancel_id IS NULL THEN RETURN OLD; END IF;
                       END IF;
                       RAISE EXCEPTION 'Restore drain evidence and active hold are permanent' USING ERRCODE='23514';
                     END $$;
                     CREATE TRIGGER module_restore_drain_hold_guard BEFORE INSERT OR UPDATE OR DELETE
                       ON module_artifact_data_snapshot_holds FOR EACH ROW EXECUTE FUNCTION module_restore_drain_hold_guard();
                     CREATE TRIGGER module_restore_drain_hold_no_truncate BEFORE TRUNCATE
                       ON module_artifact_data_snapshot_holds FOR EACH STATEMENT EXECUTE FUNCTION module_restore_drain_hold_guard();
                     CREATE FUNCTION module_restore_drain_copy_guard() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$ BEGIN
                       IF NEW.operation_kind='restore' THEN
                         IF current_setting('transaction_isolation')<>'read committed' THEN
                           RAISE EXCEPTION 'Restore copy requires read committed' USING ERRCODE='25001';
                         END IF;
                         PERFORM 1 FROM module_artifact_data_snapshot_holds h WHERE h.tenant_id=NEW.tenant_id AND h.snapshot_id=NEW.snapshot_id
 AND h.holder_kind='restore' AND h.holder_id=NEW.operation_id AND h.data_owner_id=NEW.data_owner_id
 AND h.namespace_instance_id=NEW.namespace_instance_id AND h.request_digest=NEW.operation_request_digest
                           AND h.released_at IS NULL AND h.drain_cancel_id IS NULL FOR UPDATE;
                         IF NOT FOUND THEN RAISE EXCEPTION 'Restore copy requires active exact hold without drain' USING ERRCODE='23514'; END IF;
                       END IF;
                       RETURN NEW;
                     END $$;
                     CREATE TRIGGER module_restore_drain_copy_guard BEFORE INSERT
                       ON module_artifact_data_snapshot_copy_intents FOR EACH ROW EXECUTE FUNCTION module_restore_drain_copy_guard();
                     CREATE FUNCTION module_restore_drain_put_guard() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$ BEGIN
                       IF EXISTS (SELECT 1 FROM module_artifact_data_snapshot_copy_intents i
                         WHERE i.tenant_id=NEW.tenant_id AND i.intent_id=NEW.intent_id AND i.operation_kind='restore') THEN
                         PERFORM 1 FROM module_artifact_data_snapshot_holds h
                           JOIN module_artifact_data_snapshot_copy_intents i ON h.tenant_id=i.tenant_id AND h.snapshot_id=i.snapshot_id
 AND h.holder_kind='restore' AND h.holder_id=i.operation_id AND h.data_owner_id=i.data_owner_id
 AND h.namespace_instance_id=i.namespace_instance_id AND h.request_digest=i.operation_request_digest
                           WHERE i.tenant_id=NEW.tenant_id AND i.intent_id=NEW.intent_id
                             AND h.released_at IS NULL AND h.drain_cancel_id IS NULL FOR UPDATE OF h;
                         IF NOT FOUND THEN RAISE EXCEPTION 'Restore PUT admission is closed' USING ERRCODE='23514'; END IF;
                       END IF;
                       RETURN NEW;
                     END $$;
                     CREATE TRIGGER zz_module_restore_drain_put_guard BEFORE INSERT
                       ON module_artifact_data_snapshot_put_effects FOR EACH ROW EXECUTE FUNCTION module_restore_drain_put_guard()"
                ).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(
                    "CREATE TRIGGER module_restore_drain_hold_insert BEFORE INSERT ON module_artifact_data_snapshot_holds
                     WHEN NEW.drain_cancel_id IS NOT NULL OR EXISTS (
                       SELECT 1 FROM module_artifact_data_snapshot_holds h WHERE h.tenant_id=NEW.tenant_id
                       AND h.snapshot_id=NEW.snapshot_id AND h.holder_kind=NEW.holder_kind
                       AND h.holder_id=NEW.holder_id AND h.drain_cancel_id IS NOT NULL)
                     BEGIN SELECT RAISE(ABORT,'Restore drain cannot be replaced'); END;
                     CREATE TRIGGER module_restore_drain_hold_update BEFORE UPDATE ON module_artifact_data_snapshot_holds
                     WHEN OLD.drain_cancel_id IS NOT NULL OR (NEW.drain_cancel_id IS NOT NULL AND (
                       OLD.released_at IS NOT NULL OR NEW.tenant_id IS NOT OLD.tenant_id
                       OR NEW.snapshot_id IS NOT OLD.snapshot_id OR NEW.holder_kind IS NOT OLD.holder_kind
                       OR NEW.holder_id IS NOT OLD.holder_id OR NEW.data_owner_id IS NOT OLD.data_owner_id
                       OR NEW.namespace_instance_id IS NOT OLD.namespace_instance_id
                       OR NEW.request_digest IS NOT OLD.request_digest OR NEW.created_at IS NOT OLD.created_at))
                     BEGIN SELECT RAISE(ABORT,'Restore drain evidence and active hold are permanent'); END;
                     CREATE TRIGGER module_restore_drain_hold_delete BEFORE DELETE ON module_artifact_data_snapshot_holds
                     WHEN OLD.drain_cancel_id IS NOT NULL
                     BEGIN SELECT RAISE(ABORT,'Restore drain hold cannot be deleted'); END;
                     CREATE TRIGGER module_restore_drain_copy_guard BEFORE INSERT ON module_artifact_data_snapshot_copy_intents
                     WHEN NEW.operation_kind='restore' AND NOT EXISTS (
                       SELECT 1 FROM module_artifact_data_snapshot_holds h WHERE h.tenant_id=NEW.tenant_id AND h.snapshot_id=NEW.snapshot_id
 AND h.holder_kind='restore' AND h.holder_id=NEW.operation_id AND h.data_owner_id=NEW.data_owner_id
 AND h.namespace_instance_id=NEW.namespace_instance_id AND h.request_digest=NEW.operation_request_digest
                         AND h.released_at IS NULL AND h.drain_cancel_id IS NULL)
                     BEGIN SELECT RAISE(ABORT,'Restore copy requires active exact hold without drain'); END;
                     CREATE TRIGGER module_restore_drain_put_guard BEFORE INSERT ON module_artifact_data_snapshot_put_effects
                     WHEN EXISTS (SELECT 1 FROM module_artifact_data_snapshot_copy_intents i
                        WHERE i.tenant_id=NEW.tenant_id AND i.intent_id=NEW.intent_id AND i.operation_kind='restore')
                     AND NOT EXISTS (SELECT 1 FROM module_artifact_data_snapshot_holds h
                        JOIN module_artifact_data_snapshot_copy_intents i ON h.tenant_id=i.tenant_id AND h.snapshot_id=i.snapshot_id
 AND h.holder_kind='restore' AND h.holder_id=i.operation_id AND h.data_owner_id=i.data_owner_id
 AND h.namespace_instance_id=i.namespace_instance_id AND h.request_digest=i.operation_request_digest
                        WHERE i.tenant_id=NEW.tenant_id AND i.intent_id=NEW.intent_id
                          AND h.released_at IS NULL AND h.drain_cancel_id IS NULL)
                     BEGIN SELECT RAISE(ABORT,'Restore PUT admission is closed'); END"
                ).await?;
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "Restore cancellation admission cannot be reopened safely".into(),
        ))
    }
}
