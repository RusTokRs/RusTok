//! Retain the original claim in the completed owner row; never synthesize history.
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let backend = SupportedBackend::new(manager.get_database_backend())?;
        let db = manager.get_connection();
        let invalid_insert =
            "NEW.status<>'queued' OR NEW.revision<>1 OR NEW.settled_claim_id IS NOT NULL";
        let invalid_update = |difference: &str| {
            let immutable_request = ["request", "request_hash", "created_at"]
                .map(|column| format!("OLD.{column} {difference} NEW.{column}"))
                .join(" OR ");
            let immutable_terminal = [
                "settled_claim_id",
                "revision",
                "result",
                "result_hash",
                "claimed_at",
                "completed_at",
            ]
            .map(|column| format!("OLD.{column} {difference} NEW.{column}"))
            .join(" OR ");
            format!(
                "({immutable_request})
                 OR (NEW.status<>'completed' AND NEW.settled_claim_id IS NOT NULL)
                 OR (OLD.status=NEW.status AND OLD.revision {difference} NEW.revision)
                 OR (OLD.status='running' AND NEW.status='completed' AND
                     (OLD.execution_claim_id IS NULL OR
                      CAST(OLD.execution_claim_id AS TEXT)='00000000-0000-0000-0000-000000000000' OR
                      OLD.execution_claim_id {difference} NEW.settled_claim_id OR
                      OLD.claimed_at {difference} NEW.claimed_at))
                 OR (OLD.status='completed' AND ({immutable_terminal}))"
            )
        };
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(
                    "ALTER TABLE module_build_requests ADD COLUMN settled_claim_id UUID NULL",
                )
                .await?;
                let invalid_update = invalid_update("IS DISTINCT FROM");
                db.execute_unprepared(&format!(
                    "CREATE FUNCTION module_build_settlement_guard() RETURNS TRIGGER LANGUAGE plpgsql AS $$
                     BEGIN
                       IF TG_OP IN ('TRUNCATE','DELETE') THEN
                         RAISE EXCEPTION 'module build history cannot be discarded';
                       ELSIF TG_OP='INSERT' THEN
                         IF ({invalid_insert}) THEN RAISE EXCEPTION 'invalid module build initial state'; END IF;
                       ELSIF ({invalid_update}) THEN
                         RAISE EXCEPTION 'module build settlement evidence is immutable';
                       END IF;
                       RETURN NEW;
                     END $$;
                     CREATE TRIGGER module_build_settlement_guard BEFORE INSERT OR UPDATE OR DELETE ON module_build_requests
                     FOR EACH ROW EXECUTE FUNCTION module_build_settlement_guard();
                     CREATE TRIGGER module_build_settlement_truncate_guard BEFORE TRUNCATE ON module_build_requests
                     FOR EACH STATEMENT EXECUTE FUNCTION module_build_settlement_guard()"
                )).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(
                    "ALTER TABLE module_build_requests ADD COLUMN settled_claim_id TEXT NULL",
                )
                .await?;
                let invalid_update = invalid_update("IS NOT");
                db.execute_unprepared(&format!(
                    "CREATE TRIGGER module_build_settlement_insert_guard BEFORE INSERT ON module_build_requests
                     WHEN ({invalid_insert})
                     BEGIN SELECT RAISE(ABORT, 'invalid module build initial state'); END"
                )).await?;
                // SQLite REPLACE can bypass DELETE triggers. Preserve every
                // already-queued identity too, including the pending outbox fact.
                db.execute_unprepared("CREATE TRIGGER module_build_settlement_duplicate_guard
                    BEFORE INSERT ON module_build_requests
                    WHEN EXISTS (SELECT 1 FROM module_build_requests old WHERE
                        old.rowid=NEW.rowid OR old.request_id=NEW.request_id OR
                        (old.tenant_id=NEW.tenant_id AND old.project_id=NEW.project_id AND old.idempotency_key=NEW.idempotency_key))
                    BEGIN SELECT RAISE(IGNORE); END").await?;
                db.execute_unprepared(
                    "CREATE TRIGGER module_build_settlement_delete_guard
                    BEFORE DELETE ON module_build_requests
                    BEGIN SELECT RAISE(ABORT, 'module build history cannot be discarded'); END",
                )
                .await?;
                db.execute_unprepared(&format!(
                    "CREATE TRIGGER module_build_settlement_guard BEFORE UPDATE ON module_build_requests
                     WHEN ({invalid_update})
                     BEGIN SELECT RAISE(ABORT, 'module build settlement evidence is immutable'); END"
                )).await?;
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "module build settlement identity cannot be discarded".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{Database, DatabaseTransaction, DbBackend, Statement, TransactionTrait};
    use uuid::Uuid;

    // Exercise the actual ordered migrations on both engines. Savepoints
    // isolate expected PostgreSQL trigger errors without losing the fixture.
    async fn rejected(tx: &DatabaseTransaction, sql: &str) {
        let savepoint = tx.begin().await.unwrap();
        assert!(savepoint.execute_unprepared(sql).await.is_err(), "{sql}");
        savepoint.rollback().await.unwrap();
    }

    async fn verify(tx: &DatabaseTransaction) {
        let manager = SchemaManager::new(tx);
        crate::migrations::m20260716_000012_module_build_requests::Migration
            .up(&manager)
            .await
            .unwrap();
        crate::migrations::m20260822_000044_module_build_execution_claims::Migration
            .up(&manager)
            .await
            .unwrap();
        crate::migrations::m20261224_000352_module_build_execution_fence::Migration
            .up(&manager)
            .await
            .unwrap();

        let tenant = Uuid::new_v4();
        let historic = Uuid::new_v4();
        let current = Uuid::new_v4();
        let queued = Uuid::new_v4();
        let original = Uuid::new_v4();
        let wrong = Uuid::new_v4();
        let hash = format!("sha256:{}", "a".repeat(64));
        let insert = |id: Uuid| {
            format!(
            "INSERT INTO module_build_requests (request_id,tenant_id,project_id,idempotency_key,request_hash,request,attempt,revision,status,created_at)
             VALUES ('{id}','{tenant}','project','{id}','{hash}','{{}}',1,1,'queued',CURRENT_TIMESTAMP)"
        )
        };
        let claim = |id: Uuid| {
            format!(
            "UPDATE module_build_requests SET status='running',revision=2,execution_claim_id='{original}',
                 claimed_at='2000-01-01T00:00:00+00:00',lease_expires_at='2000-01-01T00:01:00+00:00'
             WHERE request_id='{id}'"
        )
        };
        let historical_complete = format!(
            "UPDATE module_build_requests SET status='completed',revision=3,execution_claim_id=NULL,lease_expires_at=NULL,result='{{}}',result_hash='{hash}',completed_at='2000-01-01T00:02:00+00:00' WHERE request_id='{historic}'"
        );
        tx.execute_unprepared(&insert(historic)).await.unwrap();
        tx.execute_unprepared(&claim(historic)).await.unwrap();
        tx.execute_unprepared(&historical_complete).await.unwrap();
        Migration.up(&manager).await.unwrap();

        let historical = tx.query_one_raw(Statement::from_string(
            tx.get_database_backend(),
            format!("SELECT COUNT(*) AS n FROM module_build_requests WHERE request_id='{historic}' AND status='completed' AND settled_claim_id IS NULL"),
        )).await.unwrap().unwrap();
        assert_eq!(historical.try_get::<i64>("", "n").unwrap(), 1);
        rejected(tx, &format!("UPDATE module_build_requests SET settled_claim_id='{original}' WHERE request_id='{historic}'")).await;

        tx.execute_unprepared(&insert(current)).await.unwrap();
        tx.execute_unprepared(&insert(queued)).await.unwrap();
        rejected(
            tx,
            &format!("DELETE FROM module_build_requests WHERE request_id='{queued}'"),
        )
        .await;
        rejected(tx, &format!("UPDATE module_build_requests SET request_hash='sha256:{}' WHERE request_id='{queued}'", "b".repeat(64))).await;
        if tx.get_database_backend() == DbBackend::Sqlite {
            let replacement = insert(queued)
                .replace("INSERT INTO", "INSERT OR REPLACE INTO")
                .replace("'project'", "'different'");
            assert_eq!(
                tx.execute_unprepared(&replacement)
                    .await
                    .unwrap()
                    .rows_affected(),
                0
            );
        }
        tx.execute_unprepared(&claim(current)).await.unwrap();
        let complete = |value: &str| {
            format!(
            "UPDATE module_build_requests SET status='completed',revision=3,execution_claim_id=NULL,lease_expires_at=NULL,settled_claim_id={value},
                 result='{{}}',result_hash='{hash}',completed_at='2000-01-01T00:02:00+00:00' WHERE request_id='{current}'"
        )
        };
        rejected(tx, &complete("NULL")).await;
        rejected(tx, &complete(&format!("'{wrong}'"))).await;
        tx.execute_unprepared(&complete(&format!("'{original}'")))
            .await
            .unwrap();
        for sql in [
            format!("UPDATE module_build_requests SET revision=4 WHERE request_id='{current}'"),
            format!(
                "UPDATE module_build_requests SET settled_claim_id='{wrong}' WHERE request_id='{current}'"
            ),
            format!(
                "UPDATE module_build_requests SET result='{{\"changed\":true}}' WHERE request_id='{current}'"
            ),
            format!("DELETE FROM module_build_requests WHERE request_id='{current}'"),
        ] {
            rejected(tx, &sql).await;
        }
        if tx.get_database_backend() == DbBackend::Postgres {
            rejected(tx, "TRUNCATE module_build_requests").await;
        }
        let exact = tx.query_one_raw(Statement::from_string(
            tx.get_database_backend(),
            format!("SELECT COUNT(*) AS n FROM module_build_requests WHERE request_id='{current}' AND status='completed' AND revision=3 AND settled_claim_id='{original}' AND execution_claim_id IS NULL"),
        )).await.unwrap().unwrap();
        assert_eq!(exact.try_get::<i64>("", "n").unwrap(), 1);
    }

    #[tokio::test]
    async fn sqlite_module_build_settlement_guards_exact_transfer() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let tx = db.begin().await.unwrap();
        verify(&tx).await;
        tx.rollback().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_module_build_settlement_guards_exact_transfer() {
        let db = Database::connect(std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        let tx = db.begin().await.unwrap();
        let schema = format!("build_settlement_test_{}", Uuid::new_v4().simple());
        tx.execute_unprepared(&format!(
            "CREATE SCHEMA {schema}; SET LOCAL search_path TO {schema}"
        ))
        .await
        .unwrap();
        verify(&tx).await;
        tx.rollback().await.unwrap();
    }
}
