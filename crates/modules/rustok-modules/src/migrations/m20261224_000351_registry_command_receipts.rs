use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

/// Historical rows are not updated or backfilled. A new receipt must name
/// the exact current effect of its owner command; replays only read it.
const CREATE_PROOF: &str = "SELECT 1 FROM registry_publish_requests r WHERE r.id=NEW.request_id AND r.id=('rpr_' || NEW.command_digest) AND length(NEW.command_digest)=64 AND r.status='draft' AND r.revision=1 AND r.requested_by_principal=NEW.actor_principal AND r.publisher_principal=NEW.actor_principal";
const YANK_PROOF: &str = "SELECT 1 FROM registry_module_releases r JOIN registry_release_authority_revisions w ON w.slug=r.slug AND w.version=r.version WHERE r.id=NEW.release_id AND NEW.expected_revision>0 AND NEW.expected_revision<9223372036854775807 AND w.revision=NEW.expected_revision+1 AND NEW.resulting_status='yanked' AND r.status='yanked' AND r.yanked_by_principal=NEW.actor_principal";
const UNYANK_PROOF: &str = "SELECT 1 FROM registry_module_releases r JOIN registry_release_authority_revisions w ON w.slug=r.slug AND w.version=r.version WHERE r.id=NEW.release_id AND NEW.expected_revision>0 AND NEW.expected_revision<9223372036854775807 AND w.revision=NEW.expected_revision+1 AND NEW.resulting_status='active' AND r.status='active'";
const OWNER_PROOF: &str = "SELECT 1 FROM registry_module_owners o WHERE o.slug=NEW.slug AND NEW.expected_revision>0 AND NEW.expected_revision<9223372036854775807 AND o.revision=NEW.expected_revision+1 AND o.owner_principal=NEW.new_owner_principal AND o.bound_by_principal=NEW.actor_principal AND NEW.previous_owner_principal<>NEW.new_owner_principal";
const ENQUEUE_PROOF: &str = "SELECT 1 FROM registry_publish_requests r JOIN registry_validation_jobs j ON j.request_id=r.id AND j.id=NEW.validation_job_id WHERE r.id=NEW.request_id AND NEW.expected_revision>0 AND NEW.expected_revision<9223372036854775807 AND r.revision=NEW.resulting_request_revision AND r.status=NEW.request_status AND ((NEW.queued AND NEW.request_status='validating' AND NEW.resulting_request_revision=NEW.expected_revision+1 AND j.status='queued') OR (NOT NEW.queued AND NEW.resulting_request_revision=NEW.expected_revision AND NEW.request_status IN ('submitted','artifact_uploaded','validating','rejected') AND j.status IN ('queued','running')))";
const STAGE_PROOF: &str = "SELECT 1 FROM registry_publish_requests r JOIN registry_validation_stages s ON s.request_id=r.id AND s.id=NEW.stage_id AND s.stage_key=NEW.stage_key WHERE r.id=NEW.request_id AND NEW.expected_revision>0 AND NEW.expected_revision<9223372036854775807 AND r.revision=NEW.resulting_request_revision AND NEW.resulting_request_revision=NEW.expected_revision+1 AND s.status=NEW.status";

struct ReceiptGuard {
    table: &'static str,
    prefix: &'static str,
    scope: &'static str,
    parent: &'static str,
    parent_key: &'static str,
    proof: &'static str,
    additional_collision: &'static str,
}

