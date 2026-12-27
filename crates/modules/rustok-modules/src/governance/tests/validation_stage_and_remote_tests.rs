#![allow(unused_imports)]

use sea_orm::{ConnectionTrait, Database, DbBackend, Statement, TransactionTrait, Value};
use semver::Version;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::fixtures::*;
use super::*;
use crate::backend::SupportedBackend;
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
async fn external_security_stage_reconciles_exact_owner_evidence_once() {
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("database");
    for statement in [
        "CREATE TABLE registry_publish_requests (\
                id TEXT PRIMARY KEY, revision INTEGER NOT NULL DEFAULT 1, slug TEXT NOT NULL, version TEXT NOT NULL, status TEXT NOT NULL,\
                artifact_origin TEXT NOT NULL, artifact_checksum_sha256 TEXT NULL, submitted_at TEXT NULL\
             )",
        "CREATE TABLE registry_publish_external_staging (\
                expected_revision INTEGER NOT NULL DEFAULT 2, \
                request_id TEXT NOT NULL, artifact_digest TEXT NOT NULL, staged_at TEXT NOT NULL, artifact_registry TEXT, artifact_repository TEXT, artifact_manifest_digest TEXT, payload_digest TEXT, descriptor_digest TEXT, source_evidence_kind TEXT, provenance_reference TEXT, provenance_digest TEXT, provenance_policy_revision TEXT\
             )",
        "CREATE TABLE registry_publication_evidence (\
                validation_job_id TEXT,\
                attachment_revision INTEGER NULL, stage_revision INTEGER NULL, recorded_request_revision INTEGER NULL,\
                request_id TEXT NOT NULL, authority TEXT NOT NULL,\
                subject_digest_sha256 TEXT NOT NULL, signature_digest_sha256 TEXT NULL, created_at TEXT NOT NULL, evidence_digest_sha256 TEXT NULL, evidence_reference TEXT NULL, policy_revision TEXT\
             )",
        "CREATE TABLE registry_validation_stages (\
                id TEXT PRIMARY KEY, request_id TEXT NOT NULL, slug TEXT NOT NULL, version TEXT NOT NULL,\
                stage_key TEXT NOT NULL, status TEXT NOT NULL, triggered_by TEXT NOT NULL,\
                queue_reason TEXT NOT NULL, attempt_number INTEGER NOT NULL, detail TEXT NOT NULL,\
                started_at TEXT NULL, finished_at TEXT NULL, last_error TEXT NULL, claim_id TEXT NULL,\
                claimed_by TEXT NULL, claim_expires_at TEXT NULL, last_heartbeat_at TEXT NULL,\
                runner_kind TEXT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL\
             )",
        "CREATE TABLE registry_governance_events (\
                id TEXT PRIMARY KEY, slug TEXT NOT NULL, request_id TEXT NULL, release_id TEXT NULL,\
                event_type TEXT NOT NULL, actor_principal TEXT NOT NULL, publisher_principal TEXT NULL,\
                details TEXT NOT NULL, created_at TEXT NOT NULL\
             )",
        "INSERT INTO registry_publish_requests \
                (id, slug, version, status, artifact_origin, artifact_checksum_sha256, submitted_at) \
             VALUES ('request-1', 'sample-module', '1.0.0', 'approved', 'external_prebuilt', \
                     'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', \
                     '2026-07-20 10:00:00')",
        "INSERT INTO registry_publish_external_staging (request_id, artifact_digest, staged_at, artifact_registry, artifact_repository, artifact_manifest_digest, payload_digest, descriptor_digest, source_evidence_kind, provenance_reference, provenance_digest, provenance_policy_revision) \
             VALUES ('request-1', \
                     'sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', \
                     '2026-07-20 10:01:00','registry.example.com','modules/external','sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd','sha256:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee','sha256:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff','reproducible','provenance','provenance-digest','trust:1;capability:1')",
        "INSERT INTO registry_publication_evidence \
                (request_id, authority, subject_digest_sha256, signature_digest_sha256, created_at, attachment_revision, stage_revision, evidence_digest_sha256, evidence_reference, recorded_request_revision, validation_job_id, policy_revision) VALUES \
                ('request-1', 'author_signature', \
                 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', \
                 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb', \
                 '2026-07-20 10:02:00', 2, NULL, 'author', 'author', NULL, NULL, NULL), \
                ('request-1', 'platform_admission', \
                 'dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd', \
                 NULL, \
                 '2026-07-20 10:03:00', 2, 3, 'admission', 'admission', 4, 'job-1', 'trust:1;capability:1')",
        "INSERT INTO registry_validation_stages \
                (id, request_id, slug, version, stage_key, status, triggered_by, queue_reason, \
                 attempt_number, detail, runner_kind, created_at, updated_at) \
             VALUES ('stage-1', 'request-1', 'sample-module', '1.0.0', \
                     'security_policy_review', 'queued', 'validator', 'validation_passed', 1, \
                     'Awaiting owner evidence.', 'owner_evidence', \
                     '2026-07-20 10:04:00', '2026-07-20 10:04:00')",
    ] {
        database
            .execute_raw(Statement::from_string(
                DbBackend::Sqlite,
                statement.to_string(),
            ))
            .await
            .expect("schema or fixture");
    }

    seed_attachment_generation_fixture(&database, "request-1", 2, 4).await;
    database.execute_unprepared("CREATE TABLE registry_publish_platform_admissions (request_id TEXT, attachment_revision INTEGER, stage_revision INTEGER, admission_digest TEXT, admission_reference TEXT, payload_digest TEXT, registry TEXT, repository TEXT, manifest_digest TEXT, descriptor_digest TEXT, provenance_reference TEXT, provenance_digest TEXT); INSERT INTO registry_publish_platform_admissions VALUES ('request-1',2,3,'admission','admission','sha256:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee','registry.example.com','modules/external','sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd','sha256:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff','provenance','provenance-digest')").await.unwrap();
    let transaction = database.begin().await.expect("transaction");
    let actor = serde_json::json!({ "kind": "service", "id": "verification-worker" });
    let infrastructure = ControlPlaneInfrastructure::default();
    reconcile_external_prebuilt_security_stage(
        &infrastructure,
        &transaction,
        SupportedBackend::Sqlite,
        "request-1",
        &actor,
    )
    .await
    .expect("reconcile exact external evidence");
    reconcile_external_prebuilt_security_stage(
        &infrastructure,
        &transaction,
        SupportedBackend::Sqlite,
        "request-1",
        &actor,
    )
    .await
    .expect("idempotent reconciliation");
    transaction.commit().await.expect("commit");

    let stage = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT status, runner_kind FROM registry_validation_stages WHERE id = 'stage-1'"
                .to_string(),
        ))
        .await
        .expect("stage query")
        .expect("stage");
    assert_eq!(
        stage.try_get::<String>("", "status").expect("status"),
        "passed"
    );
    assert_eq!(
        stage
            .try_get::<Option<String>>("", "runner_kind")
            .expect("runner kind"),
        None
    );
    let events = database
        .query_all_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT event_type FROM registry_governance_events ORDER BY event_type".to_string(),
        ))
        .await
        .expect("events query");
    assert_eq!(events.len(), 2);

    // Same attachment and digest, different committed staging occurrence.
    // The previous exact owner pass becomes blocked until fresh evidence.
    let restage = database.begin().await.unwrap();
    restage.execute_unprepared("INSERT INTO registry_publish_external_staging (request_id,expected_revision,artifact_digest,staged_at,artifact_registry,artifact_repository,artifact_manifest_digest,payload_digest,descriptor_digest,source_evidence_kind,provenance_reference,provenance_digest,provenance_policy_revision) SELECT request_id,4,artifact_digest,staged_at,artifact_registry,artifact_repository,artifact_manifest_digest,payload_digest,descriptor_digest,source_evidence_kind,provenance_reference,provenance_digest,provenance_policy_revision FROM registry_publish_external_staging WHERE request_id='request-1'; UPDATE registry_publish_requests SET revision=5 WHERE id='request-1'").await.unwrap();
    let proof = owner_evidence_pass_exists_sql(SupportedBackend::Sqlite);
    let read = || {
        Statement::from_string(
            DbBackend::Sqlite,
            format!(
                "SELECT s.attempt_number, {proof} AS proven FROM registry_validation_stages s WHERE s.request_id='request-1' ORDER BY s.attempt_number DESC LIMIT 1"
            ),
        )
    };
    assert!(
        !restage
            .query_one_raw(read())
            .await
            .unwrap()
            .unwrap()
            .try_get::<bool>("", "proven")
            .unwrap()
    );
    reconcile_external_prebuilt_security_stage(
        &infrastructure,
        &restage,
        SupportedBackend::Sqlite,
        "request-1",
        &actor,
    )
    .await
    .unwrap();
    assert!(
        !restage
            .query_one_raw(read())
            .await
            .unwrap()
            .unwrap()
            .try_get::<bool>("", "proven")
            .unwrap()
    );
    restage.execute_unprepared("INSERT INTO registry_publication_evidence (request_id,authority,subject_digest_sha256,created_at,attachment_revision,stage_revision,evidence_digest_sha256,evidence_reference,recorded_request_revision,validation_job_id,policy_revision) SELECT request_id,authority,subject_digest_sha256,datetime('now'),2,5,'new-admission','new-admission',6,'job-2',policy_revision FROM registry_publication_evidence WHERE request_id='request-1' AND authority='platform_admission' AND stage_revision=3; INSERT INTO registry_publish_platform_admissions (request_id,attachment_revision,stage_revision,admission_digest,admission_reference,payload_digest,registry,repository,manifest_digest,descriptor_digest,provenance_reference,provenance_digest) SELECT request_id,2,5,'new-admission','new-admission',payload_digest,registry,repository,manifest_digest,descriptor_digest,provenance_reference,provenance_digest FROM registry_publish_platform_admissions WHERE request_id='request-1' AND stage_revision=3; UPDATE registry_publish_requests SET revision=6 WHERE id='request-1'").await.unwrap();
    reconcile_external_prebuilt_security_stage(
        &infrastructure,
        &restage,
        SupportedBackend::Sqlite,
        "request-1",
        &actor,
    )
    .await
    .unwrap();
    let renewed = restage.query_one_raw(read()).await.unwrap().unwrap();
    assert!(renewed.try_get::<bool>("", "proven").unwrap());
    assert_eq!(renewed.try_get::<i32>("", "attempt_number").unwrap(), 2);
    restage.rollback().await.unwrap();

    database.execute_unprepared("INSERT INTO registry_validation_stages (id,request_id,slug,version,stage_key,status,triggered_by,queue_reason,attempt_number,detail,runner_kind,created_at,updated_at) VALUES ('legacy-pass','request-1','sample-module','1.0.0','security_policy_review','passed','old-runner','legacy',2,'Unproven pass',NULL,datetime('now'),datetime('now'))").await.unwrap();
    let tx = database.begin().await.unwrap();
    reconcile_external_prebuilt_security_stage(
        &infrastructure,
        &tx,
        SupportedBackend::Sqlite,
        "request-1",
        &actor,
    )
    .await
    .unwrap();
    reconcile_external_prebuilt_security_stage(
        &infrastructure,
        &tx,
        SupportedBackend::Sqlite,
        "request-1",
        &actor,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let row = database.query_one_raw(Statement::from_string(DbBackend::Sqlite, format!("SELECT s.id, s.attempt_number, {} AS proven FROM registry_validation_stages s WHERE request_id='request-1' ORDER BY attempt_number DESC LIMIT 1", owner_evidence_pass_exists_sql(SupportedBackend::Sqlite)))).await.unwrap().unwrap();
    assert_ne!(row.try_get::<String>("", "id").unwrap(), "legacy-pass");
    assert_eq!(row.try_get::<i32>("", "attempt_number").unwrap(), 3);
    assert!(row.try_get::<bool>("", "proven").unwrap());
    database.execute_unprepared("INSERT INTO registry_validation_stages (id,request_id,slug,version,stage_key,status,triggered_by,queue_reason,attempt_number,detail,runner_kind,created_at,updated_at) VALUES ('exhausted','request-1','sample-module','1.0.0','security_policy_review','failed','validator','retry',2147483647,'failed','owner_evidence',datetime('now'),datetime('now'))").await.unwrap();
    let tx = database.begin().await.unwrap();
    assert!(
        matches!(reconcile_external_prebuilt_security_stage(&infrastructure, &tx, SupportedBackend::Sqlite, "request-1", &actor).await, Err(ModuleGovernanceError::Store(message)) if message.contains("attempt number"))
    );
    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn alloy_security_stage_reconciles_sandbox_and_admission_evidence_once() {
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("database");
    for statement in [
        "CREATE TABLE registry_publish_requests (\
                id TEXT PRIMARY KEY, revision INTEGER NOT NULL DEFAULT 1, slug TEXT NOT NULL, version TEXT NOT NULL, status TEXT NOT NULL,\
                artifact_origin TEXT NOT NULL, artifact_checksum_sha256 TEXT NULL, submitted_at TEXT NULL\
             )",
        "CREATE TABLE registry_publish_alloy_staging (\
                expected_revision INTEGER NOT NULL DEFAULT 2, \
                request_id TEXT NOT NULL, artifact_digest TEXT NOT NULL, source_digest TEXT NOT NULL,\
                sandbox_execution_id TEXT NOT NULL, sandbox_test_path TEXT NOT NULL,\
                sandbox_executor TEXT NOT NULL, sandbox_scenario_digest TEXT NOT NULL,\
                sandbox_runtime_abi TEXT NOT NULL,\
                sandbox_policy_digest TEXT NOT NULL, sandbox_capability_grants INTEGER NOT NULL,\
                staged_at TEXT NOT NULL\
             )",
        "CREATE TABLE registry_publication_evidence (\
                validation_job_id TEXT,\
                attachment_revision INTEGER NULL, stage_revision INTEGER NULL, recorded_request_revision INTEGER NULL,\
                request_id TEXT NOT NULL, authority TEXT NOT NULL,\
                subject_digest_sha256 TEXT NOT NULL, signature_digest_sha256 TEXT NULL, created_at TEXT NOT NULL, evidence_digest_sha256 TEXT NULL, evidence_reference TEXT NULL\
             )",
        "CREATE TABLE registry_validation_stages (\
                id TEXT PRIMARY KEY, request_id TEXT NOT NULL, slug TEXT NOT NULL, version TEXT NOT NULL,\
                stage_key TEXT NOT NULL, status TEXT NOT NULL, triggered_by TEXT NOT NULL,\
                queue_reason TEXT NOT NULL, attempt_number INTEGER NOT NULL, detail TEXT NOT NULL,\
                started_at TEXT NULL, finished_at TEXT NULL, last_error TEXT NULL, claim_id TEXT NULL,\
                claimed_by TEXT NULL, claim_expires_at TEXT NULL, last_heartbeat_at TEXT NULL,\
                runner_kind TEXT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL\
             )",
        "CREATE TABLE registry_governance_events (\
                id TEXT PRIMARY KEY, slug TEXT NOT NULL, request_id TEXT NULL, release_id TEXT NULL,\
                event_type TEXT NOT NULL, actor_principal TEXT NOT NULL, publisher_principal TEXT NULL,\
                details TEXT NOT NULL, created_at TEXT NOT NULL\
             )",
        "INSERT INTO registry_publish_requests \
                (id, slug, version, status, artifact_origin, artifact_checksum_sha256, submitted_at) \
             VALUES ('request-alloy', 'alloy-module', '1.0.0', 'approved', 'alloy_authored', \
                     'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb', \
                     '2026-07-20 10:00:00')",
        "INSERT INTO registry_publish_alloy_staging \
                (request_id, artifact_digest, source_digest, sandbox_execution_id, sandbox_test_path, \
                 sandbox_executor, sandbox_scenario_digest, sandbox_runtime_abi, sandbox_policy_digest, \
                 sandbox_capability_grants, staged_at) \
             VALUES ('request-alloy', \
                     'sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb', \
                     'sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb', \
                     '11111111-1111-1111-1111-111111111111', \
                     'tests/publication_smoke.rhai', 'rhai', \
                     'sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd', \
                     'rustok:module/runtime@1', \
                     'sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc', \
                     0, '2026-07-20 10:01:00')",
        "INSERT INTO registry_publication_evidence \
                (request_id, authority, subject_digest_sha256, signature_digest_sha256, created_at, attachment_revision, stage_revision, evidence_digest_sha256, evidence_reference, recorded_request_revision) VALUES \
                ('request-alloy', 'author_signature', \
                 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb', \
                 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', \
                 '2026-07-20 10:02:00', 2, NULL, 'author', 'author', NULL), \
                ('request-alloy', 'platform_admission', \
                 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb', \
                 NULL, \
                 '2026-07-20 10:03:00', 2, 3, 'admission', 'admission', 4)",
        "INSERT INTO registry_validation_stages \
                (id, request_id, slug, version, stage_key, status, triggered_by, queue_reason, \
                 attempt_number, detail, runner_kind, created_at, updated_at) \
             VALUES ('stage-alloy', 'request-alloy', 'alloy-module', '1.0.0', \
                     'security_policy_review', 'queued', 'validator', 'validation_passed', 1, \
                     'Awaiting owner evidence.', 'owner_evidence', \
                     '2026-07-20 10:04:00', '2026-07-20 10:04:00')",
    ] {
        database
            .execute_raw(Statement::from_string(
                DbBackend::Sqlite,
                statement.to_string(),
            ))
            .await
            .expect("schema or fixture");
    }
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE registry_publish_alloy_staging \
                 SET sandbox_scenario_digest = ?1 WHERE request_id = 'request-alloy'"
                .to_string(),
            vec![alloy_publication_smoke_scenario_digest().into()],
        ))
        .await
        .expect("canonical scenario evidence fixture");

    seed_attachment_generation_fixture(&database, "request-alloy", 2, 4).await;
    database.execute_unprepared("CREATE TABLE registry_publish_platform_admissions (request_id TEXT, attachment_revision INTEGER, stage_revision INTEGER, admission_digest TEXT, admission_reference TEXT, payload_digest TEXT); INSERT INTO registry_publish_platform_admissions VALUES ('request-alloy',2,3,'admission','admission','sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb')").await.unwrap();
    let transaction = database.begin().await.expect("transaction");
    let actor = serde_json::json!({ "kind": "service", "id": "alloy-release" });
    let infrastructure = ControlPlaneInfrastructure::default();
    for _ in 0..2 {
        reconcile_alloy_authored_security_stage(
            &infrastructure,
            &transaction,
            SupportedBackend::Sqlite,
            "request-alloy",
            &actor,
        )
        .await
        .expect("reconcile exact Alloy evidence");
    }
    transaction.commit().await.expect("commit");

    let stage = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT status, runner_kind FROM registry_validation_stages \
                 WHERE id = 'stage-alloy'"
                .to_string(),
        ))
        .await
        .expect("stage query")
        .expect("stage");
    assert_eq!(
        stage.try_get::<String>("", "status").expect("status"),
        "passed"
    );
    assert_eq!(
        stage
            .try_get::<Option<String>>("", "runner_kind")
            .expect("runner kind"),
        None
    );
    let events = database
        .query_all_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT event_type FROM registry_governance_events".to_string(),
        ))
        .await
        .expect("events query");
    assert_eq!(events.len(), 2);
}

