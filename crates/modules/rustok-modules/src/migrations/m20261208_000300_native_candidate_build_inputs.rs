use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE TABLE module_native_candidate_build_inputs (
    build_id TEXT PRIMARY KEY CHECK (length(build_id) = 36),
    idempotency_key TEXT NOT NULL UNIQUE CHECK (length(idempotency_key) = 36),
    input_json TEXT NOT NULL CHECK (jsonb_typeof(input_json::jsonb) = 'object'),
    admitted_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE FUNCTION module_native_candidate_build_input_fresh() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
    payload JSONB := NEW.input_json::jsonb;
    active_revision BIGINT;
    active_hash TEXT;
BEGIN
    SELECT revision, manifest_hash INTO active_revision, active_hash
      FROM platform_state WHERE id = 'active' FOR SHARE NOWAIT;
    IF NOT FOUND
       OR (payload #>> '{binding,build_id}') IS DISTINCT FROM NEW.build_id
       OR (payload ->> 'idempotency_key') IS DISTINCT FROM NEW.idempotency_key
       OR (payload #>> '{binding,candidate,base_revision}') IS DISTINCT FROM active_revision::TEXT
       OR (payload #>> '{binding,candidate,base_manifest_hash}') IS DISTINCT FROM active_hash THEN
        RAISE EXCEPTION 'native candidate build intake requires the current serving base' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_native_candidate_build_input_fresh
BEFORE INSERT ON module_native_candidate_build_inputs FOR EACH ROW
EXECUTE FUNCTION module_native_candidate_build_input_fresh();
CREATE FUNCTION module_native_candidate_build_input_immutable() RETURNS trigger
LANGUAGE plpgsql AS $$ BEGIN
    RAISE EXCEPTION 'native candidate build intake is immutable' USING ERRCODE='23514';
END $$;
CREATE TRIGGER module_native_candidate_build_input_immutable
BEFORE UPDATE OR DELETE ON module_native_candidate_build_inputs FOR EACH ROW
EXECUTE FUNCTION module_native_candidate_build_input_immutable();
CREATE TRIGGER module_native_candidate_build_input_no_truncate
BEFORE TRUNCATE ON module_native_candidate_build_inputs FOR EACH STATEMENT
EXECUTE FUNCTION module_native_candidate_build_input_immutable();
"#;

const SQLITE: &str = r#"
CREATE TABLE module_native_candidate_build_inputs (
    build_id TEXT NOT NULL PRIMARY KEY CHECK (length(build_id) = 36),
    idempotency_key TEXT NOT NULL UNIQUE CHECK (length(idempotency_key) = 36),
    input_json TEXT NOT NULL CHECK (json_valid(input_json) AND json_type(input_json) = 'object'),
    admitted_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00','now'))
);
-- BEFORE INSERT also blocks INSERT OR REPLACE regardless of recursive_triggers.
CREATE TRIGGER module_native_candidate_build_input_insert_guard
BEFORE INSERT ON module_native_candidate_build_inputs
WHEN EXISTS (
    SELECT 1 FROM module_native_candidate_build_inputs
    WHERE build_id=NEW.build_id OR idempotency_key=NEW.idempotency_key
) OR NOT EXISTS (
    SELECT 1 FROM platform_state WHERE id='active'
      AND NEW.build_id=json_extract(NEW.input_json, '$.binding.build_id')
      AND NEW.idempotency_key=json_extract(NEW.input_json, '$.idempotency_key')
      AND revision=json_extract(NEW.input_json, '$.binding.candidate.base_revision')
      AND manifest_hash=json_extract(NEW.input_json, '$.binding.candidate.base_manifest_hash')
)
BEGIN SELECT RAISE(ABORT, 'native candidate build intake requires a new identity and current serving base'); END;
CREATE TRIGGER module_native_candidate_build_input_no_update
BEFORE UPDATE ON module_native_candidate_build_inputs
BEGIN SELECT RAISE(ABORT, 'native candidate build intake is immutable'); END;
CREATE TRIGGER module_native_candidate_build_input_no_delete
BEFORE DELETE ON module_native_candidate_build_inputs
BEGIN SELECT RAISE(ABORT, 'native candidate build intake is immutable'); END;
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let sql = match SupportedBackend::new(manager.get_database_backend())? {
            SupportedBackend::Postgres => POSTGRES,
            SupportedBackend::Sqlite => SQLITE,
        };
        manager.get_connection().execute_unprepared(sql).await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "native candidate intake lineage cannot be removed by a down migration".to_string(),
        ))
    }
}
