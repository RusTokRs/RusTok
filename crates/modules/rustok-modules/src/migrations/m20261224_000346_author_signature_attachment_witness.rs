//! Bind new author-signature facts to an exact attachment occurrence.
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;
use crate::governance::receipts::current_attachment_revision_sql;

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
        // Historical evidence remains auditable but cannot prove a current attachment.
        db.execute_unprepared(
            "ALTER TABLE registry_publication_evidence ADD COLUMN attachment_revision BIGINT",
        )
        .await?;
        let witness = current_attachment_revision_sql("r");
        let proof = format!(
            "SELECT 1 FROM registry_publish_requests r WHERE r.id = NEW.request_id AND r.artifact_checksum_sha256 = NEW.subject_digest_sha256 AND NEW.attachment_revision = {witness}"
        );
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(&format!("CREATE FUNCTION registry_author_signature_attachment_guard() RETURNS TRIGGER LANGUAGE plpgsql AS $$
                    BEGIN
                      IF TG_OP <> 'INSERT' THEN
                        IF OLD.authority = 'author_signature' THEN RAISE EXCEPTION 'author signature evidence is immutable'; END IF;
                        IF TG_OP = 'DELETE' THEN RETURN OLD; END IF;
                        IF NEW.authority = 'author_signature' THEN RAISE EXCEPTION 'author signature evidence must be inserted'; END IF;
                      ELSIF NEW.authority = 'author_signature' THEN
                        PERFORM 1 FROM registry_publish_requests WHERE id = NEW.request_id FOR UPDATE;
                        IF NOT EXISTS ({proof}) THEN RAISE EXCEPTION 'author signature requires current attachment witness'; END IF;
                      END IF;
                      RETURN NEW;
                    END $$")).await?;
                db.execute_unprepared("CREATE TRIGGER registry_author_signature_attachment_guard BEFORE INSERT OR UPDATE OR DELETE ON registry_publication_evidence FOR EACH ROW EXECUTE FUNCTION registry_author_signature_attachment_guard()").await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(&format!("CREATE TRIGGER registry_author_signature_attachment_insert BEFORE INSERT ON registry_publication_evidence BEGIN
                    SELECT CASE WHEN NEW.authority = 'author_signature' AND NOT EXISTS ({proof}) THEN RAISE(ABORT, 'author signature requires current attachment witness') END;
                    SELECT CASE WHEN EXISTS (SELECT 1 FROM registry_publication_evidence e WHERE e.authority = 'author_signature' AND (e.id = NEW.id OR (e.request_id = NEW.request_id AND e.evidence_digest_sha256 = NEW.evidence_digest_sha256)))  THEN RAISE(ABORT, 'author signature evidence is immutable') END;
                  END")).await?;
                // Unique digest conflicts must be handled by the owner before
                // INSERT; reject REPLACE as well as ordinary UPDATE/DELETE.
                db.execute_unprepared("CREATE TRIGGER registry_author_signature_attachment_update BEFORE UPDATE ON registry_publication_evidence WHEN OLD.authority = 'author_signature' OR NEW.authority = 'author_signature' OR EXISTS (SELECT 1 FROM registry_publication_evidence e WHERE e.authority = 'author_signature' AND (e.id = NEW.id OR (e.request_id = NEW.request_id AND e.evidence_digest_sha256 = NEW.evidence_digest_sha256))) BEGIN SELECT RAISE(ABORT, 'author signature evidence is immutable'); END").await?;
                db.execute_unprepared("CREATE TRIGGER registry_author_signature_attachment_delete BEFORE DELETE ON registry_publication_evidence WHEN OLD.authority = 'author_signature' BEGIN SELECT RAISE(ABORT, 'author signature evidence is immutable'); END").await?;
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "author signature attachment witnesses cannot be discarded safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::Database;

    #[tokio::test]
    async fn sqlite_author_signature_witness_rejects_stale_and_replaced_evidence() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("CREATE TABLE registry_publish_requests (id TEXT PRIMARY KEY, revision BIGINT, artifact_storage_key TEXT, artifact_checksum_sha256 TEXT, artifact_size BIGINT, artifact_content_type TEXT);
            CREATE TABLE registry_publish_artifact_operations (request_id TEXT, expected_revision BIGINT, artifact_storage_key TEXT, checksum_sha256 TEXT, artifact_size BIGINT, content_type TEXT);
            CREATE TABLE registry_publication_evidence (id TEXT PRIMARY KEY, request_id TEXT, authority TEXT, subject_digest_sha256 TEXT, evidence_digest_sha256 TEXT, signature_digest_sha256 TEXT, UNIQUE(request_id,evidence_digest_sha256));
            INSERT INTO registry_publish_requests VALUES ('r',2,'key','hash',4,'type');
            INSERT INTO registry_publish_artifact_operations VALUES ('r',1,'key','hash',4,'type');
            INSERT INTO registry_publication_evidence VALUES ('historic','r','author_signature','hash','old','sig');
            INSERT INTO registry_publication_evidence VALUES ('build','r','build_service_attestation','hash','build',NULL);").await.unwrap();
        Migration.up(&SchemaManager::new(&db)).await.unwrap();
        db.execute_unprepared("INSERT INTO registry_publication_evidence VALUES ('new','r','author_signature','hash','new','sig',2)").await.unwrap();
        for invalid in [
            "INSERT INTO registry_publication_evidence VALUES ('null','r','author_signature','hash','null','sig',NULL)",
            "INSERT INTO registry_publication_evidence VALUES ('wrong','r','author_signature','wrong','wrong','sig',2)",
            "INSERT INTO registry_publication_evidence VALUES ('future','r','author_signature','hash','future','sig',3)",
            "INSERT OR REPLACE INTO registry_publication_evidence VALUES ('replace','r','author_signature','hash','new','sig',2)",
            "UPDATE OR REPLACE registry_publication_evidence SET evidence_digest_sha256='new' WHERE id='build'",
            "UPDATE registry_publication_evidence SET attachment_revision=2 WHERE id='historic'",
            "DELETE FROM registry_publication_evidence WHERE id='new'",
        ] {
            assert!(db.execute_unprepared(invalid).await.is_err(), "{invalid}");
        }
        db.execute_unprepared("UPDATE registry_publish_requests SET revision=4; INSERT INTO registry_publish_artifact_operations VALUES ('r',3,'key','hash',4,'type');").await.unwrap();
        assert!(db.execute_unprepared("INSERT INTO registry_publication_evidence VALUES ('stale','r','author_signature','hash','stale','sig',2)").await.is_err());
        db.execute_unprepared("INSERT INTO registry_publication_evidence VALUES ('renewed','r','author_signature','hash','renewed','sig',4)").await.unwrap();
    }
}