#[test]
fn validation_stage_report_normalizes_transport_values_inside_owner() {
    let actor_id = Uuid::new_v4();
    let command = ModuleValidationStageReportCommand {
        request_id: " request-1 ".to_string(),
        expected_revision: 1,
        context: ModuleCommandContext {
            actor_id,
            tenant_id: None,
            trace_id: "test:validation-stage-report".to_string(),
            correlation_id: Uuid::new_v4(),
            idempotency_key: Uuid::new_v4(),
        },
        stage_key: " TARGETED_TESTS ".to_string(),
        status: " PASSED ".to_string(),
        actor_principal: serde_json::json!({ "kind": "user", "id": actor_id }),
        actor_can_manage_modules: true,
        reason_code: Some(" TEST_FAILURE ".to_string()),
        requeue: false,
    }
    .normalized()
    .expect("owner normalizes a valid stage report");

    assert_eq!(command.request_id, "request-1");
    assert_eq!(command.stage_key, "targeted_tests");
    assert_eq!(command.status, "passed");
    assert_eq!(command.reason_code.as_deref(), Some("test_failure"));
}

#[test]
fn remote_lease_contract_rejects_blank_identity_and_unknown_reason_code() {
    assert!(matches!(
        ModuleRemoteValidationHeartbeatCommand {
            claim_id: " ".to_string(),
            runner_id: "runner-1".to_string(),
            lease_ttl_ms: 1,
        }
        .validate(),
        Err(ModuleGovernanceError::InvalidRemoteValidationLeaseCommand)
    ));
    for ttl in [0, 86_400_001, u64::MAX] {
        assert!(matches!(
            ModuleRemoteValidationHeartbeatCommand {
                claim_id: "claim-1".into(),
                runner_id: "runner-1".into(),
                lease_ttl_ms: ttl,
            }
            .validate(),
            Err(ModuleGovernanceError::InvalidRemoteValidationLeaseCommand)
        ));
        assert!(matches!(
            ModuleRemoteValidationClaimCommand {
                runner_id: "runner-1".into(),
                supported_stages: vec!["compile_smoke".into()],
                lease_ttl_ms: ttl,
            }
            .normalized_supported_stages(),
            Err(ModuleGovernanceError::InvalidRemoteValidationLeaseCommand)
        ));
    }
    assert!(matches!(
        ModuleRemoteValidationTerminalCommand {
            claim_id: "claim-1".to_string(),
            runner_id: "runner-1".to_string(),
            expected_request_revision: 1,
            outcome: ModuleRemoteValidationTerminalOutcome::Passed,
            detail: None,
            reason_code: Some("unknown".to_string()),
        }
        .validate(),
        Err(ModuleGovernanceError::InvalidValidationStageReasonCode(_))
    ));
}

