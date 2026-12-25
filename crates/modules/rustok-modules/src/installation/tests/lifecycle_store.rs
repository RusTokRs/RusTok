#![allow(unused_imports)]
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rustok_api::{
    ArtifactPermissionRegistrationPort, ArtifactPermissionScope,
    PermissionContinuityEvaluationRequest, ReleasePermissionAdmissionRequest,
    ScopedPermissionProjectionRequest,
};
use rustok_core::MigrationSource;
use rustok_sandbox::{CapabilityGrant, CapabilityName, ExecutionPhase, SandboxPolicy};
use sea_orm::{ConnectionTrait, Database, DbBackend, Statement, TransactionTrait, TryGetable};
use sea_orm_migration::prelude::{MigrationTrait, SchemaManager};
use serde_json::{Value, json};
use uuid::Uuid;

use super::super::*;
use crate::backend::SupportedBackend;
use crate::{
    AdmissionReverificationPolicyRevision, ArtifactInstallationResolveError, ArtifactModuleKind,
    ArtifactPayloadKind, ArtifactReleaseRef, ArtifactUiContribution, ArtifactUiContributionContent,
    ControlPlaneClock, ControlPlaneIdGenerator, ControlPlaneInfrastructure,
    ModuleArtifactDescriptor, ModuleCommandContext, ModuleDependencyLockGraph,
    TransitionCheckpointStore, TrustEvidenceKind, TrustEvidenceReference, TrustPolicyRevision,
    TrustVerificationDecision, TrustVerificationError, TrustVerificationRequest, TrustVerifier,
};

use super::fixtures::*;
use crate::installation::helpers::{positive_revision, validate_lifecycle_command};
use crate::installation::locks::{
    acquire_artifact_serving_locks, active_predecessor_installation,
    advance_artifact_selection_generation, assert_no_other_unresolved_governed_checkpoint,
    assert_no_unresolved_governed_checkpoint,
};
use crate::installation::store::{
    MAX_ARTIFACT_MIGRATION_CHECKPOINT_BYTES, ensure_no_active_transition_for_reverification,
    validate_migration_checkpoint_request,
};
use crate::installation::ui_resources::{
    ArtifactUiResource, ArtifactUiResourceKind, artifact_ui_resources,
};

