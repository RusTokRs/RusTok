//! Immutable admission of a separately verified signed complete native role
//! manifest. The owner service verifies cryptography and policy; the database
//! guards linkage, current serving base, live lease and immutable history.
use crate::backend::SupportedBackend;
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const TABLE: &str = r#"
CREATE TABLE module_native_release_admissions (
    build_id TEXT PRIMARY KEY REFERENCES module_native_server_publications(build_id),
    publication_id TEXT NOT NULL UNIQUE REFERENCES module_native_server_publications(publication_id),
    admission_id TEXT NOT NULL UNIQUE,
    receipt_json TEXT NOT NULL
);
"#;

const POSTGRES: &str = r#"
CREATE FUNCTION module_native_release_admission_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
    base_revision BIGINT;
    base_hash TEXT;
    candidate JSONB;
    publication JSONB;
    lease RECORD;
    receipt JSONB;
    now_ms BIGINT;
BEGIN
    IF TG_OP <> 'INSERT' THEN
        RAISE EXCEPTION 'native release admission history is immutable' USING ERRCODE='23514';
    END IF;
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'native release admission requires READ COMMITTED' USING ERRCODE='23514';
    END IF;
    SELECT revision, manifest_hash INTO base_revision, base_hash
      FROM platform_state WHERE id='active' FOR SHARE NOWAIT;
    SELECT input_json::jsonb INTO candidate FROM module_native_candidate_build_inputs
      WHERE build_id=NEW.build_id FOR UPDATE NOWAIT;
    SELECT receipt_json::jsonb INTO publication FROM module_native_server_publications
      WHERE build_id=NEW.build_id AND publication_id=NEW.publication_id;
    SELECT l.*, COALESCE((SELECT max(r.expires_at_ms)
        FROM module_native_candidate_lease_renewals r WHERE r.lease_id=l.lease_id),
        l.expires_at_ms) AS effective_expiry INTO lease
      FROM module_native_candidate_build_leases l WHERE l.build_id=NEW.build_id
      ORDER BY l.expires_at_ms DESC LIMIT 1;
    now_ms := floor(extract(epoch FROM clock_timestamp()) * 1000);
    receipt := NEW.receipt_json::jsonb;
    IF NOT FOUND OR base_revision IS NULL OR candidate IS NULL OR publication IS NULL
       OR (candidate #>> '{binding,candidate,base_revision}') IS DISTINCT FROM base_revision::TEXT
       OR (candidate #>> '{binding,candidate,base_manifest_hash}') IS DISTINCT FROM base_hash
       OR lease.lease_id IS DISTINCT FROM (publication #>> '{command,lease_id}')
       OR NOT (lease.issued_at_ms <= now_ms AND now_ms < lease.effective_expiry)
       OR (receipt #>> '{command,qualification,build_id}') IS DISTINCT FROM NEW.build_id
       OR (receipt #>> '{command,qualification,publication_id}') IS DISTINCT FROM NEW.publication_id
       OR (receipt #>> '{command,qualification,context,idempotency_key}') IS DISTINCT FROM NEW.admission_id
       OR (receipt #> '{command,qualification,context,tenant_id}') IS DISTINCT FROM 'null'::jsonb
       OR (receipt #> '{bundle_payload,publication}') IS DISTINCT FROM publication
       OR (receipt #> '{bundle_payload,build_evidence}') IS DISTINCT FROM (receipt #> '{command,qualification,build_evidence}')
       OR (receipt #> '{bundle_payload,test_evidence}') IS DISTINCT FROM (receipt #> '{command,qualification,test_evidence}')
       OR (receipt #>> '{bundle_payload,contract}') IS DISTINCT FROM 'rustok.native-server.release-bundle'
       OR jsonb_typeof(receipt #> '{bundle_payload,selected_roles,roles}') IS DISTINCT FROM 'array'
       OR jsonb_array_length(receipt #> '{bundle_payload,selected_roles,roles}') NOT BETWEEN 1 AND 6
       OR COALESCE(receipt ->> 'payload_digest','') !~ '^sha256:[0-9a-f]{64}$'
    THEN RAISE EXCEPTION 'native release admission requires matching current publication and lease' USING ERRCODE='23514'; END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_native_release_admission_guard
BEFORE INSERT OR UPDATE OR DELETE ON module_native_release_admissions
FOR EACH ROW EXECUTE FUNCTION module_native_release_admission_guard();
CREATE TRIGGER module_native_release_admission_no_truncate
BEFORE TRUNCATE ON module_native_release_admissions
FOR EACH STATEMENT EXECUTE FUNCTION module_native_release_admission_guard();
"#;

const SQLITE: &str = r#"
CREATE TRIGGER module_native_release_admission_insert_guard
BEFORE INSERT ON module_native_release_admissions
WHEN EXISTS (SELECT 1 FROM module_native_release_admissions r
             WHERE r.rowid=NEW.rowid OR r.build_id=NEW.build_id
                OR r.publication_id=NEW.publication_id OR r.admission_id=NEW.admission_id)
 OR NOT EXISTS (
    SELECT 1 FROM platform_state p
    JOIN module_native_candidate_build_inputs i ON i.build_id=NEW.build_id
    JOIN module_native_server_publications s ON s.build_id=i.build_id AND s.publication_id=NEW.publication_id
    JOIN module_native_candidate_build_leases l ON l.build_id=i.build_id AND l.lease_id=s.lease_id
    WHERE p.id='active'
      AND p.revision=json_extract(i.input_json,'$.binding.candidate.base_revision')
      AND p.manifest_hash=json_extract(i.input_json,'$.binding.candidate.base_manifest_hash')
      AND NOT EXISTS (SELECT 1 FROM module_native_candidate_build_leases later
        WHERE later.build_id=l.build_id AND later.expires_at_ms>l.expires_at_ms)
      AND l.issued_at_ms<=CAST(ROUND((julianday('now')-2440587.5)*86400000) AS INTEGER)
      AND COALESCE((SELECT max(r.expires_at_ms) FROM module_native_candidate_lease_renewals r WHERE r.lease_id=l.lease_id),l.expires_at_ms)
          >CAST(ROUND((julianday('now')-2440587.5)*86400000) AS INTEGER)
      AND json_extract(NEW.receipt_json,'$.command.qualification.build_id')=NEW.build_id
      AND json_extract(NEW.receipt_json,'$.command.qualification.publication_id')=NEW.publication_id
      AND json_extract(NEW.receipt_json,'$.command.qualification.context.idempotency_key')=NEW.admission_id
      AND json_type(NEW.receipt_json,'$.command.qualification.context.tenant_id')='null'
      AND json_extract(NEW.receipt_json,'$.bundle_payload.publication')=json(s.receipt_json)
      AND json_extract(NEW.receipt_json,'$.bundle_payload.build_evidence')=json_extract(NEW.receipt_json,'$.command.qualification.build_evidence')
      AND json_extract(NEW.receipt_json,'$.bundle_payload.test_evidence')=json_extract(NEW.receipt_json,'$.command.qualification.test_evidence')
      AND json_extract(NEW.receipt_json,'$.bundle_payload.contract')='rustok.native-server.release-bundle'
      AND json_type(NEW.receipt_json,'$.bundle_payload.selected_roles.roles')='array'
      AND json_array_length(NEW.receipt_json,'$.bundle_payload.selected_roles.roles') BETWEEN 1 AND 6
      AND length(json_extract(NEW.receipt_json,'$.payload_digest'))=71
      AND substr(json_extract(NEW.receipt_json,'$.payload_digest'),1,7)='sha256:'
      AND substr(json_extract(NEW.receipt_json,'$.payload_digest'),8) NOT GLOB '*[^0-9a-f]*'
 )
BEGIN SELECT RAISE(ABORT,'native release admission requires matching current publication and lease'); END;
CREATE TRIGGER module_native_release_admission_no_update
BEFORE UPDATE ON module_native_release_admissions
BEGIN SELECT RAISE(ABORT,'native release admission history is immutable'); END;
CREATE TRIGGER module_native_release_admission_no_delete
BEFORE DELETE ON module_native_release_admissions
BEGIN SELECT RAISE(ABORT,'native release admission history is immutable'); END;
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let guards = match SupportedBackend::new(manager.get_database_backend())? {
            SupportedBackend::Postgres => POSTGRES,
            SupportedBackend::Sqlite => SQLITE,
        };
        manager
            .get_connection()
            .execute_unprepared(&format!("{TABLE}{guards}"))
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = SupportedBackend::new(manager.get_database_backend())?;
        if backend == SupportedBackend::Postgres {
            db.execute_unprepared(
                "LOCK TABLE module_native_release_admissions IN ACCESS EXCLUSIVE MODE",
            )
            .await?;
        }
        if db
            .query_one_raw(sea_orm::Statement::from_string(
                manager.get_database_backend(),
                "SELECT 1 FROM module_native_release_admissions LIMIT 1",
            ))
            .await?
            .is_some()
        {
            return Err(DbErr::Migration(
                "verified native release admissions require forward migration".into(),
            ));
        }
        db.execute_unprepared("DROP TABLE module_native_release_admissions")
            .await?;
        if backend == SupportedBackend::Postgres {
            db.execute_unprepared("DROP FUNCTION module_native_release_admission_guard()")
                .await?;
        }
        Ok(())
    }
}
