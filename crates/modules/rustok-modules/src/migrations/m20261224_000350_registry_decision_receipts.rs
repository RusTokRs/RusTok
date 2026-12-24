use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

/// Keep historic receipt rows untouched. Future receipt writes must agree
/// with the exact owner transition, and an existing receipt cannot be
/// replaced, rewritten or deleted. Publication records the approval before
/// the final request CAS; review records the result after its CAS.
const REVIEW_PROOF: &str = "SELECT 1 FROM registry_publish_requests r WHERE r.id=NEW.request_id AND NEW.expected_revision > 0 AND NEW.expected_revision < 9223372036854775807 AND NEW.resulting_revision=NEW.expected_revision+1 AND r.revision=NEW.resulting_revision AND r.status=NEW.resulting_status AND ((NEW.operation_kind='reject' AND NEW.resulting_status='rejected') OR (NEW.operation_kind='request_changes' AND NEW.resulting_status='changes_requested') OR (NEW.operation_kind='hold' AND NEW.resulting_status='on_hold') OR (NEW.operation_kind='resume' AND NEW.resulting_status IN ('submitted','approved','changes_requested')))";
const PUBLICATION_PROOF: &str = "SELECT 1 FROM registry_publish_requests r JOIN registry_module_releases release ON release.request_id=r.id AND release.slug=r.slug AND release.version=r.version WHERE r.id=NEW.request_id AND release.id=NEW.release_id AND r.status='approved' AND r.revision=NEW.expected_revision AND NEW.expected_revision > 0 AND NEW.expected_revision < 9223372036854775807 AND EXISTS (SELECT 1 FROM registry_publication_evidence e WHERE e.request_id=r.id AND e.authority='marketplace_approval' AND e.recorded_request_revision=NEW.expected_revision+1)";

