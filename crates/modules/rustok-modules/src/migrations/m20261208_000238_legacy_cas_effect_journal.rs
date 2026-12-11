//! Register each owner-composed legacy published-key external effect before dispatch.
use crate::backend::SupportedBackend;
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE TABLE module_artifact_legacy_cas_effects (
    effect_id UUID PRIMARY KEY CHECK (effect_id<>'00000000-0000-0000-0000-000000000000'),
    kind TEXT NOT NULL CHECK (kind IN ('put','delete')),
    digest TEXT NOT NULL CHECK (digest ~ '^sha256:[0-9a-f]{64}$'),
    storage_key TEXT NOT NULL CHECK (storage_key='module-artifact/objects/platform/sha256/'
        ||substr(digest,8,2)||'/'||substr(digest,10,2)||'/'||substr(digest,8)),
    admission_revision BIGINT NOT NULL CHECK (admission_revision=0),
    started_at TIMESTAMPTZ NOT NULL,
    returned_at TIMESTAMPTZ NULL CHECK (returned_at>=started_at),
    outcome TEXT NULL,
    CHECK ((returned_at IS NULL AND outcome IS NULL) OR
      (returned_at IS NOT NULL AND outcome IS NOT NULL AND
        (outcome='success' OR (kind='put' AND outcome IN ('already_exists','precondition'))
         OR (kind='delete' AND outcome='not_found'))))
);
CREATE INDEX module_legacy_cas_unresolved ON module_artifact_legacy_cas_effects(effect_id)
WHERE returned_at IS NULL;
CREATE FUNCTION module_legacy_cas_effect_guard() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
    IF TG_OP='INSERT' THEN
        IF NEW.returned_at IS NULL AND NEW.outcome IS NULL THEN RETURN NEW; END IF;
    ELSIF TG_OP='UPDATE' THEN
        IF ROW(NEW.effect_id,NEW.kind,NEW.digest,NEW.storage_key,NEW.admission_revision,NEW.started_at)
           IS NOT DISTINCT FROM ROW(OLD.effect_id,OLD.kind,OLD.digest,OLD.storage_key,OLD.admission_revision,OLD.started_at)
           AND OLD.returned_at IS NULL AND NEW.returned_at IS NOT NULL THEN
            RETURN NEW;
        END IF;
    END IF;
    RAISE EXCEPTION 'legacy CAS effect identity and returned evidence are permanent' USING ERRCODE='23514';
END $$;
CREATE TRIGGER module_legacy_cas_effect_guard BEFORE INSERT OR UPDATE OR DELETE
ON module_artifact_legacy_cas_effects FOR EACH ROW EXECUTE FUNCTION module_legacy_cas_effect_guard();
CREATE TRIGGER module_legacy_cas_effect_truncate_guard BEFORE TRUNCATE
ON module_artifact_legacy_cas_effects FOR EACH STATEMENT EXECUTE FUNCTION module_legacy_cas_effect_guard();
CREATE TRIGGER module_legacy_cas_effect_admission BEFORE INSERT
ON module_artifact_legacy_cas_effects FOR EACH ROW EXECUTE FUNCTION module_artifact_storage_admission_guard();

CREATE FUNCTION module_legacy_cas_effect_drain_guard() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$ BEGIN
    IF row_security_active('module_artifact_legacy_cas_effects'::regclass) THEN
        RAISE EXCEPTION 'legacy CAS effect visibility incomplete' USING ERRCODE='42501';
    END IF;
    IF EXISTS (SELECT 1 FROM module_artifact_legacy_cas_effects WHERE returned_at IS NULL) THEN
        RAISE EXCEPTION 'legacy CAS has unresolved external effects' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_legacy_cas_effect_drain_guard BEFORE UPDATE
ON module_artifact_storage_cutover FOR EACH ROW
WHEN (NEW.phase='database_drained') EXECUTE FUNCTION module_legacy_cas_effect_drain_guard();
"#;

