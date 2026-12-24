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
fn validation_job_enqueue_requires_request_and_structured_actor() {
    assert!(matches!(
        ModuleValidationJobEnqueueCommand {
            request_id: " ".to_string(),
            expected_revision: 1,
            context: ModuleCommandContext {
                actor_id: Uuid::new_v4(),
                tenant_id: None,
                trace_id: "test:validation-job-enqueue".to_string(),
                correlation_id: Uuid::new_v4(),
                idempotency_key: Uuid::new_v4(),
            },
            actor_principal: serde_json::json!({ "kind": "user", "id": "operator" }),
            actor_can_manage_modules: true,
            allow_rejected_retry: false,
        }
        .validate(),
        Err(ModuleGovernanceError::InvalidValidationJobEnqueueCommand)
    ));
    assert!(matches!(
        ModuleValidationJobEnqueueCommand {
            request_id: "request-1".to_string(),
            expected_revision: 1,
            context: ModuleCommandContext {
                actor_id: Uuid::new_v4(),
                tenant_id: None,
                trace_id: "test:validation-job-enqueue".to_string(),
                correlation_id: Uuid::new_v4(),
                idempotency_key: Uuid::new_v4(),
            },
            actor_principal: serde_json::json!("operator"),
            actor_can_manage_modules: true,
            allow_rejected_retry: false,
        }
        .validate(),
        Err(ModuleGovernanceError::InvalidValidationJobEnqueueCommand)
    ));
    let actor_id = Uuid::new_v4();
    assert!(matches!(
        ModuleValidationJobEnqueueCommand {
            request_id: "request-1".to_string(),
            expected_revision: 1,
            context: ModuleCommandContext {
                actor_id,
                tenant_id: Some(Uuid::new_v4()),
                trace_id: "test:validation-job-enqueue".to_string(),
                correlation_id: Uuid::new_v4(),
                idempotency_key: Uuid::new_v4(),
            },
            actor_principal: serde_json::json!({ "kind": "user", "id": actor_id }),
            actor_can_manage_modules: true,
            allow_rejected_retry: false,
        }
        .validate(),
        Err(ModuleGovernanceError::InvalidValidationJobEnqueueCommand)
    ));
}

#[test]
fn validation_job_result_requires_coherent_evidence() {
    let actor_principal = serde_json::json!({ "kind": "service", "id": "worker" });
    assert!(matches!(
        ModuleValidationJobResultCommand {
            validation_job_id: "job-1".to_string(),
            claim_token: "token".to_string(),
            expected_request_revision: 1,
            actor_principal: actor_principal.clone(),
            outcome: ModuleValidationJobResultOutcome::Passed,
            warnings: Vec::new(),
            errors: vec!["unexpected error".to_string()],
            automated_checks: Vec::new(),
        }
        .validate(),
        Err(ModuleGovernanceError::InvalidValidationJobResultCommand)
    ));
    assert!(matches!(
        ModuleValidationJobResultCommand {
            validation_job_id: "job-1".to_string(),
            claim_token: "token".to_string(),
            expected_request_revision: 1,
            actor_principal,
            outcome: ModuleValidationJobResultOutcome::Failed,
            warnings: Vec::new(),
            errors: Vec::new(),
            automated_checks: Vec::new(),
        }
        .validate(),
        Err(ModuleGovernanceError::InvalidValidationJobResultCommand)
    ));
}

