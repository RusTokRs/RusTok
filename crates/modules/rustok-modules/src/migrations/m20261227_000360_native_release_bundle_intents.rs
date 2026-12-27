//! Durable owner reservation of one signed complete native role bundle.
use crate::backend::SupportedBackend;
use sea_orm::{ConnectionTrait, Statement};
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const TABLE: &str = r#"
CREATE TABLE module_native_release_bundle_intents (
    build_id TEXT PRIMARY KEY REFERENCES module_native_server_publications(build_id),
    publication_id TEXT NOT NULL UNIQUE REFERENCES module_native_server_publications(publication_id),
    admission_id TEXT NOT NULL UNIQUE,
    attempt_id TEXT NOT NULL UNIQUE,
    command_json TEXT NOT NULL,
    authority_json TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    payload_digest TEXT NOT NULL
);
"#;

const POSTGRES: &str = r#"
CREATE FUNCTION module_native_bundle_intent_guard() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    b_revision BIGINT;
    b_hash TEXT;
    candidate JSONB;
    server JSONB;
    lease RECORD;
    command JSONB;
    authority JSONB;
    payload JSONB;
    now_ms BIGINT;
BEGIN
    IF TG_OP <> 'INSERT' THEN
        RAISE EXCEPTION 'native bundle signing intent is immutable' USING ERRCODE='23514';
    END IF;
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'native bundle signing intent requires READ COMMITTED' USING ERRCODE='23514';
    END IF;
    SELECT revision,manifest_hash INTO b_revision,b_hash FROM platform_state WHERE id='active' FOR SHARE NOWAIT;
    SELECT input_json::jsonb INTO candidate FROM module_native_candidate_build_inputs WHERE build_id=NEW.build_id FOR UPDATE NOWAIT;
    SELECT receipt_json::jsonb INTO server FROM module_native_server_publications WHERE build_id=NEW.build_id AND publication_id=NEW.publication_id;
    SELECT l.*, COALESCE((SELECT max(r.expires_at_ms) FROM module_native_candidate_lease_renewals r WHERE r.lease_id=l.lease_id),l.expires_at_ms) AS effective_expiry
    INTO lease FROM module_native_candidate_build_leases l WHERE l.build_id=NEW.build_id ORDER BY l.expires_at_ms DESC LIMIT 1;
    now_ms := floor(extract(epoch FROM clock_timestamp())*1000);
    command:=NEW.command_json::jsonb; authority:=NEW.authority_json::jsonb; payload:=NEW.payload_json::jsonb;
    IF NOT FOUND OR candidate IS NULL OR server IS NULL OR b_revision IS NULL
       OR EXISTS (SELECT 1 FROM module_native_release_admissions a WHERE a.build_id=NEW.build_id OR a.publication_id=NEW.publication_id OR a.admission_id=NEW.admission_id)
       OR (candidate #>> '{binding,candidate,base_revision}') IS DISTINCT FROM b_revision::TEXT
       OR (candidate #>> '{binding,candidate,base_manifest_hash}') IS DISTINCT FROM b_hash
       OR lease.lease_id IS DISTINCT FROM (server #>> '{command,lease_id}')
       OR NOT (lease.issued_at_ms<=now_ms AND now_ms<lease.effective_expiry)
       OR (command ->> 'build_id') IS DISTINCT FROM NEW.build_id
       OR (command ->> 'publication_id') IS DISTINCT FROM NEW.publication_id
       OR (command #>> '{context,idempotency_key}') IS DISTINCT FROM NEW.admission_id
       OR (command ->> 'attempt_id') IS DISTINCT FROM NEW.attempt_id
       OR (payload ->> 'attempt_id') IS DISTINCT FROM NEW.attempt_id
       OR (payload ->> 'contract') IS DISTINCT FROM 'rustok.native-server.release-bundle'
       OR (payload -> 'publication') IS DISTINCT FROM server
       OR (authority -> 'publication') IS DISTINCT FROM (server -> 'authority')
       OR (payload -> 'build_evidence') IS DISTINCT FROM (command -> 'build_evidence')
       OR (payload -> 'test_evidence') IS DISTINCT FROM (command -> 'test_evidence')
       OR (payload ->> 'release_policy_revision') IS DISTINCT FROM (authority ->> 'policy_revision')
       OR (payload ->> 'reviewer_identity') IS DISTINCT FROM (authority ->> 'reviewer_identity')
       OR (payload ->> 'build_inputs_digest') IS DISTINCT FROM (authority ->> 'expected_build_inputs_digest')
       OR NEW.payload_digest !~ '^sha256:[0-9a-f]{64}$'
    THEN RAISE EXCEPTION 'native bundle signing intent requires live reviewed publication' USING ERRCODE='23514'; END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_native_bundle_intent_guard BEFORE INSERT OR UPDATE OR DELETE ON module_native_release_bundle_intents
FOR EACH ROW EXECUTE FUNCTION module_native_bundle_intent_guard();
CREATE TRIGGER module_native_bundle_intent_no_truncate BEFORE TRUNCATE ON module_native_release_bundle_intents
FOR EACH STATEMENT EXECUTE FUNCTION module_native_bundle_intent_guard();
CREATE FUNCTION module_native_bundle_admission_intent_guard() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE saved RECORD; receipt JSONB;
BEGIN
    SELECT * INTO saved FROM module_native_release_bundle_intents WHERE build_id=NEW.build_id;
    receipt:=NEW.receipt_json::jsonb;
    IF NOT FOUND OR saved.publication_id IS DISTINCT FROM NEW.publication_id OR saved.admission_id IS DISTINCT FROM NEW.admission_id
       OR saved.attempt_id IS DISTINCT FROM (receipt #>> '{command,qualification,attempt_id}')
       OR saved.command_json::jsonb IS DISTINCT FROM (receipt #> '{command,qualification}')
       OR saved.payload_json::jsonb IS DISTINCT FROM (receipt -> 'bundle_payload')
       OR saved.payload_digest IS DISTINCT FROM (receipt ->> 'payload_digest')
    THEN RAISE EXCEPTION 'native release admission requires exact bundle signing intent' USING ERRCODE='23514'; END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_native_bundle_admission_intent_guard BEFORE INSERT ON module_native_release_admissions
FOR EACH ROW EXECUTE FUNCTION module_native_bundle_admission_intent_guard();
"#;

const SQLITE: &str = r#"
CREATE TRIGGER module_native_bundle_intent_guard BEFORE INSERT ON module_native_release_bundle_intents
WHEN EXISTS (SELECT 1 FROM module_native_release_bundle_intents i WHERE i.rowid=NEW.rowid OR i.build_id=NEW.build_id
 OR i.publication_id=NEW.publication_id OR i.admission_id=NEW.admission_id OR i.attempt_id=NEW.attempt_id)
 OR EXISTS (SELECT 1 FROM module_native_release_admissions a WHERE a.build_id=NEW.build_id OR a.publication_id=NEW.publication_id OR a.admission_id=NEW.admission_id)
 OR NOT EXISTS (
 SELECT 1 FROM platform_state p JOIN module_native_candidate_build_inputs c ON c.build_id=NEW.build_id
 JOIN module_native_server_publications s ON s.build_id=c.build_id AND s.publication_id=NEW.publication_id
 JOIN module_native_candidate_build_leases l ON l.build_id=c.build_id AND l.lease_id=json_extract(s.receipt_json,'$.command.lease_id')
 WHERE p.id='active' AND p.revision=json_extract(c.input_json,'$.binding.candidate.base_revision')
 AND p.manifest_hash=json_extract(c.input_json,'$.binding.candidate.base_manifest_hash')
 AND NOT EXISTS (SELECT 1 FROM module_native_candidate_build_leases later WHERE later.build_id=l.build_id AND later.expires_at_ms>l.expires_at_ms)
 AND l.issued_at_ms<=CAST(ROUND((julianday('now')-2440587.5)*86400000) AS INTEGER)
 AND COALESCE((SELECT max(r.expires_at_ms) FROM module_native_candidate_lease_renewals r WHERE r.lease_id=l.lease_id),l.expires_at_ms)>CAST(ROUND((julianday('now')-2440587.5)*86400000) AS INTEGER)
 AND json_extract(NEW.command_json,'$.build_id')=NEW.build_id
 AND json_extract(NEW.command_json,'$.publication_id')=NEW.publication_id
 AND json_extract(NEW.command_json,'$.context.idempotency_key')=NEW.admission_id
 AND json_extract(NEW.command_json,'$.attempt_id')=NEW.attempt_id
 AND json_extract(NEW.payload_json,'$.attempt_id')=NEW.attempt_id
 AND json_extract(NEW.payload_json,'$.contract')='rustok.native-server.release-bundle'
 AND json_extract(NEW.payload_json,'$.publication')=json(s.receipt_json)
 AND json_extract(NEW.authority_json,'$.publication')=json_extract(s.receipt_json,'$.authority')
 AND json_extract(NEW.payload_json,'$.build_evidence')=json_extract(NEW.command_json,'$.build_evidence')
 AND json_extract(NEW.payload_json,'$.test_evidence')=json_extract(NEW.command_json,'$.test_evidence')
 AND json_extract(NEW.payload_json,'$.release_policy_revision')=json_extract(NEW.authority_json,'$.policy_revision')
 AND json_extract(NEW.payload_json,'$.reviewer_identity')=json_extract(NEW.authority_json,'$.reviewer_identity')
 AND json_extract(NEW.payload_json,'$.build_inputs_digest')=json_extract(NEW.authority_json,'$.expected_build_inputs_digest')
 AND length(NEW.payload_digest)=71 AND substr(NEW.payload_digest,1,7)='sha256:' AND substr(NEW.payload_digest,8) NOT GLOB '*[^0-9a-f]*'
 )
BEGIN SELECT RAISE(ABORT,'native bundle signing intent requires live reviewed publication'); END;
CREATE TRIGGER module_native_bundle_intent_no_update BEFORE UPDATE ON module_native_release_bundle_intents
BEGIN SELECT RAISE(ABORT,'native bundle signing intent is immutable'); END;
CREATE TRIGGER module_native_bundle_intent_no_delete BEFORE DELETE ON module_native_release_bundle_intents
BEGIN SELECT RAISE(ABORT,'native bundle signing intent is immutable'); END;
CREATE TRIGGER module_native_bundle_admission_intent_guard BEFORE INSERT ON module_native_release_admissions
WHEN NOT EXISTS (
 SELECT 1 FROM module_native_release_bundle_intents i WHERE i.build_id=NEW.build_id
 AND i.publication_id=NEW.publication_id AND i.admission_id=NEW.admission_id
 AND i.attempt_id=json_extract(NEW.receipt_json,'$.command.qualification.attempt_id')
 AND json(i.command_json)=json_extract(NEW.receipt_json,'$.command.qualification')
 AND json(i.payload_json)=json_extract(NEW.receipt_json,'$.bundle_payload')
 AND i.payload_digest=json_extract(NEW.receipt_json,'$.payload_digest')
 )
BEGIN SELECT RAISE(ABORT,'native release admission requires exact bundle signing intent'); END;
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
            db.execute_unprepared("LOCK TABLE module_native_release_bundle_intents, module_native_release_admissions IN ACCESS EXCLUSIVE MODE").await?;
        }
        if db
            .query_one_raw(Statement::from_string(
                manager.get_database_backend(),
                "SELECT 1 FROM module_native_release_bundle_intents LIMIT 1",
            ))
            .await?
            .is_some()
        {
            return Err(DbErr::Migration(
                "native bundle signing intents require forward migration".into(),
            ));
        }
        match backend {
            SupportedBackend::Postgres => db.execute_unprepared("DROP TRIGGER module_native_bundle_admission_intent_guard ON module_native_release_admissions; DROP TABLE module_native_release_bundle_intents; DROP FUNCTION module_native_bundle_admission_intent_guard(); DROP FUNCTION module_native_bundle_intent_guard()").await?,
            SupportedBackend::Sqlite => db.execute_unprepared("DROP TRIGGER module_native_bundle_admission_intent_guard; DROP TABLE module_native_release_bundle_intents").await?,
        };
        Ok(())
    }
}
