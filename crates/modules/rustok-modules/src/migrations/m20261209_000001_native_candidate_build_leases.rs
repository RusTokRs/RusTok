use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

const TABLE: &str = r#"
CREATE TABLE module_native_candidate_build_leases (
    lease_id TEXT NOT NULL PRIMARY KEY CHECK (length(lease_id) = 36),
    request_id TEXT NOT NULL UNIQUE CHECK (length(request_id) = 36),
    build_id TEXT NOT NULL REFERENCES module_native_candidate_build_inputs(build_id) ON DELETE RESTRICT,
    worker_id TEXT NOT NULL CHECK (length(worker_id) = 36),
    issued_at_ms BIGINT NOT NULL CHECK (issued_at_ms > 0),
    expires_at_ms BIGINT NOT NULL CHECK (expires_at_ms - issued_at_ms = 900000)
);
CREATE INDEX idx_native_candidate_lease_expiry
    ON module_native_candidate_build_leases (build_id, expires_at_ms);
"#;

const POSTGRES: &str = r#"
CREATE FUNCTION module_native_candidate_lease_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
    base_revision BIGINT;
    base_hash TEXT;
    candidate JSONB;
    now_ms BIGINT;
BEGIN
    IF TG_OP <> 'INSERT' THEN
        RAISE EXCEPTION 'native candidate lease history is immutable' USING ERRCODE='23514';
    END IF;
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'native candidate lease requires READ COMMITTED' USING ERRCODE='23514';
    END IF;
    SELECT revision, manifest_hash INTO base_revision, base_hash
      FROM platform_state WHERE id = 'active' FOR SHARE NOWAIT;
    SELECT input_json::jsonb INTO candidate FROM module_native_candidate_build_inputs
      WHERE build_id = NEW.build_id FOR UPDATE NOWAIT;
    now_ms := floor(extract(epoch FROM clock_timestamp()) * 1000);
    IF NOT FOUND OR base_revision IS NULL
       OR (candidate #>> '{binding,candidate,base_revision}') IS DISTINCT FROM base_revision::TEXT
       OR (candidate #>> '{binding,candidate,base_manifest_hash}') IS DISTINCT FROM base_hash
       OR NEW.issued_at_ms > now_ms
       OR EXISTS (SELECT 1 FROM module_native_candidate_build_leases l
                  WHERE l.build_id = NEW.build_id AND l.expires_at_ms > NEW.issued_at_ms) THEN
        RAISE EXCEPTION 'native candidate lease requires a fresh base and nonoverlapping time' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_native_candidate_lease_guard
BEFORE INSERT OR UPDATE OR DELETE ON module_native_candidate_build_leases
FOR EACH ROW EXECUTE FUNCTION module_native_candidate_lease_guard();
CREATE TRIGGER module_native_candidate_lease_no_truncate
BEFORE TRUNCATE ON module_native_candidate_build_leases
FOR EACH STATEMENT EXECUTE FUNCTION module_native_candidate_lease_guard();
"#;

const SQLITE: &str = r#"
CREATE TRIGGER module_native_candidate_lease_insert_guard
BEFORE INSERT ON module_native_candidate_build_leases
WHEN typeof(NEW.issued_at_ms) <> 'integer' OR typeof(NEW.expires_at_ms) <> 'integer'
  OR NEW.issued_at_ms > CAST(ROUND((julianday('now') - 2440587.5) * 86400000) AS INTEGER)
  OR EXISTS (SELECT 1 FROM module_native_candidate_build_leases l
             WHERE l.rowid = NEW.rowid OR l.lease_id = NEW.lease_id OR l.request_id = NEW.request_id
                OR (l.build_id = NEW.build_id AND l.expires_at_ms > NEW.issued_at_ms))
  OR NOT EXISTS (
    SELECT 1 FROM platform_state p JOIN module_native_candidate_build_inputs i
      ON i.build_id = NEW.build_id WHERE p.id = 'active'
      AND p.revision = json_extract(i.input_json, '$.binding.candidate.base_revision')
      AND p.manifest_hash = json_extract(i.input_json, '$.binding.candidate.base_manifest_hash')
  )
BEGIN SELECT RAISE(ABORT, 'native candidate lease requires a fresh base and nonoverlapping time'); END;
CREATE TRIGGER module_native_candidate_lease_no_update
BEFORE UPDATE ON module_native_candidate_build_leases
BEGIN SELECT RAISE(ABORT, 'native candidate lease history is immutable'); END;
CREATE TRIGGER module_native_candidate_lease_no_delete
BEFORE DELETE ON module_native_candidate_build_leases
BEGIN SELECT RAISE(ABORT, 'native candidate lease history is immutable'); END;
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let backend =
            SupportedBackend::new(manager.get_database_backend()).map_err(sea_orm::DbErr::from)?;
        let guards = match backend {
            SupportedBackend::Postgres => POSTGRES,
            SupportedBackend::Sqlite => SQLITE,
        };
        manager
            .get_connection()
            .execute_unprepared(&format!("{TABLE}{guards}"))
            .await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "native candidate lease history cannot be removed by a down migration".into(),
        ))
    }
}