#[tokio::test]
async fn sea_orm_store_persists_scoped_digest_pinned_installation() {
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("database");
    rustok_outbox::SysEventsMigration
        .up(&SchemaManager::new(&database))
        .await
        .expect("outbox migration");
    let module = crate::ModulesModule;
    install_admission_platform_fixture(&database)
        .await
        .expect("platform composition fixture");
    for migration in module.migrations() {
        migration
            .up(&SchemaManager::new(&database))
            .await
            .expect("migration");
    }

    let package = package(ArtifactPayloadKind::Rhai);
    let reference = package.reference.clone();
    let expected_reference = package.reference.clone();
    let expected_descriptor = package.descriptor.clone();
    let expected_lock = empty_dependency_lock();
    let tenant_id = Uuid::new_v4();
    let store = SeaOrmArtifactInstallationStore::new(database.clone());
    let installer = ModuleInstaller::new(
        FixtureRegistry(package),
        store.clone(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        AllowArtifactPermissionRegistrar,
    );
    let command = ArtifactAdmissionCommand {
        reference,
        scope: ModuleInstallationScope::Tenant { tenant_id },
        dependency_lock: expected_lock.clone(),
        platform_version: env!("CARGO_PKG_VERSION").into(),
        dependency_review_digest: None,
        sandbox_policy: SandboxPolicy::default(),
        context: lifecycle_context(Some(tenant_id)),
    };
    let conflicting_command = ArtifactAdmissionCommand {
        reference: OciArtifactReference {
            registry: "registry.example".to_string(),
            repository: "modules/sample_module".to_string(),
            digest: format!("sha256:{}", "b".repeat(64)),
        },
        scope: command.scope.clone(),
        dependency_lock: command.dependency_lock.clone(),
        platform_version: env!("CARGO_PKG_VERSION").into(),
        dependency_review_digest: None,
        sandbox_policy: command.sandbox_policy.clone(),
        context: command.context.clone(),
    };
    let admission = installer.admit(command.clone()).await.expect("admission");
    assert!(admission.created);
    let duplicate = installer
        .admit(command.clone())
        .await
        .expect("idempotent admission");
    assert!(!duplicate.created);
    assert_eq!(duplicate.installation_id, admission.installation_id);
    assert!(matches!(
        installer.admit(conflicting_command).await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    let changed_observability_command = ArtifactAdmissionCommand {
        context: ModuleCommandContext {
            trace_id: "test:changed-admission-observability-context".to_string(),
            correlation_id: Uuid::new_v4(),
            ..command.context.clone()
        },
        ..command.clone()
    };
    let changed_observability_replay = installer
        .admit(changed_observability_command)
        .await
        .expect("changed observability context replays the semantic admission");
    assert!(!changed_observability_replay.created);
    assert_eq!(
        changed_observability_replay.installation_id,
        admission.installation_id
    );
    let installed = InstalledModuleArtifact {
        installation_id: admission.installation_id,
        data_owner_id: Uuid::new_v4(),
        namespace_instance_id: expected_descriptor
            .persistence_contract
            .as_ref()
            .map(|_| Uuid::new_v4()),
        secret_instance_id: expected_descriptor
            .capabilities
            .iter()
            .any(|capability| capability.as_str() == "platform.secrets")
            .then(Uuid::new_v4),
        settings_instance_id: Uuid::new_v4(),
        scope: ModuleInstallationScope::Tenant { tenant_id },
        reference: expected_reference,
        release: expected_descriptor.release_ref(),
        descriptor: expected_descriptor,
        payload_media_type: "application/vnd.rustok.rhai.source.v1".to_string(),
        dependency_lock: expected_lock,
        capability_grant_revision: 1,
        installed_at: Utc::now(),
    };

    let row = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT installation_id, scope_kind, tenant_id, manifest_digest, payload_digest, \
             dependency_graph_revision, dependency_graph_digest \
             FROM module_artifact_installations"
                .to_string(),
        ))
        .await
        .expect("query")
        .expect("row");
    assert_eq!(
        String::try_get(&row, "", "installation_id").expect("installation id"),
        installed.installation_id.to_string()
    );
    assert_eq!(
        String::try_get(&row, "", "scope_kind").expect("scope"),
        "tenant"
    );
    assert_eq!(
        String::try_get(&row, "", "tenant_id").expect("tenant id"),
        tenant_id.to_string()
    );
    assert_eq!(
        String::try_get(&row, "", "manifest_digest").expect("manifest digest"),
        installed.reference.digest
    );
    assert_eq!(
        String::try_get(&row, "", "payload_digest").expect("payload digest"),
        installed.descriptor.artifact_digest
    );
    assert_eq!(
        i64::try_get(&row, "", "dependency_graph_revision").expect("dependency graph revision"),
        installed.dependency_lock.graph_revision as i64
    );
    assert_eq!(
        String::try_get(&row, "", "dependency_graph_digest").expect("dependency graph digest"),
        installed.dependency_lock.graph_digest
    );
    let admission = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT installation_id, payload_digest FROM module_artifact_admissions".to_string(),
        ))
        .await
        .expect("admission query")
        .expect("admission row");
    assert_eq!(
        String::try_get(&admission, "", "installation_id").expect("admission installation id"),
        installed.installation_id.to_string()
    );
    assert_eq!(
        String::try_get(&admission, "", "payload_digest").expect("admission digest"),
        installed.descriptor.artifact_digest
    );
    let admission_command_count = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS count FROM module_artifact_admission_commands".to_string(),
        ))
        .await
        .expect("admission command query")
        .expect("admission command count");
    assert_eq!(
        i64::try_get(&admission_command_count, "", "count").expect("admission command count"),
        1
    );
    let admission_command_receipt = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT actor_id, trace_id, correlation_id, idempotency_key \
             FROM module_artifact_admission_commands"
                .to_string(),
        ))
        .await
        .expect("admission command receipt query")
        .expect("admission command receipt");
    assert_eq!(
        String::try_get(&admission_command_receipt, "", "actor_id").expect("receipt actor"),
        command.context.actor_id.to_string()
    );
    assert_eq!(
        String::try_get(&admission_command_receipt, "", "trace_id").expect("receipt trace"),
        command.context.trace_id
    );
    assert_eq!(
        String::try_get(&admission_command_receipt, "", "correlation_id")
            .expect("receipt correlation"),
        command.context.correlation_id.to_string()
    );
    assert_eq!(
        String::try_get(&admission_command_receipt, "", "idempotency_key")
            .expect("receipt idempotency"),
        command.context.idempotency_key.to_string()
    );
    let outbox_count = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS count FROM sys_events WHERE event_type = 'module.artifact.admitted'"
                .to_string(),
        ))
        .await
        .expect("outbox query")
        .expect("outbox count");
    assert_eq!(
        i64::try_get(&outbox_count, "", "count").expect("outbox count"),
        1
    );
    let admitted_event = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT payload FROM sys_events WHERE event_type = 'module.artifact.admitted'"
                .to_string(),
        ))
        .await
        .expect("admitted event query")
        .expect("admitted event");
    let admitted_payload: Value = admitted_event
        .try_get("", "payload")
        .expect("admitted event payload");
    let admitted_envelope: rustok_events::EventEnvelope =
        serde_json::from_value(admitted_payload).expect("admitted event envelope");
    assert_eq!(admitted_envelope.actor_id, Some(command.context.actor_id));
    assert_eq!(
        admitted_envelope.correlation_id,
        command.context.correlation_id
    );
    assert_eq!(
        admitted_envelope.trace_id.as_deref(),
        Some(command.context.trace_id.as_str())
    );

    let reverification_policy = AdmissionReverificationPolicyRevision {
        trust_policy_revision: 2,
        capability_policy_revision: 2,
    };
    let reverification_service = ArtifactAdmissionReverificationService::new(
        store.clone(),
        trust_verifier(),
        reverification_policy,
    );
    let replay_reverification_service = ArtifactAdmissionReverificationService::new(
        store.clone(),
        unavailable_trust_verifier(),
        reverification_policy,
    );
    let reverification = ArtifactAdmissionReverificationCommand {
        installation_id: installed.installation_id,
        scope: ModuleInstallationScope::Tenant { tenant_id },
        expected_revision: 1,
        context: lifecycle_context(Some(tenant_id)),
    };
    assert_eq!(
        reverification_service
            .reverify_admission(reverification.clone())
            .await
            .expect("reverification"),
        2
    );
    assert_eq!(
        replay_reverification_service
            .reverify_admission(reverification.clone())
            .await
            .expect("exact reverification replay does not call the verifier"),
        2
    );
    let mut changed_trace_reverification = reverification.clone();
    changed_trace_reverification.context.trace_id = "changed-reverification-trace".to_string();
    changed_trace_reverification.context.correlation_id = Uuid::new_v4();
    assert_eq!(
        replay_reverification_service
            .reverify_admission(changed_trace_reverification)
            .await
            .expect("trace and correlation metadata are not semantic replay inputs"),
        2
    );
    let reverification_outbox_count = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS count FROM sys_events \
             WHERE event_type = 'module.artifact.reverified'"
                .to_string(),
        ))
        .await
        .expect("reverification outbox query")
        .expect("reverification outbox count");
    assert_eq!(
        i64::try_get(&reverification_outbox_count, "", "count")
            .expect("reverification outbox count"),
        1
    );
    let reverification_receipt = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT actor_id, trace_id, correlation_id, idempotency_key, expected_revision, resulting_revision \
             FROM module_artifact_admission_reverification_operations"
                .to_string(),
        ))
        .await
        .expect("reverification receipt query")
        .expect("reverification receipt");
    assert_eq!(
        String::try_get(&reverification_receipt, "", "actor_id").expect("receipt actor"),
        reverification.context.actor_id.to_string()
    );
    assert_eq!(
        String::try_get(&reverification_receipt, "", "trace_id").expect("receipt trace"),
        reverification.context.trace_id
    );
    assert_eq!(
        String::try_get(&reverification_receipt, "", "correlation_id")
            .expect("receipt correlation"),
        reverification.context.correlation_id.to_string()
    );
    assert_eq!(
        String::try_get(&reverification_receipt, "", "idempotency_key")
            .expect("receipt idempotency"),
        reverification.context.idempotency_key.to_string()
    );
    assert_eq!(
        i64::try_get(&reverification_receipt, "", "expected_revision")
            .expect("receipt expected revision"),
        1
    );
    assert_eq!(
        i64::try_get(&reverification_receipt, "", "resulting_revision")
            .expect("receipt resulting revision"),
        2
    );
    let reverification_event = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT payload FROM sys_events WHERE event_type = 'module.artifact.reverified'"
                .to_string(),
        ))
        .await
        .expect("reverification event query")
        .expect("reverification event");
    let reverification_payload: Value = reverification_event
        .try_get("", "payload")
        .expect("reverification event payload");
    let reverification_envelope: rustok_events::EventEnvelope =
        serde_json::from_value(reverification_payload).expect("reverification event envelope");
    assert_eq!(
        reverification_envelope.actor_id,
        Some(reverification.context.actor_id)
    );
    assert_eq!(
        reverification_envelope.correlation_id,
        reverification.context.correlation_id
    );
    assert_eq!(
        reverification_envelope.trace_id.as_deref(),
        Some(reverification.context.trace_id.as_str())
    );
    let checkpoint_request = ArtifactMigrationCheckpointRequest {
        installation_id: installed.installation_id,
        scope: ModuleInstallationScope::Tenant { tenant_id },
        expected_revision: 2,
        checkpoint: json!({ "data_contract_revision": 2 }),
        has_irreversible_migration: true,
        context: lifecycle_context(Some(tenant_id)),
        reason: "record data contract migration".to_string(),
    };
    let checkpoint_actor_id = checkpoint_request.context.actor_id;
    assert_eq!(
        store
            .record_migration_checkpoint(checkpoint_request.clone())
            .await
            .expect("migration checkpoint"),
        3
    );
    assert_eq!(
        store
            .record_migration_checkpoint(checkpoint_request.clone())
            .await
            .expect("idempotent migration checkpoint"),
        3
    );
    assert!(matches!(
        store
            .record_migration_checkpoint(ArtifactMigrationCheckpointRequest {
                context: lifecycle_context(Some(tenant_id)),
                ..checkpoint_request
            })
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    let checkpoint_outbox_count = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS count FROM sys_events \
             WHERE event_type = 'module.artifact.migration_checkpointed'"
                .to_string(),
        ))
        .await
        .expect("checkpoint outbox query")
        .expect("checkpoint outbox count");
    assert_eq!(
        i64::try_get(&checkpoint_outbox_count, "", "count").expect("checkpoint outbox count"),
        1
    );
    let checkpoint_operation = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT revision, request_digest, actor_id \
             FROM module_artifact_migration_checkpoint_operations"
                .to_string(),
        ))
        .await
        .expect("checkpoint operation query")
        .expect("checkpoint operation");
    assert_eq!(
        i64::try_get(&checkpoint_operation, "", "revision").expect("checkpoint revision"),
        3
    );
    assert!(
        String::try_get(&checkpoint_operation, "", "request_digest")
            .expect("checkpoint request digest")
            .starts_with("sha256:")
    );
    assert_eq!(
        String::try_get(&checkpoint_operation, "", "actor_id").expect("checkpoint actor"),
        checkpoint_actor_id.to_string()
    );
    let checkpoint_row = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT migration_checkpoint, has_irreversible_migration \
             FROM module_artifact_installations"
                .to_string(),
        ))
        .await
        .expect("checkpoint query")
        .expect("checkpoint row");
    assert_eq!(
        String::try_get(&checkpoint_row, "", "migration_checkpoint").expect("migration checkpoint"),
        r#"{"data_contract_revision":2}"#
    );
    assert_eq!(
        i64::try_get(&checkpoint_row, "", "has_irreversible_migration")
            .expect("irreversible migration"),
        1
    );
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_artifact_admissions SET status = 'active' WHERE installation_id = ?1"
                .to_string(),
            vec![installed.installation_id.to_string().into()],
        ))
        .await
        .expect("activate test installation");
    let deactivation_request = ArtifactDeactivationRequest {
        installation_id: installed.installation_id,
        scope: ModuleInstallationScope::Tenant { tenant_id },
        expected_revision: 3,
        context: lifecycle_context(Some(tenant_id)),
        reason: "retire runtime bindings".to_string(),
    };
    let deactivation_context = deactivation_request.context.clone();
    let deactivated = store
        .deactivate_artifact(deactivation_request.clone())
        .await
        .expect("deactivate artifact");
    assert_eq!(deactivated.revision, 4);
    assert!(matches!(
        store
            .deactivate_artifact(ArtifactDeactivationRequest {
                context: receipt_retry_as_different_actor(&deactivation_request.context),
                ..deactivation_request.clone()
            })
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    let changed_observability_deactivation = ArtifactDeactivationRequest {
        context: ModuleCommandContext {
            trace_id: "test:changed-artifact-lifecycle-observability".to_string(),
            correlation_id: Uuid::new_v4(),
            ..deactivation_request.context.clone()
        },
        ..deactivation_request.clone()
    };
    assert_eq!(
        store
            .deactivate_artifact(changed_observability_deactivation)
            .await
            .expect("changed observability context replays deactivation"),
        deactivated
    );
    assert_eq!(
        store
            .deactivate_artifact(deactivation_request)
            .await
            .expect("idempotent deactivation"),
        deactivated
    );
    let deactivation_outbox_count = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS count FROM sys_events \
             WHERE event_type = 'module.artifact.deactivated'"
                .to_string(),
        ))
        .await
        .expect("deactivation outbox query")
        .expect("deactivation outbox count");
    assert_eq!(
        i64::try_get(&deactivation_outbox_count, "", "count").expect("deactivation outbox count"),
        1
    );
    let deactivation_event = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT payload FROM sys_events \
             WHERE event_type = 'module.artifact.deactivated'"
                .to_string(),
        ))
        .await
        .expect("deactivation event query")
        .expect("deactivation event");
    let deactivation_payload: Value = deactivation_event
        .try_get("", "payload")
        .expect("deactivation event payload");
    let deactivation_envelope: rustok_events::EventEnvelope =
        serde_json::from_value(deactivation_payload).expect("deactivation event envelope");
    assert_eq!(
        deactivation_envelope.actor_id,
        Some(deactivation_context.actor_id)
    );
    assert_eq!(deactivation_envelope.tenant_id, tenant_id);
    assert_eq!(
        deactivation_envelope.correlation_id,
        deactivation_context.correlation_id
    );
    assert_eq!(
        deactivation_envelope.trace_id.as_deref(),
        Some(deactivation_context.trace_id.as_str())
    );
    let deactivation_row = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT status, revision FROM module_artifact_admissions".to_string(),
        ))
        .await
        .expect("deactivation query")
        .expect("deactivation row");
    assert_eq!(
        String::try_get(&deactivation_row, "", "status").expect("deactivation status"),
        "inactive"
    );
    assert_eq!(
        i64::try_get(&deactivation_row, "", "revision").expect("deactivation revision"),
        4
    );
    let tenant_disable = ArtifactTenantDisableRequest {
        installation_id: installed.installation_id,
        tenant_id,
        expected_revision: 1,
        context: lifecycle_context(Some(tenant_id)),
        reason: "disable tenant intent".to_string(),
    };
    let inherited_tenant_intent = store
        .artifact_tenant_lifecycle_snapshot(installed.installation_id, tenant_id)
        .await
        .expect("load inherited tenant lifecycle state");
    assert!(inherited_tenant_intent.enabled);
    assert_eq!(inherited_tenant_intent.revision, 0);
    assert_eq!(inherited_tenant_intent.expected_revision, 1);
    assert!(matches!(
        store
            .artifact_tenant_lifecycle_snapshot(installed.installation_id, Uuid::new_v4())
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    let now = Utc::now();
    let mut checkpoint = crate::ModuleTransitionCheckpoint {
        operation_id: Uuid::new_v4(),
        revision: 1,
        module_slug: installed.descriptor.slug.clone(),
        tenant_id: None,
        predecessor_digest: Some("predecessor".into()),
        candidate_digest: "candidate".into(),
        state: crate::ModuleTransitionState::InterventionRequired {
            failure_reason: "operator recovery required".into(),
        },
        security_epoch: crate::GlobalSecurityEpoch::INITIAL,
        fences: crate::ConflictFenceSet::new(vec![]),
        recovery_attempt_count: 0,
        created_at: now,
        updated_at: now,
    };
    TransitionCheckpointStore::save_checkpoint(&database, &checkpoint)
        .await
        .unwrap();
    assert!(matches!(
        store
            .disable_artifact_for_tenant(tenant_disable.clone())
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    let unchanged = store
        .artifact_tenant_lifecycle_snapshot(installed.installation_id, tenant_id)
        .await
        .unwrap();
    assert!(unchanged.enabled);
    assert_eq!(unchanged.revision, 0);
    let failed_write = database.query_one_raw(Statement::from_string(DbBackend::Sqlite,
        "SELECT (SELECT COUNT(*) FROM module_artifact_tenant_lifecycle_operations) AS operations, \
         (SELECT COUNT(*) FROM sys_events WHERE event_type = 'module.artifact.tenant_disabled') AS events")).await.unwrap().unwrap();
    assert_eq!(failed_write.try_get::<i64>("", "operations").unwrap(), 0);
    assert_eq!(failed_write.try_get::<i64>("", "events").unwrap(), 0);
    // This fixture records an explicitly resolved state; an operator's
    // actual recovery path is responsible for justifying that state.
    checkpoint.revision = 2;
    checkpoint.state = crate::ModuleTransitionState::RecoveredToPredecessor {
        failure_reason: "recovered".into(),
        recovered_at: Utc::now(),
    };
    checkpoint.updated_at = Utc::now();
    TransitionCheckpointStore::save_checkpoint(&database, &checkpoint)
        .await
        .unwrap();
    // A previously admitted journal claim also fences this mutation, even
    // if its lease is stale. A rejected command must leave no receipt or
    // event, so the exact command can be retried after claim cleanup.
    database
        .execute_unprepared("CREATE TABLE IF NOT EXISTS tenants (id TEXT PRIMARY KEY NOT NULL)")
        .await
        .unwrap();
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT OR IGNORE INTO tenants (id) VALUES (?1)",
            vec![tenant_id.to_string().into()],
        ))
        .await
        .unwrap();
    database.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO module_static_tenant_lifecycle \
         (tenant_id, module_slug, revision, active_idempotency_key, active_claimed_at, claim_owner) \
         VALUES (?1, ?2, 0, ?3, '2000-01-01T00:00:00Z', 'journal')",
        vec![tenant_id.to_string().into(), installed.descriptor.slug.clone().into(), Uuid::new_v4().to_string().into()],
    )).await.unwrap();
    assert!(
        matches!(store.disable_artifact_for_tenant(tenant_disable.clone()).await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(message)) if message.contains("lifecycle journal claim"))
    );
    let blocked = database.query_one_raw(Statement::from_string(DbBackend::Sqlite,
        "SELECT (SELECT COUNT(*) FROM module_artifact_tenant_lifecycle_operations) AS operations, \
         (SELECT COUNT(*) FROM sys_events WHERE event_type = 'module.artifact.tenant_disabled') AS events")).await.unwrap().unwrap();
    assert_eq!(blocked.try_get::<i64>("", "operations").unwrap(), 0);
    assert_eq!(blocked.try_get::<i64>("", "events").unwrap(), 0);
    database
        .execute_unprepared("DELETE FROM module_static_tenant_lifecycle")
        .await
        .unwrap();
    assert_eq!(
        store
            .disable_artifact_for_tenant(tenant_disable.clone())
            .await
            .expect("disable tenant artifact")
            .revision,
        2
    );
    database.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO module_static_tenant_lifecycle \
         (tenant_id, module_slug, revision, active_idempotency_key, active_claimed_at, claim_owner) \
         VALUES (?1, ?2, 0, ?3, '2000-01-01T00:00:00Z', 'journal')",
        vec![tenant_id.to_string().into(), installed.descriptor.slug.clone().into(), Uuid::new_v4().to_string().into()],
    )).await.unwrap();
    let changed_reason_tenant_disable = ArtifactTenantDisableRequest {
        reason: "a different disable reason".to_string(),
        ..tenant_disable.clone()
    };
    assert_eq!(
        store
            .disable_artifact_for_tenant(changed_reason_tenant_disable)
            .await
            .expect("free-text reason is audit evidence, not replay identity")
            .revision,
        2
    );
    assert_eq!(
        store
            .disable_artifact_for_tenant(tenant_disable.clone())
            .await
            .expect("idempotent tenant disable")
            .revision,
        2
    );
    database
        .execute_unprepared("DELETE FROM module_static_tenant_lifecycle")
        .await
        .unwrap();
    let disabled_tenant_intent = store
        .artifact_tenant_lifecycle_snapshot(installed.installation_id, tenant_id)
        .await
        .expect("load disabled tenant lifecycle state");
    assert!(!disabled_tenant_intent.enabled);
    assert_eq!(disabled_tenant_intent.revision, 2);
    assert_eq!(disabled_tenant_intent.expected_revision, 2);
    assert!(matches!(
        store
            .enable_artifact_for_tenant(ArtifactTenantEnableRequest {
                installation_id: installed.installation_id,
                tenant_id,
                expected_revision: 1,
                context: tenant_disable.context.clone(),
                reason: tenant_disable.reason.clone(),
            })
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    let tenant_enable = ArtifactTenantEnableRequest {
        installation_id: installed.installation_id,
        tenant_id,
        expected_revision: disabled_tenant_intent.expected_revision,
        context: lifecycle_context(Some(tenant_id)),
        reason: "restore tenant intent".to_string(),
    };
    assert_eq!(
        store
            .enable_artifact_for_tenant(tenant_enable.clone())
            .await
            .expect("enable tenant artifact")
            .revision,
        3
    );
    assert_eq!(
        store
            .enable_artifact_for_tenant(tenant_enable)
            .await
            .expect("idempotent tenant enable")
            .revision,
        3
    );
    assert_eq!(
        store
            .disable_artifact_for_tenant(tenant_disable.clone())
            .await
            .expect("replay tenant disable after a later enable")
            .revision,
        2
    );
    let enabled_tenant_intent = store
        .artifact_tenant_lifecycle_snapshot(installed.installation_id, tenant_id)
        .await
        .expect("load enabled tenant lifecycle state");
    assert!(enabled_tenant_intent.enabled);
    assert_eq!(enabled_tenant_intent.revision, 3);
    assert_eq!(enabled_tenant_intent.expected_revision, 3);
    let tenant_disable_outbox = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS count FROM sys_events WHERE event_type = 'module.artifact.tenant_disabled'".to_string(),
        ))
        .await
        .expect("tenant disable outbox query")
        .expect("tenant disable outbox row");
    assert_eq!(
        i64::try_get(&tenant_disable_outbox, "", "count").expect("tenant disable outbox count"),
        1
    );
    let tenant_enable_outbox = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS count FROM sys_events WHERE event_type = 'module.artifact.tenant_enabled'".to_string(),
        ))
        .await
        .expect("tenant enable outbox query")
        .expect("tenant enable outbox row");
    assert_eq!(
        i64::try_get(&tenant_enable_outbox, "", "count").expect("tenant enable outbox count"),
        1
    );
    let tenant_lifecycle_operations = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS count FROM module_artifact_tenant_lifecycle_operations".to_string(),
        ))
        .await
        .expect("tenant lifecycle operation query")
        .expect("tenant lifecycle operation row");
    assert_eq!(
        i64::try_get(&tenant_lifecycle_operations, "", "count")
            .expect("tenant lifecycle operation count"),
        2
    );
    // An inactive admission remains a valid maintenance candidate while
    // installed, but the terminal uninstall receipt must exclude it from
    // both the initial scan and the cursor continuation.
    let next_policy = AdmissionReverificationPolicyRevision {
        trust_policy_revision: 3,
        capability_policy_revision: 3,
    };
    let before_cursor = Uuid::from_u128(installed.installation_id.as_u128() - 1);
    for after in [None, Some(before_cursor)] {
        let page = store
            .list_stale_admission_reverification_candidates_after(&next_policy, after, 1)
            .await
            .expect("inactive admission maintenance scan");
        assert_eq!(page.candidates.len(), 1);
        assert_eq!(
            page.candidates[0].installation_id,
            installed.installation_id
        );
        assert_eq!(page.candidates[0].expected_revision, 4);
    }
    let uninstall_request = ArtifactUninstallRequest {
        installation_id: installed.installation_id,
        scope: ModuleInstallationScope::Tenant { tenant_id },
        expected_revision: 4,
        context: lifecycle_context(Some(tenant_id)),
        reason: "remove inactive selection".to_string(),
    };
    let uninstalled = store
        .uninstall_artifact(uninstall_request.clone())
        .await
        .expect("uninstall inactive artifact");
    assert_eq!(uninstalled.revision, 5);
    for after in [None, Some(before_cursor)] {
        let page = store
            .list_stale_admission_reverification_candidates_after(&next_policy, after, 1)
            .await
            .expect("terminal uninstall maintenance scan");
        assert!(page.candidates.is_empty());
        assert_eq!(page.next_cursor, after);
        assert!(!page.has_more);
    }
    assert!(matches!(
        store
            .uninstall_artifact(ArtifactUninstallRequest {
                context: receipt_retry_as_different_actor(&uninstall_request.context),
                ..uninstall_request.clone()
            })
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    let conflicting_uninstall = ArtifactUninstallRequest {
        installation_id: Uuid::new_v4(),
        ..uninstall_request.clone()
    };
    assert!(matches!(
        store.uninstall_artifact(conflicting_uninstall).await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    assert_eq!(
        store
            .uninstall_artifact(uninstall_request)
            .await
            .expect("idempotent uninstall"),
        uninstalled
    );
    assert!(matches!(
        store
            .uninstall_artifact(ArtifactUninstallRequest {
                installation_id: installed.installation_id,
                scope: ModuleInstallationScope::Tenant { tenant_id },
                expected_revision: 5,
                context: lifecycle_context(Some(tenant_id)),
                reason: "must not repeat terminal uninstall".to_string(),
            })
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    assert!(matches!(
        store
            .disable_artifact_for_tenant(ArtifactTenantDisableRequest {
                installation_id: installed.installation_id,
                tenant_id,
                expected_revision: 2,
                context: lifecycle_context(Some(tenant_id)),
                reason: "must not revive uninstalled tenant intent".to_string(),
            })
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    assert_eq!(
        store
            .disable_artifact_for_tenant(tenant_disable)
            .await
            .expect("replay tenant disable after uninstall")
            .revision,
        2
    );
    let uninstall_outbox_count = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS count FROM sys_events \
             WHERE event_type = 'module.artifact.uninstalled'"
                .to_string(),
        ))
        .await
        .expect("uninstall outbox query")
        .expect("uninstall outbox count");
    assert_eq!(
        i64::try_get(&uninstall_outbox_count, "", "count").expect("uninstall outbox count"),
        1
    );
    assert!(matches!(
        replay_reverification_service
            .reverify_admission(ArtifactAdmissionReverificationCommand {
                installation_id: installed.installation_id,
                scope: ModuleInstallationScope::Tenant { tenant_id },
                expected_revision: 5,
                context: lifecycle_context(Some(tenant_id)),
            })
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
}
