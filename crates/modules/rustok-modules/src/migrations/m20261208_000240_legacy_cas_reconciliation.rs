//! Permanent maintenance attestations for exact unresolved legacy effects.
//! No worker response is synthesized and no external quiescence is implied.
use crate::backend::SupportedBackend;
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE TABLE module_artifact_legacy_cas_reconciliations (
    effect_id UUID PRIMARY KEY REFERENCES module_artifact_legacy_cas_effects(effect_id),
    worker_instance_id UUID NULL REFERENCES module_artifact_legacy_cas_workers(worker_instance_id),
    admission_revision BIGINT NOT NULL CHECK (admission_revision=0),
    drain_id UUID NOT NULL CHECK (drain_id<>'00000000-0000-0000-0000-000000000000'),
    evidence_id UUID NOT NULL UNIQUE CHECK (evidence_id<>'00000000-0000-0000-0000-000000000000'),
    evidence_digest TEXT NOT NULL UNIQUE CHECK (evidence_digest ~ '^sha256:[0-9a-f]{64}$'),
    attestor_id UUID NOT NULL CHECK (attestor_id<>'00000000-0000-0000-0000-000000000000'),
    disposition TEXT NOT NULL CHECK (disposition IN ('never_dispatched','terminal_no_further_effects')),
    recorded_at TIMESTAMPTZ NOT NULL
);
CREATE FUNCTION module_legacy_cas_reconciliation_guard() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$ BEGIN
    IF TG_OP<>'INSERT' THEN
        RAISE EXCEPTION 'legacy CAS reconciliation evidence is permanent' USING ERRCODE='23514';
    END IF;
    IF current_setting('transaction_isolation')<>'read committed' THEN
        RAISE EXCEPTION 'legacy CAS reconciliation requires read committed' USING ERRCODE='25001';
    END IF;
    IF row_security_active('module_artifact_storage_cutover'::regclass)
       OR row_security_active('module_artifact_legacy_cas_effects'::regclass)
       OR row_security_active('module_artifact_legacy_cas_reconciliations'::regclass) THEN
        RAISE EXCEPTION 'legacy CAS reconciliation visibility incomplete' USING ERRCODE='42501';
    END IF;
    PERFORM 1 FROM module_artifact_storage_cutover WHERE state_id='current'
        AND phase='draining' AND revision=1 AND drain_id=NEW.drain_id
        AND drain_started_at<=NEW.recorded_at FOR SHARE NOWAIT;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'legacy CAS reconciliation requires current drain' USING ERRCODE='23514';
    END IF;
    PERFORM 1 FROM module_artifact_legacy_cas_effects WHERE effect_id=NEW.effect_id
        AND worker_instance_id IS NOT DISTINCT FROM NEW.worker_instance_id
        AND admission_revision=NEW.admission_revision AND returned_at IS NULL
        AND started_at<=NEW.recorded_at FOR UPDATE NOWAIT;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'legacy CAS reconciliation requires exact unreturned effect' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_legacy_cas_reconciliation_guard BEFORE INSERT OR UPDATE OR DELETE
ON module_artifact_legacy_cas_reconciliations FOR EACH ROW EXECUTE FUNCTION module_legacy_cas_reconciliation_guard();
CREATE TRIGGER module_legacy_cas_reconciliation_truncate_guard BEFORE TRUNCATE
ON module_artifact_legacy_cas_reconciliations FOR EACH STATEMENT EXECUTE FUNCTION module_legacy_cas_reconciliation_guard();

CREATE FUNCTION module_legacy_cas_return_after_reconciliation_guard() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$ BEGIN
    IF current_setting('transaction_isolation')<>'read committed' THEN
        RAISE EXCEPTION 'legacy CAS settlement requires read committed' USING ERRCODE='25001';
    END IF;
    IF row_security_active('module_artifact_legacy_cas_reconciliations'::regclass) THEN
        RAISE EXCEPTION 'legacy CAS reconciliation visibility incomplete' USING ERRCODE='42501';
    END IF;
    IF EXISTS (SELECT 1 FROM module_artifact_legacy_cas_reconciliations WHERE effect_id=OLD.effect_id) THEN
        RAISE EXCEPTION 'legacy CAS effect already reconciled' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_legacy_cas_return_after_reconciliation_guard BEFORE UPDATE
