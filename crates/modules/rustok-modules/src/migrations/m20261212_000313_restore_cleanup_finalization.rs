//! Atomically finalize a verified drained restore without reopening admission.
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

// SQL can bind evidence, not authenticate external provider/fleet facts.
const ELIGIBLE: &str = r#"EXISTS (
    SELECT 1 FROM module_artifact_data_restore_cleanup_authorizations a
    JOIN module_artifact_data_restore_cleanup_absences x ON x.tenant_id=a.tenant_id
      AND x.data_owner_id=a.data_owner_id AND x.namespace_instance_id=a.namespace_instance_id
      AND x.restore_id=a.restore_id AND x.cancel_id=a.cancel_id AND x.evidence_id=a.evidence_id
      AND x.inventory_digest=a.inventory_digest AND x.object_count=a.reserved_objects
    JOIN module_artifact_data_snapshot_holds h ON h.tenant_id=a.tenant_id
      AND h.data_owner_id=a.data_owner_id AND h.namespace_instance_id=a.namespace_instance_id
      AND h.holder_kind='restore' AND h.holder_id=a.restore_id AND h.snapshot_id=a.snapshot_id
      AND h.request_digest=a.restore_request_digest AND h.drain_cancel_id=a.cancel_id
      AND h.drain_request_digest=a.cancel_request_digest AND h.drain_started_at=a.drain_started_at
    WHERE a.tenant_id=NEW.tenant_id AND a.data_owner_id=NEW.data_owner_id
      AND a.namespace_instance_id=NEW.namespace_instance_id AND a.restore_id=NEW.restore_id
      AND a.snapshot_id=NEW.snapshot_id AND a.cancel_id=NEW.cancel_id
      AND a.restore_request_digest=NEW.restore_request_digest
      AND a.cancel_request_digest=NEW.cancel_request_digest AND h.released_at IS NULL
      AND h.drain_actor_id=NEW.actor_id AND h.drain_trace_id=NEW.trace_id
      AND h.drain_correlation_id=NEW.correlation_id AND h.drain_reason=NEW.reason)"#;
const DRAINED: &str = r#"EXISTS (
    SELECT 1 FROM module_artifact_data_snapshot_holds h
    WHERE h.tenant_id=NEW.tenant_id AND h.data_owner_id=NEW.data_owner_id
      AND h.namespace_instance_id=NEW.namespace_instance_id AND h.holder_kind='restore'
      AND h.drain_cancel_id IS NOT NULL AND (h.holder_id=NEW.restore_id OR h.drain_cancel_id=NEW.cancel_id))"#;
const DUPLICATE: &str = r#"EXISTS (
    SELECT 1 FROM module_artifact_data_restore_cancellations c
    WHERE c.tenant_id=NEW.tenant_id AND c.data_owner_id=NEW.data_owner_id
      AND c.namespace_instance_id=NEW.namespace_instance_id
      AND (c.restore_id=NEW.restore_id OR c.cancel_id=NEW.cancel_id))"#;
const CANCELLED_HOLD: &str = r#"EXISTS (
    SELECT 1 FROM module_artifact_data_restore_cancellations c
    WHERE OLD.holder_kind='restore' AND c.tenant_id=OLD.tenant_id
      AND c.data_owner_id=OLD.data_owner_id AND c.namespace_instance_id=OLD.namespace_instance_id
      AND c.restore_id=OLD.holder_id)"#;
const NEW_CANCELLED_HOLD: &str = r#"EXISTS (
    SELECT 1 FROM module_artifact_data_restore_cancellations c
    WHERE NEW.holder_kind='restore' AND c.tenant_id=NEW.tenant_id
      AND c.data_owner_id=NEW.data_owner_id AND c.namespace_instance_id=NEW.namespace_instance_id
      AND c.restore_id=NEW.holder_id)"#;
// SQLite REPLACE may bypass DELETE triggers when recursive triggers are off.
// Match the existing primary key, not the replacement's claimed owner.
const REPLACES_CANCELLED_HOLD: &str = r#"EXISTS (
    SELECT 1 FROM module_artifact_data_snapshot_holds h
    JOIN module_artifact_data_restore_cancellations c ON c.tenant_id=h.tenant_id
      AND c.data_owner_id=h.data_owner_id AND c.namespace_instance_id=h.namespace_instance_id
      AND c.restore_id=h.holder_id
    WHERE h.holder_kind='restore' AND h.tenant_id=NEW.tenant_id AND h.snapshot_id=NEW.snapshot_id
      AND h.holder_kind=NEW.holder_kind AND h.holder_id=NEW.holder_id)"#;
