//! Preserve exact validation claims and terminal result receipts.
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;
use crate::governance::validation_results::validation_job_lease_live_sql;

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
        // No identity is fabricated for old running/terminal jobs. The queue
        // owner recovers unproven running jobs through its audited retry path.
        for column in [
            "claim_token TEXT",
            "claim_actor TEXT",
            "claim_request_revision BIGINT",
            "result_receipt TEXT",
            "retry_attempt BIGINT NOT NULL DEFAULT 0",
            "retry_after_seconds BIGINT",
        ] {
            db.execute_unprepared(&format!(
                "ALTER TABLE registry_validation_jobs ADD COLUMN {column}"
            ))
            .await?;
        }
        db.execute_unprepared(
            "ALTER TABLE registry_publication_evidence ADD COLUMN validation_job_id TEXT",
        )
        .await?;
        let fresh = "NEW.status='queued' AND NEW.claim_token IS NULL AND NEW.claim_actor IS NULL AND NEW.claim_request_revision IS NULL AND NEW.result_receipt IS NULL AND NEW.retry_attempt=0 AND NEW.retry_after_seconds IS NULL";
        let live_old = validation_job_lease_live_sql(backend, "OLD.");
        let live_job = validation_job_lease_live_sql(backend, "j.");
        let valid_claim = "NEW.claim_token IS NOT NULL AND length(NEW.claim_token)>0 AND NEW.claim_actor IS NOT NULL AND NEW.claim_request_revision>0 AND NEW.claim_request_revision<9223372036854775807 AND NEW.started_at IS NOT NULL";
        // Job IDs are one-shot attempts. A result/retry can never rewrite the
        // original claim, and an old terminal row cannot become runnable.
        let immutable = |different: &str| {
            [
                "id",
                "request_id",
                "attempt_number",
                "slug",
                "version",
                "queue_reason",
                "triggered_by",
                "created_at",
            ]
            .map(|column| format!("OLD.{column} {different} NEW.{column}"))
            .join(" OR ")
        };
        let claim_changed = |different: &str| {
            [
                "claim_token",
                "claim_actor",
                "claim_request_revision",
                "started_at",
            ]
            .map(|column| format!("OLD.{column} {different} NEW.{column}"))
            .join(" OR ")
        };
        let invalid_update = |different: &str| {
            format!(
            "({}) OR OLD.status IN ('failed','succeeded')
             OR (OLD.status='queued' AND NEW.status NOT IN ('running','failed'))
             OR (OLD.status='running' AND NEW.status NOT IN ('running','failed','succeeded'))
             OR (OLD.status<>'queued' AND ({}))
             OR (OLD.status='queued' AND NEW.status='running' AND NOT COALESCE(({valid_claim}),FALSE))
             OR (OLD.status='queued' AND NEW.status='failed' AND (NEW.claim_token IS NOT NULL OR NEW.claim_actor IS NOT NULL OR NEW.claim_request_revision IS NOT NULL))
             OR (NEW.result_receipt IS NOT NULL AND (NEW.status NOT IN ('failed','succeeded') OR OLD.status<>'running' OR NOT COALESCE(({valid_claim}) AND ({live_old}),FALSE)))
             OR (NEW.status='succeeded' AND NEW.result_receipt IS NULL)
             OR NEW.retry_attempt<OLD.retry_attempt
             OR NEW.retry_attempt>OLD.retry_attempt+1
             OR (NEW.retry_attempt=OLD.retry_attempt AND OLD.retry_after_seconds {different} NEW.retry_after_seconds)
             OR (NEW.retry_attempt>OLD.retry_attempt AND (OLD.status<>'running' OR NEW.status<>'running' OR NOT COALESCE(({valid_claim}) AND ({live_old}),FALSE) OR (OLD.retry_attempt<>0 AND OLD.retry_after_seconds IS NULL)))",
            immutable(different), claim_changed(different)
        )
        };
        let actor_match = match backend {
            SupportedBackend::Postgres => {
                "CAST(j.claim_actor AS JSONB)=CAST(NEW.recorded_by_principal AS JSONB)"
            }
            SupportedBackend::Sqlite => "json(j.claim_actor)=json(NEW.recorded_by_principal)",
        };
        let attributed = format!(
            "NEW.authority IN ('build_service_attestation','platform_admission') AND EXISTS (SELECT 1 FROM registry_validation_jobs j WHERE j.id=NEW.validation_job_id AND j.request_id=NEW.request_id AND j.status='running' AND ({live_job}) AND j.claim_request_revision >= NEW.stage_revision AND j.claim_request_revision < NEW.recorded_request_revision AND ({actor_match}))"
        );
        match backend {
            SupportedBackend::Postgres => {
                let invalid = invalid_update("IS DISTINCT FROM");
                db.execute_unprepared(&format!("CREATE FUNCTION registry_validation_job_claim_guard() RETURNS TRIGGER LANGUAGE plpgsql AS $$
                    BEGIN
                      IF TG_OP='INSERT' THEN
                        IF NOT COALESCE(({fresh}),FALSE) THEN RAISE EXCEPTION 'invalid new validation job'; END IF;
                      ELSIF ({invalid}) THEN RAISE EXCEPTION 'invalid validation job claim or settlement'; END IF;
                      RETURN NEW;
                    END $$;
                    CREATE TRIGGER registry_validation_job_claim_guard BEFORE INSERT OR UPDATE ON registry_validation_jobs FOR EACH ROW EXECUTE FUNCTION registry_validation_job_claim_guard()")).await?;
                db.execute_unprepared(&format!("CREATE FUNCTION registry_validation_evidence_claim_guard() RETURNS TRIGGER LANGUAGE plpgsql AS $$
                    BEGIN
                      IF TG_OP='UPDATE' THEN
                        IF OLD.validation_job_id IS DISTINCT FROM NEW.validation_job_id THEN RAISE EXCEPTION 'validation evidence job identity is immutable'; END IF;
                      ELSIF NEW.validation_job_id IS NOT NULL THEN
                        PERFORM 1 FROM registry_validation_jobs WHERE id=NEW.validation_job_id FOR UPDATE NOWAIT;
                        IF NOT COALESCE(({attributed}),FALSE) THEN RAISE EXCEPTION 'validation evidence requires live exact job'; END IF;
                      END IF;
                      RETURN NEW;
                    END $$;
                    CREATE TRIGGER registry_validation_evidence_claim_guard BEFORE INSERT OR UPDATE ON registry_publication_evidence FOR EACH ROW EXECUTE FUNCTION registry_validation_evidence_claim_guard()")).await?;
            }
            SupportedBackend::Sqlite => {
                let invalid = invalid_update("IS NOT");
                db.execute_unprepared(&format!("CREATE TRIGGER registry_validation_job_insert_guard BEFORE INSERT ON registry_validation_jobs BEGIN
                    SELECT CASE WHEN NOT COALESCE(({fresh}),FALSE) OR EXISTS (SELECT 1 FROM registry_validation_jobs WHERE id=NEW.id) THEN RAISE(ABORT,'invalid new validation job') END;
                    END;
                    CREATE TRIGGER registry_validation_job_update_guard BEFORE UPDATE ON registry_validation_jobs BEGIN
                    SELECT CASE WHEN ({invalid}) THEN RAISE(ABORT,'invalid validation job claim or settlement') END;
                    END")).await?;
                db.execute_unprepared(&format!("CREATE TRIGGER registry_validation_evidence_insert_guard BEFORE INSERT ON registry_publication_evidence WHEN NEW.validation_job_id IS NOT NULL BEGIN
                    SELECT CASE WHEN NOT COALESCE(({attributed}),FALSE) THEN RAISE(ABORT,'validation evidence requires live exact job') END;
                    END;
                    CREATE TRIGGER registry_validation_evidence_update_guard BEFORE UPDATE ON registry_publication_evidence WHEN OLD.validation_job_id IS NOT NEW.validation_job_id BEGIN
                    SELECT RAISE(ABORT,'validation evidence job identity is immutable');
                    END")).await?;
            }
        }
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        // Removing the claim receipts would re-enable unproven settlements.
        Err(DbErr::Migration(
            "validation job claim witnesses cannot be safely removed".to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::Database;

    #[tokio::test]
    async fn validation_job_claim_and_terminal_result_are_immutable() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("CREATE TABLE registry_validation_jobs (id TEXT PRIMARY KEY, request_id TEXT NOT NULL, attempt_number INTEGER NOT NULL, slug TEXT, version TEXT, queue_reason TEXT, triggered_by TEXT, created_at TEXT, status TEXT NOT NULL, started_at TEXT, finished_at TEXT, last_error TEXT, updated_at TEXT);
            CREATE TABLE registry_publication_evidence (id TEXT PRIMARY KEY, request_id TEXT, authority TEXT, stage_revision INTEGER, recorded_request_revision INTEGER, recorded_by_principal TEXT);
            INSERT INTO registry_validation_jobs (id,request_id,attempt_number,status) VALUES ('legacy','r',1,'running');").await.unwrap();
        Migration.up(&SchemaManager::new(&db)).await.unwrap();
        db.execute_unprepared("UPDATE registry_validation_jobs SET status='failed' WHERE id='legacy';
            INSERT INTO registry_validation_jobs (id,request_id,attempt_number,status) VALUES ('a','r',2,'queued');").await.unwrap();
        assert!(
            db.execute_unprepared(
                "UPDATE registry_validation_jobs SET status='running' WHERE id='a'"
            )
            .await
            .is_err()
        );
        db.execute_unprepared("UPDATE registry_validation_jobs SET status='running', claim_token='token', claim_actor='{}', claim_request_revision=4, started_at=datetime('now') WHERE id='a'").await.unwrap();
        for invalid in [
            "UPDATE registry_validation_jobs SET claim_token='other' WHERE id='a'",
            "UPDATE registry_validation_jobs SET claim_request_revision=5 WHERE id='a'",
            "UPDATE registry_validation_jobs SET started_at=datetime('now','+1 hour') WHERE id='a'",
            "UPDATE registry_validation_jobs SET status='queued' WHERE id='a'",
            "UPDATE registry_validation_jobs SET status='succeeded' WHERE id='a'",
            "UPDATE registry_validation_jobs SET retry_attempt=2 WHERE id='a'",
            "INSERT OR REPLACE INTO registry_validation_jobs (id,request_id,attempt_number,status) VALUES ('a','r',2,'queued')",
        ] {
            assert!(db.execute_unprepared(invalid).await.is_err(), "{invalid}");
        }
        assert!(db.execute_unprepared("INSERT INTO registry_publication_evidence VALUES ('wrong','other','platform_admission',4,5,'{}','a')").await.is_err());
        db.execute_unprepared("INSERT INTO registry_publication_evidence VALUES ('right','r','platform_admission',4,5,'{}','a')").await.unwrap();
        assert!(
            db.execute_unprepared(
                "UPDATE registry_publication_evidence SET validation_job_id=NULL WHERE id='right'"
            )
            .await
            .is_err()
        );
        db.execute_unprepared("UPDATE registry_validation_jobs SET retry_attempt=1,retry_after_seconds=1 WHERE id='a';
            UPDATE registry_validation_jobs SET status='succeeded',result_receipt='receipt' WHERE id='a';").await.unwrap();
        assert!(
            db.execute_unprepared(
                "UPDATE registry_validation_jobs SET result_receipt='other' WHERE id='a'"
            )
            .await
            .is_err()
        );
        assert!(
            db.execute_unprepared(
                "UPDATE registry_validation_jobs SET status='running' WHERE id='a'"
            )
            .await
            .is_err()
        );
    }
}