#[tokio::test]
async fn remote_validation_runner_snapshot_counts_only_running_remote_claims() {
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("database");
    for statement in [
        "CREATE TABLE registry_validation_stages (\
                id TEXT PRIMARY KEY, status TEXT NOT NULL, runner_kind TEXT NULL, \
                claim_expires_at TEXT NULL\
             )",
        "INSERT INTO registry_validation_stages \
             (id, status, runner_kind, claim_expires_at) VALUES \
             ('remote-expired', 'running', 'remote', '2000-01-01T00:00:00Z'), \
             ('remote-active', 'running', 'remote', '2999-01-01T00:00:00Z'), \
             ('remote-without-expiry', 'running', 'remote', NULL), \
             ('remote-terminal', 'passed', 'remote', '2000-01-01T00:00:00Z'), \
             ('owner-expired', 'running', 'owner_evidence', '2000-01-01T00:00:00Z')",
    ] {
        database
            .execute_raw(Statement::from_string(
                DbBackend::Sqlite,
                statement.to_string(),
            ))
            .await
            .expect("schema or fixture");
    }

    let snapshot = SeaOrmModuleGovernanceService::new(database)
        .remote_validation_runner_snapshot()
        .await
        .expect("owner snapshot");
    assert_eq!(snapshot.active_claims, 3);
    assert_eq!(snapshot.expired_claims, 1);
}

