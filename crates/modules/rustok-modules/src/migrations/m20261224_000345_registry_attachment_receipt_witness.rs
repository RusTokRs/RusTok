//! Guards the existing publish-artifact receipt as the attachment generation witness.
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
        // Do not discard or invent historical generations. The owner read
        // fails closed if older receipts are inconsistent or ambiguous.
        db.execute_unprepared("CREATE INDEX registry_publish_artifact_operations_request_revision_idx ON registry_publish_artifact_operations (request_id, expected_revision DESC)").await?;
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared("CREATE FUNCTION registry_attachment_receipt_guard() RETURNS TRIGGER LANGUAGE plpgsql AS $$
                    BEGIN
                      IF TG_OP <> 'INSERT' THEN RAISE EXCEPTION 'registry attachment receipts are immutable'; END IF;
                      IF NEW.expected_revision <= 0 OR NEW.expected_revision >= 9223372036854775807 THEN
                        RAISE EXCEPTION 'registry attachment receipt requires an incrementable revision';
                      END IF;
                      PERFORM 1 FROM registry_publish_requests r
                       WHERE r.id = NEW.request_id AND r.status = 'submitted'
                         AND r.revision = NEW.expected_revision + 1
                         AND r.artifact_storage_key = NEW.artifact_storage_key
                         AND r.artifact_checksum_sha256 = NEW.checksum_sha256
                         AND r.artifact_size = NEW.artifact_size
                         AND r.artifact_content_type = NEW.content_type
                      FOR UPDATE;
                      IF NOT FOUND THEN RAISE EXCEPTION 'registry attachment receipt does not match the settled request'; END IF;
                      IF EXISTS (SELECT 1 FROM registry_publish_artifact_operations o WHERE o.request_id = NEW.request_id AND o.expected_revision = NEW.expected_revision) THEN
                        RAISE EXCEPTION 'registry attachment generation already has a receipt';
                      END IF;
                      RETURN NEW;
                    END $$").await?;
                db.execute_unprepared("CREATE TRIGGER registry_attachment_receipt_guard BEFORE INSERT OR UPDATE OR DELETE ON registry_publish_artifact_operations FOR EACH ROW EXECUTE FUNCTION registry_attachment_receipt_guard()").await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared("CREATE TRIGGER registry_attachment_receipt_insert BEFORE INSERT ON registry_publish_artifact_operations BEGIN
                    SELECT CASE WHEN typeof(NEW.expected_revision) <> 'integer' OR NEW.expected_revision <= 0 OR NEW.expected_revision >= 9223372036854775807 THEN RAISE(ABORT, 'registry attachment receipt requires an incrementable revision') END;
                    SELECT CASE WHEN NOT EXISTS (SELECT 1 FROM registry_publish_requests r WHERE r.id = NEW.request_id AND r.status = 'submitted' AND r.revision = NEW.expected_revision + 1 AND r.artifact_storage_key = NEW.artifact_storage_key AND r.artifact_checksum_sha256 = NEW.checksum_sha256 AND r.artifact_size = NEW.artifact_size AND r.artifact_content_type = NEW.content_type) THEN RAISE(ABORT, 'registry attachment receipt does not match the settled request') END;
                    SELECT CASE WHEN EXISTS (SELECT 1 FROM registry_publish_artifact_operations o WHERE o.operation_id = NEW.operation_id OR (o.request_id = NEW.request_id AND (o.idempotency_key = NEW.idempotency_key OR o.expected_revision = NEW.expected_revision))) THEN RAISE(ABORT, 'registry attachment receipt or generation already exists') END;
                  END").await?;
                db.execute_unprepared("CREATE TRIGGER registry_attachment_receipt_update BEFORE UPDATE ON registry_publish_artifact_operations BEGIN SELECT RAISE(ABORT, 'registry attachment receipts are immutable'); END").await?;
                db.execute_unprepared("CREATE TRIGGER registry_attachment_receipt_delete BEFORE DELETE ON registry_publish_artifact_operations BEGIN SELECT RAISE(ABORT, 'registry attachment receipts are immutable'); END").await?;
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "registry attachment receipt witnesses cannot be discarded safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::Database;

    #[tokio::test]
    async fn sqlite_receipt_is_exact_per_generation_and_permanent() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("CREATE TABLE registry_publish_requests (id TEXT PRIMARY KEY, revision INTEGER NOT NULL, status TEXT NOT NULL, artifact_storage_key TEXT, artifact_checksum_sha256 TEXT, artifact_size INTEGER, artifact_content_type TEXT); CREATE TABLE registry_publish_artifact_operations (operation_id TEXT PRIMARY KEY, request_id TEXT NOT NULL, idempotency_key TEXT NOT NULL, expected_revision INTEGER NOT NULL, artifact_storage_key TEXT NOT NULL, checksum_sha256 TEXT NOT NULL, artifact_size INTEGER NOT NULL, content_type TEXT NOT NULL, UNIQUE (request_id,idempotency_key)); INSERT INTO registry_publish_requests VALUES ('r',2,'submitted','key','hash',4,'type'); INSERT INTO registry_publish_artifact_operations VALUES ('historic','r','historic',0,'old','old',3,'type');").await.unwrap();
        Migration.up(&SchemaManager::new(&db)).await.unwrap();
        db.execute_unprepared("INSERT INTO registry_publish_artifact_operations VALUES ('a','r','key-a',1,'key','hash',4,'type')").await.unwrap();
        for invalid in [
            "INSERT INTO registry_publish_artifact_operations VALUES ('duplicate','r','key-duplicate',1,'key','hash',4,'type')",
            "INSERT INTO registry_publish_artifact_operations VALUES ('future','r','key-future',2,'key','hash',4,'type')",
            "INSERT INTO registry_publish_artifact_operations VALUES ('wrong','r','key-wrong',1,'key','wrong',4,'type')",
            "UPDATE registry_publish_artifact_operations SET expected_revision=3 WHERE operation_id='a'",
            "DELETE FROM registry_publish_artifact_operations WHERE operation_id='historic'",
            "INSERT OR REPLACE INTO registry_publish_artifact_operations VALUES ('historic','r','key-replace',1,'key','hash',4,'type')",
        ] {
            assert!(db.execute_unprepared(invalid).await.is_err(), "{invalid}");
        }
        db.execute_unprepared("UPDATE registry_publish_requests SET revision=4; INSERT INTO registry_publish_artifact_operations VALUES ('b','r','key-b',3,'key','hash',4,'type');").await.unwrap();
    }
}
