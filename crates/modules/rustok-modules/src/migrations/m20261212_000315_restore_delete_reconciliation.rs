//! Independently verified terminal settlement of uncertain logical DELETE operations.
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
      AND e.returned_at IS NULL AND e.reconciled_at IS NULL)";
const SAME: &str = "NEW.tenant_id=OLD.tenant_id AND NEW.data_owner_id=OLD.data_owner_id
    AND NEW.namespace_instance_id=OLD.namespace_instance_id AND NEW.restore_id=OLD.restore_id
    AND NEW.storage_key=OLD.storage_key AND NEW.started_at=OLD.started_at";
const DUP: &str = "EXISTS (SELECT 1 FROM module_artifact_data_restore_delete_effects e
    WHERE e.tenant_id=NEW.tenant_id AND e.data_owner_id=NEW.data_owner_id
      AND e.namespace_instance_id=NEW.namespace_instance_id AND e.restore_id=NEW.restore_id
      AND e.storage_key=NEW.storage_key)";

const DISTINCT_EVIDENCE: &str = "NOT EXISTS (
    SELECT 1 FROM module_artifact_data_restore_cleanup_authorizations a
    WHERE a.tenant_id=NEW.tenant_id AND (a.evidence_id=NEW.reconciliation_evidence_id
      OR a.evidence_digest=NEW.reconciliation_evidence_digest))";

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
            db.execute_unprepared("LOCK TABLE module_artifact_data_restore_delete_effects,
                module_artifact_data_restore_cleanup_absences, module_artifact_data_restore_cancellations
                IN ACCESS EXCLUSIVE MODE NOWAIT").await?;
        }
        db.execute_unprepared(&format!(
            "ALTER TABLE module_artifact_data_restore_delete_effects ADD COLUMN reconciled_at {time} NULL;
             ALTER TABLE module_artifact_data_restore_delete_effects ADD COLUMN reconciliation_evidence_id {id} NULL;
             ALTER TABLE module_artifact_data_restore_delete_effects ADD COLUMN reconciliation_attestor_id {id} NULL;
             ALTER TABLE module_artifact_data_restore_delete_effects ADD COLUMN reconciliation_evidence_digest TEXT NULL
               CHECK ((reconciled_at IS NULL AND reconciliation_evidence_id IS NULL
                        AND reconciliation_attestor_id IS NULL AND reconciliation_evidence_digest IS NULL)
                    OR (reconciled_at IS NOT NULL AND returned_at IS NULL
                        AND reconciliation_evidence_id IS NOT NULL AND reconciliation_attestor_id IS NOT NULL
                        AND reconciliation_evidence_digest IS NOT NULL AND length(reconciliation_evidence_digest)=71));
             CREATE UNIQUE INDEX idx_restore_delete_reconciliation_id
               ON module_artifact_data_restore_delete_effects(reconciliation_evidence_id)
               WHERE reconciliation_evidence_id IS NOT NULL;
             CREATE UNIQUE INDEX idx_restore_delete_reconciliation_digest
               ON module_artifact_data_restore_delete_effects(reconciliation_evidence_digest)
               WHERE reconciliation_evidence_digest IS NOT NULL"
        )).await?;
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(&format!(
                    "CREATE OR REPLACE FUNCTION module_restore_delete_guard() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$ BEGIN
                       IF TG_OP IN ('INSERT','UPDATE') AND current_setting('transaction_isolation')='read committed' THEN
                         PERFORM 1 FROM module_artifact_data_restore_cleanup_authorizations a
                           JOIN module_artifact_data_snapshot_holds h ON h.tenant_id=a.tenant_id
                             AND h.snapshot_id=a.snapshot_id AND h.holder_kind='restore' AND h.holder_id=a.restore_id
                           WHERE {SCOPE} FOR UPDATE OF h NOWAIT;
                         IF FOUND AND ({ACTIVE}) AND EXISTS (
                           SELECT 1 FROM module_artifact_data_restore_cleanup_authorizations a
                           WHERE {SCOPE} AND a.target_keys_json::jsonb ? NEW.storage_key)
                         THEN
                           IF TG_OP='INSERT' AND NEW.returned_at IS NULL AND NEW.reconciled_at IS NULL
                             THEN RETURN NEW; END IF;
                           IF TG_OP='UPDATE' AND ({SAME}) AND OLD.returned_at IS NULL AND OLD.reconciled_at IS NULL
                             AND ((NEW.returned_at IS NOT NULL AND NEW.reconciled_at IS NULL)
                               OR (NEW.returned_at IS NULL AND NEW.reconciled_at IS NOT NULL
                                 AND NEW.reconciliation_evidence_id<>'00000000-0000-0000-0000-000000000000'
                                 AND NEW.reconciliation_attestor_id<>'00000000-0000-0000-0000-000000000000'
                                 AND NEW.reconciliation_evidence_digest ~ '^sha256:[0-9a-f]{{64}}$'
                                 AND ({DISTINCT_EVIDENCE})))
                             THEN RETURN NEW; END IF;
                         END IF;
                       END IF;
                       RAISE EXCEPTION 'Restore DELETE evidence is invalid or immutable' USING ERRCODE='23514';
                     END $$;
                     CREATE OR REPLACE FUNCTION module_restore_delete_completion_guard() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$ BEGIN
                       PERFORM 1 FROM module_artifact_data_restore_cleanup_authorizations a
                         JOIN module_artifact_data_snapshot_holds h ON h.tenant_id=a.tenant_id
                           AND h.snapshot_id=a.snapshot_id AND h.holder_kind='restore' AND h.holder_id=a.restore_id
                         WHERE {SCOPE} FOR UPDATE OF h NOWAIT;
                       IF ({PENDING}) THEN
                         RAISE EXCEPTION 'Restore DELETE outcome remains unresolved' USING ERRCODE='23514';
                       END IF;
                       RETURN NEW;
                     END $$"
                )).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(&format!(
                    "DROP TRIGGER module_restore_delete_insert;
                     DROP TRIGGER module_restore_delete_update;
                     DROP TRIGGER module_restore_delete_absence_guard;
                     DROP TRIGGER module_restore_delete_finalization_guard;
                     CREATE TRIGGER module_restore_delete_insert BEFORE INSERT ON module_artifact_data_restore_delete_effects
                       WHEN NEW.returned_at IS NOT NULL OR NEW.reconciled_at IS NOT NULL OR ({DUP}) OR NOT ({ACTIVE})
                         OR NOT EXISTS (SELECT 1 FROM module_artifact_data_restore_cleanup_authorizations a,
                           json_each(a.target_keys_json) j WHERE {SCOPE} AND j.type='text' AND j.value=NEW.storage_key)
                       BEGIN SELECT RAISE(ABORT,'Restore DELETE admission invalid'); END;
                     CREATE TRIGGER module_restore_delete_update BEFORE UPDATE ON module_artifact_data_restore_delete_effects
                       WHEN NOT ({SAME}) OR OLD.returned_at IS NOT NULL OR OLD.reconciled_at IS NOT NULL
                         OR (NEW.returned_at IS NULL AND NEW.reconciled_at IS NULL) OR NOT ({ACTIVE})
                         OR (NEW.reconciled_at IS NOT NULL AND (
                           length(NEW.reconciliation_evidence_id)<>36
                           OR NEW.reconciliation_evidence_id='00000000-0000-0000-0000-000000000000'
                           OR length(NEW.reconciliation_attestor_id)<>36
                           OR NEW.reconciliation_attestor_id='00000000-0000-0000-0000-000000000000'
                           OR substr(NEW.reconciliation_evidence_digest,1,7)<>'sha256:'
                           OR substr(NEW.reconciliation_evidence_digest,8) GLOB '*[^0-9a-f]*'
                           OR NOT ({DISTINCT_EVIDENCE})
                           OR EXISTS (SELECT 1 FROM module_artifact_data_restore_delete_effects e
                             WHERE e.reconciliation_evidence_id=NEW.reconciliation_evidence_id
                                OR e.reconciliation_evidence_digest=NEW.reconciliation_evidence_digest)))
                       BEGIN SELECT RAISE(ABORT,'Restore DELETE evidence immutable'); END;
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
            "Restore DELETE reconciliation evidence cannot be discarded safely".into(),
        ))
    }
}