const IDENTITY: &str = r#"NEW.tenant_id=OLD.tenant_id AND NEW.snapshot_id=OLD.snapshot_id
    AND NEW.holder_kind=OLD.holder_kind AND NEW.holder_id=OLD.holder_id
    AND NEW.data_owner_id=OLD.data_owner_id AND NEW.namespace_instance_id=OLD.namespace_instance_id
    AND NEW.request_digest=OLD.request_digest AND NEW.created_at=OLD.created_at"#;
const FINAL_RELEASE: &str = r#"OLD.drain_cancel_id IS NOT NULL AND OLD.released_at IS NULL
    AND NEW.released_at IS NOT NULL AND NEW.drain_cancel_id IS NULL
    AND NEW.drain_request_digest IS NULL AND NEW.drain_actor_id IS NULL AND NEW.drain_trace_id IS NULL
    AND NEW.drain_correlation_id IS NULL AND NEW.drain_reason IS NULL AND NEW.drain_started_at IS NULL
    AND EXISTS (SELECT 1 FROM module_artifact_data_restore_cancellations c
        JOIN module_artifact_data_restore_cleanup_authorizations a
          ON a.tenant_id=c.tenant_id AND a.data_owner_id=c.data_owner_id
          AND a.namespace_instance_id=c.namespace_instance_id AND a.restore_id=c.restore_id
          AND a.cancel_id=c.cancel_id AND a.snapshot_id=c.snapshot_id
          AND a.restore_request_digest=c.restore_request_digest AND a.cancel_request_digest=c.cancel_request_digest
        JOIN module_artifact_data_restore_cleanup_absences x
          ON x.tenant_id=a.tenant_id AND x.data_owner_id=a.data_owner_id
          AND x.namespace_instance_id=a.namespace_instance_id AND x.restore_id=a.restore_id
          AND x.cancel_id=a.cancel_id AND x.evidence_id=a.evidence_id
          AND x.inventory_digest=a.inventory_digest AND x.object_count=a.reserved_objects
        WHERE c.tenant_id=OLD.tenant_id AND c.data_owner_id=OLD.data_owner_id
          AND c.namespace_instance_id=OLD.namespace_instance_id AND c.restore_id=OLD.holder_id
          AND c.snapshot_id=OLD.snapshot_id AND c.restore_request_digest=OLD.request_digest
          AND c.cancel_id=OLD.drain_cancel_id AND c.cancel_request_digest=OLD.drain_request_digest
          AND c.actor_id=OLD.drain_actor_id AND c.trace_id=OLD.drain_trace_id
          AND c.correlation_id=OLD.drain_correlation_id AND c.reason=OLD.drain_reason
          AND a.drain_started_at=OLD.drain_started_at AND c.cleanup_completion_digest IS NOT NULL
          AND c.cancelled_at=NEW.released_at)"#;
