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
use serde_json::json;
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
async fn owner_reverification_guards_active_and_stale_policy_before_marking_failed() {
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

    let store = SeaOrmArtifactInstallationStore::new(database.clone());
    let tenant_id = Uuid::new_v4();
    let package = package(ArtifactPayloadKind::Rhai);
    let reference = package.reference.clone();
    let expected_manifest_digest = reference.digest.clone();
    let expected_payload_digest = package.descriptor.artifact_digest.clone();
    let admission = ModuleInstaller::new(
        FixtureRegistry(package),
        store.clone(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        AllowArtifactPermissionRegistrar,
    )
    .admit(admission_command(
        reference,
        ModuleInstallationScope::Tenant { tenant_id },
    ))
    .await
    .expect("admission");
    let current_policy = AdmissionReverificationPolicyRevision {
        trust_policy_revision: 2,
        capability_policy_revision: 2,
    };
    let reverification_command = |expected_revision| ArtifactAdmissionReverificationCommand {
        installation_id: admission.installation_id,
        scope: ModuleInstallationScope::Tenant { tenant_id },
        expected_revision,
        context: lifecycle_context(Some(tenant_id)),
    };

    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_artifact_admissions SET status = 'active' WHERE installation_id = ?1"
                .to_string(),
            vec![admission.installation_id.to_string().into()],
        ))
        .await
        .expect("mark admission active");
    let unavailable_service = ArtifactAdmissionReverificationService::new(
        store.clone(),
        unavailable_trust_verifier(),
        current_policy,
    );
    assert!(matches!(
        unavailable_service
            .reverify_admission(reverification_command(1))
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));

    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_artifact_admissions SET status = 'inactive' WHERE installation_id = ?1"
                .to_string(),
            vec![admission.installation_id.to_string().into()],
        ))
        .await
        .expect("mark admission inactive");
    let stale_policy_service = ArtifactAdmissionReverificationService::new(
        store.clone(),
        stale_policy_trust_verifier(),
        current_policy,
    );
    assert!(matches!(
        stale_policy_service
            .reverify_admission(reverification_command(1))
            .await,
        Err(ModuleInstallationError::VerificationMismatch(_))
    ));
    let unchanged = database
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT status, revision FROM module_artifact_admissions WHERE installation_id = ?1"
                .to_string(),
            vec![admission.installation_id.to_string().into()],
        ))
        .await
        .expect("unchanged admission query")
        .expect("unchanged admission row");
    assert_eq!(
        String::try_get(&unchanged, "", "status").expect("unchanged status"),
        "inactive"
    );
    assert_eq!(
        i64::try_get(&unchanged, "", "revision").expect("unchanged revision"),
        1
    );

    let rejecting_service = ArtifactAdmissionReverificationService::new(
        store,
        rejecting_trust_verifier(),
        current_policy,
    );
    assert_eq!(
        rejecting_service
            .reverify_admission(reverification_command(1))
            .await
            .expect("current-policy rejected reverification"),
        2
    );
    let failed = database
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT status, revision, CAST(verification_evidence AS TEXT) AS verification_evidence \
             FROM module_artifact_admissions WHERE installation_id = ?1"
                .to_string(),
            vec![admission.installation_id.to_string().into()],
        ))
        .await
        .expect("failed admission query")
        .expect("failed admission row");
    assert_eq!(
        String::try_get(&failed, "", "status").expect("failed status"),
        "failed"
    );
    assert_eq!(
        i64::try_get(&failed, "", "revision").expect("failed revision"),
        2
    );
    let evidence: ArtifactVerificationEvidence = serde_json::from_str(
        &String::try_get(&failed, "", "verification_evidence").expect("stored evidence"),
    )
    .expect("stored evidence JSON");
    assert_eq!(evidence.manifest_digest, expected_manifest_digest);
    assert_eq!(evidence.payload_digest, expected_payload_digest);
    assert_eq!(evidence.trust_policy_revision, 2);
    assert_eq!(evidence.capability_policy_revision, 2);
    assert!(!evidence.signature_verified);
}

#[tokio::test]
async fn tenant_activation_rejects_a_platform_navigation_collision() {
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

    let store = SeaOrmArtifactInstallationStore::new(database.clone());
    let platform_package = navigation_package("platform_menu", 'b', "settings");
    let platform = ModuleInstaller::new(
        FixtureRegistry(platform_package.clone()),
        store.clone(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        AllowArtifactPermissionRegistrar,
    )
    .admit(admission_command(
        platform_package.reference.clone(),
        ModuleInstallationScope::Platform,
    ))
    .await
    .expect("platform admission");
    store
        .activate_artifact(ArtifactActivationRequest {
            installation_id: platform.installation_id,
            scope: ModuleInstallationScope::Platform,
            expected_revision: 1,
            context: lifecycle_context(None),
            reason: "activate platform navigation".to_string(),
        })
        .await
        .expect("platform activation");

    let tenant_id = Uuid::new_v4();
    let tenant_package = navigation_package("tenant_menu", 'c', "settings");
    let tenant = ModuleInstaller::new(
        FixtureRegistry(tenant_package.clone()),
        store.clone(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        AllowArtifactPermissionRegistrar,
    )
    .admit(admission_command(
        tenant_package.reference.clone(),
        ModuleInstallationScope::Tenant { tenant_id },
    ))
    .await
    .expect("tenant admission");

    assert!(matches!(
        store
            .activate_artifact(ArtifactActivationRequest {
                installation_id: tenant.installation_id,
                scope: ModuleInstallationScope::Tenant { tenant_id },
                expected_revision: 1,
                context: lifecycle_context(Some(tenant_id)),
                reason: "activate colliding tenant navigation".to_string(),
            })
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(reason))
            if reason == "activation conflicts with an active artifact UI contribution"
    ));
    let tenant_admission = database
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT status, revision FROM module_artifact_admissions \
             WHERE installation_id = ?1"
                .to_string(),
            vec![tenant.installation_id.to_string().into()],
        ))
        .await
        .expect("tenant admission query")
        .expect("tenant admission row");
    assert_eq!(
        String::try_get(&tenant_admission, "", "status").expect("tenant status"),
        "admitted"
    );
    assert_eq!(
        i64::try_get(&tenant_admission, "", "revision").expect("tenant revision"),
        1
    );
}

