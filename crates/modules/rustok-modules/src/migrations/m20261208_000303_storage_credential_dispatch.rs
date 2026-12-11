//! One-shot provider dispatch and local return observations; never credential material.
use crate::backend::SupportedBackend;
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE TABLE module_artifact_storage_credential_dispatches (
    issuance_id UUID NOT NULL CHECK (issuance_id<>'00000000-0000-0000-0000-000000000000') PRIMARY KEY,
    principal_id UUID NOT NULL CHECK (principal_id<>'00000000-0000-0000-0000-000000000000'),
    drain_id UUID NOT NULL CHECK (drain_id<>'00000000-0000-0000-0000-000000000000'),
    plan_id UUID NOT NULL CHECK (plan_id<>'00000000-0000-0000-0000-000000000000'),
    recorded_at TIMESTAMPTZ NOT NULL,
    UNIQUE (issuance_id,principal_id,drain_id,plan_id),
    FOREIGN KEY (issuance_id,principal_id,drain_id,plan_id)
        REFERENCES module_artifact_storage_credential_issuances(issuance_id,principal_id,drain_id,plan_id)
);
CREATE TABLE module_artifact_storage_credential_returns (
    issuance_id UUID NOT NULL CHECK (issuance_id<>'00000000-0000-0000-0000-000000000000') PRIMARY KEY,
    principal_id UUID NOT NULL CHECK (principal_id<>'00000000-0000-0000-0000-000000000000'),
    drain_id UUID NOT NULL CHECK (drain_id<>'00000000-0000-0000-0000-000000000000'),
    plan_id UUID NOT NULL CHECK (plan_id<>'00000000-0000-0000-0000-000000000000'),
    outcome TEXT NOT NULL CHECK (outcome IN ('response_admitted','response_discarded','uncertain')),
    recorded_at TIMESTAMPTZ NOT NULL,
    FOREIGN KEY (issuance_id,principal_id,drain_id,plan_id)
        REFERENCES module_artifact_storage_credential_dispatches(issuance_id,principal_id,drain_id,plan_id)
);
CREATE FUNCTION module_storage_credential_dispatch_guard() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$ BEGIN
    IF TG_OP<>'INSERT' THEN
        RAISE EXCEPTION 'storage credential dispatch history is permanent' USING ERRCODE='23514';
    END IF;
    IF current_setting('transaction_isolation')<>'read committed' THEN
        RAISE EXCEPTION 'storage credential dispatch requires read committed' USING ERRCODE='25001';
    END IF;
    IF row_security_active('module_artifact_storage_cutover'::regclass)
       OR row_security_active('module_artifact_storage_principals'::regclass)
       OR row_security_active('module_artifact_storage_principal_retirements'::regclass)
       OR row_security_active('module_artifact_storage_credential_issuances'::regclass)
       OR row_security_active('module_artifact_storage_credential_settlements'::regclass)
       OR row_security_active('module_artifact_storage_credential_dispatches'::regclass)
       OR row_security_active('module_artifact_storage_credential_returns'::regclass) THEN
        RAISE EXCEPTION 'storage credential dispatch visibility incomplete' USING ERRCODE='42501';
    END IF;
    PERFORM 1 FROM module_artifact_storage_cutover WHERE state_id='current' AND phase='database_drained' AND revision=2
    AND drain_id=NEW.drain_id AND database_drained_at<=NEW.recorded_at FOR UPDATE NOWAIT;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'storage credential dispatch requires current database drain' USING ERRCODE='23514';
    END IF;
    IF TG_TABLE_NAME='module_artifact_storage_credential_dispatches' THEN
        IF NOT EXISTS (SELECT 1 FROM module_artifact_storage_credential_issuances i WHERE i.issuance_id=NEW.issuance_id AND i.principal_id=NEW.principal_id AND i.drain_id=NEW.drain_id AND i.plan_id=NEW.plan_id AND i.recorded_at<=NEW.recorded_at)
 OR NOT (EXISTS (SELECT 1 FROM module_artifact_storage_principals p WHERE p.principal_id=NEW.principal_id
       AND p.drain_id=NEW.drain_id AND p.plan_id=NEW.plan_id AND p.purpose='generation')
 AND NOT EXISTS (SELECT 1 FROM module_artifact_storage_principal_retirements r WHERE r.principal_id=NEW.principal_id)
 AND NOT EXISTS (SELECT 1 FROM module_artifact_storage_credential_settlements s WHERE s.issuance_id=NEW.issuance_id)) THEN
            RAISE EXCEPTION 'storage credential dispatch is not admitted' USING ERRCODE='23514';
        END IF;
    ELSE
        IF NOT EXISTS (SELECT 1 FROM module_artifact_storage_credential_dispatches a WHERE a.issuance_id=NEW.issuance_id AND a.principal_id=NEW.principal_id AND a.drain_id=NEW.drain_id AND a.plan_id=NEW.plan_id AND a.recorded_at<=NEW.recorded_at)
 OR (NEW.outcome='response_admitted' AND NOT (EXISTS (SELECT 1 FROM module_artifact_storage_principals p WHERE p.principal_id=NEW.principal_id
       AND p.drain_id=NEW.drain_id AND p.plan_id=NEW.plan_id AND p.purpose='generation')
 AND NOT EXISTS (SELECT 1 FROM module_artifact_storage_principal_retirements r WHERE r.principal_id=NEW.principal_id)
 AND NOT EXISTS (SELECT 1 FROM module_artifact_storage_credential_settlements s WHERE s.issuance_id=NEW.issuance_id)))
 OR (NEW.outcome='response_discarded' AND (EXISTS (SELECT 1 FROM module_artifact_storage_principals p WHERE p.principal_id=NEW.principal_id
       AND p.drain_id=NEW.drain_id AND p.plan_id=NEW.plan_id AND p.purpose='generation')
 AND NOT EXISTS (SELECT 1 FROM module_artifact_storage_principal_retirements r WHERE r.principal_id=NEW.principal_id)
 AND NOT EXISTS (SELECT 1 FROM module_artifact_storage_credential_settlements s WHERE s.issuance_id=NEW.issuance_id))) THEN
            RAISE EXCEPTION 'storage credential return contradicts dispatch authority' USING ERRCODE='23514';
        END IF;
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_storage_dispatch_0_guard BEFORE INSERT OR UPDATE OR DELETE
ON module_artifact_storage_credential_dispatches FOR EACH ROW EXECUTE FUNCTION module_storage_credential_dispatch_guard();
CREATE TRIGGER module_storage_dispatch_0_truncate_guard BEFORE TRUNCATE
ON module_artifact_storage_credential_dispatches FOR EACH STATEMENT EXECUTE FUNCTION module_storage_credential_dispatch_guard();
CREATE TRIGGER module_storage_dispatch_1_guard BEFORE INSERT OR UPDATE OR DELETE
ON module_artifact_storage_credential_returns FOR EACH ROW EXECUTE FUNCTION module_storage_credential_dispatch_guard();
CREATE TRIGGER module_storage_dispatch_1_truncate_guard BEFORE TRUNCATE
ON module_artifact_storage_credential_returns FOR EACH STATEMENT EXECUTE FUNCTION module_storage_credential_dispatch_guard();
"#;

