//! Permanent CAS cutover phase and database-side admission drain fence.
//! This migration does not start a drain or switch live storage composition.
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE TABLE module_artifact_storage_cutover (
    state_id TEXT PRIMARY KEY CHECK (state_id='current'),
    phase TEXT NOT NULL,
    revision BIGINT NOT NULL,
    drain_id UUID NULL CHECK (drain_id<>'00000000-0000-0000-0000-000000000000'),
    drain_started_at TIMESTAMPTZ NULL,
    database_drained_at TIMESTAMPTZ NULL,
    CHECK (
        (phase='legacy' AND revision=0 AND drain_id IS NULL
            AND drain_started_at IS NULL AND database_drained_at IS NULL)
        OR (phase='draining' AND revision=1 AND drain_id IS NOT NULL
            AND drain_started_at IS NOT NULL AND database_drained_at IS NULL)
        OR (phase='database_drained' AND revision=2 AND drain_id IS NOT NULL
            AND drain_started_at IS NOT NULL AND database_drained_at IS NOT NULL
            AND database_drained_at>=drain_started_at)
    )
);
INSERT INTO module_artifact_storage_cutover (state_id,phase,revision)
VALUES ('current','legacy',0);

CREATE FUNCTION module_artifact_storage_cutover_guard()
RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$ BEGIN
    IF TG_OP<>'UPDATE' THEN
        RAISE EXCEPTION 'CAS cutover authority is permanent' USING ERRCODE='23514';
    END IF;
    IF current_setting('transaction_isolation')<>'read committed' THEN
        RAISE EXCEPTION 'CAS cutover requires read committed' USING ERRCODE='25001';
    END IF;
    IF NEW.state_id IS DISTINCT FROM OLD.state_id THEN
        RAISE EXCEPTION 'CAS cutover identity is immutable' USING ERRCODE='23514';
    END IF;
    IF OLD.phase='legacy' AND NEW.phase='draining'
       AND OLD.revision=0 AND NEW.revision=1 THEN
        RETURN NEW;
    END IF;
    IF OLD.phase='draining' AND NEW.phase='database_drained'
       AND OLD.revision=1 AND NEW.revision=2
       AND NEW.drain_id IS NOT DISTINCT FROM OLD.drain_id
       AND NEW.drain_started_at IS NOT DISTINCT FROM OLD.drain_started_at THEN
        IF row_security_active('module_artifact_blob_publication_reservations'::regclass)
           OR row_security_active('module_artifact_blob_gc_candidates'::regclass)
           OR row_security_active('module_artifact_node_reconciliation_assignments'::regclass) THEN
            RAISE EXCEPTION 'CAS cutover drain visibility incomplete' USING ERRCODE='42501';
        END IF;
        IF EXISTS (SELECT 1 FROM module_artifact_blob_publication_reservations)
           OR EXISTS (SELECT 1 FROM module_artifact_blob_gc_candidates WHERE state='deleting')
           OR EXISTS (SELECT 1 FROM module_artifact_node_reconciliation_assignments
                      WHERE active_claim_id IS NOT NULL) THEN
            RAISE EXCEPTION 'CAS cutover has outstanding durable admissions' USING ERRCODE='23514';
        END IF;
        RETURN NEW;
    END IF;
    RAISE EXCEPTION 'CAS cutover phase must advance exactly once' USING ERRCODE='23514';
END $$;
CREATE TRIGGER module_artifact_storage_cutover_guard
BEFORE INSERT OR UPDATE OR DELETE ON module_artifact_storage_cutover
FOR EACH ROW EXECUTE FUNCTION module_artifact_storage_cutover_guard();
CREATE TRIGGER module_artifact_storage_cutover_truncate_guard
BEFORE TRUNCATE ON module_artifact_storage_cutover
FOR EACH STATEMENT EXECUTE FUNCTION module_artifact_storage_cutover_guard();

-- Shared lock lasts until the admitting transaction commits. The transition
-- locks only this row and does not acquire digest/assignment row locks.
-- NOWAIT avoids a lock-order inversion with owner operations already in flight.
CREATE FUNCTION module_artifact_storage_admission_guard()
RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$ DECLARE current_phase TEXT; BEGIN
    SELECT phase INTO current_phase FROM module_artifact_storage_cutover
    WHERE state_id='current' FOR SHARE NOWAIT;
    IF current_phase IS DISTINCT FROM 'legacy' THEN
        RAISE EXCEPTION 'CAS cutover admission is closed' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_artifact_storage_reservation_admission