const GUARDS: [ReceiptGuard; 6] = [
    ReceiptGuard {
        table: "registry_publish_request_create_operations",
        prefix: "registry_create_receipt",
        scope: "request_id",
        parent: "registry_publish_requests",
        parent_key: "id",
        proof: CREATE_PROOF,
        additional_collision: "o.request_id=NEW.request_id",
    },
    ReceiptGuard {
        table: "registry_release_yank_operations",
        prefix: "registry_yank_receipt",
        scope: "release_id",
        parent: "registry_module_releases",
        parent_key: "id",
        proof: YANK_PROOF,
        additional_collision: "o.release_id=NEW.release_id AND (o.expected_revision=NEW.expected_revision OR o.idempotency_key=NEW.idempotency_key)",
    },
    ReceiptGuard {
        table: "registry_release_unyank_operations",
        prefix: "registry_unyank_receipt",
        scope: "release_id",
        parent: "registry_module_releases",
        parent_key: "id",
        proof: UNYANK_PROOF,
        additional_collision: "o.release_id=NEW.release_id AND (o.expected_revision=NEW.expected_revision OR o.idempotency_key=NEW.idempotency_key)",
    },
    ReceiptGuard {
        table: "registry_owner_transfer_operations",
        prefix: "registry_owner_transfer_receipt",
        scope: "slug",
        parent: "registry_module_owners",
        parent_key: "slug",
        proof: OWNER_PROOF,
        additional_collision: "o.slug=NEW.slug AND o.expected_revision=NEW.expected_revision",
    },
    ReceiptGuard {
        table: "registry_validation_job_enqueue_operations",
        prefix: "registry_enqueue_receipt",
        scope: "request_id",
        parent: "registry_publish_requests",
        parent_key: "id",
        proof: ENQUEUE_PROOF,
        additional_collision: "NEW.queued AND o.queued AND (o.validation_job_id=NEW.validation_job_id OR (o.request_id=NEW.request_id AND o.resulting_request_revision IS NOT NULL AND o.expected_revision=NEW.expected_revision))",
    },
    ReceiptGuard {
        table: "registry_validation_stage_report_operations",
        prefix: "registry_stage_report_receipt",
        scope: "request_id",
        parent: "registry_publish_requests",
        parent_key: "id",
        proof: STAGE_PROOF,
        additional_collision: "o.request_id=NEW.request_id AND o.resulting_request_revision=NEW.resulting_request_revision",
    },
];

impl ReceiptGuard {
    fn collision(&self) -> String {
        let Self {
            table,
            scope,
            additional_collision,
            ..
        } = self;
        let mut predicate = format!(
            "EXISTS (SELECT 1 FROM {table} o WHERE o.operation_id=NEW.operation_id OR (o.{scope}=NEW.{scope} AND o.idempotency_key=NEW.idempotency_key) OR ({additional_collision}))"
        );
        let other = match *table {
            "registry_release_yank_operations" => Some("registry_release_unyank_operations"),
            "registry_release_unyank_operations" => Some("registry_release_yank_operations"),
            _ => None,
        };
        if let Some(other) = other {
            predicate.push_str(&format!(" OR EXISTS (SELECT 1 FROM {other} o WHERE o.release_id=NEW.release_id AND (o.idempotency_key=NEW.idempotency_key OR o.expected_revision=NEW.expected_revision))"));
        }
        predicate
    }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = SupportedBackend::new(manager.get_database_backend())?;
        // Legacy enqueue receipts did not record the resulting revision.
        // Keep NULL as unproven history; no inference from a later aggregate.
        db.execute_unprepared(match backend {
            SupportedBackend::Postgres => "ALTER TABLE registry_validation_job_enqueue_operations ADD COLUMN resulting_request_revision BIGINT",
            SupportedBackend::Sqlite => "ALTER TABLE registry_validation_job_enqueue_operations ADD COLUMN resulting_request_revision INTEGER",
        }).await?;