#[tokio::test]
async fn obsolete_remote_claims_cannot_confirm_owner_evidence_and_reaper_preserves_latest_attempt()
{
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("database");
    for statement in [
        "CREATE TABLE registry_publish_requests (\
                id TEXT PRIMARY KEY, revision INTEGER NOT NULL, slug TEXT NOT NULL, version TEXT NOT NULL,\
                status TEXT NOT NULL, artifact_origin TEXT NOT NULL, crate_name TEXT NOT NULL, artifact_storage_key TEXT NULL,\
                artifact_checksum_sha256 TEXT NULL, updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP\
             )",
        "CREATE TABLE registry_validation_stages (\
                id TEXT PRIMARY KEY, request_id TEXT NOT NULL, slug TEXT NOT NULL, version TEXT NOT NULL,\
                stage_key TEXT NOT NULL, status TEXT NOT NULL, triggered_by TEXT NOT NULL,\
                queue_reason TEXT NOT NULL, attempt_number INTEGER NOT NULL, detail TEXT NOT NULL,\
                started_at TEXT NULL, finished_at TEXT NULL, last_error TEXT NULL, claim_id TEXT NULL,\
                claimed_by TEXT NULL, claim_expires_at TEXT NULL, last_heartbeat_at TEXT NULL,\
                runner_kind TEXT NULL, created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,\
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP\
             )",
        "CREATE TABLE registry_governance_events (\
                id TEXT PRIMARY KEY, slug TEXT NOT NULL, request_id TEXT NULL, release_id TEXT NULL,\
                event_type TEXT NOT NULL, actor_principal TEXT NOT NULL, publisher_principal TEXT NULL,\
                details TEXT NOT NULL, created_at TEXT NOT NULL\
             )",
        "INSERT INTO registry_publish_requests \
             (id, revision, slug, version, status, artifact_origin, crate_name, artifact_storage_key, artifact_checksum_sha256) \
             VALUES ('request-1', 5, 'sample_module', '1.0.0', 'approved', 'platform_built', 'sample_module', \
                     'artifacts/sha256/sample', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa')",
        "INSERT INTO registry_validation_stages \
             (id, request_id, slug, version, stage_key, status, triggered_by, queue_reason, \
              attempt_number, detail, runner_kind) \
             VALUES ('stage-1', 'request-1', 'sample_module', '1.0.0', 'compile_smoke', 'queued', \
                     'system', 'initial_validation', 1, 'Queued.', 'remote')",
    ] {
        database
            .execute_raw(Statement::from_string(
                DbBackend::Sqlite,
                statement.to_string(),
            ))
            .await
            .expect("schema or fixture");
    }

    database.execute_unprepared(
        "INSERT INTO registry_validation_stages (id, request_id, slug, version, stage_key, status, triggered_by, queue_reason, attempt_number, detail, runner_kind)
         VALUES ('newer-compile','request-1','sample_module','1.0.0','compile_smoke','queued','owner','initial_validation',2,'Queued.','owner_evidence'),
                ('old-test','request-1','sample_module','1.0.0','targeted_tests','queued','system','initial_validation',1,'Queued.','remote');
         UPDATE registry_validation_stages SET status='running', claim_id='legacy-claim', claimed_by='runner-1', claim_expires_at='2999-01-01T00:00:00.000+00:00' WHERE id='stage-1';"
    ).await.unwrap();
    let service = SeaOrmModuleGovernanceService::new(database.clone());
    assert!(
        service
            .claim_remote_validation_stage(ModuleRemoteValidationClaimCommand {
                runner_id: "runner-1".into(),
                supported_stages: vec!["compile_smoke".into(), "targeted_tests".into()],
                lease_ttl_ms: 60_000,
            })
            .await
            .unwrap()
            .is_none()
    );
    let heartbeat = ModuleRemoteValidationHeartbeatCommand {
        claim_id: "legacy-claim".into(),
        runner_id: "runner-1".into(),
        lease_ttl_ms: 60_000,
    };
    assert_eq!(
        service
            .heartbeat_remote_validation_stage(heartbeat.clone())
            .await,
        Err(ModuleGovernanceError::RemoteValidationLeaseRunnerMismatch)
    );
    let terminal = ModuleRemoteValidationTerminalCommand {
        claim_id: "legacy-claim".into(),
        runner_id: "runner-1".into(),
        expected_request_revision: 5,
        outcome: ModuleRemoteValidationTerminalOutcome::Passed,
        detail: None,
        reason_code: Some("local_runner_passed".into()),
    };
    assert_eq!(
        service.complete_remote_validation_stage(terminal).await,
        Err(ModuleGovernanceError::RemoteValidationLeaseRunnerMismatch)
    );
    let before = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT revision FROM registry_publish_requests WHERE id='request-1'",
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(before.try_get::<i64>("", "revision").unwrap(), 5);
    assert_eq!(
        service.reconcile_remote_validation_claims().await.unwrap(),
        2
    );
    assert_eq!(
        service.reconcile_remote_validation_claims().await.unwrap(),
        0
    );
    let after = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT revision FROM registry_publish_requests WHERE id='request-1'",
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after.try_get::<i64>("", "revision").unwrap(), 7);
    let latest = database.query_all_raw(Statement::from_string(DbBackend::Sqlite, "SELECT id, stage_key, status, attempt_number, runner_kind FROM registry_validation_stages WHERE status='queued' ORDER BY stage_key")).await.unwrap();
    assert_eq!(latest.len(), 2);
    assert_eq!(
        latest[0].try_get::<String>("", "id").unwrap(),
        "newer-compile"
    );
    assert_eq!(
        latest[1].try_get::<String>("", "stage_key").unwrap(),
        "targeted_tests"
    );
    assert_eq!(latest[1].try_get::<i32>("", "attempt_number").unwrap(), 2);
    assert!(
        latest
            .iter()
            .all(|row| row.try_get::<String>("", "runner_kind").unwrap() == "owner_evidence")
    );
    assert_eq!(
        service.heartbeat_remote_validation_stage(heartbeat).await,
        Err(ModuleGovernanceError::RemoteValidationLeaseNotFound)
    );
}