BEFORE INSERT OR UPDATE ON module_artifact_blob_publication_reservations
FOR EACH ROW EXECUTE FUNCTION module_artifact_storage_admission_guard();
CREATE TRIGGER module_artifact_storage_gc_admission
BEFORE INSERT OR UPDATE ON module_artifact_blob_gc_candidates
FOR EACH ROW WHEN (NEW.state='deleting')
EXECUTE FUNCTION module_artifact_storage_admission_guard();
CREATE TRIGGER module_artifact_storage_node_binding_admission
BEFORE INSERT ON module_artifact_node_claim_payloads
FOR EACH ROW EXECUTE FUNCTION module_artifact_storage_admission_guard();
CREATE TRIGGER module_artifact_storage_node_insert_admission
BEFORE INSERT ON module_artifact_node_reconciliation_assignments
FOR EACH ROW WHEN (NEW.active_claim_id IS NOT NULL)
EXECUTE FUNCTION module_artifact_storage_admission_guard();
CREATE TRIGGER module_artifact_storage_node_update_admission
BEFORE UPDATE ON module_artifact_node_reconciliation_assignments
FOR EACH ROW WHEN (NEW.active_claim_id IS NOT NULL
    AND NEW.active_claim_id IS DISTINCT FROM OLD.active_claim_id)
EXECUTE FUNCTION module_artifact_storage_admission_guard();
"#;

