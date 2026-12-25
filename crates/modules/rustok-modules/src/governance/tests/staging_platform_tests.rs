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

#[test]
fn platform_build_stage_command_requires_tenant_context_and_matching_actor() {
    let actor_id = Uuid::new_v4();
    let mut command = ModulePublishPlatformBuildStageCommand {
        request_id: "request-1".to_string(),
        expected_revision: 1,
        context: ModuleCommandContext {
            actor_id,
            tenant_id: Some(Uuid::new_v4()),
            trace_id: "test:platform-build-stage".to_string(),
            correlation_id: Uuid::new_v4(),
            idempotency_key: Uuid::new_v4(),
        },
        build_request_id: Uuid::new_v4(),
        actor_principal: serde_json::json!({ "kind": "user", "id": actor_id }),
        actor_can_manage_modules: false,
    };
    assert!(command.validate().is_ok());

    command.context.tenant_id = None;
    assert_eq!(
        command.validate(),
        Err(ModuleGovernanceError::InvalidPlatformBuildStageCommand)
    );

    command.context.tenant_id = Some(Uuid::new_v4());
    command.actor_principal = serde_json::json!({ "kind": "user", "id": Uuid::new_v4() });
    assert_eq!(
        command.validate(),
        Err(ModuleGovernanceError::InvalidPlatformBuildStageCommand)
    );
}

