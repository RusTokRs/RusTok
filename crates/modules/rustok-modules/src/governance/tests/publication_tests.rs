#![allow(unused_imports)]

use sea_orm::{ConnectionTrait, Database, DbBackend, Statement, TransactionTrait, Value};
use semver::Version;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::fixtures::*;
use super::*;
use crate::build::{
    ModuleBuildAuthoring, ModuleBuildComponentInterface, ModuleBuildDependencyPolicy,
    ModuleBuildEvidence, ModuleBuildLimits, ModuleBuildMetrics, ModuleBuildNetworkPolicy,
    ModuleBuildNextAction, ModuleBuildOutcome, ModuleBuildPublicationReceipt, ModuleBuildRequest,
    ModuleBuildResult, ModuleBuildScenario, ModuleBuildSignatureAuthority, ModuleBuildSource,
    ModuleBuildToolchain, ModuleBuildValidationOutcome, ModuleBuildValidationProfile,
    ModuleBuildValidationResult, ModuleBuildWitContract,
};
use crate::installation::{ArtifactVerificationEvidence, OciArtifactReference};
use crate::{
    ArtifactBlobStore, ArtifactModuleKind, ArtifactPayloadKind, ArtifactReleaseRef,
    ControlPlaneInfrastructure, InMemoryArtifactBlobStore, MODULE_BUILD_COMPONENT_TARGET,
    MODULE_BUILD_PROTOCOL_VERSION, MODULE_BUILD_RUNTIME_ABI, MODULE_BUILD_WIT_VERSION,
    MODULE_BUILD_WIT_WORLD, ModuleArtifactDescriptor, ModuleCommandContext,
    ModuleMarketplaceArtifactOrigin, ModuleMarketplaceArtifactRelease, ModuleMarketplaceEntry,
    ModuleMarketplaceEvidenceKind, ModuleMarketplaceEvidenceReference, TrustEvidenceKind,
    TrustEvidenceReference,
};

