//! Preserve irreversible revocation and the release's security revision witness.
use sea_orm::{ConnectionTrait, Statement};
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE FUNCTION module_artifact_security_state_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP IN ('DELETE', 'TRUNCATE') THEN
        RAISE EXCEPTION 'Artifact security witness cannot be removed' USING ERRCODE = '23514';
    END IF;
    IF TG_OP = 'INSERT' THEN
        IF NEW.revision <> 1 OR NEW.status NOT IN ('quarantined', 'revoked') THEN
            RAISE EXCEPTION 'Invalid initial artifact security state' USING ERRCODE = '23514';
        END IF;
    ELSE
        IF ROW(NEW.module_slug, NEW.module_version, NEW.payload_digest)
                IS DISTINCT FROM ROW(OLD.module_slug, OLD.module_version, OLD.payload_digest)
           OR OLD.status = 'revoked'
           OR NEW.status = OLD.status
           OR OLD.revision = 9223372036854775807 THEN
            RAISE EXCEPTION 'Invalid artifact security state transition' USING ERRCODE = '23514';
        END IF;
        IF NEW.revision <> OLD.revision + 1 THEN
            RAISE EXCEPTION 'Artifact security revision must advance by one' USING ERRCODE = '23514';
        END IF;
    END IF;
    -- Match the existing slug gate. Late maintenance DML may already own
    -- a tuple, so never wait beneath it.
    IF NOT pg_try_advisory_xact_lock(hashtextextended(
        'rustok:module-artifact-platform:' || NEW.module_slug, 0)) THEN
        RAISE EXCEPTION 'Artifact security slug fence busy' USING ERRCODE = '55P03';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_artifact_security_state_guard
BEFORE INSERT OR UPDATE OR DELETE ON module_artifact_security_states
FOR EACH ROW EXECUTE FUNCTION module_artifact_security_state_guard();
CREATE TRIGGER module_artifact_security_state_no_truncate
BEFORE TRUNCATE ON module_artifact_security_states
FOR EACH STATEMENT EXECUTE FUNCTION module_artifact_security_state_guard();
"#;

const SQLITE: &str = r#"
CREATE TRIGGER module_artifact_security_state_insert
BEFORE INSERT ON module_artifact_security_states
WHEN typeof(NEW.revision) <> 'integer' OR NEW.revision <> 1
 OR NEW.status NOT IN ('quarantined', 'revoked')
 OR EXISTS (SELECT 1 FROM module_artifact_security_states
     WHERE (module_slug = NEW.module_slug AND module_version = NEW.module_version
            AND payload_digest = NEW.payload_digest) OR rowid = NEW.rowid)
BEGIN SELECT RAISE(ABORT, 'Invalid initial artifact security state or witness replacement'); END;
CREATE TRIGGER module_artifact_security_state_update
BEFORE UPDATE ON module_artifact_security_states
WHEN NEW.rowid IS NOT OLD.rowid OR NEW.module_slug IS NOT OLD.module_slug
 OR NEW.module_version IS NOT OLD.module_version OR NEW.payload_digest IS NOT OLD.payload_digest
 OR OLD.status = 'revoked' OR NEW.status = OLD.status
 OR typeof(OLD.revision) <> 'integer' OR typeof(NEW.revision) <> 'integer'
 OR OLD.revision >= 9223372036854775807 OR NEW.revision <> OLD.revision + 1
