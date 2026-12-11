//! Bind new legacy CAS effects to a permanent worker instance and admission epoch.
//! Existing unattributed receipts remain evidence, never manufactured worker identities.
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE TABLE module_artifact_legacy_cas_workers (
    worker_instance_id UUID PRIMARY KEY CHECK (worker_instance_id<>'00000000-0000-0000-0000-000000000000'),
    admission_revision BIGINT NOT NULL CHECK (admission_revision=0),
    registered_at TIMESTAMPTZ NOT NULL
);
ALTER TABLE module_artifact_legacy_cas_effects
    ADD COLUMN worker_instance_id UUID NULL REFERENCES module_artifact_legacy_cas_workers(worker_instance_id);

CREATE FUNCTION module_legacy_cas_worker_epoch_guard() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$
DECLARE current_revision BIGINT;
BEGIN
    IF current_setting('transaction_isolation')<>'read committed' THEN
        RAISE EXCEPTION 'legacy CAS worker admission requires read committed' USING ERRCODE='25001';
    END IF;
    IF row_security_active('module_artifact_storage_cutover'::regclass)
       OR row_security_active('module_artifact_legacy_cas_workers'::regclass) THEN
        RAISE EXCEPTION 'legacy CAS worker authority visibility incomplete' USING ERRCODE='42501';
    END IF;
    SELECT revision INTO current_revision FROM module_artifact_storage_cutover
    WHERE state_id='current' AND phase='legacy' FOR SHARE NOWAIT;
    IF current_revision IS NULL OR current_revision IS DISTINCT FROM NEW.admission_revision THEN
        RAISE EXCEPTION 'legacy CAS worker epoch is not current' USING ERRCODE='23514';
    END IF;
    IF TG_TABLE_NAME='module_artifact_legacy_cas_effects' THEN
        IF NOT EXISTS (SELECT 1 FROM module_artifact_legacy_cas_workers
            WHERE worker_instance_id=NEW.worker_instance_id
              AND admission_revision=NEW.admission_revision) THEN
            RAISE EXCEPTION 'legacy CAS effect requires a registered worker epoch' USING ERRCODE='23514';
        END IF;
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_legacy_cas_worker_admission BEFORE INSERT
ON module_artifact_legacy_cas_workers FOR EACH ROW EXECUTE FUNCTION module_legacy_cas_worker_epoch_guard();

DROP TRIGGER module_legacy_cas_effect_admission ON module_artifact_legacy_cas_effects;
CREATE TRIGGER module_legacy_cas_effect_admission BEFORE INSERT
ON module_artifact_legacy_cas_effects FOR EACH ROW EXECUTE FUNCTION module_legacy_cas_worker_epoch_guard();

CREATE FUNCTION module_legacy_cas_worker_permanent() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
    RAISE EXCEPTION 'legacy CAS worker registration is permanent' USING ERRCODE='23514';
END $$;
CREATE TRIGGER module_legacy_cas_worker_permanent BEFORE UPDATE OR DELETE
ON module_artifact_legacy_cas_workers FOR EACH ROW EXECUTE FUNCTION module_legacy_cas_worker_permanent();
CREATE TRIGGER module_legacy_cas_worker_truncate_guard BEFORE TRUNCATE
ON module_artifact_legacy_cas_workers FOR EACH STATEMENT EXECUTE FUNCTION module_legacy_cas_worker_permanent();

CREATE FUNCTION module_legacy_cas_effect_worker_immutable() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
    IF NEW.worker_instance_id IS DISTINCT FROM OLD.worker_instance_id THEN
        RAISE EXCEPTION 'legacy CAS effect worker identity is immutable' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_legacy_cas_effect_worker_immutable BEFORE UPDATE
ON module_artifact_legacy_cas_effects FOR EACH ROW EXECUTE FUNCTION module_legacy_cas_effect_worker_immutable();
"#;