#[tokio::test]
async fn platform_build_stage_receipt_rejects_changed_context_or_privilege() {
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("database");
    for statement in [
        "CREATE TABLE module_build_requests (\
                request_id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, project_id TEXT NOT NULL, \
                idempotency_key TEXT NOT NULL, request_hash TEXT NOT NULL, request JSON NOT NULL, \
                result JSON NOT NULL, result_hash TEXT NOT NULL, attempt INTEGER NOT NULL, \
                status TEXT NOT NULL, revision INTEGER NOT NULL, execution_claim_id TEXT NULL, \
                settled_claim_id TEXT NULL, lease_expires_at TEXT NULL, claimed_at TEXT NULL, completed_at TEXT NULL\
             )",
        "CREATE TABLE registry_publish_requests (\
                id TEXT PRIMARY KEY, slug TEXT NOT NULL, version TEXT NOT NULL, \
                revision INTEGER NOT NULL, status TEXT NOT NULL, artifact_origin TEXT NOT NULL, \
                artifact_checksum_sha256 TEXT NULL, requested_by_principal JSON NOT NULL, \
                publisher_principal JSON NULL, submitted_at TEXT NOT NULL DEFAULT '2000-01-01T00:00:00.000+00:00', updated_at TEXT NOT NULL\
             )",
        "CREATE TABLE registry_publish_build_staging (\
                id TEXT PRIMARY KEY, request_id TEXT NOT NULL, expected_revision INTEGER NOT NULL, \
                tenant_id TEXT NOT NULL, build_request_id TEXT NOT NULL, source_reference TEXT NOT NULL, \
                source_digest TEXT NOT NULL, parent_release_slug TEXT NULL, \
                parent_release_version TEXT NULL, parent_release_digest TEXT NULL, component_digest TEXT NOT NULL, \
                artifact_manifest_digest TEXT NOT NULL, signature_manifest_digest TEXT NOT NULL, \
                staged_by_principal JSON NOT NULL, actor_id TEXT NOT NULL, trace_id TEXT NOT NULL, \
                correlation_id TEXT NOT NULL, actor_can_manage_modules BOOLEAN NOT NULL, \
                idempotency_key TEXT NOT NULL, staged_at TEXT NOT NULL, \
                UNIQUE (request_id, idempotency_key)\
             )",
        "CREATE TABLE registry_module_owners (slug TEXT PRIMARY KEY, owner_principal JSON NOT NULL)",
        "CREATE TABLE registry_module_releases (\
                id TEXT PRIMARY KEY, request_id TEXT NOT NULL, slug TEXT NOT NULL, version TEXT NOT NULL, \
                checksum_sha256 TEXT NOT NULL, status TEXT NOT NULL, artifact_origin TEXT NOT NULL, \
                crate_name TEXT NULL, entry_type TEXT NULL, published_at TEXT NULL\
             )",
        "CREATE TABLE registry_module_release_artifacts (release_id TEXT PRIMARY KEY, request_id TEXT NULL, artifact JSON NULL, descriptor JSON NULL, lineage JSON NULL)",
        "CREATE TABLE registry_publish_platform_admissions (\
                attachment_revision INTEGER NULL, stage_revision INTEGER NULL, admission_digest TEXT NULL,\
                request_id TEXT PRIMARY KEY, runtime_kind TEXT NOT NULL, registry_id TEXT, repository TEXT, manifest_digest TEXT, \
                payload_digest TEXT, descriptor_digest TEXT, descriptor JSON, media_type TEXT\
             )",
        "CREATE TABLE module_external_prebuilt_ingress (release_digest TEXT, scope_kind TEXT, scope_tenant_key TEXT)",
        "CREATE TABLE registry_validation_stages (\
                id TEXT PRIMARY KEY, request_id TEXT NOT NULL, stage_key TEXT NOT NULL, \
                status TEXT NOT NULL, attempt_number INTEGER NOT NULL, queue_reason TEXT NOT NULL, \
                runner_kind TEXT NULL, created_at TEXT NOT NULL, detail TEXT NULL, started_at TEXT NULL, \
                finished_at TEXT NULL, last_error TEXT NULL, claim_id TEXT NULL, claimed_by TEXT NULL, \
                claim_expires_at TEXT NULL, last_heartbeat_at TEXT NULL, updated_at TEXT NULL\
             )",
        "CREATE TABLE registry_governance_events (\
                id TEXT PRIMARY KEY, slug TEXT NOT NULL, request_id TEXT NULL, release_id TEXT NULL, \
                event_type TEXT NOT NULL, actor_principal JSON NOT NULL, publisher_principal JSON NULL, \
                details JSON NOT NULL, created_at TEXT NOT NULL\
             )",
    ] {
        database
            .execute_raw(Statement::from_string(
                DbBackend::Sqlite,
                statement.to_string(),
            ))
            .await
            .expect("stage fixture schema");
    }

    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let build_request_id = Uuid::new_v4();
    let (mut build_request, build_result) = completed_platform_build(tenant_id, build_request_id);
    build_request.expected_version = "1.1.0".to_string();
    build_request.parent_release = Some(ArtifactReleaseRef {
        slug: "sample_module".to_string(),
        version: "1.0.0".to_string(),
        digest: stage_digest('b'),
    });
    build_request
        .validate()
        .expect("valid evolved build request");
    build_result
        .validate_against(&build_request)
        .expect("valid evolved build result");
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO module_build_requests (request_id, tenant_id, project_id, idempotency_key, request_hash, request, result, result_hash, attempt, status, revision, settled_claim_id, claimed_at, completed_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'completed', 3, '00000000-0000-0000-0000-000000000001', '2000-01-01T00:00:00.000+00:00', '2000-01-01T00:01:00.000+00:00')"
                .to_string(),
            vec![
                build_request_id.to_string().into(),
                tenant_id.to_string().into(),
                build_request.project_id.clone().into(),
                build_request.context.idempotency_key.to_string().into(),
                crate::idempotency::semantic_request_digest(&build_request).expect("request hash").into(),
                Value::Json(Some(Box::new(
                    serde_json::to_value(&build_request).expect("build request JSON"),
                ))),
                Value::Json(Some(Box::new(
                    serde_json::to_value(&build_result).expect("build result JSON"),
                ))),
                crate::trust::sha256_digest(&serde_json::to_vec(&build_result).expect("result bytes")).into(),
                i64::from(build_request.attempt).into(),
            ],
        ))
        .await
        .expect("completed build fixture");
    let actor_principal = serde_json::json!({ "kind": "user", "id": actor_id });
    database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO registry_publish_requests (\
                    id, slug, version, revision, status, artifact_origin, artifact_checksum_sha256, \
                    requested_by_principal, publisher_principal, updated_at\
                 ) VALUES (?1, 'sample_module', '1.1.0', 1, 'submitted', 'platform_built', ?2, ?3, NULL, datetime('now'))"
                    .to_string(),
                vec![
                    "request-1".into(),
                    "a".repeat(64).into(),
                    Value::Json(Some(Box::new(actor_principal.clone()))),
                ],
            ))
            .await
            .expect("publish request fixture");
    for statement in [
        "INSERT INTO registry_module_releases \
             (id, request_id, slug, version, checksum_sha256, status, artifact_origin) VALUES \
             ('parent-release', 'parent-request', 'sample_module', '1.0.0', \
              'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb', 'active', 'alloy_authored')",
        "INSERT INTO registry_module_release_artifacts (release_id,request_id,artifact) VALUES ('parent-release','parent-request','{\"evidence\":[{\"kind\":\"platform_admission\",\"digest\":\"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"}]}')",
        "INSERT INTO registry_publish_platform_admissions (request_id, runtime_kind, admission_digest) \
             VALUES ('parent-request', 'rhai', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa')",
    ] {
        database
            .execute_raw(Statement::from_string(
                DbBackend::Sqlite,
                statement.to_string(),
            ))
            .await
            .expect("Rhai parent fixture");
    }

    seed_attachment_generation_fixture(&database, "request-1", 2, 2).await;
    let command = ModulePublishPlatformBuildStageCommand {
        request_id: "request-1".to_string(),
        expected_revision: 2,
        context: ModuleCommandContext {
            actor_id,
            tenant_id: Some(tenant_id),
            trace_id: "test:platform-build-stage-receipt".to_string(),
            correlation_id: Uuid::new_v4(),
            idempotency_key: Uuid::new_v4(),
        },
        build_request_id,
        actor_principal,
        actor_can_manage_modules: false,
    };
    let service = SeaOrmModuleGovernanceService::new(database.clone());
    let first = service
        .stage_platform_build(command.clone())
        .await
        .expect("first stage");
    assert!(first.created);
    let receipt = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT expected_revision, tenant_id, actor_id, trace_id, correlation_id, \
                 parent_release_slug, parent_release_version, parent_release_digest, \
                 actor_can_manage_modules, idempotency_key FROM registry_publish_build_staging"
                .to_string(),
        ))
        .await
        .expect("stage receipt query")
        .expect("stage receipt");
    assert_eq!(
        receipt
            .try_get::<i64>("", "expected_revision")
            .expect("expected revision"),
        command.expected_revision
    );
    assert_eq!(
        receipt.try_get::<String>("", "tenant_id").expect("tenant"),
        tenant_id.to_string()
    );
    assert_eq!(
        receipt.try_get::<String>("", "actor_id").expect("actor"),
        actor_id.to_string()
    );
    assert_eq!(
        receipt.try_get::<String>("", "trace_id").expect("trace"),
        command.context.trace_id
    );
    assert_eq!(
        receipt
            .try_get::<String>("", "correlation_id")
            .expect("correlation"),
        command.context.correlation_id.to_string()
    );
    assert!(
        !receipt
            .try_get::<bool>("", "actor_can_manage_modules")
            .expect("privilege")
    );
    assert_eq!(
        receipt
            .try_get::<String>("", "idempotency_key")
            .expect("idempotency"),
        command.context.idempotency_key.to_string()
    );
    let parent = build_request.parent_release.expect("Rhai parent");
    assert_eq!(
        receipt
            .try_get::<String>("", "parent_release_slug")
            .expect("parent slug"),
        parent.slug
    );
    assert_eq!(
        receipt
            .try_get::<String>("", "parent_release_version")
            .expect("parent version"),
        parent.version
    );
    assert_eq!(
        receipt
            .try_get::<String>("", "parent_release_digest")
            .expect("parent digest"),
        parent.digest
    );

    // A later stage attempt is not part of this already-committed staging
    // command. Replaying the old key must not silently pass it without CAS.
    database.execute_unprepared("INSERT INTO registry_validation_stages (id,request_id,stage_key,status,attempt_number,queue_reason,runner_kind,created_at) VALUES ('later-stage','request-1','compile_smoke','queued',2,'requeued','owner_evidence',datetime('now'))").await.unwrap();
    let replay = service
        .stage_platform_build(command.clone())
        .await
        .expect("exact replay");
    assert!(!replay.created);
    assert_eq!(replay.staging_id, first.staging_id);
    let later = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT status FROM registry_validation_stages WHERE id='later-stage'".to_string(),
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(later.try_get::<String>("", "status").unwrap(), "queued");
    // The OCI identities are part of the immutable staging receipt too.
    database.execute_unprepared("UPDATE registry_publish_build_staging SET signature_manifest_digest='sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd'").await.unwrap();
    assert_eq!(
        service.stage_platform_build(command.clone()).await,
        Err(ModuleGovernanceError::PlatformBuildStageIdempotencyConflict)
    );
    database.execute_unprepared("UPDATE registry_publish_build_staging SET signature_manifest_digest='sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'").await.unwrap();

    let mut changed_trace = command.clone();
    changed_trace.context.trace_id = "test:changed-trace".to_string();
    changed_trace.context.correlation_id = Uuid::new_v4();
    let changed_observability_replay = service
        .stage_platform_build(changed_trace)
        .await
        .expect("changed observability context replays platform staging");
    assert!(!changed_observability_replay.created);
    assert_eq!(changed_observability_replay.staging_id, first.staging_id);

    let mut changed_privilege = command;
    changed_privilege.actor_can_manage_modules = true;
    assert_eq!(
        service.stage_platform_build(changed_privilege).await,
        Err(ModuleGovernanceError::PlatformBuildStageIdempotencyConflict)
    );

    // The uploaded source checksum ('a') is NOT the compiled component ('c')
    // or OCI manifest ('f'). Promotion must resolve the published artifact
    // identity and immutable owner build pair, not conflate these digests.
    let mut descriptor = alloy_descriptor("sample_module", "1.1.0", 'c');
    descriptor.payload_kind = ArtifactPayloadKind::WasmComponent;
    descriptor.runtime_abi = MODULE_BUILD_RUNTIME_ABI.to_string();
    descriptor.entrypoint = "run".into();
    descriptor.validate().unwrap();
    let artifact = ModuleMarketplaceArtifactRelease {
        registry_id: "local".into(),
        repository: "modules/sample_module".into(),
        origin: ModuleMarketplaceArtifactOrigin::PlatformBuilt,
        runtime_kind: crate::ModuleMarketplaceRuntimeKind::WasmComponent,
        oci_manifest_digest: stage_digest('f'),
        payload_digest: stage_digest('c'),
        descriptor_digest: crate::canonical_artifact_descriptor_digest(&descriptor),
        source_reference: build_request.source.reference.clone(),
        source_digest: build_request.source.digest.clone(),
        evidence: [
            ModuleMarketplaceEvidenceKind::AuthorSignature,
            ModuleMarketplaceEvidenceKind::BuildServiceAttestation,
            ModuleMarketplaceEvidenceKind::Sbom,
            ModuleMarketplaceEvidenceKind::Provenance,
            ModuleMarketplaceEvidenceKind::PlatformAdmission,
            ModuleMarketplaceEvidenceKind::MarketplaceApproval,
        ]
        .into_iter()
        .map(|kind| ModuleMarketplaceEvidenceReference {
            reference: format!("evidence://{kind:?}"),
            digest: stage_digest('d'),
            kind,
        })
        .collect(),
    };
    let lineage = crate::ArtifactSourceLineage {
        origin: crate::ArtifactOrigin::Marketplace,
        source_digest: artifact.source_digest.clone(),
        parent_release: Some(parent),
    };
    database.execute_unprepared("UPDATE registry_publish_requests SET status='published' WHERE id='request-1'; INSERT INTO registry_module_releases (id,request_id,slug,version,checksum_sha256,status,artifact_origin,crate_name,entry_type,published_at) VALUES ('native-candidate','request-1','sample_module','1.1.0','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa','active','platform_built','sample-module','crate::runtime::SampleModule',datetime('now'))").await.unwrap();
    database.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
        "INSERT INTO registry_module_release_artifacts VALUES ('native-candidate','request-1',?,?,?)",
        vec![Value::Json(Some(Box::new(serde_json::to_value(&artifact).unwrap()))), Value::Json(Some(Box::new(serde_json::to_value(&descriptor).unwrap()))), Value::Json(Some(Box::new(serde_json::to_value(&lineage).unwrap())))])).await.unwrap();
    database.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
        "INSERT INTO registry_publish_platform_admissions (request_id,runtime_kind,registry_id,repository,manifest_digest,payload_digest,descriptor_digest,descriptor,media_type,admission_digest) VALUES ('request-1','wasm_component',?,?,?,?,?,?,?,?)",
        vec![artifact.registry_id.clone().into(), artifact.repository.clone().into(), artifact.oci_manifest_digest.clone().into(), artifact.payload_digest.clone().into(), artifact.descriptor_digest.clone().into(), Value::Json(Some(Box::new(serde_json::to_value(&descriptor).unwrap()))), descriptor.payload_kind.oci_layer_media_type().into(), "d".repeat(64).into()])).await.unwrap();
    let tx = database.begin().await.unwrap();
    let pinned = crate::promotion::load_platform_build_evidence(&tx, "native-candidate")
        .await
        .unwrap();
    assert_eq!(pinned.source_digest, artifact.source_digest);
    assert_eq!(
        pinned.dependency_lock_digest,
        build_request.dependency_policy.lock_digest
    );
    tx.rollback().await.unwrap();
    // A typed JSON pair that validates is still not the immutable admitted
    // build if its durable identity/hash has been tampered with.
    database
        .execute_unprepared("UPDATE module_build_requests SET result_hash='invalid'")
        .await
        .unwrap();
    let tx = database.begin().await.unwrap();
    assert!(matches!(
        crate::promotion::load_platform_build_evidence(&tx, "native-candidate").await,
        Err(crate::ModuleStaticPromotionError::BuildEvidenceMissing)
    ));
    tx.rollback().await.unwrap();
}

