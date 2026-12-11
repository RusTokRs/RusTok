//! Permanent declarations and attestations for externally enforced legacy CAS credential fences.
//! SQL cannot revoke provider or filesystem credentials or prove live enforcement.
use crate::backend::SupportedBackend;
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE TABLE module_artifact_legacy_cas_credential_fence_plans (
    drain_id UUID NOT NULL CHECK (drain_id<>'00000000-0000-0000-0000-000000000000') PRIMARY KEY,
    plan_id UUID NOT NULL CHECK (plan_id<>'00000000-0000-0000-0000-000000000000') UNIQUE,
    manifest_digest TEXT NOT NULL CHECK (manifest_digest ~ '^sha256:[0-9a-f]{64}$'),
    planner_id UUID NOT NULL CHECK (planner_id<>'00000000-0000-0000-0000-000000000000'),
    scope TEXT NOT NULL DEFAULT 'module-artifact/objects/platform/sha256/' CHECK (scope='module-artifact/objects/platform/sha256/'),
    recorded_at TIMESTAMPTZ NOT NULL,
    UNIQUE (drain_id,plan_id)
);
CREATE TABLE module_artifact_legacy_cas_credential_fence_receipts (
    drain_id UUID NOT NULL CHECK (drain_id<>'00000000-0000-0000-0000-000000000000') PRIMARY KEY,
    plan_id UUID NOT NULL CHECK (plan_id<>'00000000-0000-0000-0000-000000000000'),
    evidence_id UUID NOT NULL CHECK (evidence_id<>'00000000-0000-0000-0000-000000000000') UNIQUE,
    evidence_digest TEXT NOT NULL UNIQUE CHECK (evidence_digest ~ '^sha256:[0-9a-f]{64}$'),
    attestor_id UUID NOT NULL CHECK (attestor_id<>'00000000-0000-0000-0000-000000000000'),
    recorded_at TIMESTAMPTZ NOT NULL,
    FOREIGN KEY (drain_id,plan_id) REFERENCES module_artifact_legacy_cas_credential_fence_plans(drain_id,plan_id)
);

CREATE FUNCTION module_legacy_credential_fence_guard() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$ BEGIN
    IF TG_OP<>'INSERT' THEN
        RAISE EXCEPTION 'legacy CAS credential fence evidence is permanent' USING ERRCODE='23514';
    END IF;
    IF current_setting('transaction_isolation')<>'read committed' THEN
        RAISE EXCEPTION 'legacy CAS credential fencing requires read committed' USING ERRCODE='25001';
    END IF;
    IF row_security_active('module_artifact_storage_cutover'::regclass)
       OR row_security_active('module_artifact_legacy_cas_credential_fence_plans'::regclass)
       OR row_security_active('module_artifact_legacy_cas_credential_fence_receipts'::regclass) THEN
        RAISE EXCEPTION 'legacy CAS credential fencing visibility incomplete' USING ERRCODE='42501';
    END IF;
    PERFORM 1 FROM module_artifact_storage_cutover WHERE state_id='current'
        AND ((phase='draining' AND revision=1) OR (phase='database_drained' AND revision=2))
        AND drain_id=NEW.drain_id AND drain_started_at<=NEW.recorded_at FOR UPDATE NOWAIT;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'legacy CAS credential fencing requires current drain' USING ERRCODE='23514';
    END IF;
    IF TG_TABLE_NAME='module_artifact_legacy_cas_credential_fence_receipts' THEN
        IF NOT EXISTS (SELECT 1 FROM module_artifact_legacy_cas_credential_fence_plans
            WHERE drain_id=NEW.drain_id AND plan_id=NEW.plan_id
            AND recorded_at<=NEW.recorded_at AND manifest_digest<>NEW.evidence_digest) THEN
            RAISE EXCEPTION 'legacy CAS credential fence receipt requires matching plan and distinct evidence' USING ERRCODE='23514';
        END IF;
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_legacy_credential_fence_plans_guard BEFORE INSERT OR UPDATE OR DELETE
ON module_artifact_legacy_cas_credential_fence_plans FOR EACH ROW EXECUTE FUNCTION module_legacy_credential_fence_guard();
CREATE TRIGGER module_legacy_credential_fence_plans_truncate_guard BEFORE TRUNCATE
ON module_artifact_legacy_cas_credential_fence_plans FOR EACH STATEMENT EXECUTE FUNCTION module_legacy_credential_fence_guard();
CREATE TRIGGER module_legacy_credential_fence_receipts_guard BEFORE INSERT OR UPDATE OR DELETE
ON module_artifact_legacy_cas_credential_fence_receipts FOR EACH ROW EXECUTE FUNCTION module_legacy_credential_fence_guard();
CREATE TRIGGER module_legacy_credential_fence_receipts_truncate_guard BEFORE TRUNCATE
ON module_artifact_legacy_cas_credential_fence_receipts FOR EACH STATEMENT EXECUTE FUNCTION module_legacy_credential_fence_guard();
"#;