const SQLITE: &str = r#"
CREATE TABLE module_artifact_legacy_cas_workers (
    worker_instance_id TEXT PRIMARY KEY NOT NULL CHECK (
        length(worker_instance_id)=36 AND worker_instance_id<>'00000000-0000-0000-0000-000000000000'
        AND substr(worker_instance_id,9,1)='-' AND substr(worker_instance_id,14,1)='-'
        AND substr(worker_instance_id,19,1)='-' AND substr(worker_instance_id,24,1)='-'
        AND length(replace(worker_instance_id,'-',''))=32
        AND replace(worker_instance_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    admission_revision INTEGER NOT NULL CHECK (typeof(admission_revision)='integer' AND admission_revision=0),
    registered_at TEXT NOT NULL
);
ALTER TABLE module_artifact_legacy_cas_effects ADD COLUMN worker_instance_id TEXT
    REFERENCES module_artifact_legacy_cas_workers(worker_instance_id);

CREATE TRIGGER module_legacy_cas_worker_insert_guard BEFORE INSERT ON module_artifact_legacy_cas_workers
WHEN EXISTS (SELECT 1 FROM module_artifact_legacy_cas_workers WHERE worker_instance_id=NEW.worker_instance_id)
 OR NOT EXISTS (SELECT 1 FROM module_artifact_storage_cutover
    WHERE state_id='current' AND phase='legacy' AND revision=NEW.admission_revision)
BEGIN SELECT RAISE(ABORT,'legacy CAS worker identity already registered or epoch closed'); END;
CREATE TRIGGER module_legacy_cas_worker_update_guard BEFORE UPDATE ON module_artifact_legacy_cas_workers
BEGIN SELECT RAISE(ABORT,'legacy CAS worker registration is permanent'); END;
CREATE TRIGGER module_legacy_cas_worker_delete_guard BEFORE DELETE ON module_artifact_legacy_cas_workers
BEGIN SELECT RAISE(ABORT,'legacy CAS worker registration is permanent'); END;

CREATE TRIGGER module_legacy_cas_effect_worker_admission BEFORE INSERT ON module_artifact_legacy_cas_effects
WHEN NOT EXISTS (SELECT 1 FROM module_artifact_legacy_cas_workers
    WHERE worker_instance_id=NEW.worker_instance_id AND admission_revision=NEW.admission_revision)
 OR NOT EXISTS (SELECT 1 FROM module_artifact_storage_cutover
    WHERE state_id='current' AND phase='legacy' AND revision=NEW.admission_revision)
BEGIN SELECT RAISE(ABORT,'legacy CAS effect requires a current registered worker epoch'); END;
CREATE TRIGGER module_legacy_cas_effect_worker_immutable BEFORE UPDATE ON module_artifact_legacy_cas_effects
WHEN NEW.worker_instance_id IS NOT OLD.worker_instance_id
BEGIN SELECT RAISE(ABORT,'legacy CAS effect worker identity is immutable'); END;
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
                db.execute_unprepared(
                    "LOCK TABLE module_artifact_legacy_cas_effects IN ACCESS EXCLUSIVE MODE NOWAIT",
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
            "legacy CAS worker attribution cannot be removed safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use sea_orm::{ConnectionTrait, Database, Statement};
    use sea_orm_migration::prelude::{MigrationTrait, SchemaManager};
    use uuid::Uuid;

    use super::Migration;
    use crate::{
        ModuleControlPlane,
        storage_cutover::{LegacyCasEffectKind, LegacyCasEffectOutcome},
    };

    #[tokio::test]
    async fn sqlite_worker_registration_preserves_historical_effects_and_fences_old_permits() {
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

        let historical = Uuid::new_v4();
        let digest = format!("sha256:{}", "a".repeat(64));
        let key = format!(
            "module-artifact/objects/platform/sha256/aa/aa/{}",
            &digest[7..]
        );
        db.execute_unprepared(&format!(
            "INSERT INTO module_artifact_legacy_cas_effects
             (effect_id,kind,digest,storage_key,admission_revision,started_at)
             VALUES ('{historical}','put','{digest}','{key}',0,'2026-12-08T00:00:00.000+00:00')",
        ))
        .await
        .unwrap();
        Migration.up(&manager).await.unwrap();
        crate::migrations::m20261208_000240_legacy_cas_reconciliation::Migration
            .up(&manager)
            .await
            .unwrap();
        crate::migrations::m20261208_000241_legacy_cas_worker_shutdown::Migration
            .up(&manager)
            .await
            .unwrap();
        crate::migrations::m20261208_000242_legacy_cas_credential_fence::Migration
            .up(&manager)
            .await
            .unwrap();

        let row = db
            .query_one_raw(Statement::from_string(
                db.get_database_backend(),
                "SELECT worker_instance_id,returned_at FROM module_artifact_legacy_cas_effects",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            row.try_get::<Option<String>>("", "worker_instance_id")
                .unwrap(),
            None
        );
        assert_eq!(
            row.try_get::<Option<String>>("", "returned_at").unwrap(),
            None
        );

        let owner = ModuleControlPlane::new(db.clone());
        let writer = owner.artifact_storage_cutover();
        let effect = writer
            .admit_legacy_effect(LegacyCasEffectKind::Put, &digest, &key)
            .await
            .unwrap();
        let foreign = writer
            .admit_legacy_effect(LegacyCasEffectKind::Delete, &digest, &key)
            .await
            .unwrap();
        let other = ModuleControlPlane::new(db.clone()).artifact_storage_cutover();
        assert!(
            other
                .record_legacy_effect_returned(foreign, LegacyCasEffectOutcome::Success)
                .await
                .is_err()
        );
        assert_eq!(writer.status().await.unwrap().unresolved_legacy_effects, 3);

        assert!(db.execute_unprepared(
            "UPDATE module_artifact_legacy_cas_effects
             SET worker_instance_id=(SELECT worker_instance_id FROM module_artifact_legacy_cas_workers),
                 returned_at=started_at,outcome='success' WHERE worker_instance_id IS NULL",
        ).await.is_err(), "historical effects cannot acquire fabricated worker attribution");

        let drain_id = Uuid::new_v4();
        writer.begin_drain(drain_id).await.unwrap();
        assert!(
            writer
                .admit_legacy_effect(LegacyCasEffectKind::Delete, &digest, &key)
                .await
                .is_err()
        );
        assert!(
            other
                .admit_legacy_effect(LegacyCasEffectKind::Put, &digest, &key)
                .await
                .is_err()
        );
        owner
            .clone()
            .artifact_storage_cutover()
            .record_legacy_effect_returned(effect, LegacyCasEffectOutcome::Success)
            .await
            .unwrap();
        assert_eq!(writer.status().await.unwrap().unresolved_legacy_effects, 2);
        assert!(writer.confirm_database_drained(drain_id).await.is_err());
    }
}
