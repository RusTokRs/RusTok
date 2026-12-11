//! Permanent local-composition shutdown evidence, separate from fleet quiescence.
use crate::backend::SupportedBackend;
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE TABLE module_artifact_legacy_cas_worker_shutdowns (
    worker_instance_id UUID PRIMARY KEY REFERENCES module_artifact_legacy_cas_workers(worker_instance_id),
    admission_revision BIGINT NOT NULL CHECK (admission_revision=0),
    drain_id UUID NOT NULL CHECK (drain_id<>'00000000-0000-0000-0000-000000000000'),
    acknowledged_at TIMESTAMPTZ NOT NULL,
    source TEXT NOT NULL CHECK (source IN ('local_composition','external_attestation')),
    evidence_id UUID NULL UNIQUE CHECK (evidence_id<>'00000000-0000-0000-0000-000000000000'),
    evidence_digest TEXT NULL UNIQUE CHECK (evidence_digest ~ '^sha256:[0-9a-f]{64}$'),
    attestor_id UUID NULL CHECK (attestor_id<>'00000000-0000-0000-0000-000000000000'),
    CHECK ((source='local_composition' AND evidence_id IS NULL AND evidence_digest IS NULL AND attestor_id IS NULL)
        OR (source='external_attestation' AND evidence_id IS NOT NULL AND evidence_digest IS NOT NULL AND attestor_id IS NOT NULL))
);
CREATE FUNCTION module_legacy_cas_worker_shutdown_guard() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$ BEGIN
    IF TG_OP<>'INSERT' THEN
        RAISE EXCEPTION 'legacy CAS worker shutdown evidence is permanent' USING ERRCODE='23514';
    END IF;
    IF current_setting('transaction_isolation')<>'read committed' THEN
        RAISE EXCEPTION 'legacy CAS shutdown acknowledgement requires read committed' USING ERRCODE='25001';
    END IF;
    IF row_security_active('module_artifact_storage_cutover'::regclass)
       OR row_security_active('module_artifact_legacy_cas_workers'::regclass)
       OR row_security_active('module_artifact_legacy_cas_effects'::regclass)
       OR row_security_active('module_artifact_legacy_cas_reconciliations'::regclass)
       OR row_security_active('module_artifact_legacy_cas_worker_shutdowns'::regclass) THEN
        RAISE EXCEPTION 'legacy CAS shutdown visibility incomplete' USING ERRCODE='42501';
    END IF;
    PERFORM 1 FROM module_artifact_storage_cutover WHERE state_id='current'
        AND ((phase='draining' AND revision=1) OR (phase='database_drained' AND revision=2))
        AND drain_id=NEW.drain_id AND drain_started_at<=NEW.acknowledged_at FOR SHARE NOWAIT;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'legacy CAS shutdown requires current drain' USING ERRCODE='23514';
    END IF;
    PERFORM 1 FROM module_artifact_legacy_cas_workers
        WHERE worker_instance_id=NEW.worker_instance_id AND admission_revision=NEW.admission_revision
          AND registered_at<=NEW.acknowledged_at FOR UPDATE NOWAIT;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'legacy CAS shutdown requires registered worker epoch' USING ERRCODE='23514';
    END IF;
    IF EXISTS (SELECT 1 FROM module_artifact_legacy_cas_effects e
        WHERE e.worker_instance_id=NEW.worker_instance_id AND e.admission_revision=NEW.admission_revision
        AND e.returned_at IS NULL AND NOT EXISTS (
            SELECT 1 FROM module_artifact_legacy_cas_reconciliations r WHERE r.effect_id=e.effect_id)) THEN
        RAISE EXCEPTION 'legacy CAS worker has unresolved effects' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_legacy_cas_worker_shutdown_guard BEFORE INSERT OR UPDATE OR DELETE
ON module_artifact_legacy_cas_worker_shutdowns FOR EACH ROW EXECUTE FUNCTION module_legacy_cas_worker_shutdown_guard();
CREATE TRIGGER module_legacy_cas_worker_shutdown_truncate_guard BEFORE TRUNCATE
ON module_artifact_legacy_cas_worker_shutdowns FOR EACH STATEMENT EXECUTE FUNCTION module_legacy_cas_worker_shutdown_guard();
"#;