BEGIN SELECT RAISE(ABORT, 'Invalid artifact security state transition'); END;
CREATE TRIGGER module_artifact_security_state_delete
BEFORE DELETE ON module_artifact_security_states
BEGIN SELECT RAISE(ABORT, 'Artifact security witness cannot be removed'); END;
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = SupportedBackend::new(manager.get_database_backend())?;
        let (storage_check, guards) = match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(
                    "LOCK TABLE module_artifact_security_states IN SHARE ROW EXCLUSIVE MODE",
                )
                .await?;
                let visibility = db.query_one_raw(Statement::from_string(
                    backend.db_backend(),
                    "SELECT NOT row_security_active('module_artifact_security_states'::regclass) AS visible",
                )).await?.ok_or_else(|| DbErr::Migration("security visibility unavailable".into()))?;
                if !visibility.try_get::<bool>("", "visible")? {
                    return Err(DbErr::Migration(
                        "artifact security migration requires complete visibility".into(),
                    ));
                }
                ("", POSTGRES)
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(
                    "UPDATE module_artifact_security_states SET revision=revision WHERE 1=0",
                )
                .await?;
                (" OR typeof(revision) <> 'integer'", SQLITE)
            }
        };
        if db.query_one_raw(Statement::from_string(
            backend.db_backend(),
            format!("SELECT 1 AS invalid FROM module_artifact_security_states WHERE revision < 1 OR (revision = 1 AND status = 'clear'){storage_check} LIMIT 1"),
        )).await?.is_some() {
            return Err(DbErr::Migration("invalid artifact security witness; offline recovery required".into()));
        }
        db.execute_unprepared(guards).await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "artifact security witness integrity cannot be downgraded safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{Database, DbBackend};

    const BASELINE: &str = "INSERT INTO module_artifact_security_states
        (module_slug,module_version,payload_digest,revision,status,policy_revision,reason_code,reason_detail,changed_by)
        VALUES ('sample','1.0.0','sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',1,'quarantined','test','test','test','00000000-0000-0000-0000-000000000001')";
    const INVALID: &[&str] = &[
        "DELETE FROM module_artifact_security_states",
        "UPDATE module_artifact_security_states SET revision=1,status='clear'",
        "UPDATE module_artifact_security_states SET revision=3,status='clear'",
        "UPDATE module_artifact_security_states SET revision=2",
        "UPDATE module_artifact_security_states SET module_slug='other',revision=2,status='clear'",
    ];

    async fn verify_transitions(db: &sea_orm::DatabaseConnection) {
        for sql in INVALID {
            assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
        }
        for initial in ["2,'quarantined'", "1,'clear'"] {
            let sql = BASELINE
                .replace("'sample'", "'fresh'")
                .replace("1,'quarantined'", initial);
            assert!(db.execute_unprepared(&sql).await.is_err(), "{sql}");
        }
        db.execute_unprepared("UPDATE module_artifact_security_states SET revision=2,status='clear' WHERE module_slug='sample'").await.unwrap();
        db.execute_unprepared("UPDATE module_artifact_security_states SET revision=3,status='revoked' WHERE module_slug='sample'").await.unwrap();
        assert!(db.execute_unprepared("UPDATE module_artifact_security_states SET revision=4,status='clear' WHERE module_slug='sample'").await.is_err());
        let row = db.query_one_raw(Statement::from_string(db.get_database_backend(),
            "SELECT revision,status FROM module_artifact_security_states WHERE module_slug='sample'",
        )).await.unwrap().unwrap();
        assert_eq!(row.try_get::<i64>("", "revision").unwrap(), 3);
        assert_eq!(row.try_get::<String>("", "status").unwrap(), "revoked");
    }

    #[tokio::test]
    async fn sqlite_security_state_witness_is_monotonic_and_revocation_terminal() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let manager = SchemaManager::new(&db);
        super::super::m20260722_000036_artifact_security_state::Migration
            .up(&manager)
            .await
            .unwrap();
        db.execute_unprepared(BASELINE).await.unwrap();
        Migration.up(&manager).await.unwrap();
        db.execute_unprepared("PRAGMA recursive_triggers = OFF")
            .await
            .unwrap();
        assert!(
            db.execute_unprepared(&BASELINE.replace("INSERT INTO", "INSERT OR REPLACE INTO"))
                .await
                .is_err()
        );
        assert!(
            db.execute_unprepared(
                "UPDATE module_artifact_security_states SET revision=2.5,status='clear'"
            )
            .await
            .is_err()
        );
        assert!(db.execute_unprepared("INSERT OR REPLACE INTO module_artifact_security_states (rowid,module_slug,module_version,payload_digest,revision,status,policy_revision,reason_code,reason_detail,changed_by,changed_at) SELECT rowid,'alias',module_version,payload_digest,revision,status,policy_revision,reason_code,reason_detail,changed_by,changed_at FROM module_artifact_security_states WHERE module_slug='sample'").await.is_err());
        verify_transitions(&db).await;
    }

    #[tokio::test]
    #[ignore = "requires disposable RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema privileges"]
    async fn postgres_security_state_witness_is_monotonic_and_revocation_terminal() {
        let mut options = sea_orm::ConnectOptions::new(
            std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap(),
        );
        options.max_connections(1).min_connections(1);
        let db = Database::connect(options).await.unwrap();
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        let schema = format!("security_witness_{}", uuid::Uuid::new_v4().simple());
        db.execute_unprepared(&format!(
            "CREATE SCHEMA {schema}; SET search_path TO {schema}"
        ))
        .await
        .unwrap();
        // Migration's explicit table lock requires a transaction on PostgreSQL;
        // run setup/migration through the same transaction as the real runner.
        let tx = sea_orm::TransactionTrait::begin(&db).await.unwrap();
        let manager = SchemaManager::new(&tx);
        super::super::m20260722_000036_artifact_security_state::Migration
            .up(&manager)
            .await
            .unwrap();
        tx.execute_unprepared(BASELINE).await.unwrap();
        Migration.up(&manager).await.unwrap();
        tx.commit().await.unwrap();
        assert!(
            db.execute_unprepared("TRUNCATE module_artifact_security_states")
                .await
                .is_err()
        );
        verify_transitions(&db).await;
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }
}
