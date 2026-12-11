//! Serialize durable CAS delete claims with retention-hold admission.
//! A persisted hold is conservatively protective until explicitly reaped.
use sea_orm::{ConnectionTrait, Statement};
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

// Use the actual serialized target, not a separately supplied identity key.
// Both a referrer's digest and its subject are protected, matching the
// owner retention snapshot. The view deliberately includes expired rows.
const POSTGRES: &str = r#"
CREATE FUNCTION module_retention_target_cas_digests(target jsonb)
RETURNS TABLE(digest text) LANGUAGE sql IMMUTABLE AS $$
    SELECT target #>> '{identity,digest}'
    WHERE target->>'target_type' IN ('SourceCasBlob','AdmittedPayloadCas','OciManifest','OciLayer','PlatformExecutableCas','OciReferrer')
    UNION ALL SELECT target #>> '{identity,subject_digest}'
    WHERE target->>'target_type' = 'OciReferrer'
    UNION ALL SELECT target #>> '{identity,package_digest}'
    WHERE target->>'target_type' = 'OperationsToolPackage'
$$;
CREATE VIEW module_retention_cas_digest_refs AS
    SELECT hold.hold_id, refs.digest
    FROM module_retention_holds hold
    CROSS JOIN LATERAL module_retention_target_cas_digests(hold.target) refs;
CREATE FUNCTION module_blob_retention_admission_gate() RETURNS void LANGUAGE plpgsql VOLATILE AS $$
BEGIN
    -- A fresh statement snapshot after the nonblocking gate is required.
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'CAS retention admission requires read committed' USING ERRCODE = '25001';
    END IF;
    IF NOT pg_try_advisory_xact_lock(hashtextextended('rustok:artifact-blob-retention-gc', 0)) THEN
        RAISE EXCEPTION 'CAS retention admission fence busy' USING ERRCODE = '55P03';
    END IF;
    IF row_security_active('module_retention_holds'::regclass)
       OR row_security_active('module_artifact_blob_gc_candidates'::regclass) THEN
        RAISE EXCEPTION 'CAS retention admission visibility incomplete' USING ERRCODE = '42501';
    END IF;
END $$;
CREATE FUNCTION module_blob_retention_hold_guard() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$
BEGIN
    IF EXISTS (SELECT 1 FROM module_retention_target_cas_digests(NEW.target)) THEN
        PERFORM module_blob_retention_admission_gate();
        IF EXISTS (
            SELECT 1 FROM module_artifact_blob_gc_candidates candidate
            JOIN module_retention_target_cas_digests(NEW.target) refs ON refs.digest = candidate.digest
            WHERE candidate.state = 'deleting'
        ) THEN
            RAISE EXCEPTION 'CAS retention hold conflicts with a durable delete claim' USING ERRCODE = '23514';
        END IF;
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_blob_retention_hold_guard
BEFORE INSERT OR UPDATE ON module_retention_holds
FOR EACH ROW EXECUTE FUNCTION module_blob_retention_hold_guard();
CREATE FUNCTION module_blob_gc_retention_guard() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$
BEGIN
    IF NEW.state = 'deleting' THEN
        PERFORM module_blob_retention_admission_gate();
        IF EXISTS (SELECT 1 FROM module_retention_cas_digest_refs WHERE digest = NEW.digest) THEN
            RAISE EXCEPTION 'CAS delete claim conflicts with a persisted retention hold' USING ERRCODE = '23514';
        END IF;
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_blob_gc_retention_guard
BEFORE INSERT OR UPDATE ON module_artifact_blob_gc_candidates
FOR EACH ROW EXECUTE FUNCTION module_blob_gc_retention_guard();
"#;