const SQLITE: &str = r#"
CREATE TABLE module_artifact_legacy_cas_worker_shutdowns (
    worker_instance_id TEXT PRIMARY KEY NOT NULL REFERENCES module_artifact_legacy_cas_workers(worker_instance_id),
    admission_revision INTEGER NOT NULL CHECK (typeof(admission_revision)='integer' AND admission_revision=0),
    drain_id TEXT NOT NULL CHECK (length(drain_id)=36 AND drain_id<>'00000000-0000-0000-0000-000000000000'
        AND substr(drain_id,9,1)='-' AND substr(drain_id,14,1)='-'
        AND substr(drain_id,19,1)='-' AND substr(drain_id,24,1)='-'
        AND length(replace(drain_id,'-',''))=32 AND replace(drain_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    acknowledged_at TEXT NOT NULL,
    source TEXT NOT NULL CHECK (source IN ('local_composition','external_attestation')),
    evidence_id TEXT NULL UNIQUE CHECK (length(evidence_id)=36 AND evidence_id<>'00000000-0000-0000-0000-000000000000'
        AND substr(evidence_id,9,1)='-' AND substr(evidence_id,14,1)='-' AND substr(evidence_id,19,1)='-' AND substr(evidence_id,24,1)='-'
        AND length(replace(evidence_id,'-',''))=32 AND replace(evidence_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    evidence_digest TEXT NULL UNIQUE CHECK (length(evidence_digest)=71 AND substr(evidence_digest,1,7)='sha256:'
        AND substr(evidence_digest,8) NOT GLOB '*[^0-9a-f]*'),
    attestor_id TEXT NULL CHECK (length(attestor_id)=36 AND attestor_id<>'00000000-0000-0000-0000-000000000000'
        AND substr(attestor_id,9,1)='-' AND substr(attestor_id,14,1)='-' AND substr(attestor_id,19,1)='-' AND substr(attestor_id,24,1)='-'
        AND length(replace(attestor_id,'-',''))=32 AND replace(attestor_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    CHECK ((source='local_composition' AND evidence_id IS NULL AND evidence_digest IS NULL AND attestor_id IS NULL)
        OR (source='external_attestation' AND evidence_id IS NOT NULL AND evidence_digest IS NOT NULL AND attestor_id IS NOT NULL))
);
CREATE TRIGGER module_legacy_cas_worker_shutdown_insert_guard BEFORE INSERT ON module_artifact_legacy_cas_worker_shutdowns
WHEN EXISTS (SELECT 1 FROM module_artifact_legacy_cas_worker_shutdowns WHERE worker_instance_id=NEW.worker_instance_id OR evidence_id=NEW.evidence_id OR evidence_digest=NEW.evidence_digest)
 OR NOT EXISTS (SELECT 1 FROM module_artifact_storage_cutover WHERE state_id='current'
    AND ((phase='draining' AND revision=1) OR (phase='database_drained' AND revision=2))
    AND drain_id=NEW.drain_id AND drain_started_at<=NEW.acknowledged_at)
 OR NOT EXISTS (SELECT 1 FROM module_artifact_legacy_cas_workers
    WHERE worker_instance_id=NEW.worker_instance_id AND admission_revision=NEW.admission_revision
    AND registered_at<=NEW.acknowledged_at)
 OR EXISTS (SELECT 1 FROM module_artifact_legacy_cas_effects e
    WHERE e.worker_instance_id=NEW.worker_instance_id AND e.admission_revision=NEW.admission_revision
    AND e.returned_at IS NULL AND NOT EXISTS (
        SELECT 1 FROM module_artifact_legacy_cas_reconciliations r WHERE r.effect_id=e.effect_id))
BEGIN SELECT RAISE(ABORT,'legacy CAS shutdown requires current drain, registered worker and settled effects'); END;
CREATE TRIGGER module_legacy_cas_worker_shutdown_update_guard BEFORE UPDATE ON module_artifact_legacy_cas_worker_shutdowns
BEGIN SELECT RAISE(ABORT,'legacy CAS worker shutdown evidence is permanent'); END;
CREATE TRIGGER module_legacy_cas_worker_shutdown_delete_guard BEFORE DELETE ON module_artifact_legacy_cas_worker_shutdowns
BEGIN SELECT RAISE(ABORT,'legacy CAS worker shutdown evidence is permanent'); END;
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        match SupportedBackend::new(manager.get_database_backend())? {
            SupportedBackend::Postgres => {
                db.execute_unprepared(
                    "LOCK TABLE module_artifact_storage_cutover IN SHARE ROW EXCLUSIVE MODE NOWAIT",
                )
                .await?;
                db.execute_unprepared(POSTGRES).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(SQLITE).await?;
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "legacy CAS worker shutdown evidence cannot be removed safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::Migration;
    use crate::{
        LegacyCasEffectKind, LegacyCasReconciliation, LegacyCasReconciliationDisposition,
        LegacyWorkerShutdownAttestation, LegacyWorkerShutdownSource, ModuleControlPlane,
        storage_cutover::LegacyCasEffectOutcome,
    };
    use sea_orm::{ConnectionTrait, Database, DatabaseConnection};
    use sea_orm_migration::prelude::{MigrationTrait, SchemaManager};
    use uuid::Uuid;

    async fn sqlite_fixture() -> DatabaseConnection {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE module_artifact_blob_publication_reservations(stage_id TEXT PRIMARY KEY);
             CREATE TABLE module_artifact_blob_gc_candidates(digest TEXT PRIMARY KEY,state TEXT NOT NULL);
             CREATE TABLE module_artifact_node_claim_payloads(claim_id TEXT PRIMARY KEY);
             CREATE TABLE module_artifact_node_reconciliation_assignments(
                 assignment_id TEXT PRIMARY KEY,active_claim_id TEXT NULL)",
        ).await.unwrap();
        let manager = SchemaManager::new(&db);
        crate::migrations::m20261208_000237_artifact_storage_cutover_drain::Migration
            .up(&manager)
            .await
            .unwrap();
        crate::migrations::m20261208_000238_legacy_cas_effect_journal::Migration
            .up(&manager)
            .await
            .unwrap();
        crate::migrations::m20261208_000239_legacy_cas_worker_identity::Migration
            .up(&manager)
            .await
            .unwrap();
        crate::migrations::m20261208_000240_legacy_cas_reconciliation::Migration
            .up(&manager)
            .await
            .unwrap();
        Migration.up(&manager).await.unwrap();
        crate::migrations::m20261208_000242_legacy_cas_credential_fence::Migration
            .up(&manager)
            .await
            .unwrap();
        db
    }

    #[tokio::test]
    async fn sqlite_shutdown_requires_no_local_permit_and_durable_settlement() {
        let db = sqlite_fixture().await;
        let owner = ModuleControlPlane::new(db.clone());
        let writer = owner.artifact_storage_cutover();
        let other = ModuleControlPlane::new(db.clone()).artifact_storage_cutover();
        let digest = format!("sha256:{}", "a".repeat(64));
        let key = format!(
            "module-artifact/objects/platform/sha256/aa/aa/{}",
            &digest[7..]
        );
        let live = writer
            .admit_legacy_effect(LegacyCasEffectKind::Put, &digest, &key)
            .await
            .unwrap();
        let dropped = writer
            .admit_legacy_effect(LegacyCasEffectKind::Delete, &digest, &key)
            .await
            .unwrap();
        let other_permit = other
            .admit_legacy_effect(LegacyCasEffectKind::Put, &digest, &key)
            .await
            .unwrap();
        other
            .record_legacy_effect_returned(other_permit, LegacyCasEffectOutcome::Success)
            .await
            .unwrap();
        assert!(
            writer
                .acknowledge_legacy_worker_shutdown_if_draining()
                .await
                .is_err()
        );
        let never_used = ModuleControlPlane::new(db.clone()).artifact_storage_cutover();
        assert!(
            never_used
                .acknowledge_legacy_worker_shutdown_if_draining()
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            never_used
                .admit_legacy_effect(LegacyCasEffectKind::Put, &digest, &key)
                .await
                .is_err()
        );
        assert!(
            other
                .acknowledge_legacy_worker_shutdown(Uuid::new_v4())
                .await
                .is_err()
        );
        let drain_id = Uuid::new_v4();
        let status = writer.begin_drain(drain_id).await.unwrap();
        assert_eq!(status.registered_legacy_workers, 2);
        assert_eq!(status.unacknowledged_legacy_workers, 2);
        assert!(
            writer
                .acknowledge_legacy_worker_shutdown(Uuid::new_v4())
                .await
                .is_err()
        );
        assert!(
            writer
                .acknowledge_legacy_worker_shutdown(drain_id)
                .await
                .is_err()
        );
        let effects = writer
            .unresolved_legacy_effects_after(None, 1000)
            .await
            .unwrap();
        let put = effects
            .iter()
            .find(|e| e.kind == LegacyCasEffectKind::Put)
            .unwrap()
            .clone();
        let delete = effects
            .iter()
            .find(|e| e.kind == LegacyCasEffectKind::Delete)
            .unwrap()
            .clone();
        let worker_id = put.worker_instance_id.unwrap();
        drop(dropped);
        // Fixture evidence deliberately models the separation between a durable
        // attestation and a still-held local permit. SQL alone is insufficient.
        writer
            .reconcile_legacy_effect(LegacyCasReconciliation {
                effect: put,
                drain_id,
                evidence_id: Uuid::new_v4(),
                evidence_digest: format!("sha256:{}", "b".repeat(64)),
                attestor_id: Uuid::new_v4(),
                disposition: LegacyCasReconciliationDisposition::NeverDispatched,
            })
            .await
            .unwrap();
        assert!(
            writer
                .acknowledge_legacy_worker_shutdown(drain_id)
                .await
                .is_err()
        );
        drop(live);
        assert!(
            writer
                .acknowledge_legacy_worker_shutdown(drain_id)
                .await
                .is_err(),
            "a dropped permit with unresolved durable effect is not shutdown"
        );
        writer
            .reconcile_legacy_effect(LegacyCasReconciliation {
                effect: delete,
                drain_id,
                evidence_id: Uuid::new_v4(),
                evidence_digest: format!("sha256:{}", "c".repeat(64)),
                attestor_id: Uuid::new_v4(),
                disposition: LegacyCasReconciliationDisposition::TerminalNoFurtherEffects,
            })
            .await
            .unwrap();
        assert!(
            writer
                .unacknowledged_legacy_workers_after(None, 0)
                .await
                .is_err()
        );
        let first = writer
            .unacknowledged_legacy_workers_after(None, 1)
            .await
            .unwrap();
        let second = writer
            .unacknowledged_legacy_workers_after(Some(first[0].worker_instance_id), 1)
            .await
            .unwrap();
        assert_eq!(second.len(), 1);
        assert_ne!(first[0].worker_instance_id, second[0].worker_instance_id);
        let receipt = writer
            .acknowledge_legacy_worker_shutdown(drain_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(receipt.worker_instance_id, worker_id);
        assert_eq!(
            owner
                .clone()
                .artifact_storage_cutover()
                .acknowledge_legacy_worker_shutdown(drain_id)
                .await
                .unwrap(),
            Some(receipt.clone())
        );
        assert!(
            writer
                .admit_legacy_effect(LegacyCasEffectKind::Put, &digest, &key)
                .await
                .is_err()
        );
        let fresh = ModuleControlPlane::new(db.clone()).artifact_storage_cutover();
        assert!(
            fresh
                .acknowledge_legacy_worker_shutdown(drain_id)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            writer.status().await.unwrap().unacknowledged_legacy_workers,
            1
        );
        let pending = writer
            .unacknowledged_legacy_workers_after(None, 1000)
            .await
            .unwrap();
        assert_eq!(pending.len(), 1);
        assert_ne!(pending[0].worker_instance_id, worker_id);
        for sql in [
            "UPDATE module_artifact_legacy_cas_worker_shutdowns SET acknowledged_at=acknowledged_at",
            "DELETE FROM module_artifact_legacy_cas_worker_shutdowns",
            "INSERT OR REPLACE INTO module_artifact_legacy_cas_worker_shutdowns SELECT * FROM module_artifact_legacy_cas_worker_shutdowns",
        ] {
            assert!(
                db.execute_unprepared(sql).await.is_err(),
                "must reject {sql}"
            );
        }
        let drained = writer.confirm_database_drained(drain_id).await.unwrap();
        assert_eq!(drained.unacknowledged_legacy_workers, 1);
        // The second composition is dropped without self-acknowledging.
        // Only a distinct trusted external attestation may settle it.
        drop(other);
        let attestation = LegacyWorkerShutdownAttestation {
            worker: pending[0].clone(),
            drain_id,
            evidence_id: Uuid::new_v4(),
            evidence_digest: format!("sha256:{}", "d".repeat(64)),
            attestor_id: Uuid::new_v4(),
        };
        let mut wrong = attestation.clone();
        wrong.worker.admission_revision = 1;
        assert!(writer.attest_legacy_worker_shutdown(wrong).await.is_err());
        let external = writer
            .attest_legacy_worker_shutdown(attestation.clone())
            .await
            .unwrap();
        assert!(matches!(
            &external.source,
            LegacyWorkerShutdownSource::ExternalAttestation { .. }
        ));
        assert_eq!(
            writer
                .attest_legacy_worker_shutdown(attestation.clone())
                .await
                .unwrap(),
            external
        );
        let mut wrong = attestation;
        wrong.evidence_id = Uuid::new_v4();
        assert!(writer.attest_legacy_worker_shutdown(wrong).await.is_err());
        assert_eq!(
            writer.status().await.unwrap().unacknowledged_legacy_workers,
            0
        );
        assert_eq!(
            writer
                .acknowledge_legacy_worker_shutdown(drain_id)
                .await
                .unwrap(),
            Some(receipt)
        );
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_shutdown_rejects_unsettled_or_mismatched_worker_evidence() {
        use sea_orm::{DbBackend, TransactionTrait};
        let db = Database::connect(std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        let schema = format!("legacy_cas_shutdown_{}", Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        let setup = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        setup
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        setup.execute_unprepared(
            "CREATE TABLE module_artifact_blob_publication_reservations(stage_id UUID PRIMARY KEY);
             CREATE TABLE module_artifact_blob_gc_candidates(digest TEXT PRIMARY KEY,state TEXT NOT NULL);
             CREATE TABLE module_artifact_node_claim_payloads(claim_id UUID PRIMARY KEY);
             CREATE TABLE module_artifact_node_reconciliation_assignments(
                 assignment_id UUID PRIMARY KEY,active_claim_id UUID NULL)",
        ).await.unwrap();
        let manager = SchemaManager::new(&setup);
        crate::migrations::m20261208_000237_artifact_storage_cutover_drain::Migration
            .up(&manager)
            .await
            .unwrap();
        crate::migrations::m20261208_000238_legacy_cas_effect_journal::Migration
            .up(&manager)
            .await
            .unwrap();
        crate::migrations::m20261208_000239_legacy_cas_worker_identity::Migration
            .up(&manager)
            .await
            .unwrap();
        crate::migrations::m20261208_000240_legacy_cas_reconciliation::Migration
            .up(&manager)
            .await
            .unwrap();
        Migration.up(&manager).await.unwrap();

        let worker = Uuid::new_v4();
        let effect = Uuid::new_v4();
        let drain = Uuid::new_v4();
        let digest = format!("sha256:{}", "a".repeat(64));
        let key = format!(
            "module-artifact/objects/platform/sha256/aa/aa/{}",
            &digest[7..]
        );
        setup
            .execute_unprepared(&format!(
            "INSERT INTO module_artifact_legacy_cas_workers VALUES ('{worker}',0,clock_timestamp());
             INSERT INTO module_artifact_legacy_cas_effects
             (effect_id,kind,digest,storage_key,admission_revision,started_at,worker_instance_id)
             VALUES ('{effect}','put','{digest}','{key}',0,clock_timestamp(),'{worker}');
             UPDATE module_artifact_storage_cutover SET phase='draining',revision=1,
             drain_id='{drain}',drain_started_at=clock_timestamp()",
        ))
            .await
            .unwrap();
        setup.commit().await.unwrap();
        let insert = format!(
            "INSERT INTO module_artifact_legacy_cas_worker_shutdowns
             (worker_instance_id,admission_revision,drain_id,acknowledged_at,source)
             VALUES ('{worker}',0,'{drain}',clock_timestamp(),'local_composition')",
        );
        for sql in [
            insert.clone(),
            insert.replace(&worker.to_string(), &Uuid::new_v4().to_string()),
            insert.replace(&drain.to_string(), &Uuid::new_v4().to_string()),
        ] {
            let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
            tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
                .await
                .unwrap();
            assert!(
                tx.execute_unprepared(&sql).await.is_err(),
                "must reject {sql}"
            );
            tx.rollback().await.unwrap();
        }
        let returned = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        returned
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        returned.execute_unprepared(&format!(
            "UPDATE module_artifact_legacy_cas_effects SET returned_at=clock_timestamp(),outcome='success' WHERE effect_id='{effect}'",
        )).await.unwrap();
        // An uncommitted terminal response cannot authorize an acknowledgement.
        let premature = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        premature
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        assert!(premature.execute_unprepared(&insert).await.is_err());
        premature.rollback().await.unwrap();
        returned.commit().await.unwrap();

        let acknowledged = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        acknowledged
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        acknowledged.execute_unprepared(&insert).await.unwrap();
        acknowledged.commit().await.unwrap();
        for sql in [insert,
            "UPDATE module_artifact_legacy_cas_worker_shutdowns SET acknowledged_at=acknowledged_at".into(),
            "DELETE FROM module_artifact_legacy_cas_worker_shutdowns".into(),
            "TRUNCATE module_artifact_legacy_cas_worker_shutdowns".into(),
        ] {
            let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
            tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}")).await.unwrap();
            assert!(tx.execute_unprepared(&sql).await.is_err(), "must reject {sql}");
            tx.rollback().await.unwrap();
        }
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }
}