#[test]
fn validation_job_result_rejects_invalid_automated_check_evidence() {
    let base = ModuleValidationJobResultCommand {
        validation_job_id: "job-1".to_string(),
        claim_token: "token".to_string(),
        expected_request_revision: 1,
        actor_principal: serde_json::json!({ "kind": "service", "id": "worker" }),
        outcome: ModuleValidationJobResultOutcome::Passed,
        warnings: Vec::new(),
        errors: Vec::new(),
        automated_checks: vec![ModuleGovernanceAutomatedCheck {
            key: "artifact_contract".to_string(),
            status: "passed".to_string(),
            detail: Some("Artifact contract validation passed.".to_string()),
        }],
    };
    assert!(base.validate().is_ok());

    let mut blank_key = base.clone();
    blank_key.automated_checks[0].key = " ".to_string();
    assert_eq!(
        blank_key.validate(),
        Err(ModuleGovernanceError::InvalidValidationJobResultCommand)
    );

    let mut duplicate = base;
    duplicate
        .automated_checks
        .push(ModuleGovernanceAutomatedCheck {
            key: "ARTIFACT_CONTRACT".to_string(),
            status: "passed".to_string(),
            detail: None,
        });
    assert_eq!(
        duplicate.validate(),
        Err(ModuleGovernanceError::InvalidValidationJobResultCommand)
    );
}

#[test]
fn governance_event_payload_exposes_only_valid_typed_automated_checks() {
    let payload = governance_event_payload(&serde_json::json!({
        "automated_checks": [
            {
                "key": " artifact_contract ",
                "status": " passed ",
                "detail": " Artifact contract validation passed. "
            },
            {
                "key": "platform_publication_evidence",
                "status": "failed",
                "detail": " "
            },
            {"unknown": "missing_key", "status": "failed"},
            {"key": "", "status": "failed"}
        ]
    }));

    assert_eq!(payload.automated_checks.len(), 2);
    assert_eq!(payload.automated_checks[0].key, "artifact_contract");
    assert_eq!(payload.automated_checks[0].status, "passed");
    assert_eq!(
        payload.automated_checks[0].detail.as_deref(),
        Some("Artifact contract validation passed.")
    );
    assert_eq!(
        payload.automated_checks[1].key,
        "platform_publication_evidence"
    );
    assert!(payload.automated_checks[1].detail.is_none());
}