const SQLITE: &str = r#"
CREATE TABLE module_artifact_legacy_cas_credential_fence_plans (
    drain_id TEXT NOT NULL CHECK (length(drain_id)=36 AND drain_id<>'00000000-0000-0000-0000-000000000000'
        AND substr(drain_id,9,1)='-' AND substr(drain_id,14,1)='-' AND substr(drain_id,19,1)='-' AND substr(drain_id,24,1)='-'
        AND length(replace(drain_id,'-',''))=32 AND replace(drain_id,'-','') NOT GLOB '*[^0-9a-f]*') PRIMARY KEY,
    plan_id TEXT NOT NULL CHECK (length(plan_id)=36 AND plan_id<>'00000000-0000-0000-0000-000000000000'
        AND substr(plan_id,9,1)='-' AND substr(plan_id,14,1)='-' AND substr(plan_id,19,1)='-' AND substr(plan_id,24,1)='-'
        AND length(replace(plan_id,'-',''))=32 AND replace(plan_id,'-','') NOT GLOB '*[^0-9a-f]*') UNIQUE,
    manifest_digest TEXT NOT NULL CHECK (length(manifest_digest)=71 AND substr(manifest_digest,1,7)='sha256:' AND substr(manifest_digest,8) NOT GLOB '*[^0-9a-f]*'),
    planner_id TEXT NOT NULL CHECK (length(planner_id)=36 AND planner_id<>'00000000-0000-0000-0000-000000000000'
        AND substr(planner_id,9,1)='-' AND substr(planner_id,14,1)='-' AND substr(planner_id,19,1)='-' AND substr(planner_id,24,1)='-'
        AND length(replace(planner_id,'-',''))=32 AND replace(planner_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    scope TEXT NOT NULL DEFAULT 'module-artifact/objects/platform/sha256/' CHECK (scope='module-artifact/objects/platform/sha256/'),
    recorded_at TEXT NOT NULL,
    UNIQUE (drain_id,plan_id)
);
CREATE TABLE module_artifact_legacy_cas_credential_fence_receipts (
    drain_id TEXT NOT NULL CHECK (length(drain_id)=36 AND drain_id<>'00000000-0000-0000-0000-000000000000'
        AND substr(drain_id,9,1)='-' AND substr(drain_id,14,1)='-' AND substr(drain_id,19,1)='-' AND substr(drain_id,24,1)='-'
        AND length(replace(drain_id,'-',''))=32 AND replace(drain_id,'-','') NOT GLOB '*[^0-9a-f]*') PRIMARY KEY,
    plan_id TEXT NOT NULL CHECK (length(plan_id)=36 AND plan_id<>'00000000-0000-0000-0000-000000000000'
        AND substr(plan_id,9,1)='-' AND substr(plan_id,14,1)='-' AND substr(plan_id,19,1)='-' AND substr(plan_id,24,1)='-'
        AND length(replace(plan_id,'-',''))=32 AND replace(plan_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    evidence_id TEXT NOT NULL CHECK (length(evidence_id)=36 AND evidence_id<>'00000000-0000-0000-0000-000000000000'
        AND substr(evidence_id,9,1)='-' AND substr(evidence_id,14,1)='-' AND substr(evidence_id,19,1)='-' AND substr(evidence_id,24,1)='-'
        AND length(replace(evidence_id,'-',''))=32 AND replace(evidence_id,'-','') NOT GLOB '*[^0-9a-f]*') UNIQUE,
    evidence_digest TEXT NOT NULL UNIQUE CHECK (length(evidence_digest)=71 AND substr(evidence_digest,1,7)='sha256:' AND substr(evidence_digest,8) NOT GLOB '*[^0-9a-f]*'),
    attestor_id TEXT NOT NULL CHECK (length(attestor_id)=36 AND attestor_id<>'00000000-0000-0000-0000-000000000000'
        AND substr(attestor_id,9,1)='-' AND substr(attestor_id,14,1)='-' AND substr(attestor_id,19,1)='-' AND substr(attestor_id,24,1)='-'
        AND length(replace(attestor_id,'-',''))=32 AND replace(attestor_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    recorded_at TEXT NOT NULL,
    FOREIGN KEY (drain_id,plan_id) REFERENCES module_artifact_legacy_cas_credential_fence_plans(drain_id,plan_id)
);

CREATE TRIGGER module_legacy_credential_fence_plans_insert_guard BEFORE INSERT ON module_artifact_legacy_cas_credential_fence_plans
WHEN EXISTS (SELECT 1 FROM module_artifact_legacy_cas_credential_fence_plans WHERE drain_id=NEW.drain_id OR plan_id=NEW.plan_id)
 OR NOT EXISTS (SELECT 1 FROM module_artifact_storage_cutover WHERE state_id='current'
    AND ((phase='draining' AND revision=1) OR (phase='database_drained' AND revision=2))
    AND drain_id=NEW.drain_id AND drain_started_at<=NEW.recorded_at)
BEGIN SELECT RAISE(ABORT,'legacy CAS credential fence requires current drain and new plan'); END;
CREATE TRIGGER module_legacy_credential_fence_receipts_insert_guard BEFORE INSERT ON module_artifact_legacy_cas_credential_fence_receipts
WHEN EXISTS (SELECT 1 FROM module_artifact_legacy_cas_credential_fence_receipts
    WHERE drain_id=NEW.drain_id OR evidence_id=NEW.evidence_id OR evidence_digest=NEW.evidence_digest)
 OR NOT EXISTS (SELECT 1 FROM module_artifact_storage_cutover WHERE state_id='current'
    AND ((phase='draining' AND revision=1) OR (phase='database_drained' AND revision=2))
    AND drain_id=NEW.drain_id AND drain_started_at<=NEW.recorded_at)
 OR NOT EXISTS (SELECT 1 FROM module_artifact_legacy_cas_credential_fence_plans
    WHERE drain_id=NEW.drain_id AND plan_id=NEW.plan_id
    AND recorded_at<=NEW.recorded_at AND manifest_digest<>NEW.evidence_digest)
BEGIN SELECT RAISE(ABORT,'legacy CAS credential fence receipt requires current drain, matching plan and distinct evidence'); END;
CREATE TRIGGER module_legacy_credential_fence_plans_update_guard BEFORE UPDATE ON module_artifact_legacy_cas_credential_fence_plans
BEGIN SELECT RAISE(ABORT,'legacy CAS credential fence evidence is permanent'); END;
CREATE TRIGGER module_legacy_credential_fence_plans_delete_guard BEFORE DELETE ON module_artifact_legacy_cas_credential_fence_plans
BEGIN SELECT RAISE(ABORT,'legacy CAS credential fence evidence is permanent'); END;
CREATE TRIGGER module_legacy_credential_fence_receipts_update_guard BEFORE UPDATE ON module_artifact_legacy_cas_credential_fence_receipts
BEGIN SELECT RAISE(ABORT,'legacy CAS credential fence evidence is permanent'); END;
CREATE TRIGGER module_legacy_credential_fence_receipts_delete_guard BEFORE DELETE ON module_artifact_legacy_cas_credential_fence_receipts
BEGIN SELECT RAISE(ABORT,'legacy CAS credential fence evidence is permanent'); END;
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
            "legacy CAS credential fence evidence cannot be removed safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::Migration;
    use crate::{
        LegacyCasEffectKind, LegacyCredentialFenceAttestation, LegacyCredentialFencePlan,
        ModuleControlPlane, storage_cutover::LegacyCasEffectOutcome,
    };
    use sea_orm::{ConnectionTrait, Database, DatabaseConnection};
    use sea_orm_migration::prelude::{MigrationTrait, SchemaManager};
    use uuid::Uuid;

    async fn fixture(db: &impl ConnectionTrait) {
        db.execute_unprepared(
            "CREATE TABLE module_artifact_blob_publication_reservations(stage_id TEXT PRIMARY KEY);
             CREATE TABLE module_artifact_blob_gc_candidates(digest TEXT PRIMARY KEY,state TEXT NOT NULL);
             CREATE TABLE module_artifact_node_claim_payloads(claim_id TEXT PRIMARY KEY);
             CREATE TABLE module_artifact_node_reconciliation_assignments(
                 assignment_id TEXT PRIMARY KEY,active_claim_id TEXT NULL)",
        ).await.unwrap();
    }

    async fn sqlite_fixture() -> DatabaseConnection {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        fixture(&db).await;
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
        crate::migrations::m20261208_000241_legacy_cas_worker_shutdown::Migration
            .up(&manager)
            .await
            .unwrap();
        Migration.up(&manager).await.unwrap();
        db
    }

    #[tokio::test]
    async fn sqlite_credential_fence_attestation_is_not_sql_or_worker_drain() {
        let db = sqlite_fixture().await;
        let owner = ModuleControlPlane::new(db.clone()).artifact_storage_cutover();
        let drain_id = Uuid::new_v4();
        let plan = LegacyCredentialFencePlan {
            plan_id: Uuid::new_v4(),
            drain_id,
            manifest_digest: format!("sha256:{}", "a".repeat(64)),
            planner_id: Uuid::new_v4(),
        };
        let attestation = LegacyCredentialFenceAttestation {
            plan: plan.clone(),
            evidence_id: Uuid::new_v4(),
            evidence_digest: format!("sha256:{}", "b".repeat(64)),
            attestor_id: Uuid::new_v4(),
        };
        assert!(
            owner
                .declare_legacy_credential_fence(plan.clone())
                .await
                .is_err()
        );
        assert!(
            owner
                .attest_legacy_credential_fence(attestation.clone())
                .await
                .is_err()
        );
        let digest = format!("sha256:{}", "c".repeat(64));
        let key = format!(
            "module-artifact/objects/platform/sha256/cc/cc/{}",
            &digest[7..]
        );
        let permit = owner
            .admit_legacy_effect(LegacyCasEffectKind::Put, &digest, &key)
            .await
            .unwrap();
        owner.begin_drain(drain_id).await.unwrap();
        assert!(
            owner
                .attest_legacy_credential_fence(attestation.clone())
                .await
                .is_err()
        );
        let mut wrong = plan.clone();
        wrong.drain_id = Uuid::new_v4();
        assert!(owner.declare_legacy_credential_fence(wrong).await.is_err());
        let planned = owner
            .declare_legacy_credential_fence(plan.clone())
            .await
            .unwrap();
        assert_eq!(
            owner
                .declare_legacy_credential_fence(plan.clone())
                .await
                .unwrap(),
            planned
        );
        assert_eq!(
            owner.legacy_credential_fence_plan(drain_id).await.unwrap(),
            Some(planned)
        );
        let mut changed_plan = plan.clone();
        changed_plan.manifest_digest = format!("sha256:{}", "d".repeat(64));
        assert!(
            owner
                .declare_legacy_credential_fence(changed_plan)
                .await
                .is_err()
        );
        assert!(
            owner
                .legacy_credential_fence_evidence(drain_id)
                .await
                .unwrap()
                .is_none()
        );
        let status = owner.status().await.unwrap();
        assert_eq!(status.credential_fence_plan_id, Some(plan.plan_id));
        assert!(!status.credential_fence_attested);
        let mut wrong = attestation.clone();
        wrong.plan.manifest_digest = wrong.evidence_digest.clone();
        assert!(owner.attest_legacy_credential_fence(wrong).await.is_err());
        let mut wrong = attestation.clone();
        wrong.evidence_digest = plan.manifest_digest.clone();
        assert!(owner.attest_legacy_credential_fence(wrong).await.is_err());
        // External access may be fenced before an outstanding request settles.
        let receipt = owner
            .attest_legacy_credential_fence(attestation.clone())
            .await
            .unwrap();
        assert_eq!(
            owner
                .legacy_credential_fence_evidence(drain_id)
                .await
                .unwrap(),
            Some(receipt.clone())
        );
        let status = owner.status().await.unwrap();
        assert!(status.credential_fence_attested);
        assert_eq!(status.unresolved_legacy_effects, 1);
        assert_eq!(status.unacknowledged_legacy_workers, 1);
        assert!(owner.confirm_database_drained(drain_id).await.is_err());
        for sql in [
            "UPDATE module_artifact_legacy_cas_credential_fence_plans SET scope='wrong'",
            "DELETE FROM module_artifact_legacy_cas_credential_fence_plans",
            "INSERT OR REPLACE INTO module_artifact_legacy_cas_credential_fence_plans SELECT * FROM module_artifact_legacy_cas_credential_fence_plans",
            "UPDATE module_artifact_legacy_cas_credential_fence_receipts SET recorded_at=recorded_at",
            "DELETE FROM module_artifact_legacy_cas_credential_fence_receipts",
            "INSERT OR REPLACE INTO module_artifact_legacy_cas_credential_fence_receipts SELECT * FROM module_artifact_legacy_cas_credential_fence_receipts",
        ] {
            assert!(
                db.execute_unprepared(sql).await.is_err(),
                "must reject {sql}"
            );
        }
        owner
            .record_legacy_effect_returned(permit, LegacyCasEffectOutcome::Success)
            .await
            .unwrap();
        let drained = owner.confirm_database_drained(drain_id).await.unwrap();
        assert_eq!(drained.unacknowledged_legacy_workers, 1);
        assert_eq!(
            owner
                .attest_legacy_credential_fence(attestation.clone())
                .await
                .unwrap(),
            receipt
        );
        let mut wrong = attestation;
        wrong.evidence_id = Uuid::new_v4();
        assert!(owner.attest_legacy_credential_fence(wrong).await.is_err());
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_credential_fence_requires_exact_plan_and_current_drain() {
        use sea_orm::{DbBackend, TransactionTrait};
        let db = Database::connect(std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        let schema = format!("legacy_cas_credential_fence_{}", Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        let setup = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        setup
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        fixture(&setup).await;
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
        crate::migrations::m20261208_000241_legacy_cas_worker_shutdown::Migration
            .up(&manager)
            .await
            .unwrap();
        Migration.up(&manager).await.unwrap();
        setup.commit().await.unwrap();

        let drain = Uuid::new_v4();
        let plan = Uuid::new_v4();
        let planner = Uuid::new_v4();
        let evidence = Uuid::new_v4();
        let attestor = Uuid::new_v4();
        let manifest = format!("sha256:{}", "a".repeat(64));
        let proof = format!("sha256:{}", "b".repeat(64));
        let insert_plan = format!(
            "INSERT INTO module_artifact_legacy_cas_credential_fence_plans
             (drain_id,plan_id,manifest_digest,planner_id,recorded_at)
             VALUES ('{drain}','{plan}','{manifest}','{planner}',clock_timestamp())",
        );
        let insert_receipt = format!(
            "INSERT INTO module_artifact_legacy_cas_credential_fence_receipts
             (drain_id,plan_id,evidence_id,evidence_digest,attestor_id,recorded_at)
             VALUES ('{drain}','{plan}','{evidence}','{proof}','{attestor}',clock_timestamp())",
        );
        let invalid = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        invalid
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        assert!(invalid.execute_unprepared(&insert_plan).await.is_err());
        invalid.rollback().await.unwrap();
        let begin = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        begin
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        begin
            .execute_unprepared(&format!(
                "UPDATE module_artifact_storage_cutover SET phase='draining',revision=1,
             drain_id='{drain}',drain_started_at=clock_timestamp()",
            ))
            .await
            .unwrap();
        begin.commit().await.unwrap();
        let invalid = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        invalid
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        assert!(invalid.execute_unprepared(&insert_receipt).await.is_err());
        invalid.rollback().await.unwrap();

        let planning = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        planning
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        planning.execute_unprepared(&insert_plan).await.unwrap();
        let concurrent = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        concurrent
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        assert!(
            concurrent
                .execute_unprepared(&insert_receipt)
                .await
                .is_err(),
            "a receipt cannot race the uncommitted plan"
        );
        concurrent.rollback().await.unwrap();
        planning.commit().await.unwrap();

        for sql in [
            insert_receipt.replace(&plan.to_string(), &Uuid::new_v4().to_string()),
            insert_receipt.replace(&proof, &manifest),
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
        let confirmed = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        confirmed
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        confirmed.execute_unprepared(&insert_receipt).await.unwrap();
        confirmed.commit().await.unwrap();
        for sql in [
            insert_plan, insert_receipt,
            "UPDATE module_artifact_legacy_cas_credential_fence_plans SET recorded_at=recorded_at".into(),
            "DELETE FROM module_artifact_legacy_cas_credential_fence_receipts".into(),
            "TRUNCATE module_artifact_legacy_cas_credential_fence_plans, module_artifact_legacy_cas_credential_fence_receipts".into(),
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