        for guard in GUARDS {
            let ReceiptGuard {
                table,
                prefix,
                scope,
                parent,
                parent_key,
                proof,
                ..
            } = guard;
            let collision = guard.collision();
            match backend {
                SupportedBackend::Postgres => {
                    let digest_check = if prefix == "registry_create_receipt" {
                        " OR NEW.command_digest !~ '^[0-9a-f]{64}$'"
                    } else {
                        ""
                    };
                    let child_lock = match prefix {
                        "registry_enqueue_receipt" => {
                            "PERFORM 1 FROM registry_validation_jobs WHERE id=NEW.validation_job_id FOR KEY SHARE NOWAIT;"
                        }
                        "registry_stage_report_receipt" => {
                            "PERFORM 1 FROM registry_validation_stages WHERE id=NEW.stage_id FOR KEY SHARE NOWAIT;"
                        }
                        _ => "",
                    };
                    db.execute_unprepared(&format!("CREATE FUNCTION {prefix}_settlement_guard() RETURNS TRIGGER LANGUAGE plpgsql AS $$
                        BEGIN
                          IF TG_OP <> 'INSERT' THEN RAISE EXCEPTION 'registry command receipt is immutable'; END IF;
                          PERFORM 1 FROM {parent} WHERE {parent_key}=NEW.{scope} FOR UPDATE NOWAIT;
                          {child_lock}
                          IF NOT EXISTS ({proof}){digest_check} THEN RAISE EXCEPTION 'registry command receipt requires exact owner effect'; END IF;
                          IF {collision} THEN RAISE EXCEPTION 'registry command receipt already exists'; END IF;
                          RETURN NEW;
                        END $$")).await?;
                    db.execute_unprepared(&format!("CREATE TRIGGER {prefix}_settlement_guard BEFORE INSERT OR UPDATE OR DELETE ON {table} FOR EACH ROW EXECUTE FUNCTION {prefix}_settlement_guard()")).await?;
                }
                SupportedBackend::Sqlite => {
                    let type_check = if prefix == "registry_create_receipt" {
                        " OR NEW.command_digest GLOB '*[^0-9a-f]*'"
                    } else if matches!(
                        prefix,
                        "registry_enqueue_receipt" | "registry_stage_report_receipt"
                    ) {
                        " OR typeof(NEW.expected_revision)<>'integer' OR typeof(NEW.resulting_request_revision)<>'integer'"
                    } else {
                        " OR typeof(NEW.expected_revision)<>'integer'"
                    };
                    db.execute_unprepared(&format!("CREATE TRIGGER {prefix}_insert_guard BEFORE INSERT ON {table} BEGIN
                        SELECT CASE WHEN NOT EXISTS ({proof}){type_check} THEN RAISE(ABORT,'registry command receipt requires exact owner effect') END;
                        SELECT CASE WHEN {collision} OR EXISTS (SELECT 1 FROM {table} o WHERE o.rowid=NEW.rowid) THEN RAISE(ABORT,'registry command receipt already exists') END;
                        END")).await?;
                    db.execute_unprepared(&format!("CREATE TRIGGER {prefix}_update_guard BEFORE UPDATE ON {table} BEGIN SELECT RAISE(ABORT,'registry command receipt is immutable'); END")).await?;
                    db.execute_unprepared(&format!("CREATE TRIGGER {prefix}_delete_guard BEFORE DELETE ON {table} BEGIN SELECT RAISE(ABORT,'registry command receipt is immutable'); END")).await?;
                }
            }
        }
        match backend {
            SupportedBackend::Postgres => db.execute_unprepared("CREATE FUNCTION registry_create_request_author_guard() RETURNS TRIGGER LANGUAGE plpgsql AS $$ BEGIN IF NEW.requested_by_principal IS DISTINCT FROM OLD.requested_by_principal THEN RAISE EXCEPTION 'registry request author is immutable'; END IF; RETURN NEW; END $$; CREATE TRIGGER registry_create_request_author_guard BEFORE UPDATE OF requested_by_principal ON registry_publish_requests FOR EACH ROW EXECUTE FUNCTION registry_create_request_author_guard()").await?,
            SupportedBackend::Sqlite => db.execute_unprepared("CREATE TRIGGER registry_create_request_author_guard BEFORE UPDATE OF requested_by_principal ON registry_publish_requests WHEN NEW.requested_by_principal IS NOT OLD.requested_by_principal BEGIN SELECT RAISE(ABORT,'registry request author is immutable'); END").await?,
        };
        // Preserve identities referenced by the immutable receipts. Jobs have
        // immutable identity from claim migration 000349; stages may evolve
        // in place but the reported attempt must never be relabeled.
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared("ALTER TABLE registry_validation_job_enqueue_operations ADD CONSTRAINT registry_enqueue_job_receipt_fk FOREIGN KEY (validation_job_id) REFERENCES registry_validation_jobs(id) ON DELETE RESTRICT NOT VALID; ALTER TABLE registry_validation_stage_report_operations ADD CONSTRAINT registry_stage_report_receipt_fk FOREIGN KEY (stage_id) REFERENCES registry_validation_stages(id) ON DELETE RESTRICT NOT VALID").await?;
                db.execute_unprepared("CREATE FUNCTION registry_reported_stage_identity_guard() RETURNS TRIGGER LANGUAGE plpgsql AS $$ BEGIN
                    IF TG_OP='INSERT' THEN PERFORM 1 FROM registry_publish_requests WHERE id=NEW.request_id FOR UPDATE NOWAIT; IF EXISTS (SELECT 1 FROM registry_validation_stages s WHERE s.id=NEW.id OR (s.request_id=NEW.request_id AND s.stage_key=NEW.stage_key AND s.attempt_number=NEW.attempt_number)) THEN RAISE EXCEPTION 'validation stage identity already exists'; END IF; RETURN NEW; END IF;
                    IF TG_OP='DELETE' THEN IF EXISTS (SELECT 1 FROM registry_validation_stage_report_operations o WHERE o.stage_id=OLD.id) THEN RAISE EXCEPTION 'reported validation stage is retained'; END IF; RETURN OLD; END IF;
                    IF NEW.id IS DISTINCT FROM OLD.id OR NEW.request_id IS DISTINCT FROM OLD.request_id OR NEW.stage_key IS DISTINCT FROM OLD.stage_key OR NEW.attempt_number IS DISTINCT FROM OLD.attempt_number THEN RAISE EXCEPTION 'validation stage identity is immutable'; END IF; RETURN NEW; END $$").await?;
                db.execute_unprepared("CREATE TRIGGER registry_reported_stage_identity_guard BEFORE INSERT OR UPDATE OR DELETE ON registry_validation_stages FOR EACH ROW EXECUTE FUNCTION registry_reported_stage_identity_guard()").await?;
                db.execute_unprepared("CREATE FUNCTION registry_receipted_job_delete_guard() RETURNS TRIGGER LANGUAGE plpgsql AS $$ BEGIN IF EXISTS (SELECT 1 FROM registry_validation_job_enqueue_operations o WHERE o.validation_job_id=OLD.id) THEN RAISE EXCEPTION 'receipted validation job is retained'; END IF; RETURN OLD; END $$").await?;
                db.execute_unprepared("CREATE TRIGGER registry_receipted_job_delete_guard BEFORE DELETE ON registry_validation_jobs FOR EACH ROW EXECUTE FUNCTION registry_receipted_job_delete_guard()").await?;
            }
            SupportedBackend::Sqlite => {
                for table in [
                    "registry_publish_requests",
                    "registry_publish_request_review_operations",
                    "registry_publication_operations",
                ] {
                    db.execute_unprepared(&format!("CREATE TRIGGER {table}_receipt_rowid_insert_guard BEFORE INSERT ON {table} WHEN EXISTS (SELECT 1 FROM {table} o WHERE o.rowid=NEW.rowid) BEGIN SELECT RAISE(ABORT,'registry receipt row identity already exists'); END")).await?;
                    if table == "registry_publish_requests" {
                        db.execute_unprepared(&format!("CREATE TRIGGER {table}_receipt_rowid_update_guard BEFORE UPDATE ON {table} WHEN NEW.rowid IS NOT OLD.rowid BEGIN SELECT RAISE(ABORT,'registry request row identity is immutable'); END")).await?;
                    }
                }
                db.execute_unprepared("CREATE TRIGGER registry_reported_stage_identity_guard BEFORE UPDATE ON registry_validation_stages WHEN NEW.rowid IS NOT OLD.rowid OR NEW.id IS NOT OLD.id OR NEW.request_id IS NOT OLD.request_id OR NEW.stage_key IS NOT OLD.stage_key OR NEW.attempt_number IS NOT OLD.attempt_number BEGIN SELECT RAISE(ABORT,'validation stage identity is immutable'); END").await?;
                db.execute_unprepared("CREATE TRIGGER registry_reported_stage_replace_guard BEFORE INSERT ON registry_validation_stages WHEN EXISTS (SELECT 1 FROM registry_validation_stages s WHERE s.rowid=NEW.rowid OR s.id=NEW.id OR (s.request_id=NEW.request_id AND s.stage_key=NEW.stage_key AND s.attempt_number=NEW.attempt_number)) BEGIN SELECT RAISE(ABORT,'validation stage identity already exists'); END").await?;
                db.execute_unprepared("CREATE TRIGGER registry_reported_stage_delete_guard BEFORE DELETE ON registry_validation_stages WHEN EXISTS (SELECT 1 FROM registry_validation_stage_report_operations o WHERE o.stage_id=OLD.id) BEGIN SELECT RAISE(ABORT,'reported validation stage is retained'); END").await?;
                db.execute_unprepared("CREATE TRIGGER registry_receipted_job_delete_guard BEFORE DELETE ON registry_validation_jobs WHEN EXISTS (SELECT 1 FROM registry_validation_job_enqueue_operations o WHERE o.validation_job_id=OLD.id) BEGIN SELECT RAISE(ABORT,'receipted validation job is retained'); END").await?;
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "registry command receipt evidence cannot be discarded safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::Database;

    #[tokio::test]
    async fn sqlite_command_receipts_require_exact_effect_and_preserve_legacy_history() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("CREATE TABLE registry_publish_requests (id TEXT PRIMARY KEY, revision INTEGER, status TEXT, requested_by_principal TEXT, publisher_principal TEXT);
            CREATE TABLE registry_module_releases (id TEXT PRIMARY KEY, slug TEXT, version TEXT, status TEXT, yanked_by_principal TEXT);
            CREATE TABLE registry_release_authority_revisions (slug TEXT, version TEXT, revision INTEGER);
            CREATE TABLE registry_module_owners (slug TEXT PRIMARY KEY, revision INTEGER, owner_principal TEXT, bound_by_principal TEXT);
            CREATE TABLE registry_validation_jobs (id TEXT PRIMARY KEY, request_id TEXT, status TEXT);
            CREATE TABLE registry_validation_stages (id TEXT PRIMARY KEY, request_id TEXT, stage_key TEXT, status TEXT, attempt_number INTEGER);
            CREATE TABLE registry_publish_request_review_operations (operation_id TEXT PRIMARY KEY);
            CREATE TABLE registry_publication_operations (operation_id TEXT PRIMARY KEY);
            CREATE TABLE registry_publish_request_create_operations (operation_id TEXT PRIMARY KEY, request_id TEXT, idempotency_key TEXT, command_digest TEXT, actor_principal TEXT);
            CREATE TABLE registry_release_yank_operations (operation_id TEXT PRIMARY KEY, release_id TEXT, idempotency_key TEXT, expected_revision INTEGER, resulting_status TEXT, actor_principal TEXT);
            CREATE TABLE registry_release_unyank_operations (operation_id TEXT PRIMARY KEY, release_id TEXT, idempotency_key TEXT, expected_revision INTEGER, resulting_status TEXT);
            CREATE TABLE registry_owner_transfer_operations (operation_id TEXT PRIMARY KEY, slug TEXT, idempotency_key TEXT, expected_revision INTEGER, previous_owner_principal TEXT, new_owner_principal TEXT, actor_principal TEXT);
            CREATE TABLE registry_validation_job_enqueue_operations (operation_id TEXT PRIMARY KEY, request_id TEXT, idempotency_key TEXT, expected_revision INTEGER, request_status TEXT, queued INTEGER, validation_job_id TEXT);
            CREATE TABLE registry_validation_stage_report_operations (operation_id TEXT PRIMARY KEY, request_id TEXT, idempotency_key TEXT, expected_revision INTEGER, resulting_request_revision INTEGER, stage_id TEXT, stage_key TEXT, status TEXT);
            INSERT INTO registry_publish_requests VALUES ('rpr_' || replace(hex(zeroblob(32)), '0', 'a'),1,'draft','actor','actor'),('q',3,'validating','actor','actor'),('s',5,'approved','actor','actor');
            INSERT INTO registry_module_releases VALUES ('release','sample','1.0.0','yanked','actor');
            INSERT INTO registry_release_authority_revisions VALUES ('sample','1.0.0',2);
            INSERT INTO registry_module_owners VALUES ('sample',2,'new','actor');
            INSERT INTO registry_validation_jobs VALUES ('old','q','failed'),('job','q','queued');
            INSERT INTO registry_validation_stages VALUES ('stage','s','compile','running',1);
            INSERT INTO registry_validation_job_enqueue_operations VALUES ('legacy','q','old',2,'validating',1,'old')").await.unwrap();
        Migration.up(&SchemaManager::new(&db)).await.unwrap();
        db.execute_unprepared("INSERT INTO registry_publish_request_create_operations SELECT 'create',id,'key',substr(id,5),'actor' FROM registry_publish_requests WHERE status='draft';
            INSERT INTO registry_release_yank_operations VALUES ('yank','release','key',1,'yanked','actor');
            INSERT INTO registry_owner_transfer_operations VALUES ('transfer','sample','key',1,'old','new','actor');
            INSERT INTO registry_validation_job_enqueue_operations VALUES ('enqueue','q','key',2,'validating',1,'job',3);
            INSERT INTO registry_validation_job_enqueue_operations VALUES ('observe','q','observe',3,'validating',0,'job',3);
            INSERT INTO registry_validation_stage_report_operations VALUES ('report','s','key',4,5,'stage','compile','running')").await.unwrap();
        for invalid in [
            "UPDATE registry_publish_request_create_operations SET command_digest='fake'",
            "DELETE FROM registry_publish_request_create_operations",
            "INSERT OR REPLACE INTO registry_publish_request_create_operations SELECT 'new',request_id,'new-key',command_digest,actor_principal FROM registry_publish_request_create_operations",
            "UPDATE registry_publish_requests SET requested_by_principal='new'",
            "INSERT INTO registry_release_yank_operations VALUES ('duplicate','release','other',1,'yanked','actor')",
            "UPDATE registry_release_yank_operations SET expected_revision=2",
            "DELETE FROM registry_owner_transfer_operations",
            "INSERT INTO registry_owner_transfer_operations VALUES ('other','sample','other',1,'old','new','actor')",
            "INSERT INTO registry_owner_transfer_operations VALUES ('wrong','sample','other',1,'old','wrong','actor')",
            "UPDATE registry_validation_job_enqueue_operations SET resulting_request_revision=3 WHERE operation_id='legacy'",
            "DELETE FROM registry_validation_job_enqueue_operations WHERE operation_id='enqueue'",
            "INSERT INTO registry_validation_job_enqueue_operations VALUES ('duplicate','q','other',2,'validating',1,'job',3)",
            "INSERT INTO registry_validation_job_enqueue_operations VALUES ('invalid','q','invalid',3,'validating',0,'old',3)",
            "INSERT INTO registry_validation_job_enqueue_operations VALUES ('invalid','q','invalid',3,'validating',0,'job',4)",
            "INSERT OR REPLACE INTO registry_validation_job_enqueue_operations (rowid,operation_id,request_id,idempotency_key,expected_revision,request_status,queued,validation_job_id,resulting_request_revision) SELECT rowid,'replacement','q','replacement',3,'validating',0,'job',3 FROM registry_validation_job_enqueue_operations WHERE operation_id='legacy'",
            "DELETE FROM registry_validation_jobs WHERE id='old'",
            "UPDATE registry_validation_stage_report_operations SET status='passed'",
            "INSERT INTO registry_validation_stage_report_operations VALUES ('duplicate','s','other',4,5,'stage','compile','running')",
            "INSERT INTO registry_validation_stage_report_operations VALUES ('wrong','s','other',4,5,'stage','compile','passed')",
            "UPDATE registry_validation_stages SET attempt_number=2",
            "INSERT OR REPLACE INTO registry_validation_stages VALUES ('stage','s','compile','running',2)",
            "DELETE FROM registry_validation_stages",
        ] {
            assert!(db.execute_unprepared(invalid).await.is_err(), "{invalid}");
        }
        db.execute_unprepared("UPDATE registry_module_releases SET status='active'; UPDATE registry_release_authority_revisions SET revision=3").await.unwrap();
        assert!(db.execute_unprepared("INSERT INTO registry_release_unyank_operations VALUES ('bad','release','key',2,'active')").await.is_err());
        db.execute_unprepared("INSERT INTO registry_release_unyank_operations VALUES ('unyank','release','valid',2,'active'); UPDATE registry_validation_stages SET status='passed'; UPDATE registry_publish_requests SET revision=6 WHERE id='s'").await.unwrap();
        assert!(
            db.execute_unprepared("DELETE FROM registry_release_unyank_operations")
                .await
                .is_err()
        );
        let row = db.query_one_raw(sea_orm::Statement::from_string(sea_orm::DbBackend::Sqlite, "SELECT resulting_request_revision FROM registry_validation_job_enqueue_operations WHERE operation_id='legacy'")).await.unwrap().unwrap();
        assert_eq!(
            row.try_get::<Option<i64>>("", "resulting_request_revision")
                .unwrap(),
            None
        );
    }
}