const SQLITE: &str = r#"
CREATE TABLE module_artifact_legacy_cas_effects (
    effect_id TEXT PRIMARY KEY NOT NULL CHECK (
        length(effect_id)=36 AND effect_id<>'00000000-0000-0000-0000-000000000000'
        AND substr(effect_id,9,1)='-' AND substr(effect_id,14,1)='-'
        AND substr(effect_id,19,1)='-' AND substr(effect_id,24,1)='-'
        AND length(replace(effect_id,'-',''))=32 AND replace(effect_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    kind TEXT NOT NULL CHECK (kind IN ('put','delete')),
    digest TEXT NOT NULL CHECK (length(digest)=71 AND substr(digest,1,7)='sha256:'
        AND substr(digest,8) NOT GLOB '*[^0-9a-f]*'),
    storage_key TEXT NOT NULL CHECK (storage_key='module-artifact/objects/platform/sha256/'
        ||substr(digest,8,2)||'/'||substr(digest,10,2)||'/'||substr(digest,8)),
    admission_revision INTEGER NOT NULL CHECK (typeof(admission_revision)='integer' AND admission_revision=0),
    started_at TEXT NOT NULL,
    returned_at TEXT NULL CHECK (returned_at>=started_at),
    outcome TEXT NULL,
    CHECK ((returned_at IS NULL AND outcome IS NULL) OR
      (returned_at IS NOT NULL AND outcome IS NOT NULL AND
        (outcome='success' OR (kind='put' AND outcome IN ('already_exists','precondition'))
         OR (kind='delete' AND outcome='not_found'))))
);
CREATE INDEX module_legacy_cas_unresolved ON module_artifact_legacy_cas_effects(effect_id)
WHERE returned_at IS NULL;
CREATE TRIGGER module_legacy_cas_effect_insert_guard BEFORE INSERT ON module_artifact_legacy_cas_effects
WHEN NEW.returned_at IS NOT NULL OR NEW.outcome IS NOT NULL
 OR EXISTS (SELECT 1 FROM module_artifact_legacy_cas_effects WHERE effect_id=NEW.effect_id)
 OR NOT EXISTS (SELECT 1 FROM module_artifact_storage_cutover WHERE state_id='current' AND phase='legacy')
BEGIN SELECT RAISE(ABORT,'legacy CAS effect admission is closed or identity is invalid'); END;
CREATE TRIGGER module_legacy_cas_effect_update_guard BEFORE UPDATE ON module_artifact_legacy_cas_effects
WHEN NEW.effect_id IS NOT OLD.effect_id OR NEW.kind IS NOT OLD.kind OR NEW.digest IS NOT OLD.digest
 OR NEW.storage_key IS NOT OLD.storage_key OR NEW.admission_revision IS NOT OLD.admission_revision
 OR NEW.started_at IS NOT OLD.started_at OR OLD.returned_at IS NOT NULL OR NEW.returned_at IS NULL OR NEW.outcome IS NULL
BEGIN SELECT RAISE(ABORT,'legacy CAS effect identity and returned evidence are permanent'); END;
CREATE TRIGGER module_legacy_cas_effect_delete_guard BEFORE DELETE ON module_artifact_legacy_cas_effects
BEGIN SELECT RAISE(ABORT,'legacy CAS effect evidence is permanent'); END;
CREATE TRIGGER module_legacy_cas_effect_drain_guard BEFORE UPDATE ON module_artifact_storage_cutover
WHEN NEW.phase='database_drained'
 AND EXISTS (SELECT 1 FROM module_artifact_legacy_cas_effects WHERE returned_at IS NULL)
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
            "legacy CAS effect evidence cannot be removed safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::Migration;
    use sea_orm::{ConnectionTrait, Database, DbBackend, TransactionTrait};
    use sea_orm_migration::prelude::{MigrationTrait, SchemaManager};
    use uuid::Uuid;

    #[tokio::test]
    #[ignore = "requires RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_legacy_effect_admission_fences_drain_and_unknown_effect_blocks_confirmation()
    {
        use std::time::Duration;

        let db = Database::connect(std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        let schema = format!("legacy_cas_effect_{}", Uuid::new_v4().simple());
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
        Migration.up(&manager).await.unwrap();
        crate::migrations::m20261208_000239_legacy_cas_worker_identity::Migration
            .up(&manager)
            .await
            .unwrap();
        setup.commit().await.unwrap();

        let effect_id = Uuid::new_v4();
        let worker_id = Uuid::new_v4();
        let digest = format!("sha256:{}", "a".repeat(64));
        let key = format!(
            "module-artifact/objects/platform/sha256/aa/aa/{}",
            &digest[7..]
        );
        // Reject unbound, unknown and mismatched-epoch inserts even while legacy is open.
        for sql in [
            format!("INSERT INTO module_artifact_legacy_cas_workers (worker_instance_id,admission_revision,registered_at)
                VALUES ('{}',1,clock_timestamp())", Uuid::new_v4()),
            format!("INSERT INTO module_artifact_legacy_cas_effects
                (effect_id,kind,digest,storage_key,admission_revision,started_at)
                VALUES ('{}','put','{digest}','{key}',0,clock_timestamp())", Uuid::new_v4()),
            format!("INSERT INTO module_artifact_legacy_cas_effects
                (effect_id,kind,digest,storage_key,admission_revision,started_at,worker_instance_id)
                VALUES ('{}','put','{digest}','{key}',0,clock_timestamp(),'{worker_id}')", Uuid::new_v4()),
        ] {
            let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
            tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}")).await.unwrap();
            assert!(tx.execute_unprepared(&sql).await.is_err(), "must reject {sql}");
            tx.rollback().await.unwrap();
        }
        let admission = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        admission
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        admission.execute_unprepared(&format!(
            "INSERT INTO module_artifact_legacy_cas_workers (worker_instance_id,admission_revision,registered_at)
             VALUES ('{worker_id}',0,clock_timestamp());
             INSERT INTO module_artifact_legacy_cas_effects
             (effect_id,kind,digest,storage_key,admission_revision,started_at,worker_instance_id)
             VALUES ('{effect_id}','put','{digest}','{key}',0,clock_timestamp(),'{worker_id}')",
        )).await.unwrap();

        let worker_db = db.clone();
        let worker_schema = schema.clone();
        let drain_id = Uuid::new_v4();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let mut drain = tokio::spawn(async move {
            let tx = crate::backend::begin_fenced_transaction(&worker_db)
                .await
                .unwrap();
            tx.execute_unprepared(&format!("SET LOCAL search_path TO {worker_schema}"))
                .await
                .unwrap();
            ready_tx.send(()).unwrap();
            tx.execute_unprepared(&format!(
                "UPDATE module_artifact_storage_cutover SET phase='draining',revision=1,
                 drain_id='{drain_id}',drain_started_at=clock_timestamp() WHERE state_id='current'",
            ))
            .await
            .unwrap();
            tx.commit().await.unwrap();
        });
        ready_rx.await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(150), &mut drain)
                .await
                .is_err()
        );
        admission.commit().await.unwrap();
        drain.await.unwrap();

        for sql in [
            format!("INSERT INTO module_artifact_legacy_cas_effects
                (effect_id,kind,digest,storage_key,admission_revision,started_at,worker_instance_id)
                VALUES ('{}','delete','{digest}','{key}',0,clock_timestamp(),'{worker_id}')", Uuid::new_v4()),
            format!("INSERT INTO module_artifact_legacy_cas_workers (worker_instance_id,admission_revision,registered_at)
                VALUES ('{}',0,clock_timestamp())", Uuid::new_v4()),
            "UPDATE module_artifact_legacy_cas_workers SET admission_revision=1".into(),
            "DELETE FROM module_artifact_legacy_cas_workers".into(),
            "TRUNCATE module_artifact_legacy_cas_workers".into(),
            "UPDATE module_artifact_legacy_cas_effects SET worker_instance_id=NULL,returned_at=clock_timestamp(),outcome='success'".into(),
            "UPDATE module_artifact_storage_cutover SET phase='database_drained',revision=2,database_drained_at=clock_timestamp()".into(),
            "DELETE FROM module_artifact_legacy_cas_effects".into(),
            "TRUNCATE module_artifact_legacy_cas_effects".into(),
        ] {
            let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
            tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}")).await.unwrap();
            assert!(tx.execute_unprepared(&sql).await.is_err(), "must reject {sql}");
            tx.rollback().await.unwrap();
        }

        // A terminal response to the original dispatch may still settle
        // during drain. It is not a new effect or lease replacement.
        let settled = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        settled
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        settled.execute_unprepared(&format!(
            "UPDATE module_artifact_legacy_cas_effects
             SET returned_at=clock_timestamp(),outcome='success' WHERE effect_id='{effect_id}';
             UPDATE module_artifact_storage_cutover SET phase='database_drained',revision=2,database_drained_at=clock_timestamp()",
        )).await.unwrap();
        settled.commit().await.unwrap();
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }
}
