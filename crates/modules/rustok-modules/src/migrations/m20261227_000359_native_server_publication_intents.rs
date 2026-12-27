//! Immutable prepublication reservation, separate from the verified receipt.
//! A receipt must bind to the exact inventory reserved before external I/O.
use crate::backend::SupportedBackend;
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const TABLE: &str = r#"
CREATE TABLE module_native_server_publication_intents (
    build_id TEXT PRIMARY KEY NOT NULL REFERENCES module_native_candidate_build_inputs(build_id),
    lease_id TEXT NOT NULL UNIQUE REFERENCES module_native_candidate_build_leases(lease_id),
    publication_id TEXT NOT NULL UNIQUE,
    attempt_id TEXT NOT NULL UNIQUE,
    intent_json TEXT NOT NULL,
    authority_json TEXT NOT NULL
);
"#;

const POSTGRES: &str = r#"
CREATE FUNCTION module_native_server_intent_guard() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    base_revision BIGINT;
    base_hash TEXT;
    candidate JSONB;
    lease RECORD;
    intent JSONB;
    authority JSONB;
    now_ms BIGINT;
BEGIN
    IF TG_OP <> 'INSERT' THEN
        RAISE EXCEPTION 'native server signing intent is immutable' USING ERRCODE='23514';
    END IF;
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'native server signing intent requires READ COMMITTED' USING ERRCODE='23514';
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
    intent := NEW.intent_json::jsonb;
    authority := NEW.authority_json::jsonb;
    IF NOT FOUND OR base_revision IS NULL OR candidate IS NULL
       OR EXISTS (SELECT 1 FROM module_native_server_publications s WHERE s.build_id=NEW.build_id OR s.publication_id=NEW.publication_id)
       OR (candidate #>> '{binding,candidate,base_revision}') IS DISTINCT FROM base_revision::TEXT
       OR (candidate #>> '{binding,candidate,base_manifest_hash}') IS DISTINCT FROM base_hash
       OR lease.lease_id IS DISTINCT FROM NEW.lease_id
       OR NOT (lease.issued_at_ms <= now_ms AND now_ms < lease.effective_expiry)
       OR (intent #>> '{attempt_id}') IS DISTINCT FROM NEW.attempt_id
       OR (intent #>> '{publication_id}') IS DISTINCT FROM NEW.publication_id
       OR (intent #>> '{lease_request,build_id}') IS DISTINCT FROM NEW.build_id
       OR (intent #>> '{lease_request,request_id}') IS DISTINCT FROM lease.request_id
       OR (intent #>> '{lease_id}') IS DISTINCT FROM NEW.lease_id
       OR (intent #>> '{inventory,identity,lease_id}') IS DISTINCT FROM NEW.lease_id
       OR (intent #>> '{inventory,identity,worker_id}') IS DISTINCT FROM lease.worker_id
       OR (intent #> '{inventory,identity,binding}') IS DISTINCT FROM (candidate -> 'binding')
       OR (intent #>> '{inventory,identity,overlay_digest}') IS DISTINCT FROM (candidate ->> 'overlay_digest')
       OR (authority ->> 'worker_id') IS DISTINCT FROM lease.worker_id
       OR (intent ->> 'policy_revision') IS DISTINCT FROM (authority ->> 'policy_revision')
       OR (intent ->> 'registry') IS DISTINCT FROM (authority ->> 'registry')
       OR (intent ->> 'repository') IS DISTINCT FROM (authority ->> 'repository')
       OR (intent #>> '{inventory,identity,target}') IS DISTINCT FROM (authority ->> 'target')
       OR (intent #>> '{inventory,identity,source_lock_digest}') IS DISTINCT FROM (authority ->> 'source_lock_digest')
       OR (intent #>> '{inventory,identity,toolchain_digest}') IS DISTINCT FROM (authority ->> 'toolchain_digest')
       OR (intent #>> '{inventory,identity,publisher_config_digest}') IS DISTINCT FROM (authority ->> 'publisher_config_digest')
    THEN RAISE EXCEPTION 'native server signing intent requires current source, lease and reviewed inventory' USING ERRCODE='23514'; END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_native_server_intent_guard
BEFORE INSERT OR UPDATE OR DELETE ON module_native_server_publication_intents
FOR EACH ROW EXECUTE FUNCTION module_native_server_intent_guard();
CREATE TRIGGER module_native_server_intent_no_truncate
BEFORE TRUNCATE ON module_native_server_publication_intents
FOR EACH STATEMENT EXECUTE FUNCTION module_native_server_intent_guard();
CREATE FUNCTION module_native_server_receipt_intent_guard() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    saved RECORD;
    receipt JSONB;
BEGIN
    SELECT * INTO saved FROM module_native_server_publication_intents WHERE build_id=NEW.build_id;
    receipt:=NEW.receipt_json::jsonb;
    IF NOT FOUND OR saved.lease_id IS DISTINCT FROM NEW.lease_id
       OR saved.publication_id IS DISTINCT FROM NEW.publication_id
       OR saved.attempt_id IS DISTINCT FROM (receipt #>> '{command,attempt_id}')
       OR (receipt -> 'inventory') IS DISTINCT FROM (saved.intent_json::jsonb -> 'inventory')
       OR (receipt -> 'authority') IS DISTINCT FROM saved.authority_json::jsonb
       OR (receipt #>> '{command,policy_revision}') IS DISTINCT FROM (saved.intent_json::jsonb ->> 'policy_revision')
       OR (receipt #>> '{command,artifact,registry}') IS DISTINCT FROM (saved.intent_json::jsonb ->> 'registry')
       OR (receipt #>> '{command,artifact,repository}') IS DISTINCT FROM (saved.intent_json::jsonb ->> 'repository')
       OR (receipt #>> '{command,signature,registry}') IS DISTINCT FROM (saved.intent_json::jsonb ->> 'registry')
       OR (receipt #>> '{command,signature,repository}') IS DISTINCT FROM (saved.intent_json::jsonb ->> 'repository')
    THEN RAISE EXCEPTION 'native server receipt requires exact signing intent' USING ERRCODE='23514'; END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_native_server_receipt_intent_guard BEFORE INSERT ON module_native_server_publications
FOR EACH ROW EXECUTE FUNCTION module_native_server_receipt_intent_guard();
"#;

const SQLITE: &str = r#"
CREATE TRIGGER module_native_server_intent_insert_guard BEFORE INSERT ON module_native_server_publication_intents
WHEN EXISTS (SELECT 1 FROM module_native_server_publication_intents i WHERE i.rowid=NEW.rowid
 OR i.build_id=NEW.build_id OR i.lease_id=NEW.lease_id OR i.publication_id=NEW.publication_id OR i.attempt_id=NEW.attempt_id)
 OR EXISTS (SELECT 1 FROM module_native_server_publications s WHERE s.build_id=NEW.build_id OR s.publication_id=NEW.publication_id)
 OR NOT EXISTS (
 SELECT 1 FROM platform_state p JOIN module_native_candidate_build_inputs i ON i.build_id=NEW.build_id
 JOIN module_native_candidate_build_leases l ON l.build_id=i.build_id AND l.lease_id=NEW.lease_id
 WHERE p.id='active'
 AND p.revision=json_extract(i.input_json,'$.binding.candidate.base_revision')
 AND p.manifest_hash=json_extract(i.input_json,'$.binding.candidate.base_manifest_hash')
 AND NOT EXISTS (SELECT 1 FROM module_native_candidate_build_leases later WHERE later.build_id=l.build_id AND later.expires_at_ms>l.expires_at_ms)
 AND l.issued_at_ms<=CAST(ROUND((julianday('now')-2440587.5)*86400000) AS INTEGER)
 AND COALESCE((SELECT max(r.expires_at_ms) FROM module_native_candidate_lease_renewals r WHERE r.lease_id=l.lease_id),l.expires_at_ms)
 >CAST(ROUND((julianday('now')-2440587.5)*86400000) AS INTEGER)
 AND json_extract(NEW.intent_json,'$.attempt_id')=NEW.attempt_id
 AND json_extract(NEW.intent_json,'$.publication_id')=NEW.publication_id
 AND json_extract(NEW.intent_json,'$.lease_request.build_id')=NEW.build_id
 AND json_extract(NEW.intent_json,'$.lease_request.request_id')=l.request_id
 AND json_extract(NEW.intent_json,'$.lease_id')=NEW.lease_id
 AND json_extract(NEW.intent_json,'$.inventory.identity.lease_id')=NEW.lease_id
 AND json_extract(NEW.intent_json,'$.inventory.identity.worker_id')=l.worker_id
 AND json_extract(NEW.intent_json,'$.inventory.identity.binding')=json_extract(i.input_json,'$.binding')
 AND json_extract(NEW.intent_json,'$.inventory.identity.overlay_digest')=json_extract(i.input_json,'$.overlay_digest')
 AND json_extract(NEW.authority_json,'$.worker_id')=l.worker_id
 AND json_extract(NEW.intent_json,'$.policy_revision')=json_extract(NEW.authority_json,'$.policy_revision')
 AND json_extract(NEW.intent_json,'$.registry')=json_extract(NEW.authority_json,'$.registry')
 AND json_extract(NEW.intent_json,'$.repository')=json_extract(NEW.authority_json,'$.repository')
 AND json_extract(NEW.intent_json,'$.inventory.identity.target')=json_extract(NEW.authority_json,'$.target')
 AND json_extract(NEW.intent_json,'$.inventory.identity.source_lock_digest')=json_extract(NEW.authority_json,'$.source_lock_digest')
 AND json_extract(NEW.intent_json,'$.inventory.identity.toolchain_digest')=json_extract(NEW.authority_json,'$.toolchain_digest')
 AND json_extract(NEW.intent_json,'$.inventory.identity.publisher_config_digest')=json_extract(NEW.authority_json,'$.publisher_config_digest')
 )
BEGIN SELECT RAISE(ABORT,'native server signing intent requires current source, lease and reviewed inventory'); END;
CREATE TRIGGER module_native_server_intent_no_update BEFORE UPDATE ON module_native_server_publication_intents
BEGIN SELECT RAISE(ABORT,'native server signing intent is immutable'); END;
CREATE TRIGGER module_native_server_intent_no_delete BEFORE DELETE ON module_native_server_publication_intents
BEGIN SELECT RAISE(ABORT,'native server signing intent is immutable'); END;
CREATE TRIGGER module_native_server_receipt_intent_guard BEFORE INSERT ON module_native_server_publications
WHEN NOT EXISTS (
 SELECT 1 FROM module_native_server_publication_intents i WHERE i.build_id=NEW.build_id
 AND i.lease_id=NEW.lease_id AND i.publication_id=NEW.publication_id
 AND i.attempt_id=json_extract(NEW.receipt_json,'$.command.attempt_id')
 AND json_extract(NEW.receipt_json,'$.inventory')=json_extract(i.intent_json,'$.inventory')
 AND json_extract(NEW.receipt_json,'$.authority')=json(i.authority_json)
 AND json_extract(NEW.receipt_json,'$.command.policy_revision')=json_extract(i.intent_json,'$.policy_revision')
 AND json_extract(NEW.receipt_json,'$.command.artifact.registry')=json_extract(i.intent_json,'$.registry')
 AND json_extract(NEW.receipt_json,'$.command.artifact.repository')=json_extract(i.intent_json,'$.repository')
 AND json_extract(NEW.receipt_json,'$.command.signature.registry')=json_extract(i.intent_json,'$.registry')
 AND json_extract(NEW.receipt_json,'$.command.signature.repository')=json_extract(i.intent_json,'$.repository')
 )
BEGIN SELECT RAISE(ABORT,'native server receipt requires exact signing intent'); END;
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
            db.execute_unprepared("LOCK TABLE module_native_server_publication_intents, module_native_server_publications IN ACCESS EXCLUSIVE MODE").await?;
        }
        if db
            .query_one_raw(sea_orm::Statement::from_string(
                manager.get_database_backend(),
                "SELECT 1 FROM module_native_server_publication_intents LIMIT 1",
            ))
            .await?
            .is_some()
        {
            return Err(DbErr::Migration(
                "native server signing intents require forward migration".into(),
            ));
        }
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared("DROP TRIGGER module_native_server_receipt_intent_guard ON module_native_server_publications; DROP TABLE module_native_server_publication_intents; DROP FUNCTION module_native_server_receipt_intent_guard(); DROP FUNCTION module_native_server_intent_guard()").await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared("DROP TRIGGER module_native_server_receipt_intent_guard; DROP TABLE module_native_server_publication_intents").await?;
            }
        }
        Ok(())
    }
}
