//! Permanent externally verified reconciliation distinct from provider returns.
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
            db.execute_unprepared("LOCK TABLE module_artifact_data_snapshot_put_effects IN ACCESS EXCLUSIVE MODE NOWAIT").await?;
        }
        db.execute_unprepared(&format!(
            "ALTER TABLE module_artifact_data_snapshot_put_effects ADD COLUMN reconciled_at {time} NULL;
             ALTER TABLE module_artifact_data_snapshot_put_effects ADD COLUMN evidence_id {id} NULL;
             ALTER TABLE module_artifact_data_snapshot_put_effects ADD COLUMN evidence_digest TEXT NULL;
             ALTER TABLE module_artifact_data_snapshot_put_effects ADD COLUMN attestor_id {id} NULL;
             ALTER TABLE module_artifact_data_snapshot_put_effects ADD COLUMN disposition TEXT NULL
               CHECK ((reconciled_at IS NULL AND evidence_id IS NULL AND evidence_digest IS NULL
                        AND attestor_id IS NULL AND disposition IS NULL)
                   OR (reconciled_at IS NOT NULL AND returned_at IS NULL AND outcome IS NULL
                        AND evidence_id IS NOT NULL AND evidence_digest IS NOT NULL
                        AND length(evidence_digest)=71 AND attestor_id IS NOT NULL
                        AND disposition IS NOT NULL AND disposition IN ('never_dispatched','terminal_no_further_effects')));
             DROP INDEX idx_snapshot_put_unresolved;
             CREATE UNIQUE INDEX idx_snapshot_put_unresolved
               ON module_artifact_data_snapshot_put_effects(tenant_id,intent_id)
               WHERE returned_at IS NULL AND reconciled_at IS NULL;
             CREATE UNIQUE INDEX idx_snapshot_put_evidence_id
               ON module_artifact_data_snapshot_put_effects(evidence_id) WHERE evidence_id IS NOT NULL;
             CREATE UNIQUE INDEX idx_snapshot_put_evidence_digest
               ON module_artifact_data_snapshot_put_effects(evidence_digest) WHERE evidence_digest IS NOT NULL"
        )).await?;
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(
                    "CREATE OR REPLACE FUNCTION module_snapshot_put_guard() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$ BEGIN
                       IF current_setting('transaction_isolation') <> 'read committed' THEN
                         RAISE EXCEPTION 'Snapshot PUT evidence requires read committed' USING ERRCODE='25001';
                       END IF;
                       IF TG_OP='INSERT' THEN
                         PERFORM 1 FROM module_artifact_data_snapshots s
                           JOIN module_artifact_data_snapshot_copy_intents i
                             ON i.tenant_id=s.tenant_id AND i.snapshot_id=s.snapshot_id
                           WHERE i.tenant_id=NEW.tenant_id AND i.intent_id=NEW.intent_id FOR UPDATE OF s;
                         IF FOUND AND NEW.returned_at IS NULL AND NEW.outcome IS NULL
                           AND NEW.reconciled_at IS NULL AND EXISTS (SELECT 1 FROM module_artifact_data_snapshot_copy_intents i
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
 AND h.released_at IS NULL)))) THEN RETURN NEW; END IF;
                       ELSIF TG_OP='UPDATE' THEN
                         IF ROW(NEW.effect_id,NEW.tenant_id,NEW.intent_id,NEW.started_at)
                           IS NOT DISTINCT FROM ROW(OLD.effect_id,OLD.tenant_id,OLD.intent_id,OLD.started_at)
                           AND OLD.returned_at IS NULL AND OLD.reconciled_at IS NULL
                           AND ((NEW.returned_at IS NOT NULL AND NEW.reconciled_at IS NULL)
                             OR (NEW.returned_at IS NULL AND NEW.reconciled_at IS NOT NULL
                               AND NEW.evidence_id<>'00000000-0000-0000-0000-000000000000'
                               AND NEW.attestor_id<>'00000000-0000-0000-0000-000000000000'
                               AND NEW.evidence_digest ~ '^sha256:[0-9a-f]{64}$'))
                         THEN RETURN NEW; END IF;
                       END IF;
                       RAISE EXCEPTION 'Snapshot PUT evidence is invalid or immutable' USING ERRCODE='23514';
                     END $$"
                ).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(
                    "CREATE TRIGGER module_snapshot_put_no_reconciled_insert
                     BEFORE INSERT ON module_artifact_data_snapshot_put_effects
                     WHEN NEW.reconciled_at IS NOT NULL
                     BEGIN SELECT RAISE(ABORT,'Snapshot PUT must start unresolved'); END;
                     DROP TRIGGER module_snapshot_put_update;
                     CREATE TRIGGER module_snapshot_put_update BEFORE UPDATE ON module_artifact_data_snapshot_put_effects
                     WHEN NEW.effect_id IS NOT OLD.effect_id OR NEW.tenant_id IS NOT OLD.tenant_id
                       OR NEW.intent_id IS NOT OLD.intent_id OR NEW.started_at IS NOT OLD.started_at
                       OR OLD.returned_at IS NOT NULL OR OLD.reconciled_at IS NOT NULL
                       OR (NEW.returned_at IS NULL AND NEW.reconciled_at IS NULL)
                       OR (NEW.reconciled_at IS NOT NULL AND (
                           length(NEW.evidence_id)<>36 OR NEW.evidence_id='00000000-0000-0000-0000-000000000000'
                           OR length(NEW.attestor_id)<>36 OR NEW.attestor_id='00000000-0000-0000-0000-000000000000'
                           OR substr(NEW.evidence_digest,1,7)<>'sha256:'
                           OR substr(NEW.evidence_digest,8) GLOB '*[^0-9a-f]*'))
                     BEGIN SELECT RAISE(ABORT,'Snapshot PUT evidence is invalid or immutable'); END"
                ).await?;
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "Snapshot PUT reconciliation evidence cannot be discarded safely".into(),
        ))
    }
}