#[tokio::test]
async fn validation_job_enqueue_replays_only_the_exact_command_context() {
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("database");
    for statement in [
        "CREATE TABLE registry_publish_requests (\
                id TEXT PRIMARY KEY, revision INTEGER NOT NULL, slug TEXT NOT NULL, version TEXT NOT NULL,\
                status TEXT NOT NULL, artifact_origin TEXT NOT NULL, validation_errors TEXT NOT NULL,\
                requested_by_principal TEXT NOT NULL DEFAULT '{}', publisher_principal TEXT NULL,\
                rejected_by_principal TEXT NULL, rejection_reason TEXT NULL, validated_at TEXT NULL,\
                updated_at TEXT NOT NULL\
             )",
        "CREATE TABLE registry_module_owners (slug TEXT PRIMARY KEY, owner_principal TEXT NOT NULL)",
        "CREATE TABLE registry_validation_jobs (\
                claim_token TEXT, claim_actor TEXT, claim_request_revision INTEGER, result_receipt TEXT, retry_attempt INTEGER NOT NULL DEFAULT 0, retry_after_seconds INTEGER,\
                id TEXT PRIMARY KEY, request_id TEXT NOT NULL, slug TEXT NOT NULL, version TEXT NOT NULL,\
                status TEXT NOT NULL, triggered_by TEXT NOT NULL, queue_reason TEXT NOT NULL,\
                attempt_number INTEGER NOT NULL, started_at TEXT NULL, finished_at TEXT NULL,\
                last_error TEXT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL\
             )",
        "CREATE TABLE registry_governance_events (\
                id TEXT PRIMARY KEY, slug TEXT NOT NULL, request_id TEXT NULL, release_id TEXT NULL,\
                event_type TEXT NOT NULL, actor_principal TEXT NOT NULL, publisher_principal TEXT NULL,\
                details TEXT NOT NULL, created_at TEXT NOT NULL\
             )",
        "CREATE TABLE registry_validation_job_enqueue_operations (\
                operation_id TEXT PRIMARY KEY, request_id TEXT NOT NULL, idempotency_key TEXT NOT NULL,\
                expected_revision INTEGER NOT NULL, actor_id TEXT NOT NULL, trace_id TEXT NOT NULL,\
                correlation_id TEXT NOT NULL, actor_principal JSON NOT NULL,\
                allow_rejected_retry INTEGER NOT NULL, request_status TEXT NOT NULL, queued INTEGER NOT NULL,\
                validation_job_id TEXT NULL, resulting_request_revision INTEGER NULL, committed_at TEXT NOT NULL,\
                UNIQUE (request_id, idempotency_key)\
             )",
        "INSERT INTO registry_publish_requests (\
                id, revision, slug, version, status, artifact_origin, validation_errors, updated_at\
             ) VALUES (\
                'request-1', 1, 'sample_module', '1.0.0', 'submitted', 'platform_built', '[]', datetime('now')\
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

    let service = SeaOrmModuleGovernanceService::new(database.clone());
    let actor_id = Uuid::new_v4();
    let command = ModuleValidationJobEnqueueCommand {
        request_id: "request-1".to_string(),
        expected_revision: 1,
        context: ModuleCommandContext {
            actor_id,
            tenant_id: None,
            trace_id: "test:validation-job-enqueue-replay".to_string(),
            correlation_id: Uuid::new_v4(),
            idempotency_key: Uuid::new_v4(),
        },
        actor_principal: serde_json::json!({ "kind": "user", "id": actor_id }),
        actor_can_manage_modules: true,
        allow_rejected_retry: false,
    };

    for invalid_revision in [0, -1, i64::MAX] {
        assert_eq!(
            ModuleValidationJobEnqueueCommand {
                expected_revision: invalid_revision,
                ..command.clone()
            }
            .validate(),
            Err(ModuleGovernanceError::InvalidValidationJobEnqueueCommand)
        );
    }
    let mut requester_command = command.clone();
    requester_command.actor_can_manage_modules = false;
    assert_eq!(
        service
            .enqueue_validation_job(requester_command.clone())
            .await,
        Err(ModuleGovernanceError::PublishRequestValidationUnauthorized)
    );
    database.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "UPDATE registry_publish_requests SET requested_by_principal = ? WHERE id = 'request-1'",
        [command.actor_principal.to_string().into()],
    )).await.unwrap();
    let queued = service
        .enqueue_validation_job(requester_command.clone())
        .await
        .expect("initial enqueue");
    assert!(queued.queued);
    assert_eq!(queued.request_status, "validating");
    assert!(queued.validation_job_id.is_some());
    assert_eq!(queued.resulting_request_revision, Some(2));
    assert_eq!(
        service
            .enqueue_validation_job(command.clone())
            .await
            .expect("exact replay"),
        queued
    );

    database.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO registry_module_owners (slug, owner_principal) VALUES ('sample_module', ?)",
        [serde_json::json!({"kind":"user", "user_id":Uuid::new_v4()}).to_string().into()],
    )).await.unwrap();
    assert_eq!(
        service.enqueue_validation_job(requester_command).await,
        Err(ModuleGovernanceError::PublishRequestValidationUnauthorized)
    );
    let mut changed_context = command;
    changed_context.context.trace_id = "test:changed-validation-job-enqueue-replay".to_string();
    changed_context.context.correlation_id = Uuid::new_v4();
    assert_eq!(
        service
            .enqueue_validation_job(changed_context)
            .await
            .expect("changed observability context replays enqueue"),
        queued
    );

    let job_count = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS count FROM registry_validation_jobs".to_string(),
        ))
        .await
        .expect("job count query")
        .expect("job count row")
        .try_get::<i64>("", "count")
        .expect("job count");
    let event_count = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS count FROM registry_governance_events".to_string(),
        ))
        .await
        .expect("event count query")
        .expect("event count row")
        .try_get::<i64>("", "count")
        .expect("event count");
    assert_eq!(job_count, 1);
    assert_eq!(event_count, 2);

    // An explicitly authorized retry must not revive the obsolete queued job
    // of a request that was rejected after enqueue.
    database.execute_unprepared("UPDATE registry_publish_requests SET status = 'rejected', revision = 3 WHERE id = 'request-1'").await.unwrap();
    assert!(
        service
            .claim_next_validation_job(serde_json::json!({"kind":"service","id":"worker"}))
            .await
            .unwrap()
            .is_none()
    );
    database.execute_unprepared("INSERT INTO registry_governance_events (id, slug, request_id, event_type, actor_principal, details, created_at) VALUES ('failure', 'sample_module', 'request-1', 'validation_failed', '{}', '{}', datetime('now'))").await.unwrap();
    let retry_command = ModuleValidationJobEnqueueCommand {
        request_id: "request-1".into(),
        expected_revision: 3,
        context: ModuleCommandContext {
            actor_id,
            tenant_id: None,
            trace_id: "test:retry-rejected".into(),
            correlation_id: Uuid::new_v4(),
            idempotency_key: Uuid::new_v4(),
        },
        actor_principal: serde_json::json!({ "kind": "user", "id": actor_id }),
        actor_can_manage_modules: true,
        allow_rejected_retry: true,
    };
    // A manual terminal rejection cannot be turned into a worker retry by
    // either caller input or an earlier failure event with the same timestamp.
    database.execute_unprepared("INSERT INTO registry_governance_events (id, slug, request_id, event_type, actor_principal, details, created_at) VALUES ('manual-reject', 'sample_module', 'request-1', 'request_rejected', '{}', '{}', datetime('now'))").await.unwrap();
    assert_eq!(
        service.enqueue_validation_job(retry_command.clone()).await,
        Err(ModuleGovernanceError::PublishRequestCannotQueueValidation(
            "rejected".into()
        ))
    );
    // Isolate the genuine worker-failure case in this synthetic test.
    database
        .execute_unprepared("DELETE FROM registry_governance_events WHERE id = 'manual-reject'")
        .await
        .unwrap();
    let retry = service
        .enqueue_validation_job(retry_command.clone())
        .await
        .unwrap();
    assert_eq!(
        service.enqueue_validation_job(retry_command).await.unwrap(),
        retry
    );
    assert!(retry.queued);
    assert_eq!(retry.request_status, "validating");
    assert_ne!(retry.validation_job_id, queued.validation_job_id);
    let old = database
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT status, last_error FROM registry_validation_jobs WHERE id = ?1",
            vec![queued.validation_job_id.unwrap().into()],
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(old.try_get::<String>("", "status").unwrap(), "failed");
    assert_eq!(
        old.try_get::<String>("", "last_error").unwrap(),
        "validation_request_superseded"
    );
    // A fresh attempt against a validating aggregate must advance revision;
    // observing the already queued attempt with another key is read-only.
    let current = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT revision FROM registry_publish_requests WHERE id='request-1'",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get::<i64>("", "revision")
        .unwrap();
    database.execute_unprepared("UPDATE registry_validation_jobs SET status='failed' WHERE request_id='request-1'; UPDATE registry_publish_requests SET status='validating' WHERE id='request-1'").await.unwrap();
    let recovery = ModuleValidationJobEnqueueCommand {
        request_id: "request-1".into(),
        expected_revision: current,
        context: ModuleCommandContext {
            actor_id,
            tenant_id: None,
            trace_id: "test:recovery".into(),
            correlation_id: Uuid::new_v4(),
            idempotency_key: Uuid::new_v4(),
        },
        actor_principal: serde_json::json!({"kind":"user","id":actor_id}),
        actor_can_manage_modules: true,
        allow_rejected_retry: false,
    };
    let recovered = service
        .enqueue_validation_job(recovery.clone())
        .await
        .unwrap();
    assert!(recovered.queued);
    assert_eq!(recovered.resulting_request_revision, Some(current + 1));
    let observation = ModuleValidationJobEnqueueCommand {
        expected_revision: current + 1,
        context: ModuleCommandContext {
            idempotency_key: Uuid::new_v4(),
            ..recovery.context.clone()
        },
        ..recovery.clone()
    };
    let observed = service.enqueue_validation_job(observation).await.unwrap();
    assert!(!observed.queued);
    assert_eq!(observed.resulting_request_revision, Some(current + 1));
    assert_eq!(observed.validation_job_id, recovered.validation_job_id);
    assert_eq!(
        service.enqueue_validation_job(recovery).await.unwrap(),
        recovered
    );
}