#[tokio::test]
async fn platform_activation_rejects_a_tenant_navigation_collision() {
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

    let store = SeaOrmArtifactInstallationStore::new(database.clone());
    let tenant_id = Uuid::new_v4();
    let tenant_package = navigation_package("tenant_menu", 'b', "settings");
    let tenant = ModuleInstaller::new(
        FixtureRegistry(tenant_package.clone()),
        store.clone(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        AllowArtifactPermissionRegistrar,
    )
    .admit(admission_command(
        tenant_package.reference.clone(),
        ModuleInstallationScope::Tenant { tenant_id },
    ))
    .await
    .expect("tenant admission");
    store
        .activate_artifact(ArtifactActivationRequest {
            installation_id: tenant.installation_id,
            scope: ModuleInstallationScope::Tenant { tenant_id },
            expected_revision: 1,
            context: lifecycle_context(Some(tenant_id)),
            reason: "activate tenant navigation".to_string(),
        })
        .await
        .expect("tenant activation");

    let platform_package = navigation_package("platform_menu", 'c', "settings");
    let platform = ModuleInstaller::new(
        FixtureRegistry(platform_package.clone()),
        store.clone(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        AllowArtifactPermissionRegistrar,
    )
    .admit(admission_command(
        platform_package.reference.clone(),
        ModuleInstallationScope::Platform,
    ))
    .await
    .expect("platform admission");

    assert!(matches!(
        store
            .activate_artifact(ArtifactActivationRequest {
                installation_id: platform.installation_id,
                scope: ModuleInstallationScope::Platform,
                expected_revision: 1,
                context: lifecycle_context(None),
                reason: "activate colliding platform navigation".to_string(),
            })
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(reason))
            if reason == "activation conflicts with an active artifact UI contribution"
    ));
    let platform_admission = database
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT status, revision FROM module_artifact_admissions \
             WHERE installation_id = ?1"
                .to_string(),
            vec![platform.installation_id.to_string().into()],
        ))
        .await
        .expect("platform admission query")
        .expect("platform admission row");
    assert_eq!(
        String::try_get(&platform_admission, "", "status").expect("platform status"),
        "admitted"
    );
    assert_eq!(
        i64::try_get(&platform_admission, "", "revision").expect("platform revision"),
        1
    );
}

#[tokio::test]
async fn rollback_rejects_a_tenant_collision_with_the_predecessor_ui() {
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

    let store = SeaOrmArtifactInstallationStore::new(database.clone());
    let predecessor_package = navigation_package("platform_menu", 'b', "settings");
    let predecessor = ModuleInstaller::new(
        FixtureRegistry(predecessor_package.clone()),
        store.clone(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        AllowArtifactPermissionRegistrar,
    )
    .admit(admission_command(
        predecessor_package.reference.clone(),
        ModuleInstallationScope::Platform,
    ))
    .await
    .expect("predecessor admission");
    store
        .activate_artifact(ArtifactActivationRequest {
            installation_id: predecessor.installation_id,
            scope: ModuleInstallationScope::Platform,
            expected_revision: 1,
            context: lifecycle_context(None),
            reason: "activate predecessor navigation".to_string(),
        })
        .await
        .expect("predecessor activation");

    let mut successor_package = predecessor_package.clone();
    successor_package.reference.digest = format!("sha256:{}", "c".repeat(64));
    successor_package.descriptor.version = "2.0.0".to_string();
    let crate::ArtifactUiContributionContent::Navigation { route, .. } =
        &mut successor_package.descriptor.ui_contributions[0].content
    else {
        panic!("fixture must declare navigation");
    };
    *route = "other_settings".to_string();
    let successor = ModuleInstaller::new(
        FixtureRegistry(successor_package.clone()),
        store.clone(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        AllowArtifactPermissionRegistrar,
    )
    .admit(admission_command(
        successor_package.reference.clone(),
        ModuleInstallationScope::Platform,
    ))
    .await
    .expect("successor admission");
    store
        .activate_artifact(ArtifactActivationRequest {
            installation_id: successor.installation_id,
            scope: ModuleInstallationScope::Platform,
            expected_revision: 1,
            context: lifecycle_context(None),
            reason: "activate successor navigation".to_string(),
        })
        .await
        .expect("successor activation");

    let tenant_id = Uuid::new_v4();
    let tenant_package = navigation_package("tenant_menu", 'd', "settings");
    let tenant = ModuleInstaller::new(
        FixtureRegistry(tenant_package.clone()),
        store.clone(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        AllowArtifactPermissionRegistrar,
    )
    .admit(admission_command(
        tenant_package.reference.clone(),
        ModuleInstallationScope::Tenant { tenant_id },
    ))
    .await
    .expect("tenant admission");
    store
        .activate_artifact(ArtifactActivationRequest {
            installation_id: tenant.installation_id,
            scope: ModuleInstallationScope::Tenant { tenant_id },
            expected_revision: 1,
            context: lifecycle_context(Some(tenant_id)),
            reason: "activate tenant navigation".to_string(),
        })
        .await
        .expect("tenant activation");

    assert!(matches!(
        store
            .rollback_artifact(ArtifactRollbackRequest {
                installation_id: successor.installation_id,
                scope: ModuleInstallationScope::Platform,
                expected_revision: 2,
                context: lifecycle_context(None),
                reason: "restore colliding predecessor navigation".to_string(),
                target_capability_grant_revision: 1,
            })
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(reason))
            if reason == "activation conflicts with an active artifact UI contribution"
    ));
    let source_admission = database
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT status, revision FROM module_artifact_admissions \
             WHERE installation_id = ?1"
                .to_string(),
            vec![successor.installation_id.to_string().into()],
        ))
        .await
        .expect("source admission query")
        .expect("source admission row");
    assert_eq!(
        String::try_get(&source_admission, "", "status").expect("source status"),
        "active"
    );
    assert_eq!(
        i64::try_get(&source_admission, "", "revision").expect("source revision"),
        2
    );
}