#[tokio::test]
#[ignore = "requires disposable RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema privileges"]
async fn postgres_obsolete_remote_heartbeat_is_rejected_without_renewal() {
    let url = std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap();
    let mut options = sea_orm::ConnectOptions::new(url);
    options.max_connections(1).min_connections(1);
    let database = Database::connect(options).await.unwrap();
    assert_eq!(database.get_database_backend(), DbBackend::Postgres);
    let schema = format!("remote_heartbeat_{}", Uuid::new_v4().simple());
    database.execute_unprepared(&format!("CREATE SCHEMA {schema}; SET search_path TO {schema};
        CREATE TABLE registry_publish_requests (id TEXT PRIMARY KEY, artifact_origin TEXT NOT NULL, status TEXT NOT NULL);
        CREATE TABLE registry_validation_stages (id TEXT PRIMARY KEY, request_id TEXT NOT NULL, stage_key TEXT NOT NULL, claim_id TEXT, claimed_by TEXT, runner_kind TEXT, status TEXT, claim_expires_at TIMESTAMPTZ, last_heartbeat_at TIMESTAMPTZ, updated_at TIMESTAMPTZ);
        INSERT INTO registry_publish_requests VALUES ('request', 'platform_built', 'approved');
        INSERT INTO registry_validation_stages VALUES ('stage', 'request', 'compile_smoke', 'claim', 'runner', 'remote', 'running', clock_timestamp() + INTERVAL '1 hour', NULL, NULL)")).await.unwrap();
    let service = SeaOrmModuleGovernanceService::new(database.clone());
    assert_eq!(
        service
            .heartbeat_remote_validation_stage(ModuleRemoteValidationHeartbeatCommand {
                claim_id: "claim".into(),
                runner_id: "runner".into(),
                lease_ttl_ms: 60_000
            })
            .await,
        Err(ModuleGovernanceError::RemoteValidationLeaseRunnerMismatch)
    );
    let row = database.query_one_raw(Statement::from_string(DbBackend::Postgres,
        "SELECT (claim_expires_at > clock_timestamp() AND last_heartbeat_at IS NULL) AS unchanged FROM registry_validation_stages")).await.unwrap().unwrap();
    assert!(row.try_get::<bool>("", "unchanged").unwrap());
    database
        .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await
        .unwrap();
}

#[tokio::test]
async fn manual_stage_report_checks_current_owner_before_receipt_and_rejects_new_owner_evidence_report()
 {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    verify_manual_stage_report_receipts(database).await;
}

#[tokio::test]
#[ignore = "requires disposable RUSTOK_MODULES_TEST_DATABASE_URL with CREATE DATABASE privileges"]
async fn postgres_manual_stage_report_receipt_replays_only_exact_owner_outcome() {
    use rustok_test_utils::{
        postgres_fixture::with_postgres_database, unique_postgres_database_name,
    };
    let url = std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap();
    let name = unique_postgres_database_name("stage_report_receipt");
    with_postgres_database(&url, &name, |fixture| async move {
        verify_manual_stage_report_receipts(fixture.connection()).await;
        Ok::<(), sea_orm::DbErr>(())
    })
    .await
    .unwrap();
}

async fn verify_manual_stage_report_receipts(database: sea_orm::DatabaseConnection) {
    let backend = SupportedBackend::new(database.get_database_backend()).unwrap();
    let (uuid, json, timestamp) = match backend {
        SupportedBackend::Sqlite => ("TEXT", "TEXT", "TEXT"),
        SupportedBackend::Postgres => ("UUID", "JSONB", "TIMESTAMPTZ"),
    };
    database.execute_unprepared(&format!(
        "CREATE TABLE registry_publish_requests (id TEXT PRIMARY KEY, slug TEXT NOT NULL, version TEXT NOT NULL, revision BIGINT NOT NULL, status TEXT NOT NULL, artifact_origin TEXT NOT NULL);
         CREATE TABLE registry_module_owners (slug TEXT PRIMARY KEY, owner_principal {json} NOT NULL);
         CREATE TABLE registry_validation_stage_report_operations (operation_id {uuid} PRIMARY KEY, request_id TEXT NOT NULL, expected_revision BIGINT NOT NULL, idempotency_key {uuid} NOT NULL, actor_id {uuid} NOT NULL, trace_id TEXT NOT NULL, correlation_id {uuid} NOT NULL, actor_principal {json} NOT NULL, stage_key TEXT NOT NULL, status TEXT NOT NULL, reason_code TEXT NULL, requeue BOOLEAN NOT NULL, stage_id TEXT NOT NULL, resulting_request_revision BIGINT NOT NULL, committed_at {timestamp} NOT NULL);
         CREATE TABLE registry_validation_stages (id TEXT PRIMARY KEY, request_id TEXT NOT NULL, stage_key TEXT NOT NULL, status TEXT NOT NULL);
         INSERT INTO registry_validation_stages VALUES ('stage-1','request-1','compile_smoke','running');
         INSERT INTO registry_publish_requests VALUES ('request-1', 'sample-module', '1.0.0', 5, 'approved', 'platform_built');"
    )).await.unwrap();
    let actor_id = Uuid::new_v4();
    let key = Uuid::new_v4();
    let actor =
        serde_json::json!({"kind":"user","user_id":actor_id,"subject":format!("user:{actor_id}")});
    let command = ModuleValidationStageReportCommand {
        request_id: "request-1".into(),
        expected_revision: 4,
        context: ModuleCommandContext {
            actor_id,
            tenant_id: None,
            trace_id: "test:manual-stage".into(),
            correlation_id: key,
            idempotency_key: key,
        },
        stage_key: "compile_smoke".into(),
        status: "running".into(),
        actor_principal: actor.clone(),
        actor_can_manage_modules: false,
        reason_code: None,
        requeue: false,
    };
    let service = SeaOrmModuleGovernanceService::new(database.clone());
    // Construct a historical report through the actual receipt writer. All
    // currently owner-evidence stages disallow a fresh manual report.
    let tx = database.begin().await.unwrap();
    let written = record_validation_stage_report_receipt(
        &ControlPlaneInfrastructure::default(),
        &tx,
        backend,
        backend.now_sql(),
        &ValidationStageReportReceipt {
            request_id: &command.request_id,
            expected_revision: command.expected_revision,
            context: &command.context,
            actor_principal: &command.actor_principal,
            stage_key: &command.stage_key,
            status: &command.status,
            reason_code: None,
            requeue: false,
        },
        "stage-1",
        5,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(written.stage_id, "stage-1");
    assert_eq!(written.resulting_request_revision, 5);
    assert_eq!(
        service.report_validation_stage(command.clone()).await,
        Err(ModuleGovernanceError::PublishRequestReviewUnauthorized)
    );
    database
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO registry_module_owners VALUES ('sample-module', {})",
                backend.placeholder(1)
            ),
            [Value::Json(Some(Box::new(actor.clone())))],
        ))
        .await
        .unwrap();
    // Historical exact receipt remains read-only, even though its revision is stale.
    let original = service
        .report_validation_stage(command.clone())
        .await
        .unwrap();
    assert_eq!(original.stage_id, "stage-1");
    assert_eq!(original.status, "running");
    assert_eq!(original.resulting_request_revision, 5);
    for (corrupt, restore) in [
        (
            "UPDATE registry_validation_stages SET request_id='other'",
            "UPDATE registry_validation_stages SET request_id='request-1'",
        ),
        (
            "UPDATE registry_validation_stages SET stage_key='other'",
            "UPDATE registry_validation_stages SET stage_key='compile_smoke'",
        ),
        (
            "UPDATE registry_validation_stages SET status='passed'",
            "UPDATE registry_validation_stages SET status='running'",
        ),
        (
            "UPDATE registry_validation_stage_report_operations SET resulting_request_revision=6",
            "UPDATE registry_validation_stage_report_operations SET resulting_request_revision=5",
        ),
    ] {
        database.execute_unprepared(corrupt).await.unwrap();
        assert!(
            matches!(
                service.report_validation_stage(command.clone()).await,
                Err(ModuleGovernanceError::Store(_))
            ),
            "{corrupt}"
        );
        database.execute_unprepared(restore).await.unwrap();
    }
    database
        .execute_unprepared(
            "INSERT INTO registry_validation_stage_report_operations
         SELECT '00000000-0000-0000-0000-000000000001', request_id, expected_revision-1, '00000000-0000-0000-0000-000000000002', actor_id,
         trace_id, correlation_id, actor_principal, stage_key, status, reason_code,
         requeue, stage_id, resulting_request_revision, committed_at
         FROM registry_validation_stage_report_operations",
        )
        .await
        .unwrap();
    assert!(matches!(
        service.report_validation_stage(command.clone()).await,
        Err(ModuleGovernanceError::Store(_))
    ));
    database.execute_unprepared("DELETE FROM registry_validation_stage_report_operations WHERE operation_id='00000000-0000-0000-0000-000000000001'").await.unwrap();

    // A later valid request revision may change the historical stage's status;
    // replay still returns the original exact result, not the current projection.
    database.execute_unprepared("UPDATE registry_publish_requests SET revision=6; UPDATE registry_validation_stages SET status='passed'").await.unwrap();
    assert_eq!(
        service
            .report_validation_stage(command.clone())
            .await
            .unwrap(),
        original
    );
    database.execute_unprepared("UPDATE registry_publish_requests SET revision=5; UPDATE registry_validation_stages SET status='running'").await.unwrap();
    let mut fresh = command.clone();
    fresh.context.idempotency_key = Uuid::new_v4();
    assert_eq!(
        service.report_validation_stage(fresh.clone()).await,
        Err(ModuleGovernanceError::PublishRequestRevisionConflict {
            expected: 4,
            current: 5
        })
    );
    fresh.expected_revision = 5;
    assert_eq!(
        service.report_validation_stage(fresh).await,
        Err(
            ModuleGovernanceError::OwnerEvidenceValidationStageCannotBeReported(
                "compile_smoke".into()
            )
        )
    );
    database
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE registry_module_owners SET owner_principal = {}",
                backend.placeholder(1)
            ),
            [Value::Json(Some(Box::new(
                serde_json::json!({"kind":"user","user_id":Uuid::new_v4()}),
            )))],
        ))
        .await
        .unwrap();
    assert_eq!(
        service.report_validation_stage(command).await,
        Err(ModuleGovernanceError::PublishRequestReviewUnauthorized)
    );
}

