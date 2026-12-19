//! Immutable authenticated storage IAM admission/revocation history.
use crate::backend::SupportedBackend;
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const PG: &str = r#"
CREATE TABLE module_artifact_storage_principal_changes (
    evidence_id UUID PRIMARY KEY CHECK(evidence_id<>'00000000-0000-0000-0000-000000000000'),
    identity_digest TEXT NOT NULL CHECK(identity_digest ~ '^sha256:[0-9a-f]{64}$'),
    purpose TEXT NOT NULL CHECK(purpose IN ('generation','generation_issuer','restore_cleanup','restore_issuer')),
    action TEXT NOT NULL CHECK(action IN ('admit','revoke')),
    manifest_json TEXT NOT NULL CHECK(octet_length(manifest_json)<=4096 AND jsonb_typeof(manifest_json::jsonb)='object'),
    recorded_at TIMESTAMPTZ NOT NULL,
    UNIQUE(identity_digest,action),
    FOREIGN KEY(identity_digest) REFERENCES module_artifact_storage_principal_purposes(identity_digest) DEFERRABLE INITIALLY DEFERRED
);
CREATE FUNCTION module_storage_principal_change_guard() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
    IF current_setting('transaction_isolation')<>'read committed'
        OR row_security_active('module_artifact_storage_principal_changes'::regclass)
        OR row_security_active('module_artifact_storage_principal_history'::regclass)
        OR row_security_active('module_artifact_storage_principal_purposes'::regclass) THEN
        RAISE EXCEPTION 'storage principal change visibility or isolation incomplete' USING ERRCODE='23514';
    END IF;
    LOCK TABLE module_artifact_storage_principal_changes IN SHARE ROW EXCLUSIVE MODE NOWAIT;
    IF NOT EXISTS(SELECT 1 FROM module_artifact_storage_principal_history WHERE singleton=1)
        OR (NEW.action='admit' AND EXISTS(SELECT 1 FROM module_artifact_storage_principal_purposes WHERE identity_digest=NEW.identity_digest))
        OR (NEW.action='revoke' AND NOT EXISTS(
            SELECT 1 FROM module_artifact_storage_principal_purposes p
            WHERE p.identity_digest=NEW.identity_digest AND p.purpose=NEW.purpose
              AND (EXISTS(SELECT 1 FROM module_artifact_storage_principal_history h
                    WHERE jsonb_extract_path_text(h.allowed_json::jsonb,p.identity_digest)=p.purpose)
                OR EXISTS(SELECT 1 FROM module_artifact_storage_principal_changes c
                    WHERE c.identity_digest=p.identity_digest AND c.purpose=p.purpose AND c.action='admit')))) THEN
        RAISE EXCEPTION 'storage principal change conflicts with permanent history' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_storage_principal_change_insert BEFORE INSERT ON module_artifact_storage_principal_changes
    FOR EACH ROW EXECUTE FUNCTION module_storage_principal_change_guard();
CREATE TRIGGER module_storage_principal_change_immutable BEFORE UPDATE OR DELETE ON module_artifact_storage_principal_changes
    FOR EACH ROW EXECUTE FUNCTION module_storage_principal_purpose_immutable();
CREATE TRIGGER module_storage_principal_change_no_truncate BEFORE TRUNCATE ON module_artifact_storage_principal_changes
    FOR EACH STATEMENT EXECUTE FUNCTION module_storage_principal_purpose_immutable();
"#;

const SQLITE: &str = r#"
CREATE TABLE module_artifact_storage_principal_changes (
    evidence_id TEXT PRIMARY KEY NOT NULL CHECK(length(evidence_id)=36 AND evidence_id<>'00000000-0000-0000-0000-000000000000' AND substr(evidence_id,9,1)='-' AND substr(evidence_id,14,1)='-' AND substr(evidence_id,19,1)='-' AND substr(evidence_id,24,1)='-' AND length(replace(evidence_id,'-',''))=32 AND replace(evidence_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    identity_digest TEXT NOT NULL CHECK(length(identity_digest)=71 AND substr(identity_digest,1,7)='sha256:' AND substr(identity_digest,8) NOT GLOB '*[^0-9a-f]*'),
    purpose TEXT NOT NULL CHECK(purpose IN ('generation','generation_issuer','restore_cleanup','restore_issuer')),
    action TEXT NOT NULL CHECK(action IN ('admit','revoke')),
    manifest_json TEXT NOT NULL CHECK(length(CAST(manifest_json AS BLOB))<=4096 AND json_valid(manifest_json) AND json_type(manifest_json)='object'),
    recorded_at TEXT NOT NULL,
    UNIQUE(identity_digest,action),
    FOREIGN KEY(identity_digest) REFERENCES module_artifact_storage_principal_purposes(identity_digest) DEFERRABLE INITIALLY DEFERRED
) WITHOUT ROWID;
CREATE TRIGGER module_storage_principal_change_insert BEFORE INSERT ON module_artifact_storage_principal_changes
WHEN EXISTS(SELECT 1 FROM module_artifact_storage_principal_changes WHERE evidence_id=NEW.evidence_id OR (identity_digest=NEW.identity_digest AND action=NEW.action))
 OR NOT EXISTS(SELECT 1 FROM module_artifact_storage_principal_history WHERE singleton=1)
 OR (NEW.action='admit' AND EXISTS(SELECT 1 FROM module_artifact_storage_principal_purposes WHERE identity_digest=NEW.identity_digest))
 OR (NEW.action='revoke' AND NOT EXISTS(
    SELECT 1 FROM module_artifact_storage_principal_purposes p WHERE p.identity_digest=NEW.identity_digest AND p.purpose=NEW.purpose
    AND (EXISTS(SELECT 1 FROM module_artifact_storage_principal_history h JOIN json_each(h.allowed_json) j
        WHERE j.key=p.identity_digest AND j.type='text' AND j.value=p.purpose)
      OR EXISTS(SELECT 1 FROM module_artifact_storage_principal_changes c
        WHERE c.identity_digest=p.identity_digest AND c.purpose=p.purpose AND c.action='admit'))))
BEGIN SELECT RAISE(ABORT,'storage principal change conflicts with permanent history'); END;
CREATE TRIGGER module_storage_principal_change_no_update BEFORE UPDATE ON module_artifact_storage_principal_changes
BEGIN SELECT RAISE(ABORT,'storage principal change is permanent'); END;
CREATE TRIGGER module_storage_principal_change_no_delete BEFORE DELETE ON module_artifact_storage_principal_changes
BEGIN SELECT RAISE(ABORT,'storage principal change is permanent'); END;
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        match SupportedBackend::new(manager.get_database_backend())? {
            SupportedBackend::Postgres => {
                db.execute_unprepared(PG).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(SQLITE).await?;
            }
        }
        Ok(())
    }
    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "storage principal changes cannot be discarded".into(),
        ))
    }
}
