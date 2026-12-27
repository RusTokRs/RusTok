//! Independent exact target-bound installation review of an admitted release.
//! No worker assignment grants installation; no installer state is mutated.
use crate::backend::SupportedBackend;
use sea_orm::{ConnectionTrait, Statement};
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const TABLE: &str = r#"
CREATE TABLE module_native_release_install_grants (
    installation_id TEXT PRIMARY KEY,
    build_id TEXT NOT NULL REFERENCES module_native_release_admissions(build_id),
    admission_id TEXT NOT NULL REFERENCES module_native_release_admissions(admission_id),
    target_id TEXT NOT NULL,
    expires_at_ms BIGINT NOT NULL,
    grant_json TEXT NOT NULL,
    enabled INTEGER NOT NULL CHECK (enabled IN (0,1))
);
"#;

const POSTGRES: &str = r#"
CREATE FUNCTION module_native_release_install_grant_guard() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    base_revision BIGINT;
    base_hash TEXT;
    candidate JSONB;
    admission JSONB;
    authority JSONB;
    grant_doc JSONB;
BEGIN
    IF TG_OP = 'UPDATE' THEN
        IF NEW.installation_id IS DISTINCT FROM OLD.installation_id
           OR NEW.build_id IS DISTINCT FROM OLD.build_id OR NEW.admission_id IS DISTINCT FROM OLD.admission_id
           OR NEW.target_id IS DISTINCT FROM OLD.target_id OR NEW.expires_at_ms IS DISTINCT FROM OLD.expires_at_ms
           OR NEW.grant_json IS DISTINCT FROM OLD.grant_json OR NEW.enabled > OLD.enabled THEN
            RAISE EXCEPTION 'native install grant is immutable and cannot be restored' USING ERRCODE='23514';
        END IF;
        RETURN NEW;
    ELSIF TG_OP <> 'INSERT' THEN
        RAISE EXCEPTION 'native install grant history is immutable' USING ERRCODE='23514';
    END IF;
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'native install grants require READ COMMITTED' USING ERRCODE='23514';
    END IF;
    SELECT revision,manifest_hash INTO base_revision,base_hash FROM platform_state WHERE id='active' FOR SHARE NOWAIT;
    SELECT input_json::jsonb INTO candidate FROM module_native_candidate_build_inputs WHERE build_id=NEW.build_id FOR UPDATE NOWAIT;
    SELECT receipt_json::jsonb INTO admission FROM module_native_release_admissions
      WHERE build_id=NEW.build_id AND admission_id=NEW.admission_id;
    SELECT authority_json::jsonb INTO authority FROM module_native_release_bundle_intents WHERE build_id=NEW.build_id AND admission_id=NEW.admission_id;
    grant_doc:=NEW.grant_json::jsonb;
    IF NOT FOUND OR candidate IS NULL OR admission IS NULL OR base_revision IS NULL
       OR (candidate #>> '{binding,candidate,base_revision}') IS DISTINCT FROM base_revision::TEXT
       OR (candidate #>> '{binding,candidate,base_manifest_hash}') IS DISTINCT FROM base_hash
       OR NEW.enabled<>1 OR NEW.expires_at_ms<=floor(extract(epoch FROM clock_timestamp())*1000)
       OR NEW.installation_id=NEW.admission_id
       OR (grant_doc #>> '{request,context,idempotency_key}') IS DISTINCT FROM NEW.installation_id
       OR jsonb_typeof(grant_doc #> '{request,context,tenant_id}') IS DISTINCT FROM 'null'
       OR (grant_doc #>> '{request,build_id}') IS DISTINCT FROM NEW.build_id
       OR (grant_doc #>> '{request,admission_id}') IS DISTINCT FROM NEW.admission_id
       OR (grant_doc #>> '{request,target_id}') IS DISTINCT FROM NEW.target_id
       OR (grant_doc #>> '{request,expected_payload_digest}') IS DISTINCT FROM (admission ->> 'payload_digest')
       OR (grant_doc -> 'authority') IS DISTINCT FROM authority
       OR (grant_doc ->> 'expires_at_ms') IS DISTINCT FROM NEW.expires_at_ms::TEXT
    THEN RAISE EXCEPTION 'native install grant requires exact current admitted release and target' USING ERRCODE='23514'; END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_native_release_install_grant_guard BEFORE INSERT OR UPDATE OR DELETE ON module_native_release_install_grants
FOR EACH ROW EXECUTE FUNCTION module_native_release_install_grant_guard();
CREATE TRIGGER module_native_release_install_grant_no_truncate BEFORE TRUNCATE ON module_native_release_install_grants
FOR EACH STATEMENT EXECUTE FUNCTION module_native_release_install_grant_guard();
"#;

const SQLITE: &str = r#"
CREATE TRIGGER module_native_release_install_grant_insert_guard BEFORE INSERT ON module_native_release_install_grants
WHEN EXISTS (SELECT 1 FROM module_native_release_install_grants g WHERE g.rowid=NEW.rowid OR g.installation_id=NEW.installation_id)
 OR NEW.enabled<>1 OR NEW.installation_id=NEW.admission_id
 OR NEW.expires_at_ms<=CAST(ROUND((julianday('now')-2440587.5)*86400000) AS INTEGER)
 OR NOT EXISTS (
 SELECT 1 FROM platform_state p JOIN module_native_candidate_build_inputs c ON c.build_id=NEW.build_id
 JOIN module_native_release_admissions a ON a.build_id=c.build_id AND a.admission_id=NEW.admission_id
 JOIN module_native_release_bundle_intents b ON b.build_id=a.build_id AND b.admission_id=a.admission_id
 WHERE p.id='active' AND p.revision=json_extract(c.input_json,'$.binding.candidate.base_revision')
 AND p.manifest_hash=json_extract(c.input_json,'$.binding.candidate.base_manifest_hash')
 AND json_extract(NEW.grant_json,'$.request.context.idempotency_key')=NEW.installation_id
 AND json_type(NEW.grant_json,'$.request.context.tenant_id')='null'
 AND json_extract(NEW.grant_json,'$.request.build_id')=NEW.build_id
 AND json_extract(NEW.grant_json,'$.request.admission_id')=NEW.admission_id
 AND json_extract(NEW.grant_json,'$.request.target_id')=NEW.target_id
 AND json_extract(NEW.grant_json,'$.request.expected_payload_digest')=json_extract(a.receipt_json,'$.payload_digest')
 AND json_extract(NEW.grant_json,'$.authority')=json(b.authority_json)
 AND json_extract(NEW.grant_json,'$.expires_at_ms')=NEW.expires_at_ms
 )
BEGIN SELECT RAISE(ABORT,'native install grant requires exact current admitted release and target'); END;
CREATE TRIGGER module_native_release_install_grant_update_guard BEFORE UPDATE ON module_native_release_install_grants
WHEN NEW.rowid IS NOT OLD.rowid OR NEW.installation_id IS NOT OLD.installation_id
 OR NEW.build_id IS NOT OLD.build_id OR NEW.admission_id IS NOT OLD.admission_id
 OR NEW.target_id IS NOT OLD.target_id OR NEW.expires_at_ms IS NOT OLD.expires_at_ms
 OR NEW.grant_json IS NOT OLD.grant_json OR NEW.enabled > OLD.enabled
BEGIN SELECT RAISE(ABORT,'native install grant is immutable and cannot be restored'); END;
CREATE TRIGGER module_native_release_install_grant_no_delete BEFORE DELETE ON module_native_release_install_grants
BEGIN SELECT RAISE(ABORT,'native install grant history is immutable'); END;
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
                "LOCK TABLE module_native_release_install_grants IN ACCESS EXCLUSIVE MODE",
            )
            .await?;
        }
        if db
            .query_one_raw(Statement::from_string(
                manager.get_database_backend(),
                "SELECT 1 FROM module_native_release_install_grants LIMIT 1",
            ))
            .await?
            .is_some()
        {
            return Err(DbErr::Migration(
                "native release install grants require forward migration".into(),
            ));
        }
        db.execute_unprepared("DROP TABLE module_native_release_install_grants")
            .await?;
        if backend == SupportedBackend::Postgres {
            db.execute_unprepared("DROP FUNCTION module_native_release_install_grant_guard()")
                .await?;
        }
        Ok(())
    }
}