#[test]
fn platform_build_keeps_payload_and_oci_manifest_digests_distinct() {
    let reference = |marker: char| OciArtifactReference {
        registry: "registry.example".to_string(),
        repository: "modules/sample-module".to_string(),
        digest: format!("sha256:{}", marker.to_string().repeat(64)),
    };
    let receipt = ModuleBuildPublicationReceipt {
        artifact: reference('a'),
        signature_manifest: reference('d'),
        signature_authority: ModuleBuildSignatureAuthority::BuildService,
    };
    let component_digest = format!("sha256:{}", "e".repeat(64));

    assert_ne!(component_digest, receipt.artifact.digest);
    assert!(platform_build_artifact_identities_valid(
        &component_digest,
        &receipt
    ));
    assert!(!platform_build_artifact_identities_valid(
        "sha256:not-a-digest",
        &receipt
    ));
}

#[tokio::test]
#[ignore = "requires disposable RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema privileges"]
async fn postgres_attachment_witness_is_sampled_after_request_lock_wait() {
    let url = std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap();
    let single = |url: String| async move {
        let mut options = sea_orm::ConnectOptions::new(url);
        options.max_connections(1).min_connections(1);
        Database::connect(options).await.unwrap()
    };
    let owner = single(url.clone()).await;
    let reader = single(url).await;
    let schema = format!("attachment_lock_{}", Uuid::new_v4().simple());
    owner.execute_unprepared(&format!("CREATE SCHEMA {schema}; SET search_path TO {schema};
        CREATE TABLE registry_publish_requests (id TEXT PRIMARY KEY, revision BIGINT NOT NULL, artifact_storage_key TEXT, artifact_checksum_sha256 TEXT, artifact_size BIGINT, artifact_content_type TEXT);
        CREATE TABLE registry_publish_artifact_operations (request_id TEXT NOT NULL, expected_revision BIGINT NOT NULL, artifact_storage_key TEXT, checksum_sha256 TEXT, artifact_size BIGINT, content_type TEXT);
        INSERT INTO registry_publish_requests VALUES ('r',2,'key','hash',4,'type');
        INSERT INTO registry_publish_artifact_operations VALUES ('r',1,'key','hash',4,'type')")).await.unwrap();
    reader
        .execute_unprepared(&format!("SET search_path TO {schema}"))
        .await
        .unwrap();
    let tx = owner.begin().await.unwrap();
    lock_publish_request(&tx, SupportedBackend::Postgres, "r")
        .await
        .unwrap();
    tx.execute_unprepared("UPDATE registry_publish_requests SET revision=4 WHERE id='r'; INSERT INTO registry_publish_artifact_operations VALUES ('r',3,'key','hash',4,'type')").await.unwrap();
    let task = tokio::spawn(async move {
        let tx = reader.begin().await.unwrap();
        // This separate lock statement must finish before sampling the proof.
        lock_publish_request(&tx, SupportedBackend::Postgres, "r")
            .await
            .unwrap();
        let proof = current_attachment_revision_sql("r");
        let row = tx.query_one_raw(Statement::from_string(DbBackend::Postgres,
            format!("SELECT {proof} AS attachment_revision FROM registry_publish_requests r WHERE r.id='r'"))).await.unwrap().unwrap();
        let revision = row.try_get::<i64>("", "attachment_revision").unwrap();
        tx.commit().await.unwrap();
        revision
    });
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert!(
        !task.is_finished(),
        "receipt observation must wait for the request lock"
    );
    tx.commit().await.unwrap();
    assert_eq!(
        task.await.unwrap(),
        4,
        "same-byte reupload changes the attachment generation"
    );
    owner
        .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await
        .unwrap();
}