const SQLITE: &str = r#"
CREATE VIEW module_retention_cas_digest_refs AS
    SELECT hold_id, json_extract(target,'$.identity.digest') AS digest
    FROM module_retention_holds
    WHERE json_extract(target,'$.target_type') IN ('SourceCasBlob','AdmittedPayloadCas','OciManifest','OciLayer','PlatformExecutableCas','OciReferrer')
    UNION ALL SELECT hold_id, json_extract(target,'$.identity.subject_digest')
    FROM module_retention_holds WHERE json_extract(target,'$.target_type') = 'OciReferrer'
    UNION ALL SELECT hold_id, json_extract(target,'$.identity.package_digest')
    FROM module_retention_holds WHERE json_extract(target,'$.target_type') = 'OperationsToolPackage';
CREATE TRIGGER module_blob_gc_retention_insert
BEFORE INSERT ON module_artifact_blob_gc_candidates
WHEN NEW.state = 'deleting' AND EXISTS (
    SELECT 1 FROM module_retention_cas_digest_refs WHERE digest = NEW.digest
)
BEGIN SELECT RAISE(ABORT, 'CAS delete claim conflicts with a persisted retention hold'); END;
CREATE TRIGGER module_blob_gc_retention_update
BEFORE UPDATE ON module_artifact_blob_gc_candidates
WHEN NEW.state = 'deleting' AND EXISTS (
    SELECT 1 FROM module_retention_cas_digest_refs WHERE digest = NEW.digest
)
BEGIN SELECT RAISE(ABORT, 'CAS delete claim conflicts with a persisted retention hold'); END;
"#;

// SQLite has one writer, including a writer executing a trigger. No
// pre-read on a separate connection can authorize either conflicting birth.
const SQLITE_HOLD_PREDICATE: &str = r#"
EXISTS (SELECT 1 FROM module_artifact_blob_gc_candidates candidate
    WHERE candidate.state = 'deleting' AND (
        (json_extract(NEW.target,'$.target_type') IN ('SourceCasBlob','AdmittedPayloadCas','OciManifest','OciLayer','PlatformExecutableCas','OciReferrer')
            AND candidate.digest = json_extract(NEW.target,'$.identity.digest'))
        OR (json_extract(NEW.target,'$.target_type') = 'OciReferrer'
            AND candidate.digest = json_extract(NEW.target,'$.identity.subject_digest'))
        OR (json_extract(NEW.target,'$.target_type') = 'OperationsToolPackage'
            AND candidate.digest = json_extract(NEW.target,'$.identity.package_digest'))
    ))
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
                db.execute_unprepared(
                    "LOCK TABLE module_retention_holds, module_artifact_blob_gc_candidates IN SHARE ROW EXCLUSIVE MODE NOWAIT;
                     DO $$ BEGIN
                        IF row_security_active('module_retention_holds'::regclass)
                           OR row_security_active('module_artifact_blob_gc_candidates'::regclass) THEN
                            RAISE EXCEPTION 'CAS retention cutover requires complete visibility' USING ERRCODE = '42501';
                        END IF;
                     END $$;"
                ).await?;
                db.execute_unprepared(POSTGRES).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(SQLITE).await?;
                for event in ["INSERT", "UPDATE"] {
                    db.execute_unprepared(&format!(
                        "CREATE TRIGGER module_blob_retention_hold_{} BEFORE {event} ON module_retention_holds
                         WHEN {SQLITE_HOLD_PREDICATE}
                         BEGIN SELECT RAISE(ABORT, 'CAS retention hold conflicts with a durable delete claim'); END",
                        event.to_ascii_lowercase(),
                    )).await?;
                }
            }
        }
        let conflict = db
            .query_one_raw(Statement::from_string(
                manager.get_database_backend(),
                "SELECT 1 AS present FROM module_artifact_blob_gc_candidates candidate
             JOIN module_retention_cas_digest_refs refs ON refs.digest = candidate.digest
             WHERE candidate.state = 'deleting' LIMIT 1",
            ))
            .await?;
        if conflict.is_some() {
            return Err(DbErr::Migration(
                "conflicting CAS retention hold and delete claim; offline storage reconciliation required".into(),
            ));
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "CAS retention admission fencing cannot be removed safely".into(),
        ))
    }
}