ON module_artifact_legacy_cas_effects FOR EACH ROW EXECUTE FUNCTION module_legacy_cas_return_after_reconciliation_guard();

CREATE OR REPLACE FUNCTION module_legacy_cas_effect_drain_guard() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$ BEGIN
    IF row_security_active('module_artifact_legacy_cas_effects'::regclass)
       OR row_security_active('module_artifact_legacy_cas_reconciliations'::regclass) THEN
        RAISE EXCEPTION 'legacy CAS effect visibility incomplete' USING ERRCODE='42501';
    END IF;
    IF EXISTS (SELECT 1 FROM module_artifact_legacy_cas_effects WHERE returned_at IS NULL AND NOT EXISTS (SELECT 1 FROM module_artifact_legacy_cas_reconciliations r WHERE r.effect_id=module_artifact_legacy_cas_effects.effect_id)) THEN
        RAISE EXCEPTION 'legacy CAS has unresolved external effects' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$;
"#;

const SQLITE: &str = r#"
CREATE TABLE module_artifact_legacy_cas_reconciliations (
    effect_id TEXT PRIMARY KEY NOT NULL REFERENCES module_artifact_legacy_cas_effects(effect_id),
    worker_instance_id TEXT NULL REFERENCES module_artifact_legacy_cas_workers(worker_instance_id),
    admission_revision INTEGER NOT NULL CHECK (typeof(admission_revision)='integer' AND admission_revision=0),
    drain_id TEXT NOT NULL CHECK (length(drain_id)=36 AND drain_id<>'00000000-0000-0000-0000-000000000000'
        AND substr(drain_id,9,1)='-' AND substr(drain_id,14,1)='-'
        AND substr(drain_id,19,1)='-' AND substr(drain_id,24,1)='-'
        AND length(replace(drain_id,'-',''))=32 AND replace(drain_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    evidence_id TEXT NOT NULL UNIQUE CHECK (length(evidence_id)=36 AND evidence_id<>'00000000-0000-0000-0000-000000000000'
        AND substr(evidence_id,9,1)='-' AND substr(evidence_id,14,1)='-'
        AND substr(evidence_id,19,1)='-' AND substr(evidence_id,24,1)='-'
        AND length(replace(evidence_id,'-',''))=32 AND replace(evidence_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    evidence_digest TEXT NOT NULL UNIQUE CHECK (length(evidence_digest)=71 AND substr(evidence_digest,1,7)='sha256:'
        AND substr(evidence_digest,8) NOT GLOB '*[^0-9a-f]*'),
    attestor_id TEXT NOT NULL CHECK (length(attestor_id)=36 AND attestor_id<>'00000000-0000-0000-0000-000000000000'
        AND substr(attestor_id,9,1)='-' AND substr(attestor_id,14,1)='-'
        AND substr(attestor_id,19,1)='-' AND substr(attestor_id,24,1)='-'
        AND length(replace(attestor_id,'-',''))=32 AND replace(attestor_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    disposition TEXT NOT NULL CHECK (disposition IN ('never_dispatched','terminal_no_further_effects')),
    recorded_at TEXT NOT NULL
);
CREATE TRIGGER module_legacy_cas_reconciliation_insert_guard BEFORE INSERT ON module_artifact_legacy_cas_reconciliations
WHEN EXISTS (SELECT 1 FROM module_artifact_legacy_cas_reconciliations
        WHERE effect_id=NEW.effect_id OR evidence_id=NEW.evidence_id OR evidence_digest=NEW.evidence_digest)
 OR NOT EXISTS (SELECT 1 FROM module_artifact_storage_cutover WHERE state_id='current'
        AND phase='draining' AND revision=1 AND drain_id=NEW.drain_id AND drain_started_at<=NEW.recorded_at)
 OR NOT EXISTS (SELECT 1 FROM module_artifact_legacy_cas_effects WHERE effect_id=NEW.effect_id
        AND worker_instance_id IS NEW.worker_instance_id AND admission_revision=NEW.admission_revision
        AND returned_at IS NULL AND started_at<=NEW.recorded_at)
BEGIN SELECT RAISE(ABORT,'legacy CAS reconciliation requires exact unreturned effect and current drain'); END;
CREATE TRIGGER module_legacy_cas_reconciliation_update_guard BEFORE UPDATE ON module_artifact_legacy_cas_reconciliations
BEGIN SELECT RAISE(ABORT,'legacy CAS reconciliation evidence is permanent'); END;
CREATE TRIGGER module_legacy_cas_reconciliation_delete_guard BEFORE DELETE ON module_artifact_legacy_cas_reconciliations
BEGIN SELECT RAISE(ABORT,'legacy CAS reconciliation evidence is permanent'); END;
CREATE TRIGGER module_legacy_cas_return_after_reconciliation_guard BEFORE UPDATE ON module_artifact_legacy_cas_effects
WHEN EXISTS (SELECT 1 FROM module_artifact_legacy_cas_reconciliations WHERE effect_id=OLD.effect_id)
BEGIN SELECT RAISE(ABORT,'legacy CAS effect already reconciled'); END;
DROP TRIGGER module_legacy_cas_effect_drain_guard;
CREATE TRIGGER module_legacy_cas_effect_drain_guard BEFORE UPDATE ON module_artifact_storage_cutover
WHEN NEW.phase='database_drained'
 AND EXISTS (SELECT 1 FROM module_artifact_legacy_cas_effects WHERE returned_at IS NULL AND NOT EXISTS (SELECT 1 FROM module_artifact_legacy_cas_reconciliations r WHERE r.effect_id=module_artifact_legacy_cas_effects.effect_id))
BEGIN SELECT RAISE(ABORT,'legacy CAS has unresolved external effects'); END;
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
                db.execute_unprepared("LOCK TABLE module_artifact_legacy_cas_effects IN SHARE ROW EXCLUSIVE MODE NOWAIT").await?;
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
            "legacy CAS reconciliation evidence cannot be removed safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::Migration;
    use crate::{
        LegacyCasEffectKind, LegacyCasReconciliation, LegacyCasReconciliationDisposition,
        ModuleControlPlane, storage_cutover::LegacyCasEffectOutcome,
    };
    use sea_orm::{ConnectionTrait, Database, DatabaseConnection, Statement};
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
        Migration.up(&manager).await.unwrap();
        crate::migrations::m20261208_000241_legacy_cas_worker_shutdown::Migration
            .up(&manager)
            .await
            .unwrap();
        crate::migrations::m20261208_000242_legacy_cas_credential_fence::Migration
            .up(&manager)
            .await
            .unwrap();
        db
    }

    #[tokio::test]
    async fn sqlite_reconciliation_preserves_attempt_and_replays_only_exact_evidence() {
        let db = sqlite_fixture().await;
        let writer = ModuleControlPlane::new(db.clone()).artifact_storage_cutover();
        let digest = format!("sha256:{}", "a".repeat(64));
        let key = format!(
            "module-artifact/objects/platform/sha256/aa/aa/{}",
            &digest[7..]
        );
        let first = writer
            .admit_legacy_effect(LegacyCasEffectKind::Put, &digest, &key)
            .await
            .unwrap();
        let second = writer
            .admit_legacy_effect(LegacyCasEffectKind::Delete, &digest, &key)
            .await
            .unwrap();
        let returned = writer
            .admit_legacy_effect(LegacyCasEffectKind::Put, &digest, &key)
            .await
            .unwrap();
        // Locate exact identities through the owner lookup rather than accessing private permits.
        let rows = db
            .query_all_raw(Statement::from_string(
                db.get_database_backend(),
                "SELECT effect_id,kind FROM module_artifact_legacy_cas_effects ORDER BY effect_id",
            ))
            .await
            .unwrap();
        let delete_id = rows
            .iter()
            .find(|r| r.try_get::<String>("", "kind").unwrap() == "delete")
            .unwrap()
            .try_get::<String>("", "effect_id")
            .unwrap()
            .parse::<Uuid>()
            .unwrap();
        let identity = writer
            .legacy_effect_identity(delete_id)
            .await
            .unwrap()
            .unwrap();
        let drain_id = Uuid::new_v4();
        let attestation = LegacyCasReconciliation {
            effect: identity,
            drain_id,
            evidence_id: Uuid::new_v4(),
            evidence_digest: format!("sha256:{}", "b".repeat(64)),
            attestor_id: Uuid::new_v4(),
            disposition: LegacyCasReconciliationDisposition::TerminalNoFurtherEffects,
        };
        assert!(
            writer
                .reconcile_legacy_effect(attestation.clone())
                .await
                .is_err()
        );
        writer
            .record_legacy_effect_returned(returned, LegacyCasEffectOutcome::Success)
            .await
            .unwrap();
        writer.begin_drain(drain_id).await.unwrap();
        let mut wrong = attestation.clone();
        wrong.effect.worker_instance_id = None;
        assert!(writer.reconcile_legacy_effect(wrong).await.is_err());
        let mut wrong = attestation.clone();
        wrong.drain_id = Uuid::new_v4();
        assert!(writer.reconcile_legacy_effect(wrong).await.is_err());
        assert_eq!(writer.status().await.unwrap().unresolved_legacy_effects, 2);
        assert!(
            writer
                .unresolved_legacy_effects_after(None, 0)
                .await
                .is_err()
        );
        assert!(
            writer
                .unresolved_legacy_effects_after(None, 1001)
                .await
                .is_err()
        );
        let page = writer
            .unresolved_legacy_effects_after(None, 1)
            .await
            .unwrap();
        assert_eq!(page.len(), 1);
        let tail = writer
            .unresolved_legacy_effects_after(Some(page[0].effect_id), 1)
            .await
            .unwrap();
        assert_eq!(tail.len(), 1);
        assert_ne!(page[0].effect_id, tail[0].effect_id);
        assert!(
            writer
                .unresolved_legacy_effects_after(Some(tail[0].effect_id), 1)
                .await
                .unwrap()
                .is_empty()
        );
        let receipt = writer
            .reconcile_legacy_effect(attestation.clone())
            .await
            .unwrap();
        let reopened = ModuleControlPlane::new(db.clone()).artifact_storage_cutover();
        assert_eq!(
            reopened
                .reconcile_legacy_effect(attestation.clone())
                .await
                .unwrap(),
            receipt
        );
        let mut wrong = attestation.clone();
        wrong.evidence_id = Uuid::new_v4();
        assert!(reopened.reconcile_legacy_effect(wrong).await.is_err());
        assert!(
            writer
                .record_legacy_effect_returned(second, LegacyCasEffectOutcome::Success)
                .await
                .is_err()
        );
        assert_eq!(writer.status().await.unwrap().unresolved_legacy_effects, 1);
        let unresolved = writer
            .unresolved_legacy_effects_after(None, 1000)
            .await
            .unwrap();
        assert_eq!(unresolved.len(), 1);
        assert_ne!(unresolved[0].effect_id, delete_id);
        assert!(writer.confirm_database_drained(drain_id).await.is_err());
        let other_id = db.query_one_raw(Statement::from_string(db.get_database_backend(),
            "SELECT effect_id FROM module_artifact_legacy_cas_effects WHERE kind='put' AND returned_at IS NULL"))
            .await.unwrap().unwrap().try_get::<String>("", "effect_id").unwrap().parse::<Uuid>().unwrap();
        let mut reused = attestation.clone();
        reused.effect = writer
            .legacy_effect_identity(other_id)
            .await
            .unwrap()
            .unwrap();
        assert!(
            writer
                .reconcile_legacy_effect(reused.clone())
                .await
                .is_err()
        );
        reused.evidence_id = Uuid::new_v4();
        assert!(
            writer.reconcile_legacy_effect(reused).await.is_err(),
            "a proof digest cannot be reused for another effect"
        );
        for sql in [
            "UPDATE module_artifact_legacy_cas_reconciliations SET disposition='never_dispatched'",
            "DELETE FROM module_artifact_legacy_cas_reconciliations",
            "INSERT OR REPLACE INTO module_artifact_legacy_cas_reconciliations SELECT * FROM module_artifact_legacy_cas_reconciliations",
        ] {
            assert!(
                db.execute_unprepared(sql).await.is_err(),
                "must reject {sql}"
            );
        }
        let row = db.query_one_raw(Statement::from_string(db.get_database_backend(),
            "SELECT returned_at,outcome FROM module_artifact_legacy_cas_effects WHERE kind='delete'"))
            .await.unwrap().unwrap();
        assert_eq!(
            row.try_get::<Option<String>>("", "returned_at").unwrap(),
            None
        );
        assert_eq!(row.try_get::<Option<String>>("", "outcome").unwrap(), None);
        writer
            .record_legacy_effect_returned(first, LegacyCasEffectOutcome::Success)
            .await
            .unwrap();
        assert_eq!(
            writer
                .confirm_database_drained(drain_id)
                .await
                .unwrap()
                .unresolved_legacy_effects,
            0
        );
        assert_eq!(
            reopened.reconcile_legacy_effect(attestation).await.unwrap(),
            receipt
        );
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_reconciliation_serializes_with_terminal_return_and_drain() {
        use sea_orm::{DbBackend, TransactionTrait};
        use std::time::Duration;

        let db = Database::connect(std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        let schema = format!("legacy_cas_reconciliation_{}", Uuid::new_v4().simple());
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
        Migration.up(&manager).await.unwrap();

        let worker = Uuid::new_v4();
        let effect = Uuid::new_v4();
        let drain = Uuid::new_v4();
        let evidence = Uuid::new_v4();
        let attestor = Uuid::new_v4();
        let digest = format!("sha256:{}", "a".repeat(64));
        let proof = format!("sha256:{}", "b".repeat(64));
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
            "INSERT INTO module_artifact_legacy_cas_reconciliations
             (effect_id,worker_instance_id,admission_revision,drain_id,evidence_id,evidence_digest,attestor_id,disposition,recorded_at)
             VALUES ('{effect}','{worker}',0,'{drain}','{evidence}','{proof}','{attestor}','terminal_no_further_effects',clock_timestamp())",
        );
        let invalid = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        invalid
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        assert!(
            invalid
                .execute_unprepared(
                    &insert.replace(&worker.to_string(), &Uuid::new_v4().to_string())
                )
                .await
                .is_err()
        );
        invalid.rollback().await.unwrap();

        let reconciliation = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        reconciliation
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        reconciliation.execute_unprepared(&insert).await.unwrap();
        let competing_db = db.clone();
        let competing_schema = schema.clone();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let mut returned = tokio::spawn(async move {
            let tx = crate::backend::begin_fenced_transaction(&competing_db)
                .await
                .unwrap();
            tx.execute_unprepared(&format!("SET LOCAL search_path TO {competing_schema}"))
                .await
                .unwrap();
            ready_tx.send(()).unwrap();
            let result = tx.execute_unprepared(&format!(
                "UPDATE module_artifact_legacy_cas_effects SET returned_at=clock_timestamp(),outcome='success' WHERE effect_id='{effect}'",
            )).await;
            tx.rollback().await.unwrap();
            result
        });
        ready_rx.await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(150), &mut returned)
                .await
                .is_err()
        );
        reconciliation.commit().await.unwrap();
        assert!(
            returned.await.unwrap().is_err(),
            "a late return must not replace reconciliation"
        );

        for sql in [
            "UPDATE module_artifact_legacy_cas_reconciliations SET disposition='never_dispatched'",
            "DELETE FROM module_artifact_legacy_cas_reconciliations",
            "TRUNCATE module_artifact_legacy_cas_reconciliations",
        ] {
            let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
            tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
                .await
                .unwrap();
            assert!(
                tx.execute_unprepared(sql).await.is_err(),
                "must reject {sql}"
            );
            tx.rollback().await.unwrap();
        }
        let confirmed = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        confirmed
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        confirmed.execute_unprepared(
            "UPDATE module_artifact_storage_cutover SET phase='database_drained',revision=2,database_drained_at=clock_timestamp()",
        ).await.unwrap();
        confirmed.commit().await.unwrap();
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }
}
