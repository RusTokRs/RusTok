//! Permanent storage credential issuance reservations and no-live-credential evidence.
use crate::backend::SupportedBackend;
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE TABLE module_artifact_storage_credential_issuances (
    issuance_id UUID NOT NULL CHECK (issuance_id<>'00000000-0000-0000-0000-000000000000') PRIMARY KEY,
    principal_id UUID NOT NULL CHECK (principal_id<>'00000000-0000-0000-0000-000000000000'),
    drain_id UUID NOT NULL CHECK (drain_id<>'00000000-0000-0000-0000-000000000000'),
    plan_id UUID NOT NULL CHECK (plan_id<>'00000000-0000-0000-0000-000000000000'),
    request_digest TEXT NOT NULL CHECK (request_digest ~ '^sha256:[0-9a-f]{64}$'),
    issuer_id UUID NOT NULL CHECK (issuer_id<>'00000000-0000-0000-0000-000000000000'),
    recorded_at TIMESTAMPTZ NOT NULL,
    UNIQUE (issuance_id,principal_id,drain_id,plan_id),
    FOREIGN KEY (principal_id,drain_id,plan_id) REFERENCES module_artifact_storage_principals(principal_id,drain_id,plan_id)
);
CREATE INDEX module_storage_issuance_principal_idx ON module_artifact_storage_credential_issuances(principal_id);
CREATE TABLE module_artifact_storage_credential_settlements (
    issuance_id UUID NOT NULL CHECK (issuance_id<>'00000000-0000-0000-0000-000000000000') PRIMARY KEY,
    principal_id UUID NOT NULL CHECK (principal_id<>'00000000-0000-0000-0000-000000000000'),
    drain_id UUID NOT NULL CHECK (drain_id<>'00000000-0000-0000-0000-000000000000'),
    plan_id UUID NOT NULL CHECK (plan_id<>'00000000-0000-0000-0000-000000000000'),
    evidence_id UUID NOT NULL CHECK (evidence_id<>'00000000-0000-0000-0000-000000000000') UNIQUE,
    evidence_digest TEXT NOT NULL CHECK (evidence_digest ~ '^sha256:[0-9a-f]{64}$') UNIQUE,
    attestor_id UUID NOT NULL CHECK (attestor_id<>'00000000-0000-0000-0000-000000000000'),
    recorded_at TIMESTAMPTZ NOT NULL,
    FOREIGN KEY (issuance_id,principal_id,drain_id,plan_id)
        REFERENCES module_artifact_storage_credential_issuances(issuance_id,principal_id,drain_id,plan_id)
);
CREATE FUNCTION module_storage_issuance_guard() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$ BEGIN
    IF TG_OP<>'INSERT' THEN
        RAISE EXCEPTION 'storage credential issuance history is permanent' USING ERRCODE='23514';
    END IF;
    IF current_setting('transaction_isolation')<>'read committed' THEN
        RAISE EXCEPTION 'storage credential issuance requires read committed' USING ERRCODE='25001';
    END IF;
    IF row_security_active('module_artifact_storage_cutover'::regclass)
       OR row_security_active('module_artifact_storage_principals'::regclass)
       OR row_security_active('module_artifact_storage_principal_retirements'::regclass)
       OR row_security_active('module_artifact_legacy_cas_credential_fence_receipts'::regclass)
       OR row_security_active('module_artifact_storage_credential_issuances'::regclass)
       OR row_security_active('module_artifact_storage_credential_settlements'::regclass) THEN
        RAISE EXCEPTION 'storage credential issuance visibility incomplete' USING ERRCODE='42501';
    END IF;
    PERFORM 1 FROM module_artifact_storage_cutover WHERE state_id='current' AND phase='database_drained' AND revision=2
    AND drain_id=NEW.drain_id AND database_drained_at<=NEW.recorded_at FOR UPDATE NOWAIT;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'storage credential issuance requires current database drain' USING ERRCODE='23514';
    END IF;
    IF TG_TABLE_NAME='module_artifact_storage_credential_issuances' THEN
        IF NOT EXISTS (SELECT 1 FROM module_artifact_storage_principals p
        WHERE p.principal_id=NEW.principal_id AND p.drain_id=NEW.drain_id
          AND p.plan_id=NEW.plan_id AND p.purpose='generation' AND p.recorded_at<=NEW.recorded_at)
 OR EXISTS (SELECT 1 FROM module_artifact_storage_principal_retirements r WHERE r.principal_id=NEW.principal_id)
 OR NOT EXISTS (SELECT 1 FROM module_artifact_legacy_cas_credential_fence_receipts f WHERE f.drain_id=NEW.drain_id
        AND f.plan_id=NEW.plan_id AND f.recorded_at<=NEW.recorded_at)
 OR EXISTS (SELECT 1 FROM module_artifact_storage_credential_issuances i WHERE i.principal_id=NEW.principal_id
        AND NOT EXISTS (SELECT 1 FROM module_artifact_storage_credential_settlements s WHERE s.issuance_id=i.issuance_id)) THEN
            RAISE EXCEPTION 'storage credential issuance is not admitted' USING ERRCODE='23514';
        END IF;
    ELSE
        IF NOT EXISTS (SELECT 1 FROM module_artifact_storage_credential_issuances i WHERE i.issuance_id=NEW.issuance_id
        AND i.principal_id=NEW.principal_id AND i.drain_id=NEW.drain_id
        AND i.plan_id=NEW.plan_id AND i.recorded_at<=NEW.recorded_at
        AND i.request_digest<>NEW.evidence_digest AND i.issuer_id<>NEW.attestor_id) THEN
            RAISE EXCEPTION 'storage credential settlement requires exact issuance and independent evidence' USING ERRCODE='23514';
        END IF;
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_storage_issuance_0_guard BEFORE INSERT OR UPDATE OR DELETE
ON module_artifact_storage_credential_issuances FOR EACH ROW EXECUTE FUNCTION module_storage_issuance_guard();
CREATE TRIGGER module_storage_issuance_0_truncate_guard BEFORE TRUNCATE
ON module_artifact_storage_credential_issuances FOR EACH STATEMENT EXECUTE FUNCTION module_storage_issuance_guard();
CREATE TRIGGER module_storage_issuance_1_guard BEFORE INSERT OR UPDATE OR DELETE
ON module_artifact_storage_credential_settlements FOR EACH ROW EXECUTE FUNCTION module_storage_issuance_guard();
CREATE TRIGGER module_storage_issuance_1_truncate_guard BEFORE TRUNCATE
ON module_artifact_storage_credential_settlements FOR EACH STATEMENT EXECUTE FUNCTION module_storage_issuance_guard();
"#;