#[tokio::test]
async fn publication_persists_release_binding_request_and_audit_facts_together() {
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("database");
    for statement in [
        "CREATE TABLE registry_publish_requests (\
                id TEXT PRIMARY KEY, revision INTEGER NOT NULL DEFAULT 1, slug TEXT NOT NULL, version TEXT NOT NULL, crate_name TEXT NOT NULL,\
                default_locale TEXT NOT NULL, ownership TEXT NOT NULL, trust_level TEXT NOT NULL,\
                license TEXT NOT NULL, entry_type TEXT NULL, artifact_origin TEXT NOT NULL, marketplace TEXT NOT NULL, ui_packages TEXT NOT NULL,\
                status TEXT NOT NULL, requested_by_principal TEXT NOT NULL DEFAULT '{\"kind\":\"user\",\"id\":\"publisher\"}', publisher_principal TEXT NULL, artifact_storage_key TEXT NULL, artifact_checksum_sha256 TEXT NULL,\
                artifact_size INTEGER NULL, approved_by_principal TEXT NULL, approved_at TEXT NULL,\
                submitted_at TEXT NULL, published_at TEXT NULL, updated_at TEXT NOT NULL\
             )",
        "CREATE TABLE registry_publish_request_translations (\
                request_id TEXT NOT NULL, locale TEXT NOT NULL, name TEXT NOT NULL, description TEXT NOT NULL,\
                PRIMARY KEY (request_id, locale)\
             )",
        "CREATE TABLE registry_module_releases (\
                id TEXT PRIMARY KEY, request_id TEXT NULL, slug TEXT NOT NULL, version TEXT NOT NULL,\
                crate_name TEXT NOT NULL, default_locale TEXT NOT NULL, ownership TEXT NOT NULL,\
                trust_level TEXT NOT NULL, license TEXT NOT NULL, entry_type TEXT NULL, artifact_origin TEXT NOT NULL, marketplace TEXT NOT NULL,\
                ui_packages TEXT NOT NULL, status TEXT NOT NULL, publisher_principal TEXT NOT NULL,\
                artifact_storage_key TEXT NULL, checksum_sha256 TEXT NULL, artifact_size INTEGER NULL,\
                yanked_reason TEXT NULL, yanked_by_principal TEXT NULL, yanked_at TEXT NULL,\
                published_at TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,\
                UNIQUE (slug, version)\
             )",
        "CREATE TABLE registry_module_release_translations (\
                release_id TEXT NOT NULL, locale TEXT NOT NULL, name TEXT NOT NULL, description TEXT NOT NULL,\
                created_at TEXT NOT NULL, updated_at TEXT NOT NULL, PRIMARY KEY (release_id, locale)\
             )",
        "CREATE TABLE registry_module_release_artifacts (\
                release_id TEXT PRIMARY KEY, request_id TEXT NOT NULL UNIQUE,\
                artifact JSON NOT NULL, descriptor JSON NOT NULL, lineage JSON NOT NULL, created_at TEXT NOT NULL\
             )",
        "CREATE TABLE registry_publication_operations (\
                operation_id TEXT PRIMARY KEY, request_id TEXT NOT NULL, idempotency_key TEXT NOT NULL, expected_revision INTEGER NULL,\
                actor_id TEXT NOT NULL, trace_id TEXT NOT NULL, correlation_id TEXT NOT NULL,\
                actor_principal TEXT NOT NULL, publisher_principal TEXT NOT NULL, allow_owner_rebind INTEGER NOT NULL,\
                approval_override TEXT NULL, release_id TEXT NOT NULL, committed_at TEXT NOT NULL,\
                UNIQUE (request_id, idempotency_key)\
             )",
        "CREATE TABLE registry_module_owners (\
                slug TEXT PRIMARY KEY, owner_principal TEXT NOT NULL, bound_by_principal TEXT NOT NULL,\
                bound_at TEXT NOT NULL, updated_at TEXT NOT NULL\
             )",
        "CREATE TABLE registry_governance_events (\
                id TEXT PRIMARY KEY, slug TEXT NOT NULL, request_id TEXT NULL, release_id TEXT NULL,\
                event_type TEXT NOT NULL, actor_principal TEXT NOT NULL, publisher_principal TEXT NULL,\
                details TEXT NOT NULL, created_at TEXT NOT NULL\
             )",
        "CREATE TABLE registry_publication_evidence (\
                validation_job_id TEXT,\
                attachment_revision INTEGER NULL, stage_revision INTEGER NULL, recorded_request_revision INTEGER NULL,\
                id TEXT PRIMARY KEY, request_id TEXT NOT NULL, authority TEXT NOT NULL,\
                subject_digest_sha256 TEXT NOT NULL, evidence_reference TEXT NOT NULL,\
                issuer_identity TEXT NOT NULL, policy_revision TEXT NOT NULL,\
                signature_digest_sha256 TEXT NULL,\
                evidence_digest_sha256 TEXT NOT NULL, recorded_by_principal TEXT NOT NULL,\
                created_at TEXT NOT NULL, UNIQUE (request_id, evidence_digest_sha256)\
             )",
        "CREATE TABLE registry_validation_stages (\
                id INTEGER PRIMARY KEY AUTOINCREMENT, request_id TEXT NOT NULL, \
                stage_key TEXT NOT NULL, status TEXT NOT NULL,\
                attempt_number INTEGER NOT NULL, created_at TEXT NOT NULL\
             )",
        "CREATE TABLE registry_publish_build_staging (\
                expected_revision INTEGER NOT NULL DEFAULT 2, \
                id TEXT PRIMARY KEY, request_id TEXT NOT NULL, source_reference TEXT NULL,\
                source_digest TEXT NOT NULL, parent_release_slug TEXT NULL,\
                parent_release_version TEXT NULL, parent_release_digest TEXT NULL, component_digest TEXT NOT NULL,\
                artifact_manifest_digest TEXT NOT NULL, signature_manifest_digest TEXT NOT NULL DEFAULT 'sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd',\
                staged_at TEXT NOT NULL\
             )",
        "CREATE TABLE registry_publish_platform_admissions (\
                attachment_revision INTEGER NULL, stage_revision INTEGER NULL,\
                request_id TEXT PRIMARY KEY, registry_id TEXT NOT NULL, registry TEXT NOT NULL,\
                repository TEXT NOT NULL, manifest_digest TEXT NOT NULL, payload_digest TEXT NOT NULL,\
                descriptor_digest TEXT NOT NULL, descriptor JSON NOT NULL, runtime_kind TEXT NOT NULL,\
                media_type TEXT NOT NULL, signature_reference TEXT NOT NULL, signature_digest TEXT NOT NULL,\
                provenance_reference TEXT NOT NULL, provenance_digest TEXT NOT NULL,\
                sbom_reference TEXT NOT NULL, sbom_digest TEXT NOT NULL,\
                admission_reference TEXT NOT NULL, admission_digest TEXT NOT NULL,\
                recorded_at TEXT NOT NULL\
             )",
        "INSERT INTO registry_publish_requests (\
                id, slug, version, crate_name, default_locale, ownership, trust_level, license, entry_type,\
                artifact_origin, marketplace, ui_packages, status, artifact_storage_key, artifact_checksum_sha256, artifact_size, submitted_at, updated_at\
             ) VALUES (\
                'request-1', 'sample_module', '1.0.0', 'sample_crate', 'en', 'platform', 'verified', 'MIT',\
                NULL, 'platform_built', '{}', '[]', 'approved', 'registry/request-1', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 42, datetime('now'), datetime('now')\
             )",
        "INSERT INTO registry_publish_request_translations (request_id, locale, name, description) VALUES (\
                'request-1', 'en', 'Sample module', 'Sample module description'\
             )",
    ] {
        database
            .execute_raw(Statement::from_string(
                DbBackend::Sqlite,
                statement.to_string(),
            ))
            .await
            .expect("schema or fixture");
    }

    let actor_id = Uuid::new_v4();
    let idempotency_key = Uuid::new_v4();
    seed_attachment_generation_fixture(&database, "request-1", 2, 3).await;
    let mut command = ModulePublishRequestPublicationCommand {
        request_id: "request-1".to_string(),
        expected_revision: 3,
        context: ModuleCommandContext {
            actor_id,
            tenant_id: None,
            trace_id: format!("test:publication:{idempotency_key}"),
            correlation_id: idempotency_key,
            idempotency_key,
        },
        actor_principal: serde_json::json!({
            "kind": "user",
            "user_id": actor_id,
            "subject": format!("user:{actor_id}"),
        }),
        actor_can_manage_modules: true,
        expected_publisher_id: "publisher".into(),
        reason: None,
        reason_code: None,
    };
    let unlisted = registry_authority_fixture(&database).await;
    let service = SeaOrmModuleGovernanceService::new(database.clone());
    let blocked = service
        .publish_request(command.clone())
        .await
        .expect_err("publication without a current platform build stage must fail");
    assert!(matches!(
        blocked,
        ModuleGovernanceError::PublishRequestMissingPlatformBuildStage
    ));
    database
        .execute_raw(Statement::from_string(
            DbBackend::Sqlite,
            "INSERT INTO registry_publish_build_staging \
                 (id, request_id, source_reference, source_digest, component_digest, \
                  artifact_manifest_digest, staged_at) VALUES (\
                 'stage-1', 'request-1', \
                 'https://source.example/sample-module.tar.gz', \
                 'sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc', \
                 'sha256:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee', \
                 'sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb', \
                 datetime('now'))"
                .to_string(),
        ))
        .await
        .expect("platform build stage fixture");
    let blocked = service
        .publish_request(command.clone())
        .await
        .expect_err("publication without author evidence must fail");
    assert!(
        matches!(
            blocked,
            ModuleGovernanceError::PublishRequestMissingAuthorSignature
        ),
        "{blocked:?}"
    );

    let staged_subject = "a".repeat(64);
    let oci_subject = "b".repeat(64);
    let evidence_fixture = |id: &str, authority: &str, subject: &str, created_at: &str| {
        let policy_revision = if authority == "marketplace_approval" {
            MARKETPLACE_APPROVAL_POLICY_REVISION
        } else {
            "fixture-v1"
        };
        let reference = match authority {
            "build_service_attestation" => format!(
                "oci://registry.example/modules/sample@sha256:{}",
                "d".repeat(64)
            ),
            "platform_admission" => "evidence://platform-admission".into(),
            _ => "evidence://fixture".into(),
        };
        let generation = if id.ends_with("_current") {
            6_i64
        } else {
            2_i64
        };
        let stage_revision = (authority != "author_signature"
            && authority != "marketplace_approval")
            .then_some(generation + 1);
        Statement::from_sql_and_values(
            DbBackend::Sqlite,
            format!(
                "INSERT INTO registry_publication_evidence \
                 (id, request_id, authority, subject_digest_sha256, evidence_reference, \
                  issuer_identity, policy_revision, signature_digest_sha256, evidence_digest_sha256, \
                  recorded_by_principal, created_at, attachment_revision, stage_revision, recorded_request_revision) \
                 VALUES (?, 'request-1', ?, ?, ?, 'fixture', \
                         '{policy_revision}', ?, ?, '{{}}', {created_at}, ?, ?, ?)"
            ),
            vec![
                id.to_string().into(),
                authority.to_string().into(),
                subject.to_string().into(),
                reference.into(),
                (authority == "author_signature")
                    .then(|| "f".repeat(64))
                    .into(),
                hex::encode(Sha256::digest(id.as_bytes())).into(),
                Some(generation).into(),
                stage_revision.into(),
                stage_revision
                    .map(|stage| {
                        stage
                            + if authority == "platform_admission" {
                                2
                            } else {
                                1
                            }
                    })
                    .into(),
            ],
        )
    };
    database
        .execute_raw(evidence_fixture(
            "rpe_author",
            "author_signature",
            staged_subject.as_str(),
            "datetime('now')",
        ))
        .await
        .expect("author evidence fixture");
    let blocked = service
        .publish_request(command.clone())
        .await
        .expect_err("publication without matching build and platform evidence must fail");
    assert!(matches!(
        blocked,
        ModuleGovernanceError::PublishRequestMissingBuildOrPlatformAdmission
    ));
    for (id, authority) in [
        ("rpe_build", "build_service_attestation"),
        ("rpe_platform", "platform_admission"),
    ] {
        database
            .execute_raw(evidence_fixture(
                id,
                authority,
                oci_subject.as_str(),
                "datetime('now')",
            ))
            .await
            .expect("publication evidence fixture");
    }

    database.execute_unprepared("UPDATE registry_publication_evidence SET created_at = datetime('now', '-2 seconds') WHERE authority <> 'author_signature'; UPDATE registry_publish_build_staging SET staged_at = datetime('now', '-2 seconds')").await.unwrap();
    database
        .execute_raw(Statement::from_string(
            DbBackend::Sqlite,
            "UPDATE registry_publish_requests \
                 SET submitted_at = datetime('now') WHERE id = 'request-1'"
                .to_string(),
        ))
        .await
        .expect("reupload stage fixture");
    seed_attachment_generation_fixture(&database, "request-1", 6, 7).await;
    command.expected_revision = 7;
    assert_eq!(
        service.publish_request(command.clone()).await,
        Err(ModuleGovernanceError::PublishRequestMissingPlatformBuildStage)
    );
    database
        .execute_raw(Statement::from_string(
            DbBackend::Sqlite,
            "INSERT INTO registry_publish_build_staging \
                 (id, request_id, expected_revision, source_reference, source_digest, component_digest, \
                  artifact_manifest_digest, staged_at) VALUES (\
                 'stage-2', 'request-1', 6, \
                 'https://source.example/sample-module.tar.gz', \
                 'sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc', \
                 'sha256:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee', \
                 'sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb', \
                 datetime('now', '+2 seconds'))"
                .to_string(),
        ))
        .await
        .expect("current platform build stage fixture");
    let blocked = service
        .publish_request(command.clone())
        .await
        .expect_err("stale publication evidence must not survive a reupload");
    assert!(matches!(
        blocked,
        ModuleGovernanceError::PublishRequestMissingAuthorSignature
    ));
    database
        .execute_raw(evidence_fixture(
            "rpe_author_current",
            "author_signature",
            staged_subject.as_str(),
            "datetime('now', '+2 seconds')",
        ))
        .await
        .expect("current author evidence fixture");
    for (id, authority) in [
        ("rpe_build_current", "build_service_attestation"),
        ("rpe_platform_current", "platform_admission"),
    ] {
        database
            .execute_raw(evidence_fixture(
                id,
                authority,
                oci_subject.as_str(),
                "datetime('now', '+2 seconds')",
            ))
            .await
            .expect("current publication evidence fixture");
    }
    database
        .execute_raw(Statement::from_string(
            DbBackend::Sqlite,
            "UPDATE registry_publish_build_staging \
                 SET artifact_manifest_digest = \
                 'sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc' \
                 WHERE id = 'stage-2'"
                .to_string(),
        ))
        .await
        .expect("mismatched build manifest fixture");
    let blocked = service
        .publish_request(command.clone())
        .await
        .expect_err("publication evidence must match the staged OCI manifest");
    assert!(matches!(
        blocked,
        ModuleGovernanceError::PublishRequestMissingBuildOrPlatformAdmission
    ));
    database
        .execute_raw(Statement::from_string(
            DbBackend::Sqlite,
            "UPDATE registry_publish_build_staging \
                 SET artifact_manifest_digest = \
                 'sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb' \
                 WHERE id = 'stage-2'"
                .to_string(),
        ))
        .await
        .expect("matching build manifest fixture");

    let descriptor = crate::ModuleArtifactDescriptor {
        schema_version: crate::MODULE_ARTIFACT_DESCRIPTOR_SCHEMA_VERSION,
        slug: "sample_module".to_string(),
        version: "1.0.0".to_string(),
        payload_kind: crate::ArtifactPayloadKind::WasmComponent,
        module_kind: crate::ArtifactModuleKind::Optional,
        runtime_abi: "rustok:module/runtime@1".to_string(),
        platform_compatibility: "^0.1".to_string(),
        required_features: Vec::new(),
        artifact_digest: format!("sha256:{}", "e".repeat(64)),
        entrypoint: "main".to_string(),
        capabilities: Vec::new(),
        bindings: Vec::new(),
        dependencies: Vec::new(),
        permissions: Vec::new(),
        schema_documents: Vec::new(),
        settings_schema_digest: None,
        data_schema_digest: None,
        localization_catalogs: Vec::new(),
        ui_contributions: Vec::new(),
        persistence_contract: None,
    };
    database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO registry_publish_platform_admissions \
                 (request_id, registry_id, registry, repository, manifest_digest, payload_digest, \
                  descriptor_digest, descriptor, runtime_kind, media_type, signature_reference, \
                  signature_digest, provenance_reference, provenance_digest, sbom_reference, \
                  sbom_digest, admission_reference, admission_digest, recorded_at, attachment_revision, stage_revision) \
                 VALUES ('request-1', 'local', 'registry.example', 'modules/sample', ?, ?, ?, ?, \
                         'wasm_component', 'application/vnd.rustok.wasm.component.v1+wasm', 'evidence://signature', ?, \
                         'evidence://provenance', ?, 'evidence://sbom', ?, \
                         'evidence://platform-admission', ?, datetime('now'), 6, 7)"
                    .to_string(),
                vec![
                    format!("sha256:{}", "b".repeat(64)).into(),
                    format!("sha256:{}", "e".repeat(64)).into(),
                    crate::canonical_artifact_descriptor_digest(&descriptor).into(),
                    Value::Json(Some(Box::new(
                        serde_json::to_value(&descriptor).expect("descriptor JSON"),
                    ))),
                    format!("sha256:{}", "d".repeat(64)).into(),
                    format!("sha256:{}", "e".repeat(64)).into(),
                    format!("sha256:{}", "f".repeat(64)).into(),
                    hex::encode(Sha256::digest(b"rpe_platform_current")).into(),
                ],
            ))
            .await
            .expect("platform admission contract fixture");

    database
        .execute_unprepared("UPDATE registry_publish_requests SET revision=9 WHERE id='request-1'")
        .await
        .unwrap();
    command.expected_revision = 9;
    let blocked = service
        .publish_request(command.clone())
        .await
        .expect_err("publication with non-passed required stages requires an override");
    assert!(matches!(
        blocked,
        ModuleGovernanceError::PublishRequestApprovalOverrideRequired
    ));
    database
        .execute_raw(Statement::from_string(
            DbBackend::Sqlite,
            "INSERT INTO registry_validation_stages \
                 (request_id, stage_key, status, attempt_number, created_at) VALUES \
                 ('request-1', 'compile_smoke', 'passed', 1, datetime('now')), \
                 ('request-1', 'targeted_tests', 'passed', 1, datetime('now'))"
                .to_string(),
        ))
        .await
        .expect("passed validation stage fixtures");
    // Legacy status-only passes cannot waive the independent reviewer override.
    assert_eq!(
        service.publish_request(command.clone()).await,
        Err(ModuleGovernanceError::PublishRequestApprovalOverrideRequired)
    );
    database.execute_unprepared("INSERT INTO registry_governance_events (id,slug,request_id,event_type,actor_principal,details,created_at)
        SELECT 'wrong-attempt-' || id, 'sample_module', request_id, 'validation_stage_passed', '{}',
            json_object('stage_id',CAST(id AS TEXT),'stage_key',stage_key,'attempt_number',attempt_number+1,'status','passed','runner_kind','owner_evidence','reason_code','platform_build_evidence_passed','attachment_revision',6,'stage_revision',7), datetime('now')
        FROM registry_validation_stages").await.unwrap();
    assert_eq!(
        service.publish_request(command.clone()).await,
        Err(ModuleGovernanceError::PublishRequestApprovalOverrideRequired)
    );
    database.execute_unprepared("INSERT INTO registry_governance_events (id,slug,request_id,event_type,actor_principal,details,created_at)
        SELECT 'obsolete-owner-' || id, 'sample_module', request_id, 'validation_stage_passed', '{}',
            json_object('stage_id',CAST(id AS TEXT),'stage_key',stage_key,'attempt_number',attempt_number,'status','passed','runner_kind','owner_evidence','reason_code','platform_build_evidence_passed','attachment_revision',2,'stage_revision',3), datetime('now')
        FROM registry_validation_stages").await.unwrap();
    assert_eq!(
        service.publish_request(command.clone()).await,
        Err(ModuleGovernanceError::PublishRequestApprovalOverrideRequired)
    );
    database.execute_unprepared("INSERT INTO registry_governance_events (id,slug,request_id,event_type,actor_principal,details,created_at)
        SELECT 'exact-owner-' || id, 'sample_module', request_id, 'validation_stage_passed', '{}',
            json_object('stage_id',CAST(id AS TEXT),'stage_key',stage_key,'attempt_number',attempt_number,'status','passed','runner_kind','owner_evidence','reason_code','platform_build_evidence_passed','attachment_revision',6,'stage_revision',7), datetime('now')
        FROM registry_validation_stages").await.unwrap();

    assert!(
        unlisted.is_current(&database).await.unwrap(),
        "failed publication must not advance authority"
    );
    let mut stale = command.clone();
    stale.expected_revision = 10;
    assert_eq!(
        service.publish_request(stale).await,
        Err(ModuleGovernanceError::PublishRequestRevisionConflict {
            expected: 10,
            current: 9
        })
    );
    let mut wrong_owner = command.clone();
    wrong_owner.expected_publisher_id = "different-publisher".into();
    assert_eq!(
        service.publish_request(wrong_owner).await,
        Err(ModuleGovernanceError::PublishRequestPublisherConflict)
    );
    let mut unauthorized = command.clone();
    unauthorized.actor_can_manage_modules = false;
    assert_eq!(
        service.publish_request(unauthorized).await,
        Err(ModuleGovernanceError::PublishRequestMarketplaceApprovalUnauthorized)
    );
    database.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite, "UPDATE registry_publish_requests SET requested_by_principal = ? WHERE id = 'request-1'",
        vec![serde_json::json!({"kind":"user","id":actor_id,"display_name":"different label"}).to_string().into()],
    )).await.unwrap();
    assert_eq!(
        service.publish_request(command.clone()).await,
        Err(ModuleGovernanceError::PublishRequestMarketplaceApprovalUnauthorized)
    );
    database.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite, "UPDATE registry_publish_requests SET requested_by_principal = ? WHERE id = 'request-1'",
        vec![serde_json::json!({"kind":"user","id":"publisher"}).to_string().into()],
    )).await.unwrap();
    // A failure after the approval write must roll back the evidence and event.
    database.execute_unprepared("CREATE TRIGGER fail_release BEFORE INSERT ON registry_module_releases BEGIN SELECT RAISE(ABORT, 'release fixture failure'); END").await.unwrap();
    assert!(service.publish_request(command.clone()).await.is_err());
    database
        .execute_unprepared("DROP TRIGGER fail_release")
        .await
        .unwrap();
    let approvals = database.query_one_raw(Statement::from_string(DbBackend::Sqlite, "SELECT COUNT(*) AS count FROM registry_publication_evidence WHERE authority = 'marketplace_approval'".to_string())).await.unwrap().unwrap();
    assert_eq!(approvals.try_get::<i64>("", "count").unwrap(), 0);
    // Even a legacy approval with a later timestamp must not be selected
    // instead of the exact fact minted by this final-publication transaction.
    database
        .execute_raw(evidence_fixture(
            "rpe_legacy_marketplace",
            "marketplace_approval",
            staged_subject.as_str(),
            "datetime('now', '+20 seconds')",
        ))
        .await
        .unwrap();

    service
        .publish_request(command.clone())
        .await
        .expect("publish request");
    assert!(!unlisted.is_current(&database).await.unwrap());
    let target = SeaOrmModuleGovernanceService::published_artifact_admission_target_for(
        &database,
        "sample_module",
        "1.0.0",
    )
    .await
    .unwrap();
    assert_eq!(target.reference.registry, "registry.example");
    assert_eq!(
        target.reference.digest,
        format!("sha256:{}", "b".repeat(64))
    );
    assert_eq!(
        target.contract.artifact.payload_digest,
        format!("sha256:{}", "e".repeat(64))
    );
    let published = crate::ArtifactRegistryExecutionAuthority::capture(
        &database,
        &target.contract.descriptor.release_ref(),
    )
    .await
    .unwrap();
    assert_eq!(
        published.status(),
        crate::ModuleArtifactRegistryReleaseStatus::Active
    );
    assert!(published.eligible_for_admission());
    let upload = crate::ArtifactRegistryExecutionAuthority::capture(
        &database,
        &ArtifactReleaseRef {
            slug: "sample_module".into(),
            version: "1.0.0".into(),
            digest: format!("sha256:{}", "a".repeat(64)),
        },
    )
    .await
    .unwrap();
    assert!(!upload.eligible_for_admission());
    let receipt = service
        .publish_request(command.clone())
        .await
        .expect("published request replay");
    assert_eq!(receipt.resulting_status, "published");
    assert_eq!(receipt.resulting_revision, command.expected_revision + 1);
    assert_eq!(receipt.request_id, command.request_id);

    // Tamper with a narrow fixture, not the real immutable approval table.
    database.execute_unprepared("UPDATE registry_publication_evidence SET stage_revision=3 WHERE authority='marketplace_approval' AND id <> 'rpe_legacy_marketplace'").await.unwrap();
    assert_eq!(
        service.publish_request(command.clone()).await,
        Err(ModuleGovernanceError::PublishRequestMissingMarketplaceApproval)
    );
    database.execute_unprepared("UPDATE registry_publication_evidence SET stage_revision=7 WHERE authority='marketplace_approval' AND id <> 'rpe_legacy_marketplace'").await.unwrap();
    let mut changed_revision_replay = command.clone();
    changed_revision_replay.expected_revision += 1;
    assert_eq!(
        service.publish_request(changed_revision_replay).await,
        Err(ModuleGovernanceError::PublicationIdempotencyConflict)
    );
    let mut changed_override = command.clone();
    changed_override.reason = Some("manual approval".into());
    changed_override.reason_code = Some("manual_review_complete".into());
    assert_eq!(
        service.publish_request(changed_override).await,
        Err(ModuleGovernanceError::PublicationIdempotencyConflict)
    );
    let mut changed_observability_replay = command.clone();
    changed_observability_replay.context.trace_id = "test:publication:changed-trace".to_string();
    changed_observability_replay.context.correlation_id = Uuid::new_v4();
    service
        .publish_request(changed_observability_replay)
        .await
        .expect("changed observability context replays publication");
    assert!(published.is_current(&database).await.unwrap());
    // Historical receipts lack a trustworthy revision. Do not guess from the
    // request's mutable current revision or treat the old key as fresh.
    database
        .execute_unprepared("UPDATE registry_publication_operations SET expected_revision = NULL")
        .await
        .unwrap();
    assert_eq!(
        service.publish_request(command).await,
        Err(ModuleGovernanceError::PublicationIdempotencyConflict)
    );

    let release_count = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS count FROM registry_module_releases".to_string(),
        ))
        .await
        .expect("release count query")
        .expect("release count row");
    assert_eq!(
        release_count
            .try_get::<i64>("", "count")
            .expect("release count"),
        1
    );
    let artifact_contract_count = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS count FROM registry_module_release_artifacts".to_string(),
        ))
        .await
        .expect("artifact contract count query")
        .expect("artifact contract count row");
    assert_eq!(
        artifact_contract_count
            .try_get::<i64>("", "count")
            .expect("artifact contract count"),
        1
    );
    let publication_operation_count = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS count FROM registry_publication_operations".to_string(),
        ))
        .await
        .expect("publication operation count query")
        .expect("publication operation count row");
    assert_eq!(
        publication_operation_count
            .try_get::<i64>("", "count")
            .expect("publication operation count"),
        1
    );

    let request = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT status FROM registry_publish_requests WHERE id = 'request-1'".to_string(),
        ))
        .await
        .expect("request query")
        .expect("request row");
    assert_eq!(
        request
            .try_get::<String>("", "status")
            .expect("request status"),
        "published"
    );
    let release = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT id, status, checksum_sha256 FROM registry_module_releases".to_string(),
        ))
        .await
        .expect("release query")
        .expect("release row");
    assert_eq!(
        release
            .try_get::<String>("", "status")
            .expect("release status"),
        "active"
    );
    assert_eq!(
        release
            .try_get::<String>("", "checksum_sha256")
            .expect("release checksum"),
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    );
    let release_id: String = release.try_get("", "id").expect("release id");
    let translations = database
        .query_all_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT locale, name FROM registry_module_release_translations".to_string(),
        ))
        .await
        .expect("release translations");
    assert_eq!(translations.len(), 1);
    assert_eq!(
        translations[0]
            .try_get::<String>("", "locale")
            .expect("translation locale"),
        "en"
    );
    let owner = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT owner_principal FROM registry_module_owners WHERE slug = 'sample_module'"
                .to_string(),
        ))
        .await
        .expect("owner query")
        .expect("owner row");
    let owner: serde_json::Value = serde_json::from_str(
        &owner
            .try_get::<String>("", "owner_principal")
            .expect("owner principal"),
    )
    .expect("owner JSON");
    assert_eq!(owner["id"], "publisher");
    let events = database
        .query_all_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT event_type, release_id FROM registry_governance_events ORDER BY created_at, id"
                .to_string(),
        ))
        .await
        .expect("events query");
    let event_types = events
        .iter()
        .map(|event| {
            event
                .try_get::<String>("", "event_type")
                .expect("event type")
        })
        .collect::<Vec<_>>();
    // Two validation stages, each with three historical evidence events.
    // Publication itself must append exactly one event of each of these types.
    assert_eq!(
        event_types
            .iter()
            .filter(|event| *event == "validation_stage_passed")
            .count(),
        6
    );
    for event_type in [
        "owner_bound",
        "release_published",
        "marketplace_approval_recorded",
    ] {
        assert_eq!(
            event_types
                .iter()
                .filter(|event| event.as_str() == event_type)
                .count(),
            1,
            "{event_type}"
        );
    }
    assert_eq!(events.len(), 9);
    let publication = events
        .iter()
        .find(|event| {
            event
                .try_get::<String>("", "event_type")
                .expect("event type")
                == "release_published"
        })
        .expect("publication event");
    assert_eq!(
        publication
            .try_get::<String>("", "release_id")
            .expect("publication release ID"),
        release_id
    );
    assert!(
        event_types
            .iter()
            .any(|event_type| event_type == "marketplace_approval_recorded"),
        "publication commits its marketplace approval evidence and audit event exactly once"
    );
    let evidence = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT authority, subject_digest_sha256, evidence_reference, evidence_digest_sha256, attachment_revision, stage_revision, recorded_request_revision FROM registry_publication_evidence \
                 WHERE authority = 'marketplace_approval' AND id != 'rpe_legacy_marketplace'"
                .to_string(),
        ))
        .await
        .expect("marketplace approval evidence query")
        .expect("marketplace approval evidence row");
    assert_eq!(
        evidence
            .try_get::<String>("", "authority")
            .expect("marketplace approval authority"),
        "marketplace_approval"
    );
    assert_eq!(
        evidence
            .try_get::<String>("", "subject_digest_sha256")
            .expect("marketplace approval subject"),
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    );
    let reference = evidence
        .try_get::<String>("", "evidence_reference")
        .expect("exact approval reference");
    let digest = format!(
        "sha256:{}",
        evidence
            .try_get::<String>("", "evidence_digest_sha256")
            .expect("exact approval digest")
    );
    assert!(reference.ends_with("/revision/9"));
    assert_eq!(
        evidence.try_get::<i64>("", "attachment_revision").unwrap(),
        6
    );
    assert_eq!(evidence.try_get::<i64>("", "stage_revision").unwrap(), 7);
    assert_eq!(
        evidence
            .try_get::<i64>("", "recorded_request_revision")
            .unwrap(),
        10
    );

    let artifact_row = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT artifact FROM registry_module_release_artifacts".to_string(),
        ))
        .await
        .unwrap()
        .unwrap();
    let artifact: ModuleMarketplaceArtifactRelease =
        serde_json::from_str(&artifact_row.try_get::<String>("", "artifact").unwrap()).unwrap();
    let approval = artifact
        .evidence
        .iter()
        .find(|value| value.kind == ModuleMarketplaceEvidenceKind::MarketplaceApproval)
        .expect("release approval");
    assert_eq!(approval.reference, reference);
    assert_eq!(approval.digest, digest);
}