#[tokio::test]
#[ignore = "requires disposable RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema privileges"]
async fn postgres_eligible_remote_heartbeat_sql_cannot_revive_lease_after_row_lock_wait() {
    use std::time::Duration;
    let url = std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap();
    let single = |url: String| async move {
        let mut options = sea_orm::ConnectOptions::new(url);
        options.max_connections(1).min_connections(1);
        Database::connect(options).await.unwrap()
    };
    let owner = single(url.clone()).await;
    let worker = single(url.clone()).await;
    let monitor = single(url).await;
    assert_eq!(owner.get_database_backend(), DbBackend::Postgres);
    let schema = format!("remote_heartbeat_{}", Uuid::new_v4().simple());
    owner.execute_unprepared(&format!("CREATE SCHEMA {schema}; SET search_path TO {schema}; \
        CREATE TABLE registry_publish_requests (id TEXT PRIMARY KEY, artifact_origin TEXT, status TEXT); \n        INSERT INTO registry_publish_requests VALUES ('request', 'test_remote', 'approved'); \n        CREATE TABLE registry_validation_stages (id TEXT PRIMARY KEY, request_id TEXT, stage_key TEXT, claim_id TEXT, claimed_by TEXT, runner_kind TEXT, status TEXT, claim_expires_at TIMESTAMPTZ, last_heartbeat_at TIMESTAMPTZ, updated_at TIMESTAMPTZ); \
        INSERT INTO registry_validation_stages VALUES ('stage', 'request', 'compile_smoke', 'claim', 'runner', 'remote', 'running', clock_timestamp() + INTERVAL '2 seconds', NULL, NULL)")).await.unwrap();
    worker
        .execute_unprepared(&format!("SET search_path TO {schema}"))
        .await
        .unwrap();
    let pid: i32 = worker
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid".to_string(),
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "pid")
        .unwrap();
    let tx = owner.begin().await.unwrap();
    tx.query_one_raw(Statement::from_string(
        DbBackend::Postgres,
        "SELECT id FROM registry_validation_stages WHERE id='stage' FOR UPDATE".to_string(),
    ))
    .await
    .unwrap()
    .unwrap();
    let task = tokio::spawn(async move {
        // No current origin delegates publication gates to remote executors.
        // Exercise the actual production heartbeat SQL for a synthetic
        // eligible policy so the post-lock database-clock property remains
        // covered independently of the current origin-policy denial.
        worker
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                remote_validation_heartbeat_sql(
                    SupportedBackend::Postgres,
                    "r.artifact_origin = 'test_remote' AND s.stage_key = 'compile_smoke'",
                ),
                vec!["claim".into(), "runner".into(), 60_000_i64.into()],
            ))
            .await
            .unwrap()
            .rows_affected()
    });
    let mut blocked = false;
    for _ in 0..100 {
        let row = monitor.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE pid=$1 AND wait_event_type='Lock') AS blocked", vec![pid.into()])).await.unwrap().unwrap();
        if row.try_get::<bool>("", "blocked").unwrap() {
            blocked = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(blocked, "heartbeat must wait for the stage row");
    tokio::time::sleep(Duration::from_millis(2200)).await;
    tx.commit().await.unwrap();
    assert_eq!(task.await.unwrap(), 0);
    let row = owner.query_one_raw(Statement::from_string(DbBackend::Postgres,
        "SELECT (claim_expires_at < clock_timestamp() AND last_heartbeat_at IS NULL) AS unchanged FROM registry_validation_stages".to_string())).await.unwrap().unwrap();
    assert!(row.try_get::<bool>("", "unchanged").unwrap());
    owner
        .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await
        .unwrap();
}
