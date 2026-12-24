//! Preserve complete admission history and bind new staged evidence to its owner receipt.
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;
use crate::governance::{
    ModulePublicationArtifactOrigin,
    receipts::{
        current_attachment_revision_sql, current_build_attestation_subject_sql,
        current_publication_stage_sql, publication_stage_table,
    },
};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let backend = SupportedBackend::new(manager.get_database_backend())?;
        let db = manager.get_connection();
        db.execute_unprepared(
            "ALTER TABLE registry_publication_evidence ADD COLUMN stage_revision BIGINT",
        )
        .await?;
        db.execute_unprepared(
            "ALTER TABLE registry_publication_evidence ADD COLUMN recorded_request_revision BIGINT",
        )
        .await?;
        // The historical one-row-per-request decision stays intact and remains
        // selectable by its recorded digest. Its attachment/stage are unknown.
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared("ALTER TABLE registry_publish_platform_admissions ADD COLUMN attachment_revision BIGINT, ADD COLUMN stage_revision BIGINT, DROP CONSTRAINT registry_publish_platform_admissions_pkey, ADD PRIMARY KEY(request_id,admission_digest), ADD UNIQUE(request_id,stage_revision), ADD CHECK ((attachment_revision IS NULL AND stage_revision IS NULL) OR (attachment_revision IS NOT NULL AND stage_revision IS NOT NULL AND attachment_revision > 1 AND stage_revision > attachment_revision))").await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared("CREATE TABLE registry_publish_platform_admissions_next (\
                    request_id TEXT NOT NULL REFERENCES registry_publish_requests(id) ON DELETE RESTRICT,\
                    registry_id TEXT NOT NULL CHECK (length(trim(registry_id)) BETWEEN 1 AND 96),\
                    registry TEXT NOT NULL CHECK (length(trim(registry)) BETWEEN 1 AND 255),\
                    repository TEXT NOT NULL CHECK (length(trim(repository)) BETWEEN 1 AND 512),\
                    manifest_digest TEXT NOT NULL CHECK (length(manifest_digest) = 71),\
                    payload_digest TEXT NOT NULL CHECK (length(payload_digest) = 71),\
                    descriptor_digest TEXT NOT NULL CHECK (length(descriptor_digest) = 71),\
                    descriptor JSON NOT NULL,\
                    runtime_kind TEXT NOT NULL CHECK (runtime_kind IN ('rhai', 'wasm_component', 'sidecar')),\
                    media_type TEXT NOT NULL CHECK (length(trim(media_type)) BETWEEN 1 AND 255),\
                    signature_reference TEXT NOT NULL CHECK (length(trim(signature_reference)) BETWEEN 1 AND 512),\
                    signature_digest TEXT NOT NULL CHECK (length(signature_digest) = 71),\
                    provenance_reference TEXT NOT NULL CHECK (length(trim(provenance_reference)) BETWEEN 1 AND 512),\
                    provenance_digest TEXT NOT NULL CHECK (length(provenance_digest) = 71),\
                    sbom_reference TEXT NOT NULL CHECK (length(trim(sbom_reference)) BETWEEN 1 AND 512),\
                    sbom_digest TEXT NOT NULL CHECK (length(sbom_digest) = 71),\
                    admission_reference TEXT NOT NULL CHECK (length(trim(admission_reference)) BETWEEN 1 AND 512),\
                    admission_digest TEXT NOT NULL CHECK (length(admission_digest) = 64),\
                    recorded_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,\
                    attachment_revision BIGINT NULL, stage_revision BIGINT NULL,\
                    PRIMARY KEY(request_id,admission_digest), UNIQUE(request_id,stage_revision),\
                    CHECK ((attachment_revision IS NULL AND stage_revision IS NULL) OR (attachment_revision IS NOT NULL AND stage_revision IS NOT NULL AND attachment_revision > 1 AND stage_revision > attachment_revision))\
                )").await?;
                db.execute_unprepared("INSERT INTO registry_publish_platform_admissions_next (request_id, registry_id, registry, repository, manifest_digest, payload_digest, descriptor_digest, descriptor, runtime_kind, media_type, signature_reference, signature_digest, provenance_reference, provenance_digest, sbom_reference, sbom_digest, admission_reference, admission_digest, recorded_at) SELECT request_id, registry_id, registry, repository, manifest_digest, payload_digest, descriptor_digest, descriptor, runtime_kind, media_type, signature_reference, signature_digest, provenance_reference, provenance_digest, sbom_reference, sbom_digest, admission_reference, admission_digest, recorded_at FROM registry_publish_platform_admissions").await?;
                db.execute_unprepared("DROP TABLE registry_publish_platform_admissions; ALTER TABLE registry_publish_platform_admissions_next RENAME TO registry_publish_platform_admissions").await?;
            }
        }
        let build_proof = current_build_attestation_subject_sql("NEW", "r");
        let platform_proofs = [ModulePublicationArtifactOrigin::PlatformBuilt, ModulePublicationArtifactOrigin::ExternalPrebuilt, ModulePublicationArtifactOrigin::AlloyAuthored].map(|origin| {
            let stage = current_publication_stage_sql(origin, "s", "r");
            let table = publication_stage_table(origin);
            let subject = match origin {
                ModulePublicationArtifactOrigin::PlatformBuilt => "('sha256:' || NEW.subject_digest_sha256) = s.artifact_manifest_digest",
                _ => "NEW.subject_digest_sha256 = r.artifact_checksum_sha256 AND s.artifact_digest = ('sha256:' || r.artifact_checksum_sha256)",
            };
            format!("EXISTS (SELECT 1 FROM {table} s WHERE ({stage}) AND NEW.stage_revision = s.expected_revision + 1 AND ({subject}))")
        }).join(" OR ");
        let attachment = current_attachment_revision_sql("r");
        let evidence_proof = format!(
            "SELECT 1 FROM registry_publish_requests r WHERE r.id = NEW.request_id AND NEW.attachment_revision = {attachment} AND r.revision < 9223372036854775807 AND NEW.recorded_request_revision = r.revision + 1 AND ((NEW.authority = 'build_service_attestation' AND ({build_proof})) OR (NEW.authority = 'platform_admission' AND ({platform_proofs})))"
        );
        let contract_stages = [ModulePublicationArtifactOrigin::PlatformBuilt, ModulePublicationArtifactOrigin::ExternalPrebuilt, ModulePublicationArtifactOrigin::AlloyAuthored].map(|origin| {
            let stage = current_publication_stage_sql(origin, "s", "r");
            let table = publication_stage_table(origin);
            let identity = match origin {
                ModulePublicationArtifactOrigin::PlatformBuilt => "NEW.manifest_digest = s.artifact_manifest_digest AND NEW.payload_digest = s.component_digest AND ('sha256:' || e.subject_digest_sha256) = NEW.manifest_digest",
                _ => "NEW.payload_digest = s.artifact_digest AND e.subject_digest_sha256 = r.artifact_checksum_sha256 AND NEW.payload_digest = ('sha256:' || r.artifact_checksum_sha256)",
            };
            format!("EXISTS (SELECT 1 FROM {table} s WHERE ({stage}) AND NEW.stage_revision = s.expected_revision + 1 AND ({identity}))")
        }).join(" OR ");
        let contract_proof = format!(
            "SELECT 1 FROM registry_publication_evidence e JOIN registry_publish_requests r ON r.id=e.request_id WHERE e.request_id=NEW.request_id AND e.evidence_digest_sha256=NEW.admission_digest AND e.evidence_reference=NEW.admission_reference AND e.authority='platform_admission' AND e.attachment_revision=NEW.attachment_revision AND e.stage_revision=NEW.stage_revision AND NEW.attachment_revision={attachment} AND ({contract_stages})"
        );
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(&format!("CREATE FUNCTION registry_staged_evidence_guard() RETURNS TRIGGER LANGUAGE plpgsql AS $$
                    BEGIN
                      IF TG_OP <> 'INSERT' THEN
                        IF OLD.authority IN ('build_service_attestation','platform_admission') THEN RAISE EXCEPTION 'staged evidence is immutable'; END IF;
                        IF TG_OP = 'DELETE' THEN RETURN OLD; END IF;
                        IF NEW.authority IN ('build_service_attestation','platform_admission') THEN RAISE EXCEPTION 'staged evidence must be inserted'; END IF;
                      ELSIF NEW.authority IN ('build_service_attestation','platform_admission') THEN
                        PERFORM 1 FROM registry_publish_requests WHERE id=NEW.request_id FOR UPDATE NOWAIT;
                        IF NOT EXISTS ({evidence_proof}) THEN RAISE EXCEPTION 'staged evidence requires current stage witness'; END IF;
                      END IF;
                      RETURN NEW;
                    END $$")).await?;
                db.execute_unprepared("CREATE TRIGGER registry_staged_evidence_guard BEFORE INSERT OR UPDATE OR DELETE ON registry_publication_evidence FOR EACH ROW EXECUTE FUNCTION registry_staged_evidence_guard()").await?;
                db.execute_unprepared(&format!("CREATE FUNCTION registry_staged_admission_guard() RETURNS TRIGGER LANGUAGE plpgsql AS $$
                    BEGIN
                      IF TG_OP <> 'INSERT' THEN RAISE EXCEPTION 'platform admission history is immutable'; END IF;
                      PERFORM 1 FROM registry_publish_requests WHERE id=NEW.request_id FOR UPDATE NOWAIT;
                      IF NOT EXISTS ({contract_proof}) THEN RAISE EXCEPTION 'admission requires exact staged evidence'; END IF;
                      RETURN NEW;
                    END $$")).await?;
                db.execute_unprepared("CREATE TRIGGER registry_staged_admission_guard BEFORE INSERT OR UPDATE OR DELETE ON registry_publish_platform_admissions FOR EACH ROW EXECUTE FUNCTION registry_staged_admission_guard()").await?;
            }
            SupportedBackend::Sqlite => {
                let evidence_collision = "EXISTS (SELECT 1 FROM registry_publication_evidence e WHERE e.authority IN ('build_service_attestation','platform_admission') AND (e.id=NEW.id OR (e.request_id=NEW.request_id AND e.evidence_digest_sha256=NEW.evidence_digest_sha256)))";
                db.execute_unprepared(&format!("CREATE TRIGGER registry_staged_evidence_insert BEFORE INSERT ON registry_publication_evidence BEGIN
                    SELECT CASE WHEN NEW.authority IN ('build_service_attestation','platform_admission') AND NOT EXISTS ({evidence_proof}) THEN RAISE(ABORT,'staged evidence requires current stage witness') END;
                    SELECT CASE WHEN {evidence_collision} THEN RAISE(ABORT,'staged evidence is immutable') END;
                    END")).await?;
                db.execute_unprepared(&format!("CREATE TRIGGER registry_staged_evidence_update BEFORE UPDATE ON registry_publication_evidence WHEN OLD.authority IN ('build_service_attestation','platform_admission') OR NEW.authority IN ('build_service_attestation','platform_admission') OR {evidence_collision} BEGIN SELECT RAISE(ABORT,'staged evidence is immutable'); END")).await?;
                db.execute_unprepared("CREATE TRIGGER registry_staged_evidence_delete BEFORE DELETE ON registry_publication_evidence WHEN OLD.authority IN ('build_service_attestation','platform_admission') BEGIN SELECT RAISE(ABORT,'staged evidence is immutable'); END").await?;
                db.execute_unprepared(&format!("CREATE TRIGGER registry_staged_admission_insert BEFORE INSERT ON registry_publish_platform_admissions BEGIN
                    SELECT CASE WHEN NOT EXISTS ({contract_proof}) THEN RAISE(ABORT,'admission requires exact staged evidence') END;
                    SELECT CASE WHEN EXISTS (SELECT 1 FROM registry_publish_platform_admissions a WHERE a.request_id=NEW.request_id AND (a.admission_digest=NEW.admission_digest OR a.stage_revision=NEW.stage_revision)) THEN RAISE(ABORT,'platform admission history is immutable') END;
                    END")).await?;
                db.execute_unprepared("CREATE TRIGGER registry_staged_admission_update BEFORE UPDATE ON registry_publish_platform_admissions BEGIN SELECT RAISE(ABORT,'platform admission history is immutable'); END").await?;
                db.execute_unprepared("CREATE TRIGGER registry_staged_admission_delete BEFORE DELETE ON registry_publish_platform_admissions BEGIN SELECT RAISE(ABORT,'platform admission history is immutable'); END").await?;
            }
        }
        Ok(())
    }
    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "staged evidence and historical admission contracts cannot be discarded safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{Database, DbBackend, Statement};

    #[tokio::test]
    async fn sqlite_staged_evidence_preserves_historical_admission_and_rejects_stale_stage() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("CREATE TABLE registry_publish_requests (id TEXT PRIMARY KEY,revision BIGINT,artifact_origin TEXT,artifact_storage_key TEXT,artifact_checksum_sha256 TEXT,artifact_size BIGINT,artifact_content_type TEXT);
            CREATE TABLE registry_publish_artifact_operations (request_id TEXT,expected_revision BIGINT,artifact_storage_key TEXT,checksum_sha256 TEXT,artifact_size BIGINT,content_type TEXT);
            CREATE TABLE registry_publish_build_staging (request_id TEXT,expected_revision BIGINT,artifact_manifest_digest TEXT,component_digest TEXT,signature_manifest_digest TEXT);
            CREATE TABLE registry_publish_external_staging (request_id TEXT,expected_revision BIGINT,artifact_digest TEXT);
            CREATE TABLE registry_publish_alloy_staging (request_id TEXT,expected_revision BIGINT,artifact_digest TEXT);
            CREATE TABLE registry_publication_evidence (id TEXT PRIMARY KEY,request_id TEXT,authority TEXT,subject_digest_sha256 TEXT,evidence_reference TEXT,evidence_digest_sha256 TEXT,attachment_revision BIGINT,UNIQUE(request_id,evidence_digest_sha256));
            INSERT INTO registry_publish_requests VALUES ('r',3,'platform_built','key','hash',4,'type');
            INSERT INTO registry_publish_artifact_operations VALUES ('r',1,'key','hash',4,'type');
            INSERT INTO registry_publish_build_staging VALUES ('r',2,'sha256:manifest','sha256:payload','sha256:signature');").await.unwrap();
        super::super::m20260727_000040_registry_platform_admission_contracts::Migration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        db.execute_unprepared(&format!("INSERT INTO registry_publish_platform_admissions (request_id, registry_id, registry, repository, manifest_digest, payload_digest, descriptor_digest, descriptor, runtime_kind, media_type, signature_reference, signature_digest, provenance_reference, provenance_digest, sbom_reference, sbom_digest, admission_reference, admission_digest) VALUES ('r','local','registry','repo','sha256:{0}','sha256:{0}','sha256:{0}','{{}}','rhai','media','sig','sha256:{0}','prov','sha256:{0}','sbom','sha256:{0}','admit','{0}')", "a".repeat(64))).await.unwrap();
        // Use real-length digest subjects to satisfy the immutable OCI witness.
        db.execute_unprepared(&format!("UPDATE registry_publish_build_staging SET artifact_manifest_digest='sha256:{0}', component_digest='sha256:{1}', signature_manifest_digest='sha256:{2}'", "b".repeat(64), "c".repeat(64), "d".repeat(64))).await.unwrap();
        Migration.up(&SchemaManager::new(&db)).await.unwrap();
        let insert = |id: &str, stage: i64, recorded: i64, sig: char| {
            format!(
                "INSERT INTO registry_publication_evidence VALUES ('{id}','r','build_service_attestation','{}','oci://registry/repo@sha256:{}','{id}',2,{stage},{recorded})",
                "b".repeat(64),
                sig.to_string().repeat(64)
            )
        };
        assert!(
            db.execute_unprepared(&insert("wrong", 3, 4, 'e'))
                .await
                .is_err()
        );
        db.execute_unprepared(&insert("one", 3, 4, 'd'))
            .await
            .unwrap();
        let predicate = crate::governance::receipts::current_build_attestation_sql("e", "r");
        let read = || {
            Statement::from_string(
                DbBackend::Sqlite,
                format!(
                    "SELECT e.id FROM registry_publication_evidence e, registry_publish_requests r WHERE {predicate}"
                ),
            )
        };
        assert!(db.query_one_raw(read()).await.unwrap().is_none());
        db.execute_unprepared("UPDATE registry_publish_requests SET revision=4")
            .await
            .unwrap();
        assert_eq!(
            db.query_one_raw(read())
                .await
                .unwrap()
                .unwrap()
                .try_get::<String>("", "id")
                .unwrap(),
            "one"
        );
        db.execute_unprepared("INSERT INTO registry_publish_build_staging SELECT request_id,4,artifact_manifest_digest,component_digest,signature_manifest_digest FROM registry_publish_build_staging; UPDATE registry_publish_requests SET revision=5").await.unwrap();
        assert!(db.query_one_raw(read()).await.unwrap().is_none());
        assert!(
            db.execute_unprepared(&insert("stale", 3, 6, 'd'))
                .await
                .is_err()
        );
        db.execute_unprepared(&insert("two", 5, 6, 'd'))
            .await
            .unwrap();
        db.execute_unprepared("UPDATE registry_publish_requests SET revision=6")
            .await
            .unwrap();
        assert_eq!(
            db.query_one_raw(read())
                .await
                .unwrap()
                .unwrap()
                .try_get::<String>("", "id")
                .unwrap(),
            "two"
        );
        assert!(
            db.execute_unprepared("DELETE FROM registry_publish_platform_admissions")
                .await
                .is_err()
        );
        assert_eq!(db.query_all_raw(Statement::from_string(DbBackend::Sqlite, "SELECT admission_digest FROM registry_publish_platform_admissions WHERE stage_revision IS NULL")).await.unwrap().len(),1);
    }
}