const RELEASE_SQL: &str = r#"UPDATE module_artifact_data_snapshot_holds SET
    released_at=NEW.cancelled_at,drain_cancel_id=NULL,drain_request_digest=NULL,
    drain_actor_id=NULL,drain_trace_id=NULL,drain_correlation_id=NULL,drain_reason=NULL,drain_started_at=NULL
    WHERE tenant_id=NEW.tenant_id AND data_owner_id=NEW.data_owner_id
      AND namespace_instance_id=NEW.namespace_instance_id AND holder_kind='restore'
      AND holder_id=NEW.restore_id AND snapshot_id=NEW.snapshot_id AND request_digest=NEW.restore_request_digest
      AND drain_cancel_id=NEW.cancel_id AND drain_request_digest=NEW.cancel_request_digest AND released_at IS NULL"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = SupportedBackend::new(manager.get_database_backend())?;
        if backend == SupportedBackend::Postgres {
            db.execute_unprepared("LOCK TABLE module_artifact_data_snapshot_holds, module_artifact_data_restore_cancellations IN ACCESS EXCLUSIVE MODE NOWAIT").await?;
        }
        db.execute_unprepared(
            "ALTER TABLE module_artifact_data_restore_cancellations ADD COLUMN cleanup_completion_digest TEXT NULL
              CHECK (cleanup_completion_digest IS NULL OR length(cleanup_completion_digest)=71)"
        ).await?;
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(&format!(
                    "CREATE OR REPLACE FUNCTION module_restore_drain_hold_guard() RETURNS trigger
                       LANGUAGE plpgsql VOLATILE AS $$ BEGIN
                         IF TG_OP='INSERT' THEN
                           IF NEW.drain_cancel_id IS NULL THEN RETURN NEW; END IF;
                         ELSIF TG_OP='UPDATE' THEN
                           IF OLD.drain_cancel_id IS NOT NULL THEN
                             IF ({IDENTITY}) AND ({FINAL_RELEASE}) THEN RETURN NEW; END IF;
                           ELSIF NOT ({CANCELLED_HOLD}) AND NOT ({NEW_CANCELLED_HOLD}) THEN
                             IF NEW.drain_cancel_id IS NULL THEN RETURN NEW; END IF;
                             IF OLD.released_at IS NULL AND ({IDENTITY}) THEN RETURN NEW; END IF;
                           END IF;
                         ELSIF TG_OP='DELETE' THEN
                           IF OLD.drain_cancel_id IS NULL AND NOT ({CANCELLED_HOLD}) THEN RETURN OLD; END IF;
                         END IF;
                         RAISE EXCEPTION 'Restore drain and terminal release are immutable' USING ERRCODE='23514';
                       END $$;
                     CREATE FUNCTION module_restore_finalization_guard() RETURNS trigger
                       LANGUAGE plpgsql VOLATILE AS $$ BEGIN
                         IF NEW.cleanup_completion_digest IS NULL THEN
                           IF NOT ({DRAINED}) THEN RETURN NEW; END IF;
                         ELSE
                           IF current_setting('transaction_isolation')='read committed' AND ({ELIGIBLE})
                           THEN RETURN NEW; END IF;
                         END IF;
                         RAISE EXCEPTION 'Restore cancellation requires exact cleanup evidence' USING ERRCODE='23514';
                       END $$;
                     CREATE TRIGGER module_restore_finalization_guard BEFORE INSERT
                       ON module_artifact_data_restore_cancellations FOR EACH ROW EXECUTE FUNCTION module_restore_finalization_guard();
                     CREATE FUNCTION module_restore_finalization_release() RETURNS trigger
                       LANGUAGE plpgsql VOLATILE AS $$ BEGIN
                         IF NEW.cleanup_completion_digest IS NOT NULL THEN
                           {RELEASE_SQL};
                           IF NOT FOUND THEN RAISE EXCEPTION 'Restore finalization must release exact hold' USING ERRCODE='23514'; END IF;
                         END IF;
                         RETURN NEW;
                       END $$;
                     CREATE TRIGGER module_restore_finalization_release AFTER INSERT
                       ON module_artifact_data_restore_cancellations FOR EACH ROW EXECUTE FUNCTION module_restore_finalization_release()"
                )).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(&format!(
                    "DROP TRIGGER module_restore_drain_hold_update;
                     DROP TRIGGER module_restore_drain_hold_delete;
                     CREATE TRIGGER module_restore_terminal_hold_replace BEFORE INSERT ON module_artifact_data_snapshot_holds
                       WHEN ({REPLACES_CANCELLED_HOLD})
                       BEGIN SELECT RAISE(ABORT,'Restore terminal hold cannot be replaced'); END;
                     CREATE TRIGGER module_restore_drain_hold_update BEFORE UPDATE ON module_artifact_data_snapshot_holds
                       WHEN (OLD.drain_cancel_id IS NOT NULL AND NOT (({IDENTITY}) AND ({FINAL_RELEASE})))
                         OR (OLD.drain_cancel_id IS NULL AND (({CANCELLED_HOLD}) OR ({NEW_CANCELLED_HOLD}) OR
                           (NEW.drain_cancel_id IS NOT NULL AND (OLD.released_at IS NOT NULL OR NOT ({IDENTITY})))))
                       BEGIN SELECT RAISE(ABORT,'Restore drain and terminal release are immutable'); END;
                     CREATE TRIGGER module_restore_drain_hold_delete BEFORE DELETE ON module_artifact_data_snapshot_holds
                       WHEN OLD.drain_cancel_id IS NOT NULL OR ({CANCELLED_HOLD})
                       BEGIN SELECT RAISE(ABORT,'Restore hold evidence is immutable'); END;
                     CREATE TRIGGER module_restore_finalization_guard BEFORE INSERT ON module_artifact_data_restore_cancellations
                       WHEN ({DUPLICATE}) OR (NEW.cleanup_completion_digest IS NULL AND ({DRAINED}))
                         OR (NEW.cleanup_completion_digest IS NOT NULL AND NOT ({ELIGIBLE}))
                       BEGIN SELECT RAISE(ABORT,'Restore cancellation requires exact immutable cleanup evidence'); END;
                     CREATE TRIGGER module_restore_finalization_release AFTER INSERT ON module_artifact_data_restore_cancellations
                       WHEN NEW.cleanup_completion_digest IS NOT NULL
                       BEGIN
                         {RELEASE_SQL};
                         SELECT CASE WHEN changes()<>1 THEN RAISE(ABORT,'Restore finalization must release exact hold') END;
                       END"
                )).await?;
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "Restore terminal cancellation cannot be reopened safely".into(),
        ))
    }
}
