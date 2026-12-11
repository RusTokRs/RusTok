//! Permanent storage principal registrations and irreversible local retirement.
use crate::backend::SupportedBackend;
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE TABLE module_artifact_storage_principals (
    principal_id UUID NOT NULL CHECK (principal_id<>'00000000-0000-0000-0000-000000000000') PRIMARY KEY,
    drain_id UUID NOT NULL CHECK (drain_id<>'00000000-0000-0000-0000-000000000000'),
    plan_id UUID NOT NULL CHECK (plan_id<>'00000000-0000-0000-0000-000000000000'),
    identity_digest TEXT NOT NULL UNIQUE CHECK (identity_digest ~ '^sha256:[0-9a-f]{64}$'),
    purpose TEXT NOT NULL CHECK (purpose IN ('legacy','generation')),
    registrar_id UUID NOT NULL CHECK (registrar_id<>'00000000-0000-0000-0000-000000000000'),
    recorded_at TIMESTAMPTZ NOT NULL,
    UNIQUE (principal_id,drain_id,plan_id),
    FOREIGN KEY (drain_id,plan_id) REFERENCES module_artifact_legacy_cas_credential_fence_plans(drain_id,plan_id)
);
CREATE TABLE module_artifact_storage_principal_retirements (
    principal_id UUID NOT NULL CHECK (principal_id<>'00000000-0000-0000-0000-000000000000') PRIMARY KEY,
    drain_id UUID NOT NULL CHECK (drain_id<>'00000000-0000-0000-0000-000000000000'),
    plan_id UUID NOT NULL CHECK (plan_id<>'00000000-0000-0000-0000-000000000000'),
    operation_id UUID NOT NULL CHECK (operation_id<>'00000000-0000-0000-0000-000000000000') UNIQUE,
    actor_id UUID NOT NULL CHECK (actor_id<>'00000000-0000-0000-0000-000000000000'),
    recorded_at TIMESTAMPTZ NOT NULL,
    FOREIGN KEY (principal_id,drain_id,plan_id) REFERENCES module_artifact_storage_principals(principal_id,drain_id,plan_id)
);
CREATE FUNCTION module_storage_principal_guard() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$ BEGIN
    IF TG_OP<>'INSERT' THEN
        RAISE EXCEPTION 'storage principal history is permanent' USING ERRCODE='23514';
    END IF;
    IF current_setting('transaction_isolation')<>'read committed' THEN
        RAISE EXCEPTION 'storage principal registry requires read committed' USING ERRCODE='25001';
    END IF;
    IF row_security_active('module_artifact_storage_cutover'::regclass)
       OR row_security_active('module_artifact_legacy_cas_credential_fence_plans'::regclass)
       OR row_security_active('module_artifact_storage_principals'::regclass)
       OR row_security_active('module_artifact_storage_principal_retirements'::regclass) THEN
        RAISE EXCEPTION 'storage principal registry visibility incomplete' USING ERRCODE='42501';
    END IF;
    PERFORM 1 FROM module_artifact_storage_cutover WHERE state_id='current' AND ((phase='draining' AND revision=1) OR (phase='database_drained' AND revision=2))
    AND drain_id=NEW.drain_id AND drain_started_at<=NEW.recorded_at FOR UPDATE NOWAIT;
    IF NOT FOUND OR NOT EXISTS (SELECT 1 FROM module_artifact_legacy_cas_credential_fence_plans WHERE drain_id=NEW.drain_id AND plan_id=NEW.plan_id AND recorded_at<=NEW.recorded_at) THEN
        RAISE EXCEPTION 'storage principal requires current drain and plan' USING ERRCODE='23514';
    END IF;
    IF TG_TABLE_NAME='module_artifact_storage_principal_retirements' AND NOT EXISTS (SELECT 1 FROM module_artifact_storage_principals WHERE principal_id=NEW.principal_id AND drain_id=NEW.drain_id AND plan_id=NEW.plan_id AND recorded_at<=NEW.recorded_at) THEN
        RAISE EXCEPTION 'storage principal retirement requires exact registration' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_storage_principal_0_guard BEFORE INSERT OR UPDATE OR DELETE