const SQLITE: &str = r#"
CREATE TABLE module_artifact_storage_cutover (
    state_id TEXT PRIMARY KEY NOT NULL CHECK (state_id='current'),
    phase TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (typeof(revision)='integer'),
    drain_id TEXT NULL CHECK (drain_id IS NULL OR (
        length(drain_id)=36 AND drain_id<>'00000000-0000-0000-0000-000000000000'
        AND substr(drain_id,9,1)='-' AND substr(drain_id,14,1)='-'
        AND substr(drain_id,19,1)='-' AND substr(drain_id,24,1)='-'
        AND length(replace(drain_id,'-',''))=32
        AND replace(drain_id,'-','') NOT GLOB '*[^0-9a-f]*')),
    drain_started_at TEXT NULL,
    database_drained_at TEXT NULL,
    CHECK (
        (phase='legacy' AND revision=0 AND drain_id IS NULL
            AND drain_started_at IS NULL AND database_drained_at IS NULL)
        OR (phase='draining' AND revision=1 AND drain_id IS NOT NULL
            AND drain_started_at IS NOT NULL AND database_drained_at IS NULL)
        OR (phase='database_drained' AND revision=2 AND drain_id IS NOT NULL
            AND drain_started_at IS NOT NULL AND database_drained_at IS NOT NULL
            AND database_drained_at>=drain_started_at)
    )
);
INSERT INTO module_artifact_storage_cutover (state_id,phase,revision)
VALUES ('current','legacy',0);
CREATE TRIGGER module_artifact_storage_cutover_insert_guard
BEFORE INSERT ON module_artifact_storage_cutover
BEGIN SELECT RAISE(ABORT,'CAS cutover authority is permanent'); END;
CREATE TRIGGER module_artifact_storage_cutover_delete_guard
BEFORE DELETE ON module_artifact_storage_cutover
BEGIN SELECT RAISE(ABORT,'CAS cutover authority is permanent'); END;
CREATE TRIGGER module_artifact_storage_cutover_update_guard
BEFORE UPDATE ON module_artifact_storage_cutover
WHEN NEW.state_id IS NOT OLD.state_id OR NOT (
    (OLD.phase='legacy' AND NEW.phase='draining' AND OLD.revision=0 AND NEW.revision=1)
    OR (OLD.phase='draining' AND NEW.phase='database_drained'
        AND OLD.revision=1 AND NEW.revision=2
        AND NEW.drain_id IS OLD.drain_id AND NEW.drain_started_at IS OLD.drain_started_at
        AND NOT EXISTS (SELECT 1 FROM module_artifact_blob_publication_reservations)
        AND NOT EXISTS (SELECT 1 FROM module_artifact_blob_gc_candidates WHERE state='deleting')
        AND NOT EXISTS (SELECT 1 FROM module_artifact_node_reconciliation_assignments
                        WHERE active_claim_id IS NOT NULL))
)
BEGIN SELECT RAISE(ABORT,'CAS cutover phase is invalid or durable admissions remain'); END;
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
                    "LOCK TABLE module_artifact_blob_publication_reservations,
                                module_artifact_blob_gc_candidates,
                                module_artifact_node_reconciliation_assignments,
                                module_artifact_node_claim_payloads
                     IN SHARE ROW EXCLUSIVE MODE NOWAIT",
                )
                .await?;
                db.execute_unprepared(POSTGRES).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(SQLITE).await?;
                // Each new durable admission is rejected by the same
                // singleton predicate, including SQLite REPLACE inserts.
                for (name, table, event, predicate) in [
                    (
                        "reservation_insert",
                        "module_artifact_blob_publication_reservations",
                        "INSERT",
                        "1=1",
                    ),
                    (
                        "reservation_update",
                        "module_artifact_blob_publication_reservations",
                        "UPDATE",
                        "1=1",
                    ),
                    (
                        "gc_insert",
                        "module_artifact_blob_gc_candidates",
                        "INSERT",
                        "NEW.state='deleting'",
                    ),
                    (
                        "gc_update",
                        "module_artifact_blob_gc_candidates",
                        "UPDATE",
                        "NEW.state='deleting'",
                    ),
                    (
                        "node_binding_insert",
                        "module_artifact_node_claim_payloads",
                        "INSERT",
                        "1=1",
                    ),
                    (
                        "node_insert",
                        "module_artifact_node_reconciliation_assignments",
                        "INSERT",
                        "NEW.active_claim_id IS NOT NULL",
                    ),
                    (
                        "node_update",
                        "module_artifact_node_reconciliation_assignments",
                        "UPDATE",
                        "NEW.active_claim_id IS NOT NULL AND NEW.active_claim_id IS NOT OLD.active_claim_id",
                    ),
                ] {
                    db.execute_unprepared(&format!(
                        "CREATE TRIGGER module_artifact_storage_{name}_admission
                         BEFORE {event} ON {table}
                         WHEN ({predicate}) AND NOT EXISTS (
                            SELECT 1 FROM module_artifact_storage_cutover
                            WHERE state_id='current' AND phase='legacy')
                         BEGIN SELECT RAISE(ABORT,'CAS cutover admission is closed'); END"
                    ))
                    .await?;
                }
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "CAS cutover authority cannot be removed safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use sea_orm::{ConnectionTrait, Database, DbBackend, TransactionTrait};
    use sea_orm_migration::prelude::{MigrationTrait, SchemaManager};
    use uuid::Uuid;

    use super::Migration;

    #[tokio::test]
    async fn sqlite_active_assignment_cannot_be_replaced_during_drain() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE module_artifact_blob_publication_reservations(stage_id TEXT PRIMARY KEY);
             CREATE TABLE module_artifact_blob_gc_candidates(digest TEXT PRIMARY KEY,state TEXT NOT NULL);
             CREATE TABLE module_artifact_node_claim_payloads(claim_id TEXT PRIMARY KEY);
             CREATE TABLE module_artifact_node_reconciliation_assignments(
                 assignment_id TEXT PRIMARY KEY,active_claim_id TEXT NULL,heartbeat_count INTEGER NOT NULL);
             INSERT INTO module_artifact_node_reconciliation_assignments VALUES ('existing','old',0)",
        ).await.unwrap();
        Migration.up(&SchemaManager::new(&db)).await.unwrap();
        let id = Uuid::new_v4();
        db.execute_unprepared(&format!(
            "UPDATE module_artifact_storage_cutover SET phase='draining',revision=1,
             drain_id='{id}',drain_started_at='2026-12-08T12:00:00.000+00:00'",
        ))
        .await
        .unwrap();
        for sql in [
            "UPDATE module_artifact_node_reconciliation_assignments SET active_claim_id='replacement'",
            "INSERT INTO module_artifact_node_reconciliation_assignments VALUES ('other','new',0)",
            "INSERT OR REPLACE INTO module_artifact_node_reconciliation_assignments VALUES ('existing','old',0)",
            "INSERT INTO module_artifact_node_claim_payloads VALUES ('new')",
            "UPDATE module_artifact_storage_cutover SET phase='database_drained',revision=2,database_drained_at=drain_started_at",
        ] {
            assert!(
                db.execute_unprepared(sql).await.is_err(),
                "must reject {sql}"
            );
        }
        db.execute_unprepared(
            "UPDATE module_artifact_node_reconciliation_assignments SET heartbeat_count=heartbeat_count+1;
             UPDATE module_artifact_node_reconciliation_assignments SET active_claim_id=NULL;
             UPDATE module_artifact_storage_cutover SET phase='database_drained',revision=2,database_drained_at=drain_started_at",
        ).await.unwrap();
        assert!(
            db.execute_unprepared(
                "UPDATE module_artifact_node_reconciliation_assignments SET active_claim_id='late'",
            )
            .await
            .is_err()
        );
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_drain_waits_for_admission_and_preserves_outstanding_claims() {
        use std::time::Duration;

        let db = Database::connect(std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        let schema = format!("cas_cutover_{}", Uuid::new_v4().simple());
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
                 assignment_id UUID PRIMARY KEY,active_claim_id UUID NULL,heartbeat_count BIGINT NOT NULL);
             INSERT INTO module_artifact_blob_gc_candidates VALUES ('fixture','marked')",
        ).await.unwrap();
        Migration.up(&SchemaManager::new(&setup)).await.unwrap();
        setup.commit().await.unwrap();

        let admission = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        admission
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        let stage_id = Uuid::new_v4();
        let assignment_id = Uuid::new_v4();
        let claim_id = Uuid::new_v4();
        admission.execute_unprepared(&format!(
            "INSERT INTO module_artifact_blob_publication_reservations VALUES ('{stage_id}');
             INSERT INTO module_artifact_node_reconciliation_assignments VALUES ('{assignment_id}','{claim_id}',0);
             INSERT INTO module_artifact_node_claim_payloads VALUES ('{claim_id}')",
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

        // Existing work can settle, but neither a lease replacement nor
        // another durable admission can enter after the phase commit.
        for sql in [
            format!("INSERT INTO module_artifact_blob_publication_reservations VALUES ('{}')", Uuid::new_v4()),
            "UPDATE module_artifact_blob_gc_candidates SET state='deleting' WHERE digest='fixture'".into(),
            format!("UPDATE module_artifact_node_reconciliation_assignments SET active_claim_id='{}' WHERE assignment_id='{assignment_id}'", Uuid::new_v4()),
            format!("INSERT INTO module_artifact_node_claim_payloads VALUES ('{}')", Uuid::new_v4()),
            "UPDATE module_artifact_storage_cutover SET phase='database_drained',revision=2,database_drained_at=clock_timestamp()".into(),
        ] {
            let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
            tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}")).await.unwrap();
            assert!(tx.execute_unprepared(&sql).await.is_err(), "must reject {sql}");
            tx.rollback().await.unwrap();
        }
        let settlement = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        settlement
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        settlement.execute_unprepared(
            "UPDATE module_artifact_node_reconciliation_assignments SET heartbeat_count=heartbeat_count+1;
             DELETE FROM module_artifact_blob_publication_reservations",
        ).await.unwrap();
        settlement.commit().await.unwrap();

        let blocked = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        blocked
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        assert!(blocked.execute_unprepared(
            "UPDATE module_artifact_storage_cutover SET phase='database_drained',revision=2,database_drained_at=clock_timestamp()",
        ).await.is_err(), "active node claim still blocks confirmation");
        blocked.rollback().await.unwrap();

        let final_tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        final_tx
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        final_tx.execute_unprepared(
            "UPDATE module_artifact_node_reconciliation_assignments SET active_claim_id=NULL;
             UPDATE module_artifact_storage_cutover SET phase='database_drained',revision=2,database_drained_at=clock_timestamp()",
        ).await.unwrap();
        final_tx.commit().await.unwrap();
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }
}
