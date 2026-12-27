//! Separate the author-signed external metadata occurrence from the OCI manifest,
//! executable and descriptor. Preserve old unbound rows as immutable audit history.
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
        // Nullable only to preserve historical immutable stages. New inserts
        // require a complete identity. Never backfill executable evidence from
        // the old metadata checksum.
        for (column, bound) in [("artifact_registry", 253), ("artifact_repository", 512)] {
            db.execute_unprepared(&format!("ALTER TABLE registry_publish_external_staging ADD COLUMN {column} TEXT CHECK ({column} IS NULL OR length({column}) BETWEEN 1 AND {bound})")).await?;
        }
        for column in [
            "artifact_manifest_digest",
            "payload_digest",
            "descriptor_digest",
        ] {
            let shape = match backend {
                SupportedBackend::Postgres => format!("{column} ~ '^sha256:[0-9a-f]{{64}}$'"),
                SupportedBackend::Sqlite => format!(
                    "length({column})=71 AND substr({column},1,7)='sha256:' AND substr({column},8) NOT GLOB '*[^0-9a-f]*'"
                ),
            };
            db.execute_unprepared(&format!("ALTER TABLE registry_publish_external_staging ADD COLUMN {column} TEXT CHECK ({column} IS NULL OR ({shape}))")).await?;
        }
        let missing = "NEW.artifact_registry IS NULL OR NEW.artifact_repository IS NULL OR NEW.artifact_manifest_digest IS NULL OR NEW.payload_digest IS NULL OR NEW.descriptor_digest IS NULL";
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(&format!("CREATE FUNCTION registry_external_oci_identity_required() RETURNS TRIGGER LANGUAGE plpgsql AS $$ BEGIN IF {missing} THEN RAISE EXCEPTION 'external stage requires exact OCI identity'; END IF; RETURN NEW; END $$")).await?;
                db.execute_unprepared("CREATE TRIGGER registry_external_oci_identity_required BEFORE INSERT ON registry_publish_external_staging FOR EACH ROW EXECUTE FUNCTION registry_external_oci_identity_required()").await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(&format!("CREATE TRIGGER registry_external_oci_identity_required BEFORE INSERT ON registry_publish_external_staging BEGIN SELECT CASE WHEN {missing} THEN RAISE(ABORT,'external stage requires exact OCI identity') END; END")).await?;
            }
        }
        // Replace the original stage/admission insert proofs, leaving every
        // immutable-history guard and original nonexternal-origin proof intact.
        let build_proof = current_build_attestation_subject_sql("NEW", "r");
        let platform_proofs = [ModulePublicationArtifactOrigin::PlatformBuilt, ModulePublicationArtifactOrigin::ExternalPrebuilt, ModulePublicationArtifactOrigin::AlloyAuthored].map(|origin| {
            let stage = current_publication_stage_sql(origin, "s", "r");
            let table = publication_stage_table(origin);
            let subject = match origin {
                ModulePublicationArtifactOrigin::PlatformBuilt => "('sha256:' || NEW.subject_digest_sha256) = s.artifact_manifest_digest",
                ModulePublicationArtifactOrigin::ExternalPrebuilt => "('sha256:' || NEW.subject_digest_sha256) = s.artifact_manifest_digest AND s.artifact_digest = ('sha256:' || r.artifact_checksum_sha256) AND s.source_evidence_kind = 'reproducible' AND s.artifact_registry IS NOT NULL AND NEW.policy_revision = s.provenance_policy_revision AND NEW.validation_job_id IS NOT NULL",
                ModulePublicationArtifactOrigin::AlloyAuthored => "NEW.subject_digest_sha256 = r.artifact_checksum_sha256 AND s.artifact_digest = ('sha256:' || r.artifact_checksum_sha256)",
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
                ModulePublicationArtifactOrigin::ExternalPrebuilt => "NEW.manifest_digest = s.artifact_manifest_digest AND NEW.registry=s.artifact_registry AND NEW.repository=s.artifact_repository AND NEW.payload_digest = s.payload_digest AND NEW.descriptor_digest = s.descriptor_digest AND s.artifact_digest = ('sha256:' || r.artifact_checksum_sha256) AND s.source_evidence_kind = 'reproducible' AND s.artifact_registry IS NOT NULL AND NEW.provenance_reference = s.provenance_reference AND NEW.provenance_digest = s.provenance_digest AND e.policy_revision = s.provenance_policy_revision AND e.validation_job_id IS NOT NULL AND ('sha256:' || e.subject_digest_sha256) = NEW.manifest_digest",
                ModulePublicationArtifactOrigin::AlloyAuthored => "NEW.payload_digest = s.artifact_digest AND e.subject_digest_sha256 = r.artifact_checksum_sha256 AND NEW.payload_digest = ('sha256:' || r.artifact_checksum_sha256)",
            };
            format!("EXISTS (SELECT 1 FROM {table} s WHERE ({stage}) AND NEW.stage_revision = s.expected_revision + 1 AND ({identity}))")
        }).join(" OR ");
        let contract_proof = format!(
            "SELECT 1 FROM registry_publication_evidence e JOIN registry_publish_requests r ON r.id=e.request_id WHERE e.request_id=NEW.request_id AND e.evidence_digest_sha256=NEW.admission_digest AND e.evidence_reference=NEW.admission_reference AND e.authority='platform_admission' AND e.attachment_revision=NEW.attachment_revision AND e.stage_revision=NEW.stage_revision AND NEW.attachment_revision={attachment} AND ({contract_stages})"
        );
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(&format!("CREATE OR REPLACE FUNCTION registry_staged_evidence_guard() RETURNS TRIGGER LANGUAGE plpgsql AS $$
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
                db.execute_unprepared(&format!("CREATE OR REPLACE FUNCTION registry_staged_admission_guard() RETURNS TRIGGER LANGUAGE plpgsql AS $$
                    BEGIN
                      IF TG_OP <> 'INSERT' THEN RAISE EXCEPTION 'platform admission history is immutable'; END IF;
                      PERFORM 1 FROM registry_publish_requests WHERE id=NEW.request_id FOR UPDATE NOWAIT;
                      IF NOT EXISTS ({contract_proof}) THEN RAISE EXCEPTION 'admission requires exact staged evidence'; END IF;
                      RETURN NEW;
                    END $$")).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared("DROP TRIGGER registry_staged_evidence_insert; DROP TRIGGER registry_staged_admission_insert").await?;
                let evidence_collision = "EXISTS (SELECT 1 FROM registry_publication_evidence e WHERE e.authority IN ('build_service_attestation','platform_admission') AND (e.id=NEW.id OR (e.request_id=NEW.request_id AND e.evidence_digest_sha256=NEW.evidence_digest_sha256)))";
                db.execute_unprepared(&format!("CREATE TRIGGER registry_staged_evidence_insert BEFORE INSERT ON registry_publication_evidence BEGIN
                    SELECT CASE WHEN NEW.authority IN ('build_service_attestation','platform_admission') AND NOT EXISTS ({evidence_proof}) THEN RAISE(ABORT,'staged evidence requires current stage witness') END;
                    SELECT CASE WHEN {evidence_collision} THEN RAISE(ABORT,'staged evidence is immutable') END;
                    END")).await?;
                db.execute_unprepared(&format!("CREATE TRIGGER registry_staged_admission_insert BEFORE INSERT ON registry_publish_platform_admissions BEGIN
                    SELECT CASE WHEN NOT EXISTS ({contract_proof}) THEN RAISE(ABORT,'admission requires exact staged evidence') END;
                    SELECT CASE WHEN EXISTS (SELECT 1 FROM registry_publish_platform_admissions a WHERE a.request_id=NEW.request_id AND (a.admission_digest=NEW.admission_digest OR a.stage_revision=NEW.stage_revision)) THEN RAISE(ABORT,'platform admission history is immutable') END;
                    END")).await?;
            }
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let backend = SupportedBackend::new(manager.get_database_backend())?;
        let db = manager.get_connection();
        // The rollback is only safe before exact OCI evidence has been written.
        // Keep the admission and evidence writers fenced until old guards return.
        match backend {
            SupportedBackend::Postgres => db.execute_unprepared("LOCK TABLE registry_publish_requests, registry_publish_external_staging, registry_publication_evidence, registry_publish_platform_admissions IN ACCESS EXCLUSIVE MODE").await?,
            SupportedBackend::Sqlite => db.execute_unprepared("UPDATE registry_publish_external_staging SET expected_revision = expected_revision WHERE 1 = 0").await?,
        };
        let columns = [
            "artifact_registry",
            "artifact_repository",
            "artifact_manifest_digest",
            "payload_digest",
            "descriptor_digest",
        ];
        let occupied = columns
            .map(|column| format!("{column} IS NOT NULL"))
            .join(" OR ");
        if db
            .query_one_raw(sea_orm::Statement::from_string(
                manager.get_database_backend(),
                format!("SELECT 1 FROM registry_publish_external_staging WHERE {occupied} LIMIT 1"),
            ))
            .await?
            .is_some()
        {
            return Err(DbErr::Migration(
                "external OCI identity evidence cannot be discarded safely".into(),
            ));
        }
        // Restore exactly the predecessor insert proofs (000347), without
        // touching its immutable-history triggers or retained stage rows.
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
                db.execute_unprepared(&format!("CREATE OR REPLACE FUNCTION registry_staged_evidence_guard() RETURNS TRIGGER LANGUAGE plpgsql AS $$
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
                db.execute_unprepared(&format!("CREATE OR REPLACE FUNCTION registry_staged_admission_guard() RETURNS TRIGGER LANGUAGE plpgsql AS $$
                    BEGIN
                      IF TG_OP <> 'INSERT' THEN RAISE EXCEPTION 'platform admission history is immutable'; END IF;
                      PERFORM 1 FROM registry_publish_requests WHERE id=NEW.request_id FOR UPDATE NOWAIT;
                      IF NOT EXISTS ({contract_proof}) THEN RAISE EXCEPTION 'admission requires exact staged evidence'; END IF;
                      RETURN NEW;
                    END $$")).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared("DROP TRIGGER registry_staged_evidence_insert; DROP TRIGGER registry_staged_admission_insert").await?;
                let evidence_collision = "EXISTS (SELECT 1 FROM registry_publication_evidence e WHERE e.authority IN ('build_service_attestation','platform_admission') AND (e.id=NEW.id OR (e.request_id=NEW.request_id AND e.evidence_digest_sha256=NEW.evidence_digest_sha256)))";
                db.execute_unprepared(&format!("CREATE TRIGGER registry_staged_evidence_insert BEFORE INSERT ON registry_publication_evidence BEGIN
                    SELECT CASE WHEN NEW.authority IN ('build_service_attestation','platform_admission') AND NOT EXISTS ({evidence_proof}) THEN RAISE(ABORT,'staged evidence requires current stage witness') END;
                    SELECT CASE WHEN {evidence_collision} THEN RAISE(ABORT,'staged evidence is immutable') END;
                    END")).await?;
                db.execute_unprepared(&format!("CREATE TRIGGER registry_staged_admission_insert BEFORE INSERT ON registry_publish_platform_admissions BEGIN
                    SELECT CASE WHEN NOT EXISTS ({contract_proof}) THEN RAISE(ABORT,'admission requires exact staged evidence') END;
                    SELECT CASE WHEN EXISTS (SELECT 1 FROM registry_publish_platform_admissions a WHERE a.request_id=NEW.request_id AND (a.admission_digest=NEW.admission_digest OR a.stage_revision=NEW.stage_revision)) THEN RAISE(ABORT,'platform admission history is immutable') END;
                    END")).await?;
            }
        }
        db.execute_unprepared(match backend {
            SupportedBackend::Postgres => "DROP TRIGGER registry_external_oci_identity_required ON registry_publish_external_staging",
            SupportedBackend::Sqlite => "DROP TRIGGER registry_external_oci_identity_required",
        }).await?;
        if backend == SupportedBackend::Postgres {
            db.execute_unprepared("DROP FUNCTION registry_external_oci_identity_required()")
                .await?;
        }
        for column in columns {
            db.execute_unprepared(&format!(
                "ALTER TABLE registry_publish_external_staging DROP COLUMN {column}"
            ))
            .await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{Database, DatabaseConnection, Statement, TransactionTrait};

    #[tokio::test]
    async fn sqlite_external_stage_requires_complete_exact_oci_contract_and_claim() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        external_stage_contract(db).await;
    }

    #[tokio::test]
    #[ignore = "requires an explicitly disposable PostgreSQL admin database"]
    async fn postgres_external_stage_requires_complete_exact_oci_contract_and_claim() {
        let url = std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL")
            .expect("explicit disposable test database URL");
        let name = rustok_test_utils::unique_postgres_database_name("external_oci_rollback");
        rustok_test_utils::postgres_fixture::with_postgres_database(&url, &name, |db| async move {
            external_stage_contract(db.connection()).await;
            Ok::<(), std::convert::Infallible>(())
        })
        .await
        .unwrap();
    }

    async fn external_stage_contract(db: DatabaseConnection) {
        let backend = db.get_database_backend();
        db.execute_unprepared("CREATE TABLE registry_publish_requests (id TEXT PRIMARY KEY,revision BIGINT,artifact_origin TEXT,artifact_storage_key TEXT,artifact_checksum_sha256 TEXT,artifact_size BIGINT,artifact_content_type TEXT);
            CREATE TABLE registry_publish_artifact_operations (request_id TEXT,expected_revision BIGINT,artifact_storage_key TEXT,checksum_sha256 TEXT,artifact_size BIGINT,content_type TEXT);
            CREATE TABLE registry_publish_build_staging (request_id TEXT,expected_revision BIGINT,artifact_manifest_digest TEXT,component_digest TEXT,signature_manifest_digest TEXT);
            CREATE TABLE registry_publish_external_staging (request_id TEXT,expected_revision BIGINT,artifact_digest TEXT,source_evidence_kind TEXT,provenance_reference TEXT,provenance_digest TEXT,provenance_policy_revision TEXT);
            CREATE TABLE registry_publish_alloy_staging (request_id TEXT,expected_revision BIGINT,artifact_digest TEXT);
            CREATE TABLE registry_publication_evidence (id TEXT PRIMARY KEY,request_id TEXT,authority TEXT,subject_digest_sha256 TEXT,evidence_reference TEXT,evidence_digest_sha256 TEXT,attachment_revision BIGINT,policy_revision TEXT,validation_job_id TEXT,UNIQUE(request_id,evidence_digest_sha256));").await.unwrap();
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        let c = "c".repeat(64);
        let d = "d".repeat(64);
        let e = "e".repeat(64);
        db.execute_unprepared(&format!("INSERT INTO registry_publish_requests VALUES ('r',3,'external_prebuilt','key','{a}',4,'type');
            INSERT INTO registry_publish_artifact_operations VALUES ('r',1,'key','{a}',4,'type');
            INSERT INTO registry_publish_external_staging VALUES ('r',2,'sha256:{a}','reproducible','prov','sha256:{e}','trust:3;capability:5');")).await.unwrap();
        super::super::m20260727_000040_registry_platform_admission_contracts::Migration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        super::super::m20261224_000347_registry_staged_evidence_witness::Migration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        Migration.up(&SchemaManager::new(&db)).await.unwrap();
        // An unused OCI extension rolls back without deleting the historical stage.
        let txn = db.begin().await.unwrap();
        Migration.down(&SchemaManager::new(&txn)).await.unwrap();
        txn.commit().await.unwrap();
        assert_eq!(
            db.query_all_raw(Statement::from_string(
                backend,
                "SELECT request_id FROM registry_publish_external_staging"
            ))
            .await
            .unwrap()
            .len(),
            1
        );
        assert!(
            !SchemaManager::new(&db)
                .has_column("registry_publish_external_staging", "artifact_registry")
                .await
                .unwrap()
        );
        Migration.up(&SchemaManager::new(&db)).await.unwrap();
        let stage = |revision: i64, registry: &str, descriptor: &str| {
            format!(
                "INSERT INTO registry_publish_external_staging VALUES ('r',{revision},'sha256:{a}','reproducible','prov','sha256:{e}','trust:3;capability:5','{registry}','modules/external','sha256:{b}','sha256:{c}','{descriptor}')"
            )
        };
        assert!(db.execute_unprepared("INSERT INTO registry_publish_external_staging (request_id,expected_revision) VALUES ('r',3)").await.is_err());
        assert!(
            db.execute_unprepared(&stage(3, "registry.example.com", "invalid"))
                .await
                .is_err()
        );
        let insert = |subject: &str, claim: &str, revision: i64, recorded: i64| {
            format!(
                "INSERT INTO registry_publication_evidence (id,request_id,authority,subject_digest_sha256,evidence_reference,evidence_digest_sha256,attachment_revision,policy_revision,validation_job_id,stage_revision,recorded_request_revision) VALUES ('one','r','platform_admission','{subject}','admit','{e}',2,'trust:3;capability:5',{claim},{revision},{recorded})"
            )
        };
        // Historical metadata-only stage remains readable but is never a witness.
        assert!(
            db.execute_unprepared(&insert(&a, "'job'", 3, 4))
                .await
                .is_err()
        );
        db.execute_unprepared(&stage(3, "registry.example.com", &format!("sha256:{d}")))
            .await
            .unwrap();
        let txn = db.begin().await.unwrap();
        assert!(Migration.down(&SchemaManager::new(&txn)).await.is_err());
        txn.rollback().await.unwrap();
        assert!(
            SchemaManager::new(&db)
                .has_column("registry_publish_external_staging", "artifact_registry")
                .await
                .unwrap()
        );
        db.execute_unprepared("UPDATE registry_publish_requests SET revision=4")
            .await
            .unwrap();
        assert!(
            db.execute_unprepared(&insert(&a, "'job'", 4, 5))
                .await
                .is_err()
        );
        assert!(
            db.execute_unprepared(&insert(&b, "NULL", 4, 5))
                .await
                .is_err()
        );
        db.execute_unprepared(&insert(&b, "'job'", 4, 5))
            .await
            .unwrap();
        let admission = |registry: &str, descriptor: &str| {
            format!(
                "INSERT INTO registry_publish_platform_admissions (request_id,registry_id,registry,repository,manifest_digest,payload_digest,descriptor_digest,descriptor,runtime_kind,media_type,signature_reference,signature_digest,provenance_reference,provenance_digest,sbom_reference,sbom_digest,admission_reference,admission_digest,attachment_revision,stage_revision) VALUES ('r','local','{registry}','modules/external','sha256:{b}','sha256:{c}','sha256:{descriptor}','{{}}','wasm_component','media','sig','sha256:{e}','prov','sha256:{e}','sbom','sha256:{e}','admit','{e}',2,4)"
            )
        };
        assert!(
            db.execute_unprepared(&admission("foreign.example.com", &d))
                .await
                .is_err()
        );
        assert!(
            db.execute_unprepared(&admission("registry.example.com", &c))
                .await
                .is_err()
        );
        db.execute_unprepared(&admission("registry.example.com", &d))
            .await
            .unwrap();
        db.execute_unprepared("UPDATE registry_publish_requests SET revision=5")
            .await
            .unwrap();
        let predicate = crate::governance::receipts::current_platform_admission_sql(
            ModulePublicationArtifactOrigin::ExternalPrebuilt,
            "e",
            "r",
        );
        let read = || {
            Statement::from_string(
                backend,
                format!(
                    "SELECT e.id FROM registry_publication_evidence e, registry_publish_requests r WHERE {predicate}"
                ),
            )
        };
        assert!(db.query_one_raw(read()).await.unwrap().is_some());
        db.execute_unprepared(&stage(5, "registry.example.com", &format!("sha256:{d}")))
            .await
            .unwrap();
        db.execute_unprepared("UPDATE registry_publish_requests SET revision=6")
            .await
            .unwrap();
        assert!(db.query_one_raw(read()).await.unwrap().is_none());
        assert_eq!(db.query_all_raw(Statement::from_string(backend,"SELECT request_id FROM registry_publish_external_staging WHERE artifact_registry IS NULL")).await.unwrap().len(),1);
    }
}