const SQLITE: &str = r#"
CREATE TABLE module_artifact_storage_credential_issuances (
    issuance_id TEXT NOT NULL CHECK (typeof(issuance_id)='text' AND length(issuance_id)=36 AND issuance_id<>'00000000-0000-0000-0000-000000000000' AND substr(issuance_id,9,1)='-' AND substr(issuance_id,14,1)='-' AND substr(issuance_id,19,1)='-' AND substr(issuance_id,24,1)='-' AND length(replace(issuance_id,'-',''))=32 AND replace(issuance_id,'-','') NOT GLOB '*[^0-9a-f]*') PRIMARY KEY,
    principal_id TEXT NOT NULL CHECK (typeof(principal_id)='text' AND length(principal_id)=36 AND principal_id<>'00000000-0000-0000-0000-000000000000' AND substr(principal_id,9,1)='-' AND substr(principal_id,14,1)='-' AND substr(principal_id,19,1)='-' AND substr(principal_id,24,1)='-' AND length(replace(principal_id,'-',''))=32 AND replace(principal_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    drain_id TEXT NOT NULL CHECK (typeof(drain_id)='text' AND length(drain_id)=36 AND drain_id<>'00000000-0000-0000-0000-000000000000' AND substr(drain_id,9,1)='-' AND substr(drain_id,14,1)='-' AND substr(drain_id,19,1)='-' AND substr(drain_id,24,1)='-' AND length(replace(drain_id,'-',''))=32 AND replace(drain_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    plan_id TEXT NOT NULL CHECK (typeof(plan_id)='text' AND length(plan_id)=36 AND plan_id<>'00000000-0000-0000-0000-000000000000' AND substr(plan_id,9,1)='-' AND substr(plan_id,14,1)='-' AND substr(plan_id,19,1)='-' AND substr(plan_id,24,1)='-' AND length(replace(plan_id,'-',''))=32 AND replace(plan_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    request_digest TEXT NOT NULL CHECK (typeof(request_digest)='text' AND length(request_digest)=71 AND substr(request_digest,1,7)='sha256:' AND substr(request_digest,8) NOT GLOB '*[^0-9a-f]*'),
    issuer_id TEXT NOT NULL CHECK (typeof(issuer_id)='text' AND length(issuer_id)=36 AND issuer_id<>'00000000-0000-0000-0000-000000000000' AND substr(issuer_id,9,1)='-' AND substr(issuer_id,14,1)='-' AND substr(issuer_id,19,1)='-' AND substr(issuer_id,24,1)='-' AND length(replace(issuer_id,'-',''))=32 AND replace(issuer_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    recorded_at TEXT NOT NULL,
    UNIQUE (issuance_id,principal_id,drain_id,plan_id),
    FOREIGN KEY (principal_id,drain_id,plan_id) REFERENCES module_artifact_storage_principals(principal_id,drain_id,plan_id)
) WITHOUT ROWID;
CREATE INDEX module_storage_issuance_principal_idx ON module_artifact_storage_credential_issuances(principal_id);
CREATE TABLE module_artifact_storage_credential_settlements (
    issuance_id TEXT NOT NULL CHECK (typeof(issuance_id)='text' AND length(issuance_id)=36 AND issuance_id<>'00000000-0000-0000-0000-000000000000' AND substr(issuance_id,9,1)='-' AND substr(issuance_id,14,1)='-' AND substr(issuance_id,19,1)='-' AND substr(issuance_id,24,1)='-' AND length(replace(issuance_id,'-',''))=32 AND replace(issuance_id,'-','') NOT GLOB '*[^0-9a-f]*') PRIMARY KEY,
    principal_id TEXT NOT NULL CHECK (typeof(principal_id)='text' AND length(principal_id)=36 AND principal_id<>'00000000-0000-0000-0000-000000000000' AND substr(principal_id,9,1)='-' AND substr(principal_id,14,1)='-' AND substr(principal_id,19,1)='-' AND substr(principal_id,24,1)='-' AND length(replace(principal_id,'-',''))=32 AND replace(principal_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    drain_id TEXT NOT NULL CHECK (typeof(drain_id)='text' AND length(drain_id)=36 AND drain_id<>'00000000-0000-0000-0000-000000000000' AND substr(drain_id,9,1)='-' AND substr(drain_id,14,1)='-' AND substr(drain_id,19,1)='-' AND substr(drain_id,24,1)='-' AND length(replace(drain_id,'-',''))=32 AND replace(drain_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    plan_id TEXT NOT NULL CHECK (typeof(plan_id)='text' AND length(plan_id)=36 AND plan_id<>'00000000-0000-0000-0000-000000000000' AND substr(plan_id,9,1)='-' AND substr(plan_id,14,1)='-' AND substr(plan_id,19,1)='-' AND substr(plan_id,24,1)='-' AND length(replace(plan_id,'-',''))=32 AND replace(plan_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    evidence_id TEXT NOT NULL CHECK (typeof(evidence_id)='text' AND length(evidence_id)=36 AND evidence_id<>'00000000-0000-0000-0000-000000000000' AND substr(evidence_id,9,1)='-' AND substr(evidence_id,14,1)='-' AND substr(evidence_id,19,1)='-' AND substr(evidence_id,24,1)='-' AND length(replace(evidence_id,'-',''))=32 AND replace(evidence_id,'-','') NOT GLOB '*[^0-9a-f]*') UNIQUE,
    evidence_digest TEXT NOT NULL CHECK (typeof(evidence_digest)='text' AND length(evidence_digest)=71 AND substr(evidence_digest,1,7)='sha256:' AND substr(evidence_digest,8) NOT GLOB '*[^0-9a-f]*') UNIQUE,
    attestor_id TEXT NOT NULL CHECK (typeof(attestor_id)='text' AND length(attestor_id)=36 AND attestor_id<>'00000000-0000-0000-0000-000000000000' AND substr(attestor_id,9,1)='-' AND substr(attestor_id,14,1)='-' AND substr(attestor_id,19,1)='-' AND substr(attestor_id,24,1)='-' AND length(replace(attestor_id,'-',''))=32 AND replace(attestor_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    recorded_at TEXT NOT NULL,
    FOREIGN KEY (issuance_id,principal_id,drain_id,plan_id)
        REFERENCES module_artifact_storage_credential_issuances(issuance_id,principal_id,drain_id,plan_id)
) WITHOUT ROWID;
CREATE TRIGGER module_storage_issuance_register_guard BEFORE INSERT ON module_artifact_storage_credential_issuances
WHEN NOT EXISTS (SELECT 1 FROM module_artifact_storage_cutover WHERE state_id='current' AND phase='database_drained' AND revision=2
    AND drain_id=NEW.drain_id AND database_drained_at<=NEW.recorded_at)
 OR EXISTS (SELECT 1 FROM module_artifact_storage_credential_issuances WHERE issuance_id=NEW.issuance_id)
 OR NOT EXISTS (SELECT 1 FROM module_artifact_storage_principals p
        WHERE p.principal_id=NEW.principal_id AND p.drain_id=NEW.drain_id
          AND p.plan_id=NEW.plan_id AND p.purpose='generation' AND p.recorded_at<=NEW.recorded_at)
 OR EXISTS (SELECT 1 FROM module_artifact_storage_principal_retirements r WHERE r.principal_id=NEW.principal_id)
 OR NOT EXISTS (SELECT 1 FROM module_artifact_legacy_cas_credential_fence_receipts f WHERE f.drain_id=NEW.drain_id
        AND f.plan_id=NEW.plan_id AND f.recorded_at<=NEW.recorded_at)
 OR EXISTS (SELECT 1 FROM module_artifact_storage_credential_issuances i WHERE i.principal_id=NEW.principal_id
        AND NOT EXISTS (SELECT 1 FROM module_artifact_storage_credential_settlements s WHERE s.issuance_id=i.issuance_id))
BEGIN SELECT RAISE(ABORT,'storage credential issuance is not admitted'); END;
CREATE TRIGGER module_storage_issuance_settle_guard BEFORE INSERT ON module_artifact_storage_credential_settlements
WHEN NOT EXISTS (SELECT 1 FROM module_artifact_storage_cutover WHERE state_id='current' AND phase='database_drained' AND revision=2
    AND drain_id=NEW.drain_id AND database_drained_at<=NEW.recorded_at)
 OR EXISTS (SELECT 1 FROM module_artifact_storage_credential_settlements WHERE issuance_id=NEW.issuance_id
    OR evidence_id=NEW.evidence_id OR evidence_digest=NEW.evidence_digest)
 OR NOT EXISTS (SELECT 1 FROM module_artifact_storage_credential_issuances i WHERE i.issuance_id=NEW.issuance_id
        AND i.principal_id=NEW.principal_id AND i.drain_id=NEW.drain_id
        AND i.plan_id=NEW.plan_id AND i.recorded_at<=NEW.recorded_at
        AND i.request_digest<>NEW.evidence_digest AND i.issuer_id<>NEW.attestor_id)
BEGIN SELECT RAISE(ABORT,'storage credential settlement requires exact issuance and independent evidence'); END;
CREATE TRIGGER module_storage_issuance_0_update_guard BEFORE UPDATE ON module_artifact_storage_credential_issuances
BEGIN SELECT RAISE(ABORT,'storage credential issuance history is permanent'); END;
CREATE TRIGGER module_storage_issuance_0_delete_guard BEFORE DELETE ON module_artifact_storage_credential_issuances
BEGIN SELECT RAISE(ABORT,'storage credential issuance history is permanent'); END;
CREATE TRIGGER module_storage_issuance_1_update_guard BEFORE UPDATE ON module_artifact_storage_credential_settlements
BEGIN SELECT RAISE(ABORT,'storage credential issuance history is permanent'); END;
CREATE TRIGGER module_storage_issuance_1_delete_guard BEFORE DELETE ON module_artifact_storage_credential_settlements
BEGIN SELECT RAISE(ABORT,'storage credential issuance history is permanent'); END;
-- SQLite REPLACE can implicitly delete a row on rowid conflict even when all
-- declared identity keys differ and recursive triggers are disabled.
CREATE TRIGGER module_storage_principal_0_rowid_guard BEFORE INSERT ON module_artifact_storage_principals
WHEN EXISTS (SELECT 1 FROM module_artifact_storage_principals WHERE rowid=NEW.rowid)
BEGIN SELECT RAISE(ABORT,'storage principal rowid replacement is forbidden'); END;
CREATE TRIGGER module_storage_principal_1_rowid_guard BEFORE INSERT ON module_artifact_storage_principal_retirements
WHEN EXISTS (SELECT 1 FROM module_artifact_storage_principal_retirements WHERE rowid=NEW.rowid)
BEGIN SELECT RAISE(ABORT,'storage principal rowid replacement is forbidden'); END;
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
            "storage credential issuance history cannot be removed safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        LegacyCredentialFenceAttestation, LegacyCredentialFencePlan, ModuleControlPlane,
        StorageCredentialIssuance, StorageCredentialSettlement, StoragePrincipalPurpose,
        StoragePrincipalRegistration, StoragePrincipalRetirement,
    };
    use sea_orm::Database;
    use uuid::Uuid;

    #[tokio::test]
    async fn issuance_replay_retirement_and_uncertain_effects_fail_closed() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE module_artifact_blob_publication_reservations(stage_id TEXT PRIMARY KEY);
             CREATE TABLE module_artifact_blob_gc_candidates(digest TEXT PRIMARY KEY,state TEXT NOT NULL);
             CREATE TABLE module_artifact_node_claim_payloads(claim_id TEXT PRIMARY KEY);
             CREATE TABLE module_artifact_node_reconciliation_assignments(
                 assignment_id TEXT PRIMARY KEY,active_claim_id TEXT NULL)",
        ).await.unwrap();
        let manager = SchemaManager::new(&db);
        super::super::m20261208_000237_artifact_storage_cutover_drain::Migration
            .up(&manager)
            .await
            .unwrap();
        super::super::m20261208_000238_legacy_cas_effect_journal::Migration
            .up(&manager)
            .await
            .unwrap();
        super::super::m20261208_000239_legacy_cas_worker_identity::Migration
            .up(&manager)
            .await
            .unwrap();
        super::super::m20261208_000240_legacy_cas_reconciliation::Migration
            .up(&manager)
            .await
            .unwrap();
        super::super::m20261208_000241_legacy_cas_worker_shutdown::Migration
            .up(&manager)
            .await
            .unwrap();
        super::super::m20261208_000242_legacy_cas_credential_fence::Migration
            .up(&manager)
            .await
            .unwrap();
        super::super::m20261208_000301_storage_principal_registry::Migration
            .up(&manager)
            .await
            .unwrap();
        Migration.up(&manager).await.unwrap();
        let owner = ModuleControlPlane::new(db.clone()).artifact_storage_cutover();
        let plan = LegacyCredentialFencePlan {
            drain_id: Uuid::new_v4(),
            plan_id: Uuid::new_v4(),
            manifest_digest: format!("sha256:{}", "a".repeat(64)),
            planner_id: Uuid::new_v4(),
        };
        let principal = StoragePrincipalRegistration {
            principal_id: Uuid::new_v4(),
            drain_id: plan.drain_id,
            plan_id: plan.plan_id,
            identity_digest: format!("sha256:{}", "b".repeat(64)),
            purpose: StoragePrincipalPurpose::Generation,
            registrar_id: Uuid::new_v4(),
        };
        let command = StorageCredentialIssuance {
            issuance_id: Uuid::new_v4(),
            principal_id: principal.principal_id,
            drain_id: plan.drain_id,
            plan_id: plan.plan_id,
            request_digest: format!("sha256:{}", "c".repeat(64)),
            issuer_id: Uuid::new_v4(),
        };
        assert!(
            owner
                .reserve_storage_credential_issuance(command.clone())
                .await
                .is_err()
        );
        owner.begin_drain(plan.drain_id).await.unwrap();
        owner
            .declare_legacy_credential_fence(plan.clone())
            .await
            .unwrap();
        owner
            .register_storage_principal(principal.clone())
            .await
            .unwrap();
        assert!(
            owner
                .reserve_storage_credential_issuance(command.clone())
                .await
                .is_err()
        );
        owner.confirm_database_drained(plan.drain_id).await.unwrap();
        assert!(
            owner
                .reserve_storage_credential_issuance(command.clone())
                .await
                .is_err()
        );
        owner
            .attest_legacy_credential_fence(LegacyCredentialFenceAttestation {
                plan: plan.clone(),
                evidence_id: Uuid::new_v4(),
                evidence_digest: format!("sha256:{}", "d".repeat(64)),
                attestor_id: Uuid::new_v4(),
            })
            .await
            .unwrap();
        let mut legacy = principal.clone();
        legacy.principal_id = Uuid::new_v4();
        legacy.identity_digest = format!("sha256:{}", "e".repeat(64));
        legacy.purpose = StoragePrincipalPurpose::Legacy;
        owner
            .register_storage_principal(legacy.clone())
            .await
            .unwrap();
        let mut legacy_issue = command.clone();
        legacy_issue.principal_id = legacy.principal_id;
        assert!(
            owner
                .reserve_storage_credential_issuance(legacy_issue)
                .await
                .is_err()
        );
        let first = owner
            .reserve_storage_credential_issuance(command.clone())
            .await
            .unwrap();
        assert_eq!(first.issuance, command);
        assert!(
            owner
                .reserve_storage_credential_issuance(command.clone())
                .await
                .is_err()
        );
        let mut next = command.clone();
        next.issuance_id = Uuid::new_v4();
        assert!(
            owner
                .reserve_storage_credential_issuance(next.clone())
                .await
                .is_err()
        );
        let mut proof = StorageCredentialSettlement {
            issuance: command.clone(),
            evidence_id: Uuid::new_v4(),
            evidence_digest: format!("sha256:{}", "f".repeat(64)),
            attestor_id: command.issuer_id,
        };
        assert!(
            owner
                .settle_storage_credential_issuance(proof.clone())
                .await
                .is_err()
        );
        proof.attestor_id = Uuid::new_v4();
        let receipt = owner
            .settle_storage_credential_issuance(proof.clone())
            .await
            .unwrap();
        assert_eq!(
            owner
                .settle_storage_credential_issuance(proof)
                .await
                .unwrap(),
            receipt
        );
        assert!(
            owner
                .reserve_storage_credential_issuance(command.clone())
                .await
                .is_err()
        );
        let next_receipt = owner
            .reserve_storage_credential_issuance(next.clone())
            .await
            .unwrap();
        owner
            .retire_storage_principal(StoragePrincipalRetirement {
                principal_id: principal.principal_id,
                drain_id: plan.drain_id,
                plan_id: plan.plan_id,
                operation_id: Uuid::new_v4(),
                actor_id: Uuid::new_v4(),
            })
            .await
            .unwrap();
        let state = owner
            .storage_credential_issuance(next.issuance_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(state.reservation, next_receipt);
        assert!(state.settlement.is_none());
        owner
            .settle_storage_credential_issuance(StorageCredentialSettlement {
                issuance: next.clone(),
                evidence_id: Uuid::new_v4(),
                evidence_digest: format!("sha256:{}", "1".repeat(64)),
                attestor_id: Uuid::new_v4(),
            })
            .await
            .unwrap();
        next.issuance_id = Uuid::new_v4();
        assert!(
            owner
                .reserve_storage_credential_issuance(next)
                .await
                .is_err()
        );
        for sql in [
            "UPDATE module_artifact_storage_credential_issuances SET recorded_at=recorded_at",
            "DELETE FROM module_artifact_storage_credential_issuances",
            "INSERT OR REPLACE INTO module_artifact_storage_credential_issuances SELECT * FROM module_artifact_storage_credential_issuances",
            "DELETE FROM module_artifact_storage_credential_settlements",
            "UPDATE module_artifact_storage_credential_settlements SET recorded_at=recorded_at",
            "INSERT OR REPLACE INTO module_artifact_storage_credential_settlements SELECT * FROM module_artifact_storage_credential_settlements",
        ] {
            assert!(
                db.execute_unprepared(sql).await.is_err(),
                "must reject {sql}"
            );
        }
        // The old tables have implicit rowids; a replacement must not erase
        // a different registered principal or retirement.
        assert!(
            db.execute_unprepared(&format!(
                "INSERT OR REPLACE INTO module_artifact_storage_principals
             (rowid,principal_id,drain_id,plan_id,identity_digest,purpose,registrar_id,recorded_at)
             SELECT rowid,'{}',drain_id,plan_id,'sha256:{}','generation',registrar_id,recorded_at
             FROM module_artifact_storage_principals WHERE principal_id='{}'",
                Uuid::new_v4(),
                "9".repeat(64),
                principal.principal_id,
            ))
            .await
            .is_err()
        );
        assert!(
            db.execute_unprepared(&format!(
                "INSERT OR REPLACE INTO module_artifact_storage_principal_retirements
             (rowid,principal_id,drain_id,plan_id,operation_id,actor_id,recorded_at)
             SELECT rowid,'{}',drain_id,plan_id,'{}',actor_id,recorded_at
             FROM module_artifact_storage_principal_retirements WHERE principal_id='{}'",
                legacy.principal_id,
                Uuid::new_v4(),
                principal.principal_id,
            ))
            .await
            .is_err()
        );
        assert!(
            owner
                .storage_principal(principal.principal_id)
                .await
                .unwrap()
                .unwrap()
                .retirement
                .is_some()
        );
    }
}