#[tokio::test]
async fn rollback_replays_an_exact_command_after_the_source_state_changes() {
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

    let predecessor_package = package(ArtifactPayloadKind::Rhai);
    let mut successor_package = predecessor_package.clone();
    successor_package.reference.digest = format!("sha256:{}", "b".repeat(64));
    successor_package.descriptor.version = "2.0.0".to_string();
    let store = SeaOrmArtifactInstallationStore::new(database.clone());
    let predecessor = ModuleInstaller::new(
        FixtureRegistry(predecessor_package.clone()),
        store.clone(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        AllowArtifactPermissionRegistrar,
    )
    .admit(admission_command(
        predecessor_package.reference.clone(),
        ModuleInstallationScope::Platform,
    ))
    .await
    .expect("predecessor admission");
    let predecessor_activation_request = ArtifactActivationRequest {
        installation_id: predecessor.installation_id,
        scope: ModuleInstallationScope::Platform,
        expected_revision: 1,
        context: lifecycle_context(None),
        reason: "activate initial module release".to_string(),
    };
    let predecessor_activation = store
        .activate_artifact(predecessor_activation_request.clone())
        .await
        .expect("activate predecessor");
    assert_eq!(predecessor_activation.predecessor_installation_id, None);
    assert_eq!(predecessor_activation.installation_revision, 2);
    assert!(matches!(
        store
            .activate_artifact(ArtifactActivationRequest {
                context: receipt_retry_as_different_actor(&predecessor_activation_request.context),
                ..predecessor_activation_request.clone()
            })
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    assert_eq!(
        store
            .activate_artifact(predecessor_activation_request.clone())
            .await
            .expect("idempotent predecessor activation"),
        predecessor_activation
    );
    assert!(matches!(
        store
            .activate_artifact(ArtifactActivationRequest {
                context: lifecycle_context(None),
                ..predecessor_activation_request
            })
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));

    let mut incompatible_settings_package = predecessor_package.clone();
    incompatible_settings_package.reference.digest = format!("sha256:{}", "c".repeat(64));
    incompatible_settings_package.descriptor.version = "1.1.0".to_string();
    let settings_schema = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": { "theme": { "type": "string" } },
        "additionalProperties": false,
    });
    let settings_schema_digest = crate::canonical_schema_digest(&settings_schema);
    incompatible_settings_package.descriptor.schema_documents =
        vec![crate::ArtifactSchemaDocument {
            digest: settings_schema_digest.clone(),
            document: settings_schema,
        }];
    incompatible_settings_package
        .descriptor
        .settings_schema_digest = Some(settings_schema_digest);
    let incompatible_settings = ModuleInstaller::new(
        FixtureRegistry(incompatible_settings_package.clone()),
        store.clone(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        AllowArtifactPermissionRegistrar,
    )
    .admit(admission_command(
        incompatible_settings_package.reference.clone(),
        ModuleInstallationScope::Platform,
    ))
    .await
    .expect("incompatible settings admission");
    assert!(matches!(
        store
            .activate_artifact(ArtifactActivationRequest {
                installation_id: incompatible_settings.installation_id,
                scope: ModuleInstallationScope::Platform,
                expected_revision: 1,
                context: lifecycle_context(None),
                reason: "attempt schema-changing activation".to_string(),
            })
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(reason))
            if reason == "activation requires equal artifact settings schemas until a guarded settings migration is available"
    ));
    let successor = ModuleInstaller::new(
        FixtureRegistry(successor_package.clone()),
        store.clone(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        AllowArtifactPermissionRegistrar,
    )
    .admit(admission_command(
        successor_package.reference.clone(),
        ModuleInstallationScope::Platform,
    ))
    .await
    .expect("successor admission");
    let admitted_successor_pointer = database
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT previous_installation_id FROM module_artifact_installations \
             WHERE installation_id = ?1"
                .to_string(),
            vec![successor.installation_id.to_string().into()],
        ))
        .await
        .expect("admitted successor pointer query")
        .expect("admitted successor pointer row");
    assert_eq!(
        admitted_successor_pointer
            .try_get::<Option<String>>("", "previous_installation_id")
            .expect("admitted successor predecessor pointer"),
        None
    );
    let successor_activation = store
        .activate_artifact(ArtifactActivationRequest {
            installation_id: successor.installation_id,
            scope: ModuleInstallationScope::Platform,
            expected_revision: 1,
            context: lifecycle_context(None),
            reason: "activate upgrade candidate".to_string(),
        })
        .await
        .expect("activate successor");
    assert_eq!(
        successor_activation.predecessor_installation_id,
        Some(predecessor.installation_id)
    );
    assert_eq!(successor_activation.installation_revision, 2);
    assert_eq!(successor_activation.predecessor_revision, Some(3));

    // Plain activation has no rollout-window hold. Its active successor
    // must nevertheless keep the exact predecessor installed for rollback.
    let uninstall_predecessor = ArtifactUninstallRequest {
        installation_id: predecessor.installation_id,
        scope: ModuleInstallationScope::Platform,
        expected_revision: 3,
        context: lifecycle_context(None),
        reason: "attempt to remove retained predecessor".into(),
    };
    assert!(matches!(
        store.uninstall_artifact(uninstall_predecessor).await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(reason))
            if reason == "uninstall is blocked by an active release retaining this direct rollback predecessor"
    ));
    let retained = database
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT admission.status, admission.revision, generation.retired, \
                    (SELECT COUNT(*) FROM module_artifact_uninstall_operations) AS uninstalls, \
                    (SELECT COUNT(*) FROM sys_events WHERE event_type = 'module.artifact.uninstalled') AS events \
             FROM module_artifact_admissions admission \
             JOIN module_artifact_work_generations generation \
               ON generation.installation_id = admission.installation_id \
             WHERE admission.installation_id = ?1",
            vec![predecessor.installation_id.to_string().into()],
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        retained.try_get::<String>("", "status").unwrap(),
        "inactive"
    );
    assert_eq!(retained.try_get::<i64>("", "revision").unwrap(), 3);
    assert_eq!(retained.try_get::<i64>("", "retired").unwrap(), 0);
    assert_eq!(retained.try_get::<i64>("", "uninstalls").unwrap(), 0);
    assert_eq!(retained.try_get::<i64>("", "events").unwrap(), 0);

    for (table, label) in [
        ("module_transition_checkpoints", "transition checkpoints"),
        ("module_retention_holds", "retention holds"),
    ] {
        let row = database
            .query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                format!("SELECT COUNT(*) AS count FROM {table}"),
            ))
            .await
            .expect("plain activation side-effect query")
            .expect("plain activation side-effect row");
        assert_eq!(
            i64::try_get(&row, "", "count").expect("plain activation side-effect count"),
            0,
            "plain activation must not create {label}"
        );
    }
    let successor_pointer = database
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT previous_installation_id FROM module_artifact_installations \
             WHERE installation_id = ?1"
                .to_string(),
            vec![successor.installation_id.to_string().into()],
        ))
        .await
        .expect("successor pointer query")
        .expect("successor pointer row");
    assert_eq!(
        successor_pointer
            .try_get::<String>("", "previous_installation_id")
            .expect("successor predecessor pointer"),
        predecessor.installation_id.to_string()
    );
    let predecessor_persistence = database
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT data_owner_id, settings_instance_id FROM module_artifact_installations \
             WHERE installation_id = ?1"
                .to_string(),
            vec![predecessor.installation_id.to_string().into()],
        ))
        .await
        .expect("predecessor persistence query")
        .expect("predecessor persistence row");
    let successor_persistence = database
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT data_owner_id, settings_instance_id FROM module_artifact_installations \
             WHERE installation_id = ?1"
                .to_string(),
            vec![successor.installation_id.to_string().into()],
        ))
        .await
        .expect("successor persistence query")
        .expect("successor persistence row");
    assert_eq!(
        successor_persistence
            .try_get::<String>("", "data_owner_id")
            .expect("successor data owner"),
        predecessor_persistence
            .try_get::<String>("", "data_owner_id")
            .expect("predecessor data owner")
    );
    assert_eq!(
        successor_persistence
            .try_get::<String>("", "settings_instance_id")
            .expect("successor settings instance"),
        predecessor_persistence
            .try_get::<String>("", "settings_instance_id")
            .expect("predecessor settings instance")
    );

    let request = ArtifactRollbackRequest {
        installation_id: successor.installation_id,
        scope: ModuleInstallationScope::Platform,
        expected_revision: 2,
        context: lifecycle_context(None),
        reason: "restore predecessor after failed upgrade".to_string(),
        target_capability_grant_revision: 1,
    };
    // 1. Verify that irreversible migration prohibits rollback:
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_artifact_installations SET has_irreversible_migration = 1 WHERE installation_id = ?1".to_string(),
            vec![successor.installation_id.to_string().into()],
        ))
        .await
        .expect("set irreversible migration flag");

    let irreversible_attempt = store.rollback_artifact(request.clone()).await;

    assert!(matches!(
        irreversible_attempt,
        Err(ModuleInstallationError::AdmissionRevisionConflict(reason))
            if reason == "rollback is prohibited by the recorded data-migration policy"
    ));

    // 2. Clear irreversible migration flag and verify rollback succeeds:
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_artifact_installations SET has_irreversible_migration = 0 WHERE installation_id = ?1".to_string(),
            vec![successor.installation_id.to_string().into()],
        ))
        .await
        .expect("clear irreversible migration flag");

    // A previously completed projection acknowledgement can be reset by
    // the seal cutover. Rollback must not select that pending target.
    database.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "UPDATE module_artifact_admissions SET permission_registration_status = 'pending' WHERE installation_id = ?1",
        vec![predecessor.installation_id.to_string().into()],
    )).await.unwrap();
    assert!(matches!(
        store.rollback_artifact(request.clone()).await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(reason))
            if reason == "serving target requires completed artifact permission registration"
    ));
    store
        .mark_permission_registration_complete(
            predecessor.installation_id,
            &ModuleInstallationScope::Platform,
        )
        .await
        .unwrap();

    // A caller cannot mint an arbitrary grant revision through rollback.
    assert!(matches!(
        store
            .rollback_artifact(ArtifactRollbackRequest {
                target_capability_grant_revision: 7,
                ..request.clone()
            })
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(reason))
            if reason == "rollback predecessor capability grant revision is stale"
    ));
    let result = store
        .rollback_artifact(request.clone())
        .await
        .expect("rollback");
    let grant_row = database
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT installation.capability_grant_revision AS installation_revision,
                    policy.capability_grant_revision AS policy_revision
             FROM module_artifact_installations installation
             JOIN module_artifact_sandbox_policies policy
               ON policy.installation_id = installation.installation_id
             WHERE installation.installation_id = ?1",
            vec![predecessor.installation_id.to_string().into()],
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        grant_row
            .try_get::<i64>("", "installation_revision")
            .unwrap(),
        1
    );
    assert_eq!(grant_row.try_get::<i64>("", "policy_revision").unwrap(), 1);
    assert_eq!(result.source_installation_id, successor.installation_id);
    assert_eq!(result.target_installation_id, predecessor.installation_id);
    assert_eq!(result.source_revision, 3);
    assert_eq!(result.target_revision, 4);
    assert!(matches!(
        store
            .rollback_artifact(ArtifactRollbackRequest {
                context: receipt_retry_as_different_actor(&request.context),
                ..request.clone()
            })
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    assert_eq!(
        store
            .rollback_artifact(ArtifactRollbackRequest {
                context: ModuleCommandContext {
                    trace_id: "test:retried-rollback".to_string(),
                    correlation_id: Uuid::new_v4(),
                    ..request.context.clone()
                },
                reason: "retry after a lost response".to_string(),
                ..request.clone()
            })
            .await
            .expect("idempotent rollback"),
        result
    );
    assert!(matches!(
        store
            .rollback_artifact(ArtifactRollbackRequest {
                target_capability_grant_revision: 8,
                ..request
            })
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    let rollback_event_count = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS count FROM sys_events \
             WHERE event_type = 'module.artifact.rolled_back'"
                .to_string(),
        ))
        .await
        .expect("rollback outbox query")
        .expect("rollback outbox row");
    assert_eq!(
        i64::try_get(&rollback_event_count, "", "count").expect("rollback event count"),
        1
    );
}

#[tokio::test]
async fn governed_activation_uses_only_its_persisted_predecessor_holds() {
    use crate::{
        ConflictFenceSet, ModuleTransitionCheckpoint, ModuleTransitionState, RetentionHoldKind,
        RetentionHoldRecord, RetentionHoldStore, RetentionTarget, SeaOrmSecurityEpochStore,
    };

    let database = Database::connect("sqlite::memory:")
        .await
        .expect("database");
    let schema = SchemaManager::new(&database);
    rustok_outbox::SysEventsMigration
        .up(&schema)
        .await
        .expect("outbox");
    install_admission_platform_fixture(&database)
        .await
        .expect("platform composition fixture");
    for migration in crate::ModulesModule.migrations() {
        migration.up(&schema).await.expect("module migration");
    }

    let store = SeaOrmArtifactInstallationStore::new(database.clone());
    let initial = package(ArtifactPayloadKind::Rhai);
    let mut candidate = initial.clone();
    candidate.reference.digest = format!("sha256:{}", "7".repeat(64));
    candidate.descriptor.version = "2.0.0".into();
    let candidate_payload = b"let result = input.value; result + 1".to_vec();
    candidate.descriptor.artifact_digest = sha256_digest(&candidate_payload);
    candidate.payload = ArtifactPayloadSource::Bytes(candidate_payload);
    let mut admitted = Vec::new();
    for artifact in [&initial, &candidate] {
        let registration = ModuleInstaller::new(
            FixtureRegistry(artifact.clone()),
            store.clone(),
            InMemoryArtifactBlobStore::default(),
            trust_verifier(),
            trust_policy(),
            AllowArtifactPermissionRegistrar,
        )
        .admit(admission_command(
            artifact.reference.clone(),
            ModuleInstallationScope::Platform,
        ))
        .await
        .expect("artifact admission");
        admitted.push(registration.installation_id);
    }
    let activate = |id| ArtifactActivationRequest {
        installation_id: id,
        scope: ModuleInstallationScope::Platform,
        expected_revision: 1,
        context: lifecycle_context(None),
        reason: "fixture activation".into(),
    };
    store
        .activate_artifact(activate(admitted[0]))
        .await
        .expect("activate predecessor");

    let now = Utc::now();
    let checkpoint = ModuleTransitionCheckpoint {
        operation_id: Uuid::new_v4(),
        revision: 1,
        module_slug: candidate.descriptor.slug.clone(),
        tenant_id: None,
        predecessor_digest: Some(initial.descriptor.artifact_digest.clone()),
        candidate_digest: candidate.descriptor.artifact_digest.clone(),
        state: ModuleTransitionState::PreStaging,
        security_epoch: SeaOrmSecurityEpochStore::current(&database)
            .await
            .expect("epoch"),
        fences: ConflictFenceSet::new(vec![]),
        recovery_attempt_count: 0,
        created_at: now,
        updated_at: now,
    };
    TransitionCheckpointStore::save_checkpoint_for_test(&database, &checkpoint)
        .await
        .expect("staged checkpoint");

    RetentionHoldStore::insert_hold(
        &database,
        &RetentionHoldRecord {
            hold_id: Uuid::new_v4(),
            target: RetentionTarget::RecoveryPoint {
                snapshot_id: Uuid::new_v4(),
            },
            kind: RetentionHoldKind::LegalHold {
                reference: "unrelated legal protection".into(),
            },
            created_at: now,
        },
    )
    .await
    .expect("unrelated hold");
    database
        .execute_unprepared(
            "UPDATE module_retention_holds SET kind = 'unreadable fixture' \
         WHERE target_type = 'recovery_point'",
        )
        .await
        .expect("simulate unrelated unreadable hold");
    assert!(
        RetentionHoldStore::load_active_ledger(&database)
            .await
            .is_err()
    );

    let result = store
        .activate_artifact_governed(
            activate(admitted[1]),
            crate::installation::GovernedArtifactActivation {
                operation_id: checkpoint.operation_id,
                expected_candidate_digest: checkpoint.candidate_digest.clone(),
                expected_predecessor_digest: checkpoint.predecessor_digest.clone(),
                observation_duration: std::time::Duration::from_secs(30),
            },
        )
        .await
        .expect("unrelated hold does not block governed activation");
    assert_eq!(result.operation_id, checkpoint.operation_id);
    assert_eq!(result.predecessor_installation_id, Some(admitted[0]));

    let observed = TransitionCheckpointStore::load_checkpoint(&database, checkpoint.operation_id)
        .await
        .expect("checkpoint read")
        .expect("observing checkpoint");
    assert_eq!(observed.revision, checkpoint.revision + 1);
    assert!(matches!(
        observed.state,
        ModuleTransitionState::Observing { .. }
    ));

    let holds = database
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT target_type, target_identity FROM module_retention_holds WHERE \
         CASE WHEN json_valid(kind) THEN json_extract(kind, '$.details.operation_id') END = ?1",
            [checkpoint.operation_id.to_string().into()],
        ))
        .await
        .expect("query exact durable rollout holds");
    let targets = holds
        .into_iter()
        .map(|row| {
            (
                row.try_get::<String>("", "target_type").unwrap(),
                row.try_get::<String>("", "target_identity").unwrap(),
            )
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(
        targets,
        BTreeSet::from([
            ("payload_cas".into(), initial.descriptor.artifact_digest),
            ("oci_manifest".into(), initial.reference.digest),
        ])
    );
    assert!(
        RetentionHoldStore::load_active_ledger(&database)
            .await
            .is_err(),
        "activation must leave unrelated records untouched"
    );
}

#[tokio::test]
async fn test_transition_rollback_operation_resolves_and_recovers_predecessor() {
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
    let initial_package = package(ArtifactPayloadKind::Rhai);
    let mut successor_package = initial_package.clone();
    successor_package.reference.digest = format!("sha256:{}", "7".repeat(64));
    successor_package.descriptor.version = "2.0.0".to_string();

    let store = SeaOrmArtifactInstallationStore::new(database.clone());
    let installer = ModuleInstaller::new(
        FixtureRegistry(initial_package.clone()),
        store.clone(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        AllowArtifactPermissionRegistrar,
    );
    let predecessor = installer
        .admit(admission_command(
            initial_package.reference.clone(),
            ModuleInstallationScope::Platform,
        ))
        .await
        .expect("predecessor admission");
    store
        .activate_artifact(ArtifactActivationRequest {
            installation_id: predecessor.installation_id,
            scope: ModuleInstallationScope::Platform,
            expected_revision: 1,
            context: lifecycle_context(None),
            reason: "initial activation".to_string(),
        })
        .await
        .expect("activate predecessor");

    let successor = ModuleInstaller::new(
        FixtureRegistry(successor_package.clone()),
        store.clone(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        AllowArtifactPermissionRegistrar,
    )
    .admit(admission_command(
        successor_package.reference.clone(),
        ModuleInstallationScope::Platform,
    ))
    .await
    .expect("successor admission");

    let activation_result = store
        .activate_artifact(ArtifactActivationRequest {
            installation_id: successor.installation_id,
            scope: ModuleInstallationScope::Platform,
            expected_revision: 1,
            context: lifecycle_context(None),
            reason: "activate successor".to_string(),
        })
        .await
        .expect("activate successor");

    // Reactivate the same source with the same predecessor. The former
    // activation operation must not authorize the new serving incarnation.
    store
        .deactivate_artifact(ArtifactDeactivationRequest {
            installation_id: successor.installation_id,
            scope: ModuleInstallationScope::Platform,
            expected_revision: 2,
            context: lifecycle_context(None),
            reason: "deactivate successor".into(),
        })
        .await
        .unwrap();
    store
        .activate_artifact(ArtifactActivationRequest {
            installation_id: predecessor.installation_id,
            scope: ModuleInstallationScope::Platform,
            expected_revision: 3,
            context: lifecycle_context(None),
            reason: "reactivate predecessor".into(),
        })
        .await
        .unwrap();
    let latest = store
        .activate_artifact(ArtifactActivationRequest {
            installation_id: successor.installation_id,
            scope: ModuleInstallationScope::Platform,
            expected_revision: 3,
            context: lifecycle_context(None),
            reason: "reactivate successor".into(),
        })
        .await
        .unwrap();
    let stale = TransitionRollbackRequest {
        operation_id: activation_result.operation_id,
        expected_checkpoint_revision: None,
        scope: ModuleInstallationScope::Platform,
        context: lifecycle_context(None),
        reason: "rollback stale transition".into(),
    };
    assert!(matches!(
        store.rollback_transition_operation(stale.clone()).await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(reason))
            if reason == "rollback activation operation is stale"
    ));
    let now = Utc::now();
    TransitionCheckpointStore::save_checkpoint(
        &database,
        &crate::ModuleTransitionCheckpoint {
            operation_id: latest.operation_id,
            revision: 1,
            module_slug: successor_package.descriptor.slug.clone(),
            tenant_id: None,
            predecessor_digest: Some(initial_package.descriptor.artifact_digest.clone()),
            candidate_digest: successor_package.descriptor.artifact_digest.clone(),
            state: crate::ModuleTransitionState::Observing {
                timeout_at: now + chrono::Duration::minutes(5),
            },
            security_epoch: crate::GlobalSecurityEpoch::INITIAL,
            fences: crate::ConflictFenceSet::new(vec![]),
            recovery_attempt_count: 0,
            created_at: now,
            updated_at: now,
        },
    )
    .await
    .unwrap();
    let request = TransitionRollbackRequest {
        operation_id: latest.operation_id,
        expected_checkpoint_revision: Some(1),
        ..stale
    };
    for expected in [None, Some(2)] {
        assert!(matches!(
            store.rollback_transition_operation(TransitionRollbackRequest {
                expected_checkpoint_revision: expected,
                ..request.clone()
            }).await,
            Err(ModuleInstallationError::AdmissionRevisionConflict(reason))
                if reason.contains("rollback checkpoint changed")
        ));
    }
    let wrong_tenant = Uuid::new_v4();
    assert!(matches!(
        store
            .rollback_transition_operation(TransitionRollbackRequest {
                scope: ModuleInstallationScope::Tenant {
                    tenant_id: wrong_tenant
                },
                context: lifecycle_context(Some(wrong_tenant)),
                ..request.clone()
            })
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    let rollback_result = store
        .rollback_transition_operation(request.clone())
        .await
        .expect("rollback transition operation succeeds");
    assert!(matches!(
        store
            .rollback_transition_operation(TransitionRollbackRequest {
                context: receipt_retry_as_different_actor(&request.context),
                ..request.clone()
            })
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    assert_eq!(
        store
            .rollback_transition_operation(request.clone())
            .await
            .expect("replay after rollback changed source status"),
        rollback_result
    );
    assert!(matches!(
        store.rollback_transition_operation(TransitionRollbackRequest {
            expected_checkpoint_revision: Some(2),
            ..request.clone()
        }).await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(reason))
            if reason.contains("reviewed rollback checkpoint revision")
    ));
    assert!(matches!(
        store
            .rollback_transition_operation(TransitionRollbackRequest {
                operation_id: activation_result.operation_id,
                ..request.clone()
            })
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    assert!(matches!(
        store
            .rollback_artifact(ArtifactRollbackRequest {
                installation_id: successor.installation_id,
                scope: ModuleInstallationScope::Platform,
                expected_revision: latest.installation_revision,
                context: request.context,
                reason: "different command kind".into(),
                target_capability_grant_revision: 1,
            })
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    let count = database.query_one_raw(Statement::from_string(
        DbBackend::Sqlite,
        "SELECT COUNT(*) AS count FROM sys_events WHERE event_type = 'module.artifact.rolled_back'".to_string(),
    )).await.unwrap().unwrap();
    assert_eq!(count.try_get::<i64>("", "count").unwrap(), 1);

    assert_eq!(
        rollback_result.source_installation_id,
        successor.installation_id
    );
    assert_eq!(
        rollback_result.target_installation_id,
        predecessor.installation_id
    );
}

#[tokio::test]
async fn lifecycle_rejects_inconsistent_descriptor_identity_before_serving_or_intent_writes() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    rustok_outbox::SysEventsMigration
        .up(&SchemaManager::new(&database))
        .await
        .unwrap();
    install_admission_platform_fixture(&database)
        .await
        .expect("platform composition fixture");
    for migration in crate::ModulesModule.migrations() {
        migration.up(&SchemaManager::new(&database)).await.unwrap();
    }
    let store = SeaOrmArtifactInstallationStore::new(database.clone());
    let first_package = package(ArtifactPayloadKind::Rhai);
    let mut next_package = first_package.clone();
    next_package.reference.digest = format!("sha256:{}", "b".repeat(64));
    next_package.descriptor.version = "2.0.0".into();
    let mut installations = Vec::new();
    for package in [first_package.clone(), next_package] {
        let reference = package.reference.clone();
        let admitted = ModuleInstaller::new(
            FixtureRegistry(package),
            store.clone(),
            InMemoryArtifactBlobStore::default(),
            trust_verifier(),
            trust_policy(),
            AllowArtifactPermissionRegistrar,
        )
        .admit(admission_command(
            reference,
            ModuleInstallationScope::Platform,
        ))
        .await
        .unwrap();
        installations.push(admitted.installation_id);
    }
    let [predecessor, candidate] = installations.as_slice() else {
        panic!("expected the predecessor and candidate installations");
    };
    let (predecessor, candidate) = (*predecessor, *candidate);

    async fn set_version(database: &sea_orm::DatabaseConnection, id: Uuid, version: &str) {
        assert_eq!(
            database
                .execute_raw(Statement::from_sql_and_values(
                    DbBackend::Sqlite,
                    "UPDATE module_artifact_installations SET version = ?1 WHERE installation_id = ?2",
                    vec![version.to_owned().into(), id.to_string().into()],
                ))
                .await
                .unwrap()
                .rows_affected(),
            1
        );
    }
    async fn assert_admission(
        database: &sea_orm::DatabaseConnection,
        id: Uuid,
        expected_status: &str,
        expected_revision: i64,
    ) {
        let row = database
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "SELECT status, revision FROM module_artifact_admissions WHERE installation_id = ?1",
                vec![id.to_string().into()],
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            row.try_get::<String>("", "status").unwrap(),
            expected_status
        );
        assert_eq!(
            row.try_get::<i64>("", "revision").unwrap(),
            expected_revision
        );
    }
    let activation = |installation_id| ArtifactActivationRequest {
        installation_id,
        scope: ModuleInstallationScope::Platform,
        expected_revision: 1,
        context: lifecycle_context(None),
        reason: "select exact installed artifact".into(),
    };
    store
        .activate_artifact(activation(predecessor))
        .await
        .unwrap();
    let candidate_activation = activation(candidate);
    set_version(&database, candidate, "9.0.0").await;
    assert!(matches!(
        store.activate_artifact(candidate_activation.clone()).await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(reason))
            if reason.contains("candidate installation descriptor")
    ));
    let tenant_id = Uuid::new_v4();
    assert!(matches!(
        store.artifact_tenant_lifecycle_snapshot(candidate, tenant_id).await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(reason))
            if reason.contains("tenant lifecycle descriptor")
    ));
    let disable = ArtifactTenantDisableRequest {
        installation_id: candidate,
        tenant_id,
        expected_revision: 1,
        context: lifecycle_context(Some(tenant_id)),
        reason: "disable exact installed artifact".into(),
    };
    assert!(matches!(
        store.disable_artifact_for_tenant(disable.clone()).await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(reason))
            if reason.contains("tenant lifecycle descriptor")
    ));
    assert_admission(&database, predecessor, "active", 2).await;
    assert_admission(&database, candidate, "admitted", 1).await;
    set_version(&database, candidate, "2.0.0").await;
    assert_eq!(
        store
            .artifact_tenant_lifecycle_snapshot(candidate, tenant_id)
            .await
            .unwrap()
            .revision,
        0
    );
    // A valid descriptor with different admission-payload evidence must not
    // authorize deprecating the still-serving predecessor.
    for (digest, must_reject) in [
        (format!("sha256:{}", "c".repeat(64)), true),
        (first_package.descriptor.artifact_digest.clone(), false),
    ] {
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "UPDATE module_artifact_admissions SET payload_digest = ?1 WHERE installation_id = ?2",
                vec![digest.into(), predecessor.to_string().into()],
            ))
            .await
            .unwrap();
        if must_reject {
            assert!(matches!(
                store.activate_artifact(candidate_activation.clone()).await,
                Err(ModuleInstallationError::AdmissionRevisionConflict(reason))
                    if reason.contains("serving predecessor descriptor")
            ));
            assert_admission(&database, predecessor, "active", 2).await;
            assert_admission(&database, candidate, "admitted", 1).await;
        }
    }
    // The same commands are still usable; rejected calls did not publish receipts.
    store.disable_artifact_for_tenant(disable).await.unwrap();
    store.activate_artifact(candidate_activation).await.unwrap();
    assert_admission(&database, predecessor, "inactive", 3).await;
    assert_admission(&database, candidate, "active", 2).await;
    let rollback = ArtifactRollbackRequest {
        installation_id: candidate,
        scope: ModuleInstallationScope::Platform,
        expected_revision: 2,
        context: lifecycle_context(None),
        reason: "restore exact predecessor".into(),
        target_capability_grant_revision: 1,
    };
    set_version(&database, predecessor, "9.0.0").await;
    assert!(matches!(
        store.rollback_artifact(rollback.clone()).await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(reason))
            if reason.contains("rollback predecessor descriptor")
    ));
    assert_admission(&database, predecessor, "inactive", 3).await;
    assert_admission(&database, candidate, "active", 2).await;
    set_version(&database, predecessor, "1.0.0").await;
    // Recovery cannot silently re-enable the tenant that disabled the
    // current release. Keep the existing descriptor-identity assertions,
    // then preserve the withdrawal on the actual rollback target.
    assert!(matches!(
        store.rollback_artifact(rollback.clone()).await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(reason))
            if reason.contains("withdraw")
    ));
    store
        .disable_artifact_for_tenant(ArtifactTenantDisableRequest {
            installation_id: predecessor,
            tenant_id,
            expected_revision: 1,
            context: lifecycle_context(Some(tenant_id)),
            reason: "retain the withdrawal on recovery target".into(),
        })
        .await
        .unwrap();
    store.rollback_artifact(rollback).await.unwrap();
    assert_admission(&database, predecessor, "active", 4).await;
    assert_admission(&database, candidate, "rolled_back", 3).await;

    let mut unrelated_package = first_package;
    unrelated_package.reference.digest = format!("sha256:{}", "d".repeat(64));
    unrelated_package.reference.repository = "modules/unrelated_module".into();
    unrelated_package.descriptor.slug = "unrelated_module".into();
    let reference = unrelated_package.reference.clone();
    let unrelated = ModuleInstaller::new(
        FixtureRegistry(unrelated_package),
        store.clone(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        AllowArtifactPermissionRegistrar,
    )
    .admit(admission_command(
        reference,
        ModuleInstallationScope::Platform,
    ))
    .await
    .unwrap();
    store
        .activate_artifact(activation(unrelated.installation_id))
        .await
        .unwrap();
    set_version(&database, unrelated.installation_id, "9.0.0").await;
    let deactivate = ArtifactDeactivationRequest {
        installation_id: predecessor,
        scope: ModuleInstallationScope::Platform,
        expected_revision: 4,
        context: lifecycle_context(None),
        reason: "deactivate after dependent validation".into(),
    };
    assert!(matches!(
        store.deactivate_artifact(deactivate.clone()).await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(reason))
            if reason.contains("active dependent descriptor")
    ));
    assert_admission(&database, predecessor, "active", 4).await;
    set_version(&database, unrelated.installation_id, "1.0.0").await;
    store.deactivate_artifact(deactivate).await.unwrap();
    assert_admission(&database, predecessor, "inactive", 5).await;
}