const SQLITE: &str = r#"
CREATE TABLE module_artifact_storage_credential_dispatches (
    issuance_id TEXT NOT NULL CHECK (typeof(issuance_id)='text' AND length(issuance_id)=36 AND issuance_id<>'00000000-0000-0000-0000-000000000000' AND substr(issuance_id,9,1)='-' AND substr(issuance_id,14,1)='-' AND substr(issuance_id,19,1)='-' AND substr(issuance_id,24,1)='-' AND length(replace(issuance_id,'-',''))=32 AND replace(issuance_id,'-','') NOT GLOB '*[^0-9a-f]*') PRIMARY KEY,
    principal_id TEXT NOT NULL CHECK (typeof(principal_id)='text' AND length(principal_id)=36 AND principal_id<>'00000000-0000-0000-0000-000000000000' AND substr(principal_id,9,1)='-' AND substr(principal_id,14,1)='-' AND substr(principal_id,19,1)='-' AND substr(principal_id,24,1)='-' AND length(replace(principal_id,'-',''))=32 AND replace(principal_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    drain_id TEXT NOT NULL CHECK (typeof(drain_id)='text' AND length(drain_id)=36 AND drain_id<>'00000000-0000-0000-0000-000000000000' AND substr(drain_id,9,1)='-' AND substr(drain_id,14,1)='-' AND substr(drain_id,19,1)='-' AND substr(drain_id,24,1)='-' AND length(replace(drain_id,'-',''))=32 AND replace(drain_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    plan_id TEXT NOT NULL CHECK (typeof(plan_id)='text' AND length(plan_id)=36 AND plan_id<>'00000000-0000-0000-0000-000000000000' AND substr(plan_id,9,1)='-' AND substr(plan_id,14,1)='-' AND substr(plan_id,19,1)='-' AND substr(plan_id,24,1)='-' AND length(replace(plan_id,'-',''))=32 AND replace(plan_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    recorded_at TEXT NOT NULL,
    UNIQUE (issuance_id,principal_id,drain_id,plan_id),
    FOREIGN KEY (issuance_id,principal_id,drain_id,plan_id)
        REFERENCES module_artifact_storage_credential_issuances(issuance_id,principal_id,drain_id,plan_id)
) WITHOUT ROWID;
CREATE TABLE module_artifact_storage_credential_returns (
    issuance_id TEXT NOT NULL CHECK (typeof(issuance_id)='text' AND length(issuance_id)=36 AND issuance_id<>'00000000-0000-0000-0000-000000000000' AND substr(issuance_id,9,1)='-' AND substr(issuance_id,14,1)='-' AND substr(issuance_id,19,1)='-' AND substr(issuance_id,24,1)='-' AND length(replace(issuance_id,'-',''))=32 AND replace(issuance_id,'-','') NOT GLOB '*[^0-9a-f]*') PRIMARY KEY,
    principal_id TEXT NOT NULL CHECK (typeof(principal_id)='text' AND length(principal_id)=36 AND principal_id<>'00000000-0000-0000-0000-000000000000' AND substr(principal_id,9,1)='-' AND substr(principal_id,14,1)='-' AND substr(principal_id,19,1)='-' AND substr(principal_id,24,1)='-' AND length(replace(principal_id,'-',''))=32 AND replace(principal_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    drain_id TEXT NOT NULL CHECK (typeof(drain_id)='text' AND length(drain_id)=36 AND drain_id<>'00000000-0000-0000-0000-000000000000' AND substr(drain_id,9,1)='-' AND substr(drain_id,14,1)='-' AND substr(drain_id,19,1)='-' AND substr(drain_id,24,1)='-' AND length(replace(drain_id,'-',''))=32 AND replace(drain_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    plan_id TEXT NOT NULL CHECK (typeof(plan_id)='text' AND length(plan_id)=36 AND plan_id<>'00000000-0000-0000-0000-000000000000' AND substr(plan_id,9,1)='-' AND substr(plan_id,14,1)='-' AND substr(plan_id,19,1)='-' AND substr(plan_id,24,1)='-' AND length(replace(plan_id,'-',''))=32 AND replace(plan_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    outcome TEXT NOT NULL CHECK (outcome IN ('response_admitted','response_discarded','uncertain')),
    recorded_at TEXT NOT NULL,
    FOREIGN KEY (issuance_id,principal_id,drain_id,plan_id)
        REFERENCES module_artifact_storage_credential_dispatches(issuance_id,principal_id,drain_id,plan_id)
) WITHOUT ROWID;
CREATE TRIGGER module_storage_dispatch_admit_guard BEFORE INSERT ON module_artifact_storage_credential_dispatches
WHEN NOT EXISTS (SELECT 1 FROM module_artifact_storage_cutover WHERE state_id='current' AND phase='database_drained' AND revision=2
    AND drain_id=NEW.drain_id AND database_drained_at<=NEW.recorded_at)
 OR EXISTS (SELECT 1 FROM module_artifact_storage_credential_dispatches WHERE issuance_id=NEW.issuance_id)
 OR NOT EXISTS (SELECT 1 FROM module_artifact_storage_credential_issuances i WHERE i.issuance_id=NEW.issuance_id AND i.principal_id=NEW.principal_id AND i.drain_id=NEW.drain_id AND i.plan_id=NEW.plan_id AND i.recorded_at<=NEW.recorded_at)
 OR NOT (EXISTS (SELECT 1 FROM module_artifact_storage_principals p WHERE p.principal_id=NEW.principal_id
       AND p.drain_id=NEW.drain_id AND p.plan_id=NEW.plan_id AND p.purpose='generation')
 AND NOT EXISTS (SELECT 1 FROM module_artifact_storage_principal_retirements r WHERE r.principal_id=NEW.principal_id)
 AND NOT EXISTS (SELECT 1 FROM module_artifact_storage_credential_settlements s WHERE s.issuance_id=NEW.issuance_id))
BEGIN SELECT RAISE(ABORT,'storage credential dispatch is not admitted'); END;
CREATE TRIGGER module_storage_dispatch_return_guard BEFORE INSERT ON module_artifact_storage_credential_returns
WHEN NOT EXISTS (SELECT 1 FROM module_artifact_storage_cutover WHERE state_id='current' AND phase='database_drained' AND revision=2
    AND drain_id=NEW.drain_id AND database_drained_at<=NEW.recorded_at)
 OR EXISTS (SELECT 1 FROM module_artifact_storage_credential_returns WHERE issuance_id=NEW.issuance_id)
 OR NOT EXISTS (SELECT 1 FROM module_artifact_storage_credential_dispatches a WHERE a.issuance_id=NEW.issuance_id AND a.principal_id=NEW.principal_id AND a.drain_id=NEW.drain_id AND a.plan_id=NEW.plan_id AND a.recorded_at<=NEW.recorded_at)
 OR (NEW.outcome='response_admitted' AND NOT (EXISTS (SELECT 1 FROM module_artifact_storage_principals p WHERE p.principal_id=NEW.principal_id
       AND p.drain_id=NEW.drain_id AND p.plan_id=NEW.plan_id AND p.purpose='generation')
 AND NOT EXISTS (SELECT 1 FROM module_artifact_storage_principal_retirements r WHERE r.principal_id=NEW.principal_id)
 AND NOT EXISTS (SELECT 1 FROM module_artifact_storage_credential_settlements s WHERE s.issuance_id=NEW.issuance_id)))
 OR (NEW.outcome='response_discarded' AND (EXISTS (SELECT 1 FROM module_artifact_storage_principals p WHERE p.principal_id=NEW.principal_id
       AND p.drain_id=NEW.drain_id AND p.plan_id=NEW.plan_id AND p.purpose='generation')
 AND NOT EXISTS (SELECT 1 FROM module_artifact_storage_principal_retirements r WHERE r.principal_id=NEW.principal_id)
 AND NOT EXISTS (SELECT 1 FROM module_artifact_storage_credential_settlements s WHERE s.issuance_id=NEW.issuance_id)))
BEGIN SELECT RAISE(ABORT,'storage credential return contradicts dispatch authority'); END;
CREATE TRIGGER module_storage_dispatch_0_update_guard BEFORE UPDATE ON module_artifact_storage_credential_dispatches
BEGIN SELECT RAISE(ABORT,'storage credential dispatch history is permanent'); END;
CREATE TRIGGER module_storage_dispatch_0_delete_guard BEFORE DELETE ON module_artifact_storage_credential_dispatches
BEGIN SELECT RAISE(ABORT,'storage credential dispatch history is permanent'); END;
CREATE TRIGGER module_storage_dispatch_1_update_guard BEFORE UPDATE ON module_artifact_storage_credential_returns
BEGIN SELECT RAISE(ABORT,'storage credential dispatch history is permanent'); END;
CREATE TRIGGER module_storage_dispatch_1_delete_guard BEFORE DELETE ON module_artifact_storage_credential_returns
BEGIN SELECT RAISE(ABORT,'storage credential dispatch history is permanent'); END;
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
            "storage credential dispatch history cannot be removed safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ArtifactStorageCutoverService, LegacyCredentialFenceAttestation, LegacyCredentialFencePlan,
        ModuleControlPlane, StorageCredentialDispatchOutcome, StorageCredentialIssuance,
        StorageCredentialProvider, StorageCredentialProviderError, StorageCredentialSettlement,
        StoragePrincipalPurpose, StoragePrincipalRegistration, StoragePrincipalRetirement,
    };
    use sea_orm::{Database, DatabaseConnection};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use uuid::Uuid;

    struct Provider {
        owner: ArtifactStorageCutoverService,
        calls: AtomicUsize,
        retire_during_call: bool,
        fail: bool,
    }

    #[async_trait::async_trait]
    impl StorageCredentialProvider for Provider {
        type Credential = String;

        async fn issue_once(
            &self,
            request: &StorageCredentialIssuance,
            identity_digest: &str,
        ) -> Result<Self::Credential, StorageCredentialProviderError> {
            assert_eq!(identity_digest, format!("sha256:{}", "b".repeat(64)));
            self.calls.fetch_add(1, Ordering::SeqCst);
            // The marker must already be committed and no DB lock may be held.
            let record = self
                .owner
                .storage_credential_dispatch(request.issuance_id)
                .await
                .unwrap()
                .unwrap();
            assert!(record.outcome.is_none());
            if self.retire_during_call {
                self.owner
                    .retire_storage_principal(StoragePrincipalRetirement {
                        principal_id: request.principal_id,
                        drain_id: request.drain_id,
                        plan_id: request.plan_id,
                        operation_id: Uuid::new_v4(),
                        actor_id: Uuid::new_v4(),
                    })
                    .await
                    .unwrap();
            }
            if self.fail {
                Err(StorageCredentialProviderError)
            } else {
                Ok("test-credential".into())
            }
        }
    }

    async fn fixture() -> (
        DatabaseConnection,
        ArtifactStorageCutoverService,
        StorageCredentialIssuance,
    ) {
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
        super::super::m20261208_000302_storage_credential_issuance::Migration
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
        owner.begin_drain(plan.drain_id).await.unwrap();
        owner
            .declare_legacy_credential_fence(plan.clone())
            .await
            .unwrap();
        let principal = StoragePrincipalRegistration {
            principal_id: Uuid::new_v4(),
            drain_id: plan.drain_id,
            plan_id: plan.plan_id,
            identity_digest: format!("sha256:{}", "b".repeat(64)),
            purpose: StoragePrincipalPurpose::Generation,
            registrar_id: Uuid::new_v4(),
        };
        owner
            .register_storage_principal(principal.clone())
            .await
            .unwrap();
        owner.confirm_database_drained(plan.drain_id).await.unwrap();
        owner
            .attest_legacy_credential_fence(LegacyCredentialFenceAttestation {
                plan: plan.clone(),
                evidence_id: Uuid::new_v4(),
                evidence_digest: format!("sha256:{}", "c".repeat(64)),
                attestor_id: Uuid::new_v4(),
            })
            .await
            .unwrap();
        let request = StorageCredentialIssuance {
            issuance_id: Uuid::new_v4(),
            principal_id: principal.principal_id,
            drain_id: plan.drain_id,
            plan_id: plan.plan_id,
            request_digest: format!("sha256:{}", "d".repeat(64)),
            issuer_id: Uuid::new_v4(),
        };
        (db, owner, request)
    }

    #[tokio::test]
    async fn broker_does_not_dispatch_twice_or_reuse_settled_receipt() {
        let (db, owner, request) = fixture().await;
        let provider = Provider {
            owner: owner.clone(),
            calls: AtomicUsize::new(0),
            retire_during_call: false,
            fail: false,
        };
        assert_eq!(
            owner
                .issue_storage_credential(request.clone(), &provider)
                .await
                .unwrap(),
            "test-credential"
        );
        assert!(
            owner
                .issue_storage_credential(request.clone(), &provider)
                .await
                .is_err()
        );
        let mut next = request.clone();
        next.issuance_id = Uuid::new_v4();
        assert!(
            owner
                .issue_storage_credential(next.clone(), &provider)
                .await
                .is_err()
        );
        assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            owner
                .storage_credential_dispatch(request.issuance_id)
                .await
                .unwrap()
                .unwrap()
                .outcome,
            Some(StorageCredentialDispatchOutcome::ResponseAdmitted)
        );
        for sql in [
            "UPDATE module_artifact_storage_credential_dispatches SET recorded_at=recorded_at",
            "DELETE FROM module_artifact_storage_credential_dispatches",
            "INSERT OR REPLACE INTO module_artifact_storage_credential_dispatches SELECT * FROM module_artifact_storage_credential_dispatches",
            "DELETE FROM module_artifact_storage_credential_returns",
            "INSERT OR REPLACE INTO module_artifact_storage_credential_returns SELECT * FROM module_artifact_storage_credential_returns",
        ] {
            assert!(
                db.execute_unprepared(sql).await.is_err(),
                "must reject {sql}"
            );
        }
        owner
            .settle_storage_credential_issuance(StorageCredentialSettlement {
                issuance: request.clone(),
                evidence_id: Uuid::new_v4(),
                evidence_digest: format!("sha256:{}", "e".repeat(64)),
                attestor_id: Uuid::new_v4(),
            })
            .await
            .unwrap();
        assert!(
            owner
                .issue_storage_credential(request, &provider)
                .await
                .is_err()
        );
        assert!(
            owner
                .issue_storage_credential(next, &provider)
                .await
                .is_ok()
        );
        assert_eq!(provider.calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn retirement_during_external_call_discards_response_and_preserves_hold() {
        let (_, owner, request) = fixture().await;
        let provider = Provider {
            owner: owner.clone(),
            calls: AtomicUsize::new(0),
            retire_during_call: true,
            fail: false,
        };
        assert!(
            owner
                .issue_storage_credential(request.clone(), &provider)
                .await
                .is_err()
        );
        assert_eq!(
            owner
                .storage_credential_dispatch(request.issuance_id)
                .await
                .unwrap()
                .unwrap()
                .outcome,
            Some(StorageCredentialDispatchOutcome::ResponseDiscarded)
        );
        assert!(
            owner
                .storage_credential_issuance(request.issuance_id)
                .await
                .unwrap()
                .unwrap()
                .settlement
                .is_none()
        );
        let mut next = request;
        next.issuance_id = Uuid::new_v4();
        assert!(
            owner
                .issue_storage_credential(next, &provider)
                .await
                .is_err()
        );
        assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn provider_failure_remains_uncertain_and_cannot_be_retried() {
        let (_, owner, request) = fixture().await;
        let provider = Provider {
            owner: owner.clone(),
            calls: AtomicUsize::new(0),
            retire_during_call: false,
            fail: true,
        };
        assert!(
            owner
                .issue_storage_credential(request.clone(), &provider)
                .await
                .is_err()
        );
        assert_eq!(
            owner
                .storage_credential_dispatch(request.issuance_id)
                .await
                .unwrap()
                .unwrap()
                .outcome,
            Some(StorageCredentialDispatchOutcome::Uncertain)
        );
        assert!(
            owner
                .issue_storage_credential(request.clone(), &provider)
                .await
                .is_err()
        );
        let mut next = request;
        next.issuance_id = Uuid::new_v4();
        assert!(
            owner
                .issue_storage_credential(next, &provider)
                .await
                .is_err()
        );
        assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn existing_reservation_is_not_a_dispatch_permit() {
        let (_, owner, request) = fixture().await;
        let provider = Provider {
            owner: owner.clone(),
            calls: AtomicUsize::new(0),
            retire_during_call: false,
            fail: false,
        };
        owner
            .reserve_storage_credential_issuance(request.clone())
            .await
            .unwrap();
        assert!(
            owner
                .issue_storage_credential(request.clone(), &provider)
                .await
                .is_err()
        );
        assert!(
            owner
                .storage_credential_dispatch(request.issuance_id)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
    }
}
