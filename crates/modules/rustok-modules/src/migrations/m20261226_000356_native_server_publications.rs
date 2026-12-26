//! Verified native server publication receipts are immutable and may only
//! settle against the current admitted candidate and live native worker lease.
use crate::backend::SupportedBackend;
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const TABLE: &str = r#"
CREATE TABLE module_native_server_publications (
    build_id TEXT PRIMARY KEY REFERENCES module_native_candidate_build_inputs(build_id),
    lease_id TEXT NOT NULL UNIQUE REFERENCES module_native_candidate_build_leases(lease_id),
    publication_id TEXT NOT NULL UNIQUE,
    receipt_json TEXT NOT NULL
);
"#;

const POSTGRES: &str = r#"
CREATE FUNCTION module_native_server_publication_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
    base_revision BIGINT;
    base_hash TEXT;
    candidate JSONB;
    lease RECORD;
    receipt JSONB;
    now_ms BIGINT;
BEGIN
    IF TG_OP <> 'INSERT' THEN
        RAISE EXCEPTION 'native server publication history is immutable' USING ERRCODE='23514';
    END IF;
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'native publication requires READ COMMITTED' USING ERRCODE='23514';
    END IF;
    SELECT revision, manifest_hash INTO base_revision, base_hash
      FROM platform_state WHERE id='active' FOR SHARE NOWAIT;
    SELECT input_json::jsonb INTO candidate FROM module_native_candidate_build_inputs
      WHERE build_id=NEW.build_id FOR UPDATE NOWAIT;
    SELECT l.*, COALESCE((SELECT max(r.expires_at_ms)
        FROM module_native_candidate_lease_renewals r WHERE r.lease_id=l.lease_id),
        l.expires_at_ms) AS effective_expiry INTO lease
      FROM module_native_candidate_build_leases l WHERE l.build_id=NEW.build_id
      ORDER BY l.expires_at_ms DESC LIMIT 1;
    now_ms := floor(extract(epoch FROM clock_timestamp()) * 1000);
    receipt := NEW.receipt_json::jsonb;
    IF NOT FOUND OR base_revision IS NULL OR candidate IS NULL
       OR (candidate #>> '{binding,candidate,base_revision}') IS DISTINCT FROM base_revision::TEXT
       OR (candidate #>> '{binding,candidate,base_manifest_hash}') IS DISTINCT FROM base_hash
       OR lease.lease_id IS DISTINCT FROM NEW.lease_id
       OR NOT (lease.issued_at_ms <= now_ms AND now_ms < lease.effective_expiry)
       OR (receipt #>> '{command,publication_id}') IS DISTINCT FROM NEW.publication_id
       OR (receipt #>> '{command,lease_request,build_id}') IS DISTINCT FROM NEW.build_id
       OR (receipt #>> '{command,lease_request,request_id}') IS DISTINCT FROM lease.request_id
       OR (receipt #>> '{command,lease_id}') IS DISTINCT FROM NEW.lease_id
       OR (receipt #>> '{authority,worker_id}') IS DISTINCT FROM lease.worker_id
       OR (receipt #>> '{inventory,identity,lease_id}') IS DISTINCT FROM NEW.lease_id
       OR (receipt #>> '{inventory,identity,worker_id}') IS DISTINCT FROM lease.worker_id
       OR (receipt #> '{inventory,identity,binding}') IS DISTINCT FROM (candidate -> 'binding')
       OR (receipt #>> '{inventory,identity,overlay_digest}') IS DISTINCT FROM (candidate ->> 'overlay_digest')
    THEN RAISE EXCEPTION 'native server publication requires matching current lease and candidate' USING ERRCODE='23514'; END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_native_server_publication_guard
BEFORE INSERT OR UPDATE OR DELETE ON module_native_server_publications
FOR EACH ROW EXECUTE FUNCTION module_native_server_publication_guard();
CREATE TRIGGER module_native_server_publication_no_truncate
BEFORE TRUNCATE ON module_native_server_publications
FOR EACH STATEMENT EXECUTE FUNCTION module_native_server_publication_guard();
"#;

const SQLITE: &str = r#"
CREATE TRIGGER module_native_server_publication_insert_guard
BEFORE INSERT ON module_native_server_publications
WHEN EXISTS (SELECT 1 FROM module_native_server_publications r
             WHERE r.rowid=NEW.rowid OR r.build_id=NEW.build_id
                OR r.lease_id=NEW.lease_id OR r.publication_id=NEW.publication_id)
 OR NOT EXISTS (
    SELECT 1 FROM platform_state p JOIN module_native_candidate_build_inputs i ON i.build_id=NEW.build_id
    JOIN module_native_candidate_build_leases l ON l.build_id=i.build_id AND l.lease_id=NEW.lease_id
    WHERE p.id='active'
      AND p.revision=json_extract(i.input_json,'$.binding.candidate.base_revision')
      AND p.manifest_hash=json_extract(i.input_json,'$.binding.candidate.base_manifest_hash')
      AND NOT EXISTS (SELECT 1 FROM module_native_candidate_build_leases later
        WHERE later.build_id=l.build_id AND later.expires_at_ms>l.expires_at_ms)
      AND l.issued_at_ms<=CAST(ROUND((julianday('now')-2440587.5)*86400000) AS INTEGER)
      AND COALESCE((SELECT max(r.expires_at_ms) FROM module_native_candidate_lease_renewals r WHERE r.lease_id=l.lease_id),l.expires_at_ms)
          >CAST(ROUND((julianday('now')-2440587.5)*86400000) AS INTEGER)
      AND json_extract(NEW.receipt_json,'$.command.publication_id')=NEW.publication_id
      AND json_extract(NEW.receipt_json,'$.command.lease_request.build_id')=NEW.build_id
      AND json_extract(NEW.receipt_json,'$.command.lease_request.request_id')=l.request_id
      AND json_extract(NEW.receipt_json,'$.command.lease_id')=NEW.lease_id
      AND json_extract(NEW.receipt_json,'$.authority.worker_id')=l.worker_id
      AND json_extract(NEW.receipt_json,'$.inventory.identity.lease_id')=NEW.lease_id
      AND json_extract(NEW.receipt_json,'$.inventory.identity.worker_id')=l.worker_id
      AND json_extract(NEW.receipt_json,'$.inventory.identity.binding')=json_extract(i.input_json,'$.binding')
      AND json_extract(NEW.receipt_json,'$.inventory.identity.overlay_digest')=json_extract(i.input_json,'$.overlay_digest')
 )
BEGIN SELECT RAISE(ABORT,'native server publication requires matching current lease and candidate'); END;
CREATE TRIGGER module_native_server_publication_no_update
BEFORE UPDATE ON module_native_server_publications
BEGIN SELECT RAISE(ABORT,'native server publication history is immutable'); END;
CREATE TRIGGER module_native_server_publication_no_delete
BEFORE DELETE ON module_native_server_publications
BEGIN SELECT RAISE(ABORT,'native server publication history is immutable'); END;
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
                "LOCK TABLE module_native_server_publications IN ACCESS EXCLUSIVE MODE",
            )
            .await?;
        }
        if db
            .query_one_raw(sea_orm::Statement::from_string(
                manager.get_database_backend(),
                "SELECT 1 FROM module_native_server_publications LIMIT 1",
            ))
            .await?
            .is_some()
        {
            return Err(DbErr::Migration(
                "verified native server publications require forward migration".into(),
            ));
        }
        db.execute_unprepared("DROP TABLE module_native_server_publications")
            .await?;
        if backend == SupportedBackend::Postgres {
            db.execute_unprepared("DROP FUNCTION module_native_server_publication_guard()")
                .await?;
        }
        Ok(())
    }
}