ON module_artifact_storage_principals FOR EACH ROW EXECUTE FUNCTION module_storage_principal_guard();
CREATE TRIGGER module_storage_principal_0_truncate_guard BEFORE TRUNCATE
ON module_artifact_storage_principals FOR EACH STATEMENT EXECUTE FUNCTION module_storage_principal_guard();
CREATE TRIGGER module_storage_principal_1_guard BEFORE INSERT OR UPDATE OR DELETE
ON module_artifact_storage_principal_retirements FOR EACH ROW EXECUTE FUNCTION module_storage_principal_guard();
CREATE TRIGGER module_storage_principal_1_truncate_guard BEFORE TRUNCATE
ON module_artifact_storage_principal_retirements FOR EACH STATEMENT EXECUTE FUNCTION module_storage_principal_guard();
"#;

const SQLITE: &str = r#"
CREATE TABLE module_artifact_storage_principals (
    principal_id TEXT NOT NULL CHECK (typeof(principal_id)='text' AND length(principal_id)=36 AND principal_id<>'00000000-0000-0000-0000-000000000000' AND substr(principal_id,9,1)='-' AND substr(principal_id,14,1)='-' AND substr(principal_id,19,1)='-' AND substr(principal_id,24,1)='-' AND length(replace(principal_id,'-',''))=32 AND replace(principal_id,'-','') NOT GLOB '*[^0-9a-f]*') PRIMARY KEY,
    drain_id TEXT NOT NULL CHECK (typeof(drain_id)='text' AND length(drain_id)=36 AND drain_id<>'00000000-0000-0000-0000-000000000000' AND substr(drain_id,9,1)='-' AND substr(drain_id,14,1)='-' AND substr(drain_id,19,1)='-' AND substr(drain_id,24,1)='-' AND length(replace(drain_id,'-',''))=32 AND replace(drain_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    plan_id TEXT NOT NULL CHECK (typeof(plan_id)='text' AND length(plan_id)=36 AND plan_id<>'00000000-0000-0000-0000-000000000000' AND substr(plan_id,9,1)='-' AND substr(plan_id,14,1)='-' AND substr(plan_id,19,1)='-' AND substr(plan_id,24,1)='-' AND length(replace(plan_id,'-',''))=32 AND replace(plan_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    identity_digest TEXT NOT NULL UNIQUE CHECK (typeof(identity_digest)='text' AND length(identity_digest)=71 AND substr(identity_digest,1,7)='sha256:' AND substr(identity_digest,8) NOT GLOB '*[^0-9a-f]*'),
    purpose TEXT NOT NULL CHECK (purpose IN ('legacy','generation')),
    registrar_id TEXT NOT NULL CHECK (typeof(registrar_id)='text' AND length(registrar_id)=36 AND registrar_id<>'00000000-0000-0000-0000-000000000000' AND substr(registrar_id,9,1)='-' AND substr(registrar_id,14,1)='-' AND substr(registrar_id,19,1)='-' AND substr(registrar_id,24,1)='-' AND length(replace(registrar_id,'-',''))=32 AND replace(registrar_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    recorded_at TEXT NOT NULL,
    UNIQUE (principal_id,drain_id,plan_id),
    FOREIGN KEY (drain_id,plan_id) REFERENCES module_artifact_legacy_cas_credential_fence_plans(drain_id,plan_id)
);
CREATE TABLE module_artifact_storage_principal_retirements (
    principal_id TEXT NOT NULL CHECK (typeof(principal_id)='text' AND length(principal_id)=36 AND principal_id<>'00000000-0000-0000-0000-000000000000' AND substr(principal_id,9,1)='-' AND substr(principal_id,14,1)='-' AND substr(principal_id,19,1)='-' AND substr(principal_id,24,1)='-' AND length(replace(principal_id,'-',''))=32 AND replace(principal_id,'-','') NOT GLOB '*[^0-9a-f]*') PRIMARY KEY,
    drain_id TEXT NOT NULL CHECK (typeof(drain_id)='text' AND length(drain_id)=36 AND drain_id<>'00000000-0000-0000-0000-000000000000' AND substr(drain_id,9,1)='-' AND substr(drain_id,14,1)='-' AND substr(drain_id,19,1)='-' AND substr(drain_id,24,1)='-' AND length(replace(drain_id,'-',''))=32 AND replace(drain_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    plan_id TEXT NOT NULL CHECK (typeof(plan_id)='text' AND length(plan_id)=36 AND plan_id<>'00000000-0000-0000-0000-000000000000' AND substr(plan_id,9,1)='-' AND substr(plan_id,14,1)='-' AND substr(plan_id,19,1)='-' AND substr(plan_id,24,1)='-' AND length(replace(plan_id,'-',''))=32 AND replace(plan_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    operation_id TEXT NOT NULL CHECK (typeof(operation_id)='text' AND length(operation_id)=36 AND operation_id<>'00000000-0000-0000-0000-000000000000' AND substr(operation_id,9,1)='-' AND substr(operation_id,14,1)='-' AND substr(operation_id,19,1)='-' AND substr(operation_id,24,1)='-' AND length(replace(operation_id,'-',''))=32 AND replace(operation_id,'-','') NOT GLOB '*[^0-9a-f]*') UNIQUE,
    actor_id TEXT NOT NULL CHECK (typeof(actor_id)='text' AND length(actor_id)=36 AND actor_id<>'00000000-0000-0000-0000-000000000000' AND substr(actor_id,9,1)='-' AND substr(actor_id,14,1)='-' AND substr(actor_id,19,1)='-' AND substr(actor_id,24,1)='-' AND length(replace(actor_id,'-',''))=32 AND replace(actor_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    recorded_at TEXT NOT NULL,
    FOREIGN KEY (principal_id,drain_id,plan_id) REFERENCES module_artifact_storage_principals(principal_id,drain_id,plan_id)
);
CREATE TRIGGER module_storage_principal_register_guard BEFORE INSERT ON module_artifact_storage_principals
WHEN NOT EXISTS (SELECT 1 FROM module_artifact_storage_cutover WHERE state_id='current' AND ((phase='draining' AND revision=1) OR (phase='database_drained' AND revision=2))
    AND drain_id=NEW.drain_id AND drain_started_at<=NEW.recorded_at)
 OR NOT EXISTS (SELECT 1 FROM module_artifact_legacy_cas_credential_fence_plans WHERE drain_id=NEW.drain_id AND plan_id=NEW.plan_id AND recorded_at<=NEW.recorded_at)
 OR EXISTS (SELECT 1 FROM module_artifact_storage_principals WHERE principal_id=NEW.principal_id OR identity_digest=NEW.identity_digest)
BEGIN SELECT RAISE(ABORT,'storage principal requires current plan and new identity'); END;
CREATE TRIGGER module_storage_principal_retire_guard BEFORE INSERT ON module_artifact_storage_principal_retirements
WHEN NOT EXISTS (SELECT 1 FROM module_artifact_storage_cutover WHERE state_id='current' AND ((phase='draining' AND revision=1) OR (phase='database_drained' AND revision=2))
    AND drain_id=NEW.drain_id AND drain_started_at<=NEW.recorded_at)
 OR NOT EXISTS (SELECT 1 FROM module_artifact_legacy_cas_credential_fence_plans WHERE drain_id=NEW.drain_id AND plan_id=NEW.plan_id AND recorded_at<=NEW.recorded_at)
 OR EXISTS (SELECT 1 FROM module_artifact_storage_principal_retirements WHERE principal_id=NEW.principal_id OR operation_id=NEW.operation_id)
 OR NOT EXISTS (SELECT 1 FROM module_artifact_storage_principals WHERE principal_id=NEW.principal_id AND drain_id=NEW.drain_id AND plan_id=NEW.plan_id AND recorded_at<=NEW.recorded_at)
BEGIN SELECT RAISE(ABORT,'storage principal retirement requires exact registration'); END;
CREATE TRIGGER module_storage_principal_0_update_guard BEFORE UPDATE ON module_artifact_storage_principals
BEGIN SELECT RAISE(ABORT,'storage principal history is permanent'); END;
CREATE TRIGGER module_storage_principal_0_delete_guard BEFORE DELETE ON module_artifact_storage_principals
BEGIN SELECT RAISE(ABORT,'storage principal history is permanent'); END;
CREATE TRIGGER module_storage_principal_1_update_guard BEFORE UPDATE ON module_artifact_storage_principal_retirements
BEGIN SELECT RAISE(ABORT,'storage principal history is permanent'); END;
CREATE TRIGGER module_storage_principal_1_delete_guard BEFORE DELETE ON module_artifact_storage_principal_retirements
BEGIN SELECT RAISE(ABORT,'storage principal history is permanent'); END;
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
            "storage principal history cannot be removed safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        LegacyCredentialFencePlan, ModuleControlPlane, StoragePrincipalPurpose,
        StoragePrincipalRegistration, StoragePrincipalRetirement,
    };
    use sea_orm::Database;
    use uuid::Uuid;

    #[tokio::test]
    async fn registration_and_retirement_are_permanent_and_exact() {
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
        assert!(
            owner
                .register_storage_principal(principal.clone())
                .await
                .is_err()
        );
        owner.begin_drain(plan.drain_id).await.unwrap();
        assert!(
            owner
                .register_storage_principal(principal.clone())
                .await
                .is_err()
        );
        owner.declare_legacy_credential_fence(plan).await.unwrap();
        let registered = owner
            .register_storage_principal(principal.clone())
            .await
            .unwrap();
        assert_eq!(
            owner
                .register_storage_principal(principal.clone())
                .await
                .unwrap(),
            registered
        );
        let mut alias = principal.clone();
        alias.principal_id = Uuid::new_v4();
        assert!(owner.register_storage_principal(alias).await.is_err());
        let mut changed = principal.clone();
        changed.purpose = StoragePrincipalPurpose::Legacy;
        assert!(owner.register_storage_principal(changed).await.is_err());
        let retirement = StoragePrincipalRetirement {
            principal_id: principal.principal_id,
            drain_id: principal.drain_id,
            plan_id: principal.plan_id,
            operation_id: Uuid::new_v4(),
            actor_id: Uuid::new_v4(),
        };
        let receipt = owner
            .retire_storage_principal(retirement.clone())
            .await
            .unwrap();
        assert_eq!(
            owner
                .retire_storage_principal(retirement.clone())
                .await
                .unwrap(),
            receipt
        );
        let mut changed = retirement;
        changed.operation_id = Uuid::new_v4();
        assert!(owner.retire_storage_principal(changed).await.is_err());
        assert_eq!(
            owner
                .register_storage_principal(principal.clone())
                .await
                .unwrap(),
            registered
        );
        let current = owner
            .storage_principal(principal.principal_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(current.registration, registered);
        assert_eq!(current.retirement, Some(receipt));
        for sql in [
            "UPDATE module_artifact_storage_principals SET purpose='legacy'",
            "DELETE FROM module_artifact_storage_principals",
            "INSERT OR REPLACE INTO module_artifact_storage_principals SELECT * FROM module_artifact_storage_principals",
            "DELETE FROM module_artifact_storage_principal_retirements",
            "UPDATE module_artifact_storage_principal_retirements SET recorded_at=recorded_at",
            "INSERT OR REPLACE INTO module_artifact_storage_principal_retirements SELECT * FROM module_artifact_storage_principal_retirements",
        ] {
            assert!(
                db.execute_unprepared(sql).await.is_err(),
                "must reject {sql}"
            );
        }
        assert!(!owner.status().await.unwrap().credential_fence_attested);
    }
}