#[tokio::test]
async fn validation_worker_result_uses_claimed_request_revision_and_keeps_terminal_replay() {
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("database");
    for statement in [
        "CREATE TABLE registry_publish_requests (\
                id TEXT PRIMARY KEY, revision INTEGER NOT NULL, slug TEXT NOT NULL, version TEXT NOT NULL,\
                artifact_origin TEXT NOT NULL, status TEXT NOT NULL, validation_warnings TEXT NOT NULL,\
                validation_errors TEXT NOT NULL, rejected_by_principal TEXT NULL, rejection_reason TEXT NULL,\
                validated_at TEXT NULL, approved_by_principal TEXT NULL, approved_at TEXT NULL,\
                published_at TEXT NULL, updated_at TEXT NOT NULL\
             )",
        "CREATE TABLE registry_validation_jobs (\
                claim_token TEXT, claim_actor TEXT, claim_request_revision INTEGER, result_receipt TEXT, retry_attempt INTEGER NOT NULL DEFAULT 0, retry_after_seconds INTEGER,\
                id TEXT PRIMARY KEY, request_id TEXT NOT NULL, status TEXT NOT NULL,\
                attempt_number INTEGER NOT NULL, queue_reason TEXT NOT NULL, started_at TEXT, finished_at TEXT NULL,\
                last_error TEXT NULL, updated_at TEXT NOT NULL\
             )",
        "CREATE TABLE registry_governance_events (\
                id TEXT PRIMARY KEY, slug TEXT NOT NULL, request_id TEXT NULL, release_id TEXT NULL,\
                event_type TEXT NOT NULL, actor_principal TEXT NOT NULL, publisher_principal TEXT NULL,\
                details TEXT NOT NULL, created_at TEXT NOT NULL\
             )",
        "INSERT INTO registry_publish_requests (\
                id, revision, slug, version, artifact_origin, status, validation_warnings,\
                validation_errors, updated_at\
             ) VALUES (\
                'request-1', 4, 'sample_module', '1.0.0', 'external_prebuilt', 'validating',\
                '[]', '[]', datetime('now')\
             )",
        "INSERT INTO registry_validation_jobs (\
                id, request_id, status, attempt_number, queue_reason, updated_at, started_at, claim_token, claim_actor, claim_request_revision\
             ) VALUES (\
                'job-1', 'request-1', 'running', 1, 'initial_validation', datetime('now'), datetime('now'), 'token', '{\"kind\":\"service\",\"id\":\"worker\"}', 4\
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

    let service = SeaOrmModuleGovernanceService::new(database.clone());
    let failed_result = ModuleValidationJobResultCommand {
        validation_job_id: "job-1".to_string(),
        claim_token: "token".to_string(),
        expected_request_revision: 4,
        actor_principal: serde_json::json!({ "kind": "service", "id": "worker" }),
        outcome: ModuleValidationJobResultOutcome::Failed,
        warnings: Vec::new(),
        errors: vec!["artifact validation failed".to_string()],
        automated_checks: vec![ModuleGovernanceAutomatedCheck {
            key: "artifact_contract".to_string(),
            status: "failed".to_string(),
            detail: Some("Artifact contract validation failed.".to_string()),
        }],
    };
    let mut stale_result = failed_result.clone();
    stale_result.expected_request_revision = 3;
    assert_eq!(
        service.apply_validation_job_result(stale_result).await,
        Err(ModuleGovernanceError::PublishRequestRevisionConflict {
            expected: 3,
            current: 4,
        })
    );

    let mut wrong_claim = failed_result.clone();
    wrong_claim.claim_token = "different-token".to_string();
    assert!(
        service
            .apply_validation_job_result(wrong_claim)
            .await
            .is_err()
    );
    let mut wrong_actor = failed_result.clone();
    wrong_actor.actor_principal = serde_json::json!({"kind":"service","id":"other-worker"});
    assert!(
        service
            .apply_validation_job_result(wrong_actor)
            .await
            .is_err()
    );
    database.execute_unprepared("UPDATE registry_validation_jobs SET started_at=datetime('now','-16 minutes') WHERE id='job-1'").await.unwrap();
    assert!(
        service
            .apply_validation_job_result(failed_result.clone())
            .await
            .is_err()
    );
    database.execute_unprepared("UPDATE registry_validation_jobs SET started_at=datetime('now') WHERE id='job-1'; UPDATE registry_publish_requests SET revision=5 WHERE id='request-1'").await.unwrap();
    let mut substituted_revision = failed_result.clone();
    substituted_revision.expected_request_revision = 5;
    assert!(
        service
            .apply_validation_job_result(substituted_revision)
            .await
            .is_err()
    );
    database
        .execute_unprepared("UPDATE registry_publish_requests SET revision=4 WHERE id='request-1'")
        .await
        .unwrap();
    let retry = ModuleValidationJobRetryCommand {
        validation_job_id: "job-1".to_string(),
        claim_token: "token".to_string(),
        expected_request_revision: 4,
        actor_principal: failed_result.actor_principal.clone(),
        attempt: 1,
        retry_after_seconds: Some(1),
        error: "delivery".to_string(),
    };
    service
        .record_validation_job_retry(retry.clone())
        .await
        .unwrap();
    service
        .record_validation_job_retry(retry.clone())
        .await
        .unwrap();
    let mut changed = retry;
    changed.retry_after_seconds = Some(2);
    assert!(service.record_validation_job_retry(changed).await.is_err());
    assert_eq!(
        service
            .apply_validation_job_result(failed_result.clone())
            .await,
        Ok("request-1".to_string())
    );
    assert_eq!(
        service
            .apply_validation_job_result(failed_result.clone())
            .await,
        Ok("request-1".to_string())
    );
    let mut changed_result = failed_result.clone();
    changed_result.errors.push("different result".to_string());
    assert!(
        service
            .apply_validation_job_result(changed_result)
            .await
            .is_err()
    );
    database.execute_unprepared("UPDATE registry_publish_requests SET revision=6,status='validating' WHERE id='request-1'").await.unwrap();
    assert_eq!(
        service.apply_validation_job_result(failed_result).await,
        Ok("request-1".to_string())
    );
    database.execute_unprepared("UPDATE registry_publish_requests SET revision=5,status='rejected' WHERE id='request-1'").await.unwrap();
    let request = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT status, revision FROM registry_publish_requests WHERE id = 'request-1'"
                .to_string(),
        ))
        .await
        .expect("request query")
        .expect("request row");
    assert_eq!(
        request
            .try_get::<String>("", "status")
            .expect("request status"),
        "rejected"
    );
    assert_eq!(
        request
            .try_get::<i64>("", "revision")
            .expect("request revision"),
        5
    );
    let job = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT status FROM registry_validation_jobs WHERE id = 'job-1'".to_string(),
        ))
        .await
        .expect("job query")
        .expect("job row");
    assert_eq!(
        job.try_get::<String>("", "status").expect("job status"),
        "failed"
    );
}