const RECEIPTS: [(&str, &str, &str); 2] = [
    (
        "registry_publish_request_review_operations",
        "registry_review_receipt",
        REVIEW_PROOF,
    ),
    (
        "registry_publication_operations",
        "registry_publication_receipt",
        PUBLICATION_PROOF,
    ),
];

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = SupportedBackend::new(manager.get_database_backend())?;
        // Review/publication receipts refer to canonical immutable request
        // identity; do not let a later update change what a receipt names.
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared("CREATE FUNCTION registry_decision_request_identity_guard() RETURNS TRIGGER LANGUAGE plpgsql AS $$ BEGIN IF NEW.id IS DISTINCT FROM OLD.id OR NEW.slug IS DISTINCT FROM OLD.slug OR NEW.version IS DISTINCT FROM OLD.version THEN RAISE EXCEPTION 'registry request identity is immutable'; END IF; RETURN NEW; END $$").await?;
                db.execute_unprepared("CREATE TRIGGER registry_decision_request_identity_guard BEFORE UPDATE OF id, slug, version ON registry_publish_requests FOR EACH ROW EXECUTE FUNCTION registry_decision_request_identity_guard()").await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared("CREATE TRIGGER registry_decision_request_identity_guard BEFORE UPDATE OF id, slug, version ON registry_publish_requests WHEN NEW.id IS NOT OLD.id OR NEW.slug IS NOT OLD.slug OR NEW.version IS NOT OLD.version BEGIN SELECT RAISE(ABORT,'registry request identity is immutable'); END").await?;
                db.execute_unprepared("CREATE TRIGGER registry_decision_request_replace_guard BEFORE INSERT ON registry_publish_requests WHEN EXISTS (SELECT 1 FROM registry_publish_requests r WHERE r.id=NEW.id) BEGIN SELECT RAISE(ABORT,'registry request identity already exists'); END").await?;
            }
        }
        for (table, prefix, proof) in RECEIPTS {
            let same_outcome = if table == "registry_publish_request_review_operations" {
                "o.request_id=NEW.request_id AND o.resulting_revision=NEW.resulting_revision"
            } else {
                "o.request_id=NEW.request_id"
            };
            let collision = format!(
                "EXISTS (SELECT 1 FROM {table} o WHERE o.operation_id=NEW.operation_id OR (o.request_id=NEW.request_id AND o.idempotency_key=NEW.idempotency_key) OR ({same_outcome}))"
            );
            match backend {
                SupportedBackend::Postgres => {
                    db.execute_unprepared(&format!("CREATE FUNCTION {prefix}_settlement_guard() RETURNS TRIGGER LANGUAGE plpgsql AS $$
                        BEGIN
                          IF TG_OP <> 'INSERT' THEN RAISE EXCEPTION 'registry decision receipt is immutable'; END IF;
                          PERFORM 1 FROM registry_publish_requests WHERE id=NEW.request_id FOR UPDATE NOWAIT;
                          IF NOT EXISTS ({proof}) THEN RAISE EXCEPTION 'registry decision receipt requires exact owner outcome'; END IF;
                          IF {collision} THEN RAISE EXCEPTION 'registry decision receipt already exists'; END IF;
                          RETURN NEW;
                        END $$")).await?;
                    db.execute_unprepared(&format!("CREATE TRIGGER {prefix}_settlement_guard BEFORE INSERT OR UPDATE OR DELETE ON {table} FOR EACH ROW EXECUTE FUNCTION {prefix}_settlement_guard()")).await?;
                }
                SupportedBackend::Sqlite => {
                    db.execute_unprepared(&format!("CREATE TRIGGER {prefix}_insert_guard BEFORE INSERT ON {table} BEGIN
                        SELECT CASE WHEN NOT EXISTS ({proof}) OR typeof(NEW.expected_revision) <> 'integer' THEN RAISE(ABORT,'registry decision receipt requires exact owner outcome') END;
                        SELECT CASE WHEN {collision} THEN RAISE(ABORT,'registry decision receipt already exists') END;
                        END")).await?;
                    db.execute_unprepared(&format!("CREATE TRIGGER {prefix}_update_guard BEFORE UPDATE ON {table} BEGIN SELECT RAISE(ABORT,'registry decision receipt is immutable'); END")).await?;
                    db.execute_unprepared(&format!("CREATE TRIGGER {prefix}_delete_guard BEFORE DELETE ON {table} BEGIN SELECT RAISE(ABORT,'registry decision receipt is immutable'); END")).await?;
                }
            }
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = SupportedBackend::new(manager.get_database_backend())?;
        for (table, prefix, _) in RECEIPTS {
            match backend {
                SupportedBackend::Postgres => {
                    db.execute_unprepared(&format!("DROP TRIGGER IF EXISTS {prefix}_settlement_guard ON {table}; DROP FUNCTION IF EXISTS {prefix}_settlement_guard()")).await?;
                }
                SupportedBackend::Sqlite => {
                    for operation in ["insert", "update", "delete"] {
                        db.execute_unprepared(&format!(
                            "DROP TRIGGER IF EXISTS {prefix}_{operation}_guard"
                        ))
                        .await?;
                    }
                }
            }
        }
        match backend {
            SupportedBackend::Postgres => db.execute_unprepared("DROP TRIGGER IF EXISTS registry_decision_request_identity_guard ON registry_publish_requests; DROP FUNCTION IF EXISTS registry_decision_request_identity_guard()").await?,
            SupportedBackend::Sqlite => db.execute_unprepared("DROP TRIGGER IF EXISTS registry_decision_request_identity_guard; DROP TRIGGER IF EXISTS registry_decision_request_replace_guard").await?,
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::Database;

    #[tokio::test]
    async fn sqlite_decision_receipts_require_exact_outcome_and_resist_replace() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("CREATE TABLE registry_publish_requests (id TEXT PRIMARY KEY, slug TEXT NOT NULL, version TEXT NOT NULL, revision INTEGER NOT NULL, status TEXT NOT NULL);
            CREATE TABLE registry_module_releases (id TEXT PRIMARY KEY, request_id TEXT NOT NULL, slug TEXT NOT NULL, version TEXT NOT NULL);
            CREATE TABLE registry_publication_evidence (request_id TEXT NOT NULL, authority TEXT NOT NULL, recorded_request_revision INTEGER NOT NULL);
            CREATE TABLE registry_publish_request_review_operations (operation_id TEXT PRIMARY KEY, request_id TEXT NOT NULL, idempotency_key TEXT NOT NULL, expected_revision INTEGER NOT NULL, resulting_revision INTEGER NOT NULL, operation_kind TEXT NOT NULL, resulting_status TEXT NOT NULL, UNIQUE(request_id,idempotency_key));
            CREATE TABLE registry_publication_operations (operation_id TEXT PRIMARY KEY, request_id TEXT NOT NULL, idempotency_key TEXT NOT NULL, expected_revision INTEGER, release_id TEXT NOT NULL, UNIQUE(request_id,idempotency_key));
            INSERT INTO registry_publish_requests VALUES ('r','sample','1.0.0',3,'on_hold'), ('p','pub','1.0.0',7,'approved');
            INSERT INTO registry_module_releases VALUES ('release','p','pub','1.0.0'), ('wrong','r','sample','1.0.0');
            INSERT INTO registry_publication_evidence VALUES ('p','marketplace_approval',8);
            INSERT INTO registry_publish_request_review_operations VALUES ('legacy','r','legacy',0,1,'hold','on_hold')").await.unwrap();
        Migration.up(&SchemaManager::new(&db)).await.unwrap();
        db.execute_unprepared("INSERT INTO registry_publish_request_review_operations VALUES ('hold','r','h',2,3,'hold','on_hold'); INSERT INTO registry_publication_operations VALUES ('publish','p','p-key',7,'release')").await.unwrap();
        for invalid in [
            "UPDATE registry_publish_request_review_operations SET resulting_status='approved' WHERE operation_id='hold'",
            "DELETE FROM registry_publish_request_review_operations WHERE operation_id='legacy'",
            "INSERT OR REPLACE INTO registry_publish_request_review_operations VALUES ('hold','r','other',2,3,'hold','on_hold')",
            "INSERT INTO registry_publish_request_review_operations VALUES ('duplicate','r','new-key',2,3,'hold','on_hold')",
            "INSERT INTO registry_publish_request_review_operations VALUES ('wrong-kind','r','bad',2,3,'resume','on_hold')",
            "INSERT INTO registry_publish_request_review_operations VALUES ('bad-revision','r','bad',1,3,'hold','on_hold')",
            "UPDATE registry_publication_operations SET release_id='wrong' WHERE operation_id='publish'",
            "DELETE FROM registry_publication_operations WHERE operation_id='publish'",
            "INSERT OR REPLACE INTO registry_publication_operations VALUES ('publish','p','other',7,'release')",
            "INSERT INTO registry_publication_operations VALUES ('duplicate','p','new-key',7,'release')",
            "INSERT INTO registry_publication_operations VALUES ('wrong','p','wrong',7,'wrong')",
            "UPDATE registry_publish_requests SET slug='changed' WHERE id='r'",
            "INSERT OR REPLACE INTO registry_publish_requests VALUES ('r','changed','1.0.0',3,'on_hold')",
        ] {
            assert!(db.execute_unprepared(invalid).await.is_err(), "{invalid}");
        }
        // A later valid transition does not alter the previous receipt.
        db.execute_unprepared("UPDATE registry_publish_requests SET revision=4,status='approved' WHERE id='r'; INSERT INTO registry_publish_request_review_operations VALUES ('resume','r','r-key',3,4,'resume','approved'); UPDATE registry_publish_requests SET revision=8,status='published' WHERE id='p'").await.unwrap();
    }
}
