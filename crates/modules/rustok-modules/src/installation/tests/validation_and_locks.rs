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

#[test]
fn positive_revision_rejects_zero_and_negative_stored_values() {
    assert_eq!(positive_revision(1, "test").expect("positive revision"), 1);
    assert!(matches!(
        positive_revision(0, "test"),
        Err(ModuleInstallationError::Store(message))
            if message == "test revision is not positive"
    ));
    assert!(matches!(
        positive_revision(-1, "test"),
        Err(ModuleInstallationError::Store(message))
            if message == "test revision is not positive"
    ));
}

#[tokio::test]
async fn serving_lock_rejects_overlapping_journal_claims() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    db.execute_unprepared(
        "CREATE TABLE module_artifact_activation_locks (scope_kind TEXT NOT NULL, scope_tenant_key TEXT NOT NULL, slug TEXT NOT NULL, PRIMARY KEY(scope_kind, scope_tenant_key, slug)); \
         CREATE TABLE module_static_tenant_lifecycle (tenant_id BLOB NOT NULL, module_slug TEXT NOT NULL, active_idempotency_key BLOB, active_claimed_at TEXT, claim_owner TEXT NOT NULL)",
    ).await.unwrap();
    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO module_static_tenant_lifecycle VALUES (?1, 'sample_module', ?2, '2000-01-01T00:00:00Z', 'journal')",
        vec![tenant.into(), Uuid::new_v4().into()],
    )).await.unwrap();
    for scope in [
        ModuleInstallationScope::Platform,
        ModuleInstallationScope::Tenant { tenant_id: tenant },
    ] {
        let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        assert!(
            matches!(acquire_artifact_serving_locks(&tx, &scope, "sample_module").await,
            Err(ModuleInstallationError::AdmissionRevisionConflict(message)) if message.contains("lifecycle journal claim"))
        );
        tx.rollback().await.unwrap();
    }
    let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
    assert!(
        acquire_artifact_serving_locks(
            &tx,
            &ModuleInstallationScope::Tenant { tenant_id: other },
            "sample_module"
        )
        .await
        .is_ok()
    );
    assert!(
        acquire_artifact_serving_locks(&tx, &ModuleInstallationScope::Platform, "another_module")
            .await
            .is_ok()
    );
    tx.rollback().await.unwrap();
    db.execute_unprepared(
        "UPDATE module_static_tenant_lifecycle SET active_idempotency_key = NULL",
    )
    .await
    .unwrap();
    let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
    assert!(
        acquire_artifact_serving_locks(&tx, &ModuleInstallationScope::Platform, "sample_module")
            .await
            .is_ok()
    );
    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn intervention_required_remains_a_lifecycle_and_reverification_fence() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    crate::migrations::m20260902_000046_module_transition_and_retention_tables::Migration
        .up(&SchemaManager::new(&database))
        .await
        .unwrap();
    let tenant = Uuid::new_v4();
    let other_tenant = Uuid::new_v4();
    let scope = ModuleInstallationScope::Tenant { tenant_id: tenant };
    let other_scope = ModuleInstallationScope::Tenant {
        tenant_id: other_tenant,
    };
    let now = Utc::now();
    let mut checkpoint = crate::ModuleTransitionCheckpoint {
        operation_id: Uuid::new_v4(),
        revision: 1,
        module_slug: "sample_module".into(),
        tenant_id: Some(tenant),
        predecessor_digest: Some("predecessor".into()),
        candidate_digest: "candidate".into(),
        state: crate::ModuleTransitionState::InterventionRequired {
            failure_reason: "operator needed".into(),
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
        ensure_no_active_transition_for_reverification(&database, &scope, "sample_module").await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    assert!(matches!(
        assert_no_unresolved_governed_checkpoint(
            &database,
            &scope,
            "sample_module",
            "tenant lifecycle"
        )
        .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    assert!(matches!(
        assert_no_unresolved_governed_checkpoint(
            &database,
            &ModuleInstallationScope::Platform,
            "sample_module",
            "activation"
        )
        .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    assert!(matches!(
        ensure_no_active_transition_for_reverification(
            &database,
            &ModuleInstallationScope::Platform,
            "sample_module"
        )
        .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    assert!(
        assert_no_other_unresolved_governed_checkpoint(
            &database,
            &scope,
            "sample_module",
            "rollback",
            Some(checkpoint.operation_id)
        )
        .await
        .is_ok()
    );
    assert!(matches!(
        assert_no_other_unresolved_governed_checkpoint(
            &database,
            &scope,
            "sample_module",
            "rollback",
            Some(Uuid::new_v4())
        )
        .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    assert!(
        ensure_no_active_transition_for_reverification(&database, &scope, "other")
            .await
            .is_ok()
    );
    assert!(
        ensure_no_active_transition_for_reverification(&database, &other_scope, "sample_module")
            .await
            .is_ok()
    );
    assert!(
        assert_no_unresolved_governed_checkpoint(
            &database,
            &other_scope,
            "sample_module",
            "tenant lifecycle"
        )
        .await
        .is_ok()
    );
    checkpoint.revision = 2;
    checkpoint.state = crate::ModuleTransitionState::RecoveredToPredecessor {
        failure_reason: "recovered".into(),
        recovered_at: Utc::now(),
    };
    checkpoint.updated_at = Utc::now();
    TransitionCheckpointStore::save_checkpoint(&database, &checkpoint)
        .await
        .unwrap();
    assert!(
        ensure_no_active_transition_for_reverification(&database, &scope, "sample_module")
            .await
            .is_ok()
    );
    assert!(
        assert_no_unresolved_governed_checkpoint(
            &database,
            &scope,
            "sample_module",
            "tenant lifecycle"
        )
        .await
        .is_ok()
    );
    checkpoint.operation_id = Uuid::new_v4();
    checkpoint.revision = 1;
    checkpoint.tenant_id = None;
    checkpoint.state = crate::ModuleTransitionState::InterventionRequired {
        failure_reason: "platform operator needed".into(),
    };
    TransitionCheckpointStore::save_checkpoint(&database, &checkpoint)
        .await
        .unwrap();
    assert!(matches!(
        ensure_no_active_transition_for_reverification(
            &database,
            &ModuleInstallationScope::Platform,
            "sample_module"
        )
        .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    assert!(matches!(
        ensure_no_active_transition_for_reverification(&database, &other_scope, "sample_module")
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    assert!(matches!(
        assert_no_unresolved_governed_checkpoint(
            &database,
            &other_scope,
            "sample_module",
            "tenant lifecycle"
        )
        .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
}

#[tokio::test]
async fn admission_limits_must_be_positive_and_payload_must_not_be_empty() {
    assert!(matches!(
        ArtifactAdmissionLimits::new(0, 1),
        Err(ModuleInstallationError::InvalidAdmissionLimits)
    ));
    assert!(matches!(
        ArtifactAdmissionLimits::new(1, 0),
        Err(ModuleInstallationError::InvalidAdmissionLimits)
    ));
    assert!(matches!(
        ArtifactAdmissionLimits {
            max_descriptor_bytes: 0,
            max_payload_bytes: 1,
        }
        .validate(),
        Err(ModuleInstallationError::InvalidAdmissionLimits)
    ));

    let mut empty_package = package(ArtifactPayloadKind::Rhai);
    empty_package.payload = ArtifactPayloadSource::Bytes(Vec::new());
    empty_package.descriptor.artifact_digest = sha256_digest(&[]);
    assert!(matches!(
        empty_package
            .verify(ArtifactAdmissionLimits::default())
            .await,
        Err(ModuleInstallationError::EmptyPayload)
    ));
}

#[test]
fn migration_checkpoint_rejects_oversized_owner_metadata() {
    let request = ArtifactMigrationCheckpointRequest {
        installation_id: Uuid::new_v4(),
        scope: ModuleInstallationScope::Platform,
        expected_revision: 1,
        checkpoint: json!({ "payload": "x".repeat(MAX_ARTIFACT_MIGRATION_CHECKPOINT_BYTES) }),
        has_irreversible_migration: false,
        context: lifecycle_context(None),
        reason: "record test checkpoint".to_string(),
    };

    assert!(matches!(
        validate_migration_checkpoint_request(&request),
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
}

#[test]
fn lifecycle_command_requires_non_nil_identities_and_tenant_scope() {
    let installation_id = Uuid::new_v4();
    let tenant_id = Uuid::new_v4();
    let valid = || {
        validate_lifecycle_command(
            installation_id,
            &ModuleInstallationScope::Tenant { tenant_id },
            1,
            &lifecycle_context(Some(tenant_id)),
            "operator request",
        )
    };
    assert!(valid().is_ok());
    // The last representable successor is valid; a command starting at
    // the signed database maximum has no representable successor.
    assert!(
        validate_lifecycle_command(
            installation_id,
            &ModuleInstallationScope::Platform,
            (i64::MAX - 1) as u64,
            &lifecycle_context(None),
            "operator request",
        )
        .is_ok()
    );
    assert!(
        validate_lifecycle_command(
            installation_id,
            &ModuleInstallationScope::Platform,
            i64::MAX as u64,
            &lifecycle_context(None),
            "operator request",
        )
        .is_err()
    );
    assert!(
        validate_lifecycle_command(
            Uuid::nil(),
            &ModuleInstallationScope::Platform,
            1,
            &lifecycle_context(None),
            "operator request",
        )
        .is_err()
    );
    assert!(
        validate_lifecycle_command(
            installation_id,
            &ModuleInstallationScope::Tenant {
                tenant_id: Uuid::nil(),
            },
            1,
            &lifecycle_context(None),
            "operator request",
        )
        .is_err()
    );
    assert!(
        validate_lifecycle_command(
            installation_id,
            &ModuleInstallationScope::Platform,
            1,
            &ModuleCommandContext {
                actor_id: Uuid::nil(),
                ..lifecycle_context(None)
            },
            "operator request",
        )
        .is_err()
    );
    assert!(
        validate_lifecycle_command(
            installation_id,
            &ModuleInstallationScope::Platform,
            1,
            &ModuleCommandContext {
                idempotency_key: Uuid::nil(),
                ..lifecycle_context(None)
            },
            "operator request",
        )
        .is_err()
    );
    assert!(
        validate_lifecycle_command(
            installation_id,
            &ModuleInstallationScope::Platform,
            u64::MAX,
            &lifecycle_context(None),
            "operator request",
        )
        .is_err()
    );
}

#[test]
fn admission_command_requires_a_scope_matched_command_context() {
    let reference = OciArtifactReference {
        registry: "registry.example".to_string(),
        repository: "modules/sample_module".to_string(),
        digest: format!("sha256:{}", "a".repeat(64)),
    };
    let tenant_id = Uuid::new_v4();
    let tenant_command = ArtifactAdmissionCommand {
        reference: reference.clone(),
        scope: ModuleInstallationScope::Tenant { tenant_id },
        dependency_lock: empty_dependency_lock(),
        platform_version: env!("CARGO_PKG_VERSION").into(),
        dependency_review_digest: None,
        sandbox_policy: SandboxPolicy::default(),
        context: lifecycle_context(None),
    };
    assert!(matches!(
        tenant_command.validate(),
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    let platform_command = ArtifactAdmissionCommand {
        reference,
        scope: ModuleInstallationScope::Platform,
        dependency_lock: empty_dependency_lock(),
        platform_version: env!("CARGO_PKG_VERSION").into(),
        dependency_review_digest: None,
        sandbox_policy: SandboxPolicy::default(),
        context: lifecycle_context(Some(tenant_id)),
    };
    assert!(matches!(
        platform_command.validate(),
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
}

#[tokio::test]
async fn rollback_predecessor_selection_uses_one_active_non_uninstalled_serving_release() {
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("database");
    for statement in [
        "CREATE TABLE module_artifact_installations (\
            installation_id TEXT PRIMARY KEY, scope_kind TEXT NOT NULL, tenant_id TEXT NULL,\
            slug TEXT NOT NULL\
         )",
        "CREATE TABLE module_artifact_admissions (\
            installation_id TEXT PRIMARY KEY, status TEXT NOT NULL\
         )",
        "CREATE TABLE module_artifact_uninstall_operations (\
            installation_id TEXT PRIMARY KEY\
         )",
    ] {
        database
            .execute_raw(Statement::from_string(
                DbBackend::Sqlite,
                statement.to_string(),
            ))
            .await
            .expect("fixture schema");
    }

    let package = package(ArtifactPayloadKind::Rhai);
    let artifact = InstalledModuleArtifact {
        installation_id: Uuid::new_v4(),
        data_owner_id: Uuid::new_v4(),
        namespace_instance_id: package
            .descriptor
            .persistence_contract
            .as_ref()
            .map(|_| Uuid::new_v4()),
        secret_instance_id: package
            .descriptor
            .capabilities
            .iter()
            .any(|capability| capability.as_str() == "platform.secrets")
            .then(Uuid::new_v4),
        settings_instance_id: Uuid::new_v4(),
        scope: ModuleInstallationScope::Platform,
        reference: package.reference.clone(),
        release: package.descriptor.release_ref(),
        descriptor: package.descriptor,
        payload_media_type: package.media_type,
        dependency_lock: empty_dependency_lock(),
        capability_grant_revision: 1,
        installed_at: Utc::now(),
    };
    let active = Uuid::new_v4();
    let inactive = Uuid::new_v4();
    let uninstalled = Uuid::new_v4();
    let conflicting = Uuid::new_v4();
    for (installation_id, status) in [
        (active, "active"),
        (inactive, "inactive"),
        (uninstalled, "active"),
    ] {
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO module_artifact_installations \
                 (installation_id, scope_kind, tenant_id, slug) VALUES (?1, 'platform', NULL, ?2)"
                    .to_string(),
                vec![
                    installation_id.to_string().into(),
                    artifact.release.slug.clone().into(),
                ],
            ))
            .await
            .expect("installation fixture");
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO module_artifact_admissions (installation_id, status) VALUES (?1, ?2)"
                    .to_string(),
                vec![installation_id.to_string().into(), status.into()],
            ))
            .await
            .expect("admission fixture");
    }
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO module_artifact_uninstall_operations (installation_id) VALUES (?1)"
                .to_string(),
            vec![uninstalled.to_string().into()],
        ))
        .await
        .expect("uninstall fixture");

    assert_eq!(
        active_predecessor_installation(
            &database,
            &artifact.scope,
            &artifact.release.slug,
            SupportedBackend::Sqlite,
        )
        .await
        .expect("one serving predecessor"),
        Some(active)
    );

    for (installation_id, status) in [(conflicting, "active")] {
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO module_artifact_installations \
                 (installation_id, scope_kind, tenant_id, slug) VALUES (?1, 'platform', NULL, ?2)"
                    .to_string(),
                vec![
                    installation_id.to_string().into(),
                    artifact.release.slug.clone().into(),
                ],
            ))
            .await
            .expect("conflicting installation fixture");
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO module_artifact_admissions (installation_id, status) VALUES (?1, ?2)"
                    .to_string(),
                vec![installation_id.to_string().into(), status.into()],
            ))
            .await
            .expect("conflicting admission fixture");
    }
    assert!(matches!(
        active_predecessor_installation(
            &database,
            &artifact.scope,
            &artifact.release.slug,
            SupportedBackend::Sqlite,
        )
        .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(message))
            if message.contains("multiple active installations")
    ));

    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_artifact_admissions SET status = 'inactive' WHERE installation_id = ?1"
                .to_string(),
            vec![conflicting.to_string().into()],
        ))
        .await
        .expect("clear conflicting predecessor");
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_artifact_admissions SET status = 'inactive' WHERE installation_id = ?1"
                .to_string(),
            vec![active.to_string().into()],
        ))
        .await
        .expect("deactivate predecessor");
    assert_eq!(
        active_predecessor_installation(
            &database,
            &artifact.scope,
            &artifact.release.slug,
            SupportedBackend::Sqlite,
        )
        .await
        .expect("no serving predecessor"),
        None
    );
}

#[test]
fn artifact_ui_resources_cover_navigation_and_storefront_slots() {
    let mut descriptor = navigation_package("sample_module", 'b', "settings").descriptor;
    let catalog = descriptor
        .localization_catalogs
        .first()
        .expect("navigation fixture localization catalog")
        .clone();
    descriptor
        .ui_contributions
        .push(crate::ArtifactUiContribution {
            id: "storefront".to_string(),
            surface: rustok_api::ArtifactUiSurface::StorefrontSlot,
            localization_digest: catalog.digest,
            permission: "sample_module.ui.view".to_string(),
            content: crate::ArtifactUiContributionContent::StorefrontSlot {
                title_key: "navigation.title".to_string(),
                slot: "product_details".to_string(),
            },
        });
    descriptor.validate().expect("valid declarative resources");

    assert_eq!(
        artifact_ui_resources(&descriptor),
        BTreeSet::from([
            ArtifactUiResource {
                kind: ArtifactUiResourceKind::NavigationRoute,
                key: "settings".to_string(),
            },
            ArtifactUiResource {
                kind: ArtifactUiResourceKind::StorefrontSlot,
                key: "product_details".to_string(),
            },
        ])
    );
}

#[test]
fn m4_admission_historic_unreviewed_fingerprint_is_unchanged() {
    #[derive(serde::Serialize)]
    struct OriginalRequest<'a> {
        reference: &'a OciArtifactReference,
        scope: &'a ModuleInstallationScope,
        dependency_lock: &'a ModuleDependencyLockGraph,
        sandbox_policy: &'a SandboxPolicy,
    }
    let item = package(ArtifactPayloadKind::Rhai);
    let mut command = admission_command(item.reference, ModuleInstallationScope::Platform);
    let original = crate::trust::sha256_digest(
        &serde_json::to_vec(&OriginalRequest {
            reference: &command.reference,
            scope: &command.scope,
            dependency_lock: &command.dependency_lock,
            sandbox_policy: &command.sandbox_policy,
        })
        .unwrap(),
    );
    assert_eq!(command.request_digest().unwrap(), original);
    command.dependency_review_digest = Some(format!("sha256:{}", "a".repeat(64)));
    let reviewed = command.request_digest().unwrap();
    assert_ne!(reviewed, original);
    command.platform_version = "1.0.0".into();
    assert_ne!(reviewed, command.request_digest().unwrap());
}
