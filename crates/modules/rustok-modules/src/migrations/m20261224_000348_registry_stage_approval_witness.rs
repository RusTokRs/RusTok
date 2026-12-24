//! Protect immutable staging and marketplace approval source identities.
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;
use crate::governance::{
    ModulePublicationArtifactOrigin,
    receipts::{
        current_attachment_revision_sql, current_publication_stage_revision_sql,
        publication_stage_table,
    },
};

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
        let attachment = current_attachment_revision_sql("r");
        // Old rows remain audit history. New stages are immutable and unique
        // per committed request revision; no historical timestamps are repaired.
        for origin in ModulePublicationArtifactOrigin::ALL {
            let table = publication_stage_table(origin);
            let proof = format!(
                "SELECT 1 FROM registry_publish_requests r WHERE r.id=NEW.request_id AND r.artifact_origin='{}' AND r.status IN ('submitted','validating','approved') AND r.revision=NEW.expected_revision AND NEW.expected_revision < 9223372036854775807 AND NEW.expected_revision >= {attachment}",
                origin.as_str()
            );
            let collision = format!(
                "EXISTS (SELECT 1 FROM {table} s WHERE s.id=NEW.id OR (s.request_id=NEW.request_id AND (s.idempotency_key=NEW.idempotency_key OR s.expected_revision=NEW.expected_revision)))"
            );
            match backend {
                SupportedBackend::Postgres => {
                    db.execute_unprepared(&format!("CREATE FUNCTION {table}_immutable_guard() RETURNS TRIGGER LANGUAGE plpgsql AS $$
                        BEGIN
                          IF TG_OP <> 'INSERT' THEN RAISE EXCEPTION 'registry publication stages are immutable'; END IF;
                          PERFORM 1 FROM registry_publish_requests WHERE id=NEW.request_id FOR UPDATE NOWAIT;
                          IF NOT EXISTS ({proof}) THEN RAISE EXCEPTION 'publication stage requires exact current attachment and revision'; END IF;
                          IF {collision} THEN RAISE EXCEPTION 'publication stage receipt already exists'; END IF;
                          RETURN NEW;
                        END $$")).await?;
                    db.execute_unprepared(&format!("CREATE TRIGGER registry_stage_immutable_guard BEFORE INSERT OR UPDATE OR DELETE ON {table} FOR EACH ROW EXECUTE FUNCTION {table}_immutable_guard()")).await?;
                }
                SupportedBackend::Sqlite => {
                    db.execute_unprepared(&format!("CREATE TRIGGER {table}_insert_guard BEFORE INSERT ON {table} BEGIN
                        SELECT CASE WHEN NOT EXISTS ({proof}) THEN RAISE(ABORT,'publication stage requires exact current attachment and revision') END;
                        SELECT CASE WHEN {collision} THEN RAISE(ABORT,'publication stage receipt already exists') END;
                        END")).await?;
                    db.execute_unprepared(&format!("CREATE TRIGGER {table}_update_guard BEFORE UPDATE ON {table} BEGIN SELECT RAISE(ABORT,'registry publication stages are immutable'); END")).await?;
                    db.execute_unprepared(&format!("CREATE TRIGGER {table}_delete_guard BEFORE DELETE ON {table} BEGIN SELECT RAISE(ABORT,'registry publication stages are immutable'); END")).await?;
                }
            }
        }

        let stages = ModulePublicationArtifactOrigin::ALL
            .map(|origin| {
                format!(
                    "(r.artifact_origin='{}' AND NEW.stage_revision={})",
                    origin.as_str(),
                    current_publication_stage_revision_sql(origin, "r")
                )
            })
            .join(" OR ");
        let approval_proof = format!(
            "SELECT 1 FROM registry_publish_requests r WHERE r.id=NEW.request_id AND r.status='approved' AND NEW.subject_digest_sha256=r.artifact_checksum_sha256 AND NEW.attachment_revision={attachment} AND ({stages}) AND r.revision < 9223372036854775807 AND NEW.recorded_request_revision=r.revision+1 AND NOT EXISTS (SELECT 1 FROM registry_publication_evidence e WHERE e.request_id=NEW.request_id AND e.authority='marketplace_approval' AND e.recorded_request_revision=NEW.recorded_request_revision)"
        );
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(&format!("CREATE FUNCTION registry_marketplace_approval_guard() RETURNS TRIGGER LANGUAGE plpgsql AS $$
                    BEGIN
                      IF TG_OP <> 'INSERT' THEN
                        IF OLD.authority='marketplace_approval' THEN RAISE EXCEPTION 'marketplace approval is immutable'; END IF;
                        IF TG_OP='DELETE' THEN RETURN OLD; END IF;
                        IF NEW.authority='marketplace_approval' THEN RAISE EXCEPTION 'marketplace approval must be inserted'; END IF;
                      ELSIF NEW.authority='marketplace_approval' THEN
                        PERFORM 1 FROM registry_publish_requests WHERE id=NEW.request_id FOR UPDATE NOWAIT;
                        IF NOT EXISTS ({approval_proof}) THEN RAISE EXCEPTION 'marketplace approval requires current stage and reviewed revision'; END IF;
                      END IF;
                      RETURN NEW;
                    END $$")).await?;
                db.execute_unprepared("CREATE TRIGGER registry_marketplace_approval_guard BEFORE INSERT OR UPDATE OR DELETE ON registry_publication_evidence FOR EACH ROW EXECUTE FUNCTION registry_marketplace_approval_guard()").await?;
            }
            SupportedBackend::Sqlite => {
                let collision = "EXISTS (SELECT 1 FROM registry_publication_evidence e WHERE e.authority='marketplace_approval' AND (e.id=NEW.id OR (e.request_id=NEW.request_id AND e.evidence_digest_sha256=NEW.evidence_digest_sha256)))";
                db.execute_unprepared(&format!("CREATE TRIGGER registry_marketplace_approval_insert BEFORE INSERT ON registry_publication_evidence BEGIN
                    SELECT CASE WHEN NEW.authority='marketplace_approval' AND NOT EXISTS ({approval_proof}) THEN RAISE(ABORT,'marketplace approval requires current stage and reviewed revision') END;
                    SELECT CASE WHEN {collision} THEN RAISE(ABORT,'marketplace approval is immutable') END;
                    END")).await?;
                db.execute_unprepared(&format!("CREATE TRIGGER registry_marketplace_approval_update BEFORE UPDATE ON registry_publication_evidence WHEN OLD.authority='marketplace_approval' OR NEW.authority='marketplace_approval' OR {collision} BEGIN SELECT RAISE(ABORT,'marketplace approval is immutable'); END")).await?;
                db.execute_unprepared("CREATE TRIGGER registry_marketplace_approval_delete BEFORE DELETE ON registry_publication_evidence WHEN OLD.authority='marketplace_approval' BEGIN SELECT RAISE(ABORT,'marketplace approval is immutable'); END").await?;
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "publication stage and approval identity guards cannot be discarded safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{Database, DbBackend, Statement};

    #[tokio::test]
    async fn sqlite_stage_receipt_and_approval_are_immutable_and_revision_bound() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("CREATE TABLE registry_publish_requests (id TEXT PRIMARY KEY,revision BIGINT,status TEXT,artifact_origin TEXT,artifact_storage_key TEXT,artifact_checksum_sha256 TEXT,artifact_size INTEGER,artifact_content_type TEXT);
            CREATE TABLE registry_publish_artifact_operations (request_id TEXT,expected_revision BIGINT,artifact_storage_key TEXT,checksum_sha256 TEXT,artifact_size INTEGER,content_type TEXT);
            CREATE TABLE registry_publication_evidence (id TEXT PRIMARY KEY,request_id TEXT,authority TEXT,subject_digest_sha256 TEXT,evidence_digest_sha256 TEXT,attachment_revision BIGINT,stage_revision BIGINT,recorded_request_revision BIGINT,UNIQUE(request_id,evidence_digest_sha256));
            INSERT INTO registry_publish_requests VALUES ('r',2,'approved','platform_built','key','hash',4,'type');
            INSERT INTO registry_publish_artifact_operations VALUES ('r',1,'key','hash',4,'type');
            INSERT INTO registry_publication_evidence VALUES ('historical','r','marketplace_approval','hash','historical',NULL,NULL,NULL)").await.unwrap();
        for origin in ModulePublicationArtifactOrigin::ALL {
            db.execute_unprepared(&format!("CREATE TABLE {} (id TEXT PRIMARY KEY,request_id TEXT,expected_revision BIGINT,idempotency_key TEXT,UNIQUE(request_id,idempotency_key))", publication_stage_table(origin))).await.unwrap();
        }
        Migration.up(&SchemaManager::new(&db)).await.unwrap();
        db.execute_unprepared(
            "INSERT INTO registry_publish_build_staging VALUES ('one','r',2,'key1')",
        )
        .await
        .unwrap();
        for invalid in [
            "INSERT INTO registry_publish_build_staging VALUES ('duplicate','r',2,'key2')",
            "INSERT OR REPLACE INTO registry_publish_build_staging VALUES ('one','r',2,'key2')",
            "INSERT INTO registry_publish_alloy_staging VALUES ('wrong-origin','r',2,'key2')",
            "UPDATE registry_publish_build_staging SET expected_revision=3 WHERE id='one'",
            "DELETE FROM registry_publish_build_staging WHERE id='one'",
            "INSERT INTO registry_publication_evidence VALUES ('uncommitted','r','marketplace_approval','hash','uncommitted',2,3,3)",
        ] {
            assert!(db.execute_unprepared(invalid).await.is_err(), "{invalid}");
        }
        db.execute_unprepared("UPDATE registry_publish_requests SET revision=3; INSERT INTO registry_publish_build_staging VALUES ('two','r',3,'key2'); UPDATE registry_publish_requests SET revision=4").await.unwrap();
        for invalid in [
            "INSERT INTO registry_publication_evidence VALUES ('stale','r','marketplace_approval','hash','stale',2,3,5)",
            "INSERT INTO registry_publication_evidence VALUES ('future','r','marketplace_approval','hash','future',2,4,6)",
            "UPDATE registry_publication_evidence SET attachment_revision=2 WHERE id='historical'",
        ] {
            assert!(db.execute_unprepared(invalid).await.is_err(), "{invalid}");
        }
        db.execute_unprepared("INSERT INTO registry_publication_evidence VALUES ('approval','r','marketplace_approval','hash','approval',2,4,5)").await.unwrap();
        assert!(db.execute_unprepared("INSERT INTO registry_publication_evidence VALUES ('second','r','marketplace_approval','hash','second',2,4,5)").await.is_err());
        assert!(
            db.execute_unprepared("DELETE FROM registry_publication_evidence WHERE id='approval'")
                .await
                .is_err()
        );
        assert_eq!(
            db.query_all_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT id FROM registry_publication_evidence"
            ))
            .await
            .unwrap()
            .len(),
            2
        );
    }
}
