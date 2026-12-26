#![allow(unused_imports)]
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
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
use rustok_sandbox::{
    CapabilityGrant, CapabilityName, ExecutionPhase, RhaiBindingInput, SandboxContext,
    SandboxPolicy, SandboxSubject,
};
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
async fn reconciler_marks_then_rechecks_before_deleting_published_blobs() {
    let blobs = InMemoryArtifactBlobStore::default();
    let payload = b"orphaned admitted payload";
    let digest = sha256_digest(payload);
    let staged = blobs
        .stage(
            &digest,
            crate::MODULE_ARTIFACT_RHAI_SOURCE_MEDIA_TYPE,
            payload,
        )
        .await
        .expect("stage blob");
    blobs.publish(&staged).await.expect("publish blob");
    let store = RecoveryStore::default();
    let reconciler = ArtifactAdmissionReconciler::new(blobs, store.clone());
    let first_seen = DateTime::parse_from_rfc3339("2026-10-25T12:00:00Z")
        .expect("fixed time")
        .with_timezone(&Utc);
    let grace_ends = first_seen + chrono::Duration::seconds(ARTIFACT_BLOB_GC_GRACE_PERIOD_SECONDS);

    let report = reconciler
        .reconcile_published_blobs_at(&AllowBlobDeletion, first_seen)
        .await
        .expect("mark orphaned blob");
    assert_eq!(report.newly_marked, 1);
    assert_eq!(report.deleted, 0);
    assert!(
        reconciler
            .blobs
            .get_verified(&digest)
            .await
            .expect("marked blob remains during grace")
            == payload
    );

    let report = reconciler
        .reconcile_published_blobs_at(&AllowBlobDeletion, first_seen + chrono::Duration::hours(1))
        .await
        .expect("grace period still blocks collection");
    assert_eq!(report.pending_grace, 1);
    assert_eq!(report.deleted, 0);

    // Simulate an admission that committed after the inventory snapshot
    // but before the final claim. The claim/revoke transaction must see
    // the new live reference and preserve its bytes.
    store.insert_reference_without_fence(&digest);
    let report = reconciler
        .reconcile_published_blobs_at(&AllowBlobDeletion, grace_ends)
        .await
        .expect("final recheck sees new reference");
    assert_eq!(report.referenced, 1);
    assert_eq!(report.revoked, 1);
    assert_eq!(report.deleted, 0);
    assert!(
        reconciler
            .blobs
            .get_verified(&digest)
            .await
            .expect("referenced blob remains")
            == payload
    );

    store.remove_reference(&digest);
    let report = reconciler
        .reconcile_published_blobs_at(&AllowBlobDeletion, grace_ends)
        .await
        .expect("remark unreferenced blob");
    assert_eq!(report.newly_marked, 1);
    assert_eq!(report.deleted, 0);

    let second_grace_ends =
        grace_ends + chrono::Duration::seconds(ARTIFACT_BLOB_GC_GRACE_PERIOD_SECONDS);
    let report = reconciler
        .reconcile_published_blobs_at(&AllowBlobDeletion, second_grace_ends)
        .await
        .expect("claim and delete after second grace period");
    assert_eq!(report.deleted, 1);
    assert!(matches!(
        reconciler.blobs.get_verified(&digest).await,
        Err(ModuleInstallationError::BlobNotFound(_))
    ));
}

#[tokio::test]
async fn publication_reservation_blocks_blob_gc_until_it_is_released() {
    let blobs = InMemoryArtifactBlobStore::default();
    let payload = b"reserved admitted payload";
    let digest = sha256_digest(payload);
    let staged = blobs
        .stage(
            &digest,
            crate::MODULE_ARTIFACT_RHAI_SOURCE_MEDIA_TYPE,
            payload,
        )
        .await
        .expect("stage blob");
    blobs.publish(&staged).await.expect("publish blob");
    let store = RecoveryStore::default();
    let reconciler = ArtifactAdmissionReconciler::new(blobs, store.clone());
    let first_seen = DateTime::parse_from_rfc3339("2026-10-25T12:00:00Z")
        .expect("fixed time")
        .with_timezone(&Utc);
    let grace_ends = first_seen + chrono::Duration::seconds(ARTIFACT_BLOB_GC_GRACE_PERIOD_SECONDS);

    let report = reconciler
        .reconcile_published_blobs_at(&AllowBlobDeletion, first_seen)
        .await
        .expect("mark reserved blob candidate");
    assert_eq!(report.newly_marked, 1);

    store
        .reserve_blob_publication(&staged, grace_ends)
        .await
        .expect("reserve publication");
    let report = reconciler
        .reconcile_published_blobs_at(&AllowBlobDeletion, grace_ends)
        .await
        .expect("live reservation blocks claim");
    assert_eq!(report.referenced, 1);
    assert_eq!(report.deleted, 0);
    assert_eq!(
        reconciler
            .blobs
            .get_verified(&digest)
            .await
            .expect("reserved blob remains"),
        payload
    );

    assert!(
        store
            .release_blob_publication_reservation(&staged)
            .await
            .expect("release publication reservation")
    );
    let report = reconciler
        .reconcile_published_blobs_at(&AllowBlobDeletion, grace_ends)
        .await
        .expect("released reservation allows claim");
    assert_eq!(report.deleted, 1);
}

#[tokio::test]
async fn retention_snapshot_requires_an_explicit_eligible_rule_for_deletion() {
    let now = Utc::now();
    let digest = sha256_digest(b"retained artifact payload");
    let policy = SnapshotArtifactBlobRetentionPolicy::new(now, HashMap::new());

    assert!(
        !policy
            .may_delete(&digest)
            .await
            .expect("missing retention rule fails closed")
    );

    let policy = SnapshotArtifactBlobRetentionPolicy::new(
        now,
        HashMap::from([(
            digest.clone(),
            ArtifactBlobRetentionRule {
                retain_until: now,
                legal_hold: false,
                rollback_protected: false,
                audit_retained: false,
            },
        )]),
    );

    assert!(
        policy
            .may_delete(&digest)
            .await
            .expect("expired unprotected rule allows deletion")
    );
}

#[tokio::test]
async fn digest_pinned_package_installs_without_changing_server_source() {
    let package = package(ArtifactPayloadKind::Rhai);
    let reference = package.reference.clone();
    let store = CapturingStore::default();
    let installed_at = DateTime::parse_from_rfc3339("2026-07-20T12:00:00Z")
        .expect("fixed time")
        .with_timezone(&Utc);
    let installation_id =
        Uuid::parse_str("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa").expect("fixed UUID");
    let installer = ModuleInstaller::new(
        FixtureRegistry(package),
        store.clone(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        AllowArtifactPermissionRegistrar,
    )
    .with_infrastructure(ControlPlaneInfrastructure::new(
        Arc::new(FixedClock(installed_at.to_owned())),
        Arc::new(FixedId(installation_id)),
    ));

    let admission = installer
        .admit(admission_command(
            reference,
            ModuleInstallationScope::Platform,
        ))
        .await
        .expect("admission");
    assert!(admission.created);
    let installed = store.0.lock().expect("store lock")[0].clone();

    assert_eq!(admission.installation_id, installation_id);
    assert_eq!(installed.installed_at, installed_at);
    assert_eq!(installed.release.slug, "sample_module");
    assert_eq!(installed.descriptor.payload_kind, ArtifactPayloadKind::Rhai);
}

#[tokio::test]
async fn admission_rejects_a_transitive_selection_of_its_own_root() {
    let mut package = package(ArtifactPayloadKind::Rhai);
    let root = package.descriptor.release_ref();
    let manifest = package.reference.digest.clone();
    package
        .descriptor
        .dependencies
        .push(crate::ModuleDependencyConstraint {
            slug: "dependency".into(),
            version_requirement: "*".into(),
        });
    let mut command =
        admission_command(package.reference.clone(), ModuleInstallationScope::Platform);
    command.dependency_lock = ModuleDependencyLockGraph::create(
        1,
        vec![
            crate::ModuleDependencyLockNode {
                slug: "dependency".into(),
                version: "1.0.0".into(),
                payload_digest: root.digest.clone(),
                manifest_digest: manifest.clone(),
                dependencies: vec![root.slug.clone()],
            },
            crate::ModuleDependencyLockNode {
                slug: root.slug,
                version: root.version,
                payload_digest: root.digest,
                manifest_digest: manifest,
                dependencies: vec![],
            },
        ],
    )
    .expect("standalone graph is acyclic");
    command.dependency_review_digest = Some(format!("sha256:{}", "a".repeat(64)));
    let store = CapturingStore::default();
    let installer = ModuleInstaller::new(
        FixtureRegistry(package),
        store.clone(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        AllowArtifactPermissionRegistrar,
    );

    assert!(matches!(
        installer.admit(command).await,
        Err(ModuleInstallationError::DependencyLock(message))
            if message.contains("root artifact")
    ));
    assert!(store.0.lock().expect("store lock").is_empty());
}

#[tokio::test]
async fn admission_registers_only_descriptor_permissions_without_role_grants() {
    let mut package = package(ArtifactPayloadKind::Rhai);
    package.descriptor.permissions = vec![crate::ArtifactPermissionDescriptor {
        key: "sample_module.events.handle".to_string(),
        localizations: vec![rustok_api::ArtifactPermissionLocalization {
            locale: "en".to_string(),
            label: "Handle events".to_string(),
            description: "Allows handling admitted sample events".to_string(),
        }],
    }];
    let reference = package.reference.clone();
    let registrar = RecordingArtifactPermissionRegistrar::default();
    let installer = ModuleInstaller::new(
        FixtureRegistry(package),
        CapturingStore::default(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        registrar.clone(),
    );

    let result = installer
        .admit(admission_command(
            reference,
            ModuleInstallationScope::Tenant {
                tenant_id: Uuid::new_v4(),
            },
        ))
        .await
        .expect("admission");
    let admissions = registrar.admissions.lock().expect("registrar lock");
    assert_eq!(admissions.len(), 1);
    assert_eq!(admissions[0].module_slug, "sample_module");
    assert_eq!(admissions[0].permissions.len(), 1);
    assert_eq!(
        admissions[0].permissions[0].key,
        "sample_module.events.handle"
    );
    let projections = registrar.projections.lock().expect("registrar lock");
    assert_eq!(projections.len(), 1);
    assert_eq!(projections[0].installation_id, result.installation_id);
}

#[tokio::test]
async fn empty_descriptor_still_registers_complete_release_vocabulary() {
    let package = package(ArtifactPayloadKind::Rhai);
    assert!(package.descriptor.permissions.is_empty());
    let reference = package.reference.clone();
    let registrar = RecordingArtifactPermissionRegistrar::default();
    let installer = ModuleInstaller::new(
        FixtureRegistry(package),
        CapturingStore::default(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        registrar.clone(),
    );
    let result = installer
        .admit(admission_command(
            reference,
            ModuleInstallationScope::Platform,
        ))
        .await
        .unwrap();
    assert_eq!(
        result.permission_registration,
        ArtifactPermissionRegistrationStatus::Registered
    );
    let admissions = registrar.admissions.lock().unwrap();
    assert_eq!(admissions.len(), 1);
    assert!(admissions[0].permissions.is_empty());
    let projections = registrar.projections.lock().unwrap();
    assert_eq!(projections.len(), 1);
    assert_eq!(projections[0].installation_id, result.installation_id);
}

#[tokio::test]
async fn static_promotion_is_not_a_runtime_install_path() {
    let package = package(ArtifactPayloadKind::StaticPromoted);
    let reference = package.reference.clone();
    let installer = ModuleInstaller::new(
        FixtureRegistry(package),
        CapturingStore::default(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        AllowArtifactPermissionRegistrar,
    );

    assert!(matches!(
        installer
            .admit(admission_command(
                reference,
                ModuleInstallationScope::Platform,
            ))
            .await,
        Err(ModuleInstallationError::StaticPromotionRequired)
    ));
}

#[tokio::test]
async fn admission_removes_temporary_payload_on_early_rejection() {
    let mut package = package(ArtifactPayloadKind::StaticPromoted);
    let ArtifactPayloadSource::Bytes(payload) = package.payload.clone() else {
        panic!("fixture uses an in-memory payload");
    };
    let path =
        std::env::temp_dir().join(format!("rustok-admission-payload-{}.tmp", Uuid::new_v4()));
    std::fs::write(&path, payload).expect("temporary payload fixture");
    package.payload = ArtifactPayloadSource::TemporaryFile(path.clone());
    let reference = package.reference.clone();
    let installer = ModuleInstaller::new(
        FixtureRegistry(package),
        CapturingStore::default(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        AllowArtifactPermissionRegistrar,
    );

    assert!(matches!(
        installer
            .admit(admission_command(
                reference,
                ModuleInstallationScope::Platform,
            ))
            .await,
        Err(ModuleInstallationError::StaticPromotionRequired)
    ));
    assert!(
        !path.exists(),
        "temporary payload must be removed on every exit"
    );
}

#[tokio::test]
async fn admission_cancellation_during_verification_removes_temporary_payload() {
    #[derive(Default)]
    struct PendingVerifier(tokio::sync::Notify);
    #[async_trait]
    impl TrustVerifier for PendingVerifier {
        async fn verify(
            &self,
            _request: TrustVerificationRequest,
        ) -> Result<TrustVerificationDecision, TrustVerificationError> {
            self.0.notify_one();
            std::future::pending().await
        }
    }
    let mut package = package(ArtifactPayloadKind::Rhai);
    let ArtifactPayloadSource::Bytes(payload) = package.payload.clone() else {
        panic!("fixture uses in-memory payload")
    };
    let path =
        std::env::temp_dir().join(format!("rustok-cancelled-admission-{}.tmp", Uuid::new_v4()));
    std::fs::write(&path, payload).unwrap();
    package.payload = ArtifactPayloadSource::TemporaryFile(path.clone());
    let reference = package.reference.clone();
    let verifier = Arc::new(PendingVerifier::default());
    let installer = ModuleInstaller::new(
        FixtureRegistry(package),
        CapturingStore::default(),
        InMemoryArtifactBlobStore::default(),
        verifier.clone(),
        trust_policy(),
        AllowArtifactPermissionRegistrar,
    );
    let mut admission = Box::pin(installer.admit(admission_command(
        reference,
        ModuleInstallationScope::Platform,
    )));
    tokio::select! {
        result = &mut admission => panic!("expected pending verification: {result:?}"),
        signal = tokio::time::timeout(std::time::Duration::from_secs(5), verifier.0.notified()) => signal.unwrap(),
    }
    assert!(path.exists(), "staging retained during verification");
    drop(admission);
    assert!(
        !path.exists(),
        "cancelled admission owns and removes its local staging"
    );
}

#[test]
fn artifact_reference_rejects_ambiguous_registry_authorities_before_broker_io() {
    let package = package(ArtifactPayloadKind::Rhai);
    for host in [
        "user@registry.example",
        "registry.example?query",
        "registry.example#fragment",
        "registry.example\\child",
        "reg%69stry.example",
        "registry.example:invalid",
        "registry.example\u{007f}",
    ] {
        let mut reference = package.reference.clone();
        reference.registry = host.into();
        assert!(
            reference.validate().is_err(),
            "malformed registry authority {host:?}"
        );
    }
    let mut reference = package.reference;
    reference.registry = "registry.example:8443".into();
    assert!(reference.validate().is_ok());
}

#[tokio::test]
async fn admission_rejects_payload_larger_than_the_configured_limit() {
    let package = package(ArtifactPayloadKind::Rhai);
    let reference = package.reference.clone();
    let installer = ModuleInstaller::new(
        FixtureRegistry(package),
        CapturingStore::default(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        AllowArtifactPermissionRegistrar,
    )
    .with_admission_limits(ArtifactAdmissionLimits {
        max_descriptor_bytes: 1024,
        max_payload_bytes: 1,
    });

    assert!(matches!(
        installer
            .admit(admission_command(
                reference,
                ModuleInstallationScope::Platform,
            ))
            .await,
        Err(ModuleInstallationError::ArtifactTooLarge {
            kind: "payload",
            ..
        })
    ));
}

#[tokio::test]
async fn installation_only_builds_requests_for_declared_capabilities() {
    let package = package(ArtifactPayloadKind::Rhai);
    let reference = package.reference.clone();
    let ArtifactPayloadSource::Bytes(payload) = package.payload.clone() else {
        panic!("fixture uses an in-memory payload")
    };
    let scope = ModuleInstallationScope::Tenant {
        tenant_id: Uuid::new_v4(),
    };
    let store = CapturingStore::default();
    let installer = ModuleInstaller::new(
        FixtureRegistry(package),
        store.clone(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        AllowArtifactPermissionRegistrar,
    );
    let admission = installer
        .admit(admission_command(reference, scope.clone()))
        .await
        .expect("admission");
    assert!(admission.created);
    let installed = store.0.lock().expect("store lock")[0].clone();

    let request = installed
        .sandbox_request(
            payload,
            SandboxContext::new(ExecutionPhase::Event),
            json!({ "topic": "module.installed", "payload": { "value": 42 } }),
            SandboxPolicy {
                grants: vec![CapabilityGrant {
                    name: CapabilityName::new("platform.events").expect("capability"),
                    constraints: json!({
                        "topics": ["module.installed"],
                        "operations": ["publish"]
                    }),
                }],
                ..Default::default()
            },
        )
        .expect("request");

    assert!(matches!(
        request.subject,
        SandboxSubject::ModuleArtifact { installation_id, .. }
            if installation_id == installed.installation_id
    ));
    assert_eq!(
        request.payload.executor,
        rustok_sandbox::SandboxExecutorKind::Rhai
    );
    assert_eq!(
        RhaiBindingInput::decode(request.input)
            .expect("versioned Rhai input")
            .input,
        json!({ "topic": "module.installed", "payload": { "value": 42 } })
    );
    assert_eq!(installed.scope, scope);
}

#[tokio::test]
async fn admission_replay_heals_pending_permission_registration_without_registry() {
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

    let mut package = package(ArtifactPayloadKind::Rhai);
    package.descriptor.permissions = vec![crate::ArtifactPermissionDescriptor {
        key: "sample_module.events.handle".to_string(),
        localizations: vec![rustok_api::ArtifactPermissionLocalization {
            locale: "en".to_string(),
            label: "Handle events".to_string(),
            description: "Allows handling admitted sample events".to_string(),
        }],
    }];
    let reference = package.reference.clone();
    let tenant_id = Uuid::new_v4();
    let command = admission_command(reference, ModuleInstallationScope::Tenant { tenant_id });
    let store = SeaOrmArtifactInstallationStore::new(database.clone());

    let first = ModuleInstaller::new(
        FixtureRegistry(package),
        store.clone(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        UnavailableArtifactPermissionRegistrar,
    )
    .admit(command.clone())
    .await
    .expect("admission remains acknowledged when permission projection is pending");
    assert!(first.created);
    assert_eq!(
        first.permission_registration,
        ArtifactPermissionRegistrationStatus::Pending
    );

    let activation = ArtifactActivationRequest {
        installation_id: first.installation_id,
        scope: ModuleInstallationScope::Tenant { tenant_id },
        expected_revision: 1,
        context: lifecycle_context(Some(tenant_id)),
        reason: "activate only after permission registration".into(),
    };
    assert!(matches!(
        store.activate_artifact(activation.clone()).await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(reason))
            if reason == "serving target requires completed artifact permission registration"
    ));
    let registrar = RecordingArtifactPermissionRegistrar::default();
    // A pending registration replay cannot use a structurally valid but
    // identity-inconsistent descriptor to register permissions at RBAC.
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_artifact_installations SET version = ?1 WHERE installation_id = ?2",
            vec!["9.0.0".into(), first.installation_id.to_string().into()],
        ))
        .await
        .unwrap();
    assert!(matches!(
        ModuleInstaller::new(
            UnavailableRegistry,
            store.clone(),
            InMemoryArtifactBlobStore::default(),
            trust_verifier(),
            trust_policy(),
            registrar.clone(),
        )
        .admit(command.clone())
        .await,
        Err(ModuleInstallationError::Store(reason))
            if reason.contains("stored admitted artifact descriptor does not match")
    ));
    assert!(registrar.admissions.lock().unwrap().is_empty());
    assert!(registrar.projections.lock().unwrap().is_empty());
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_artifact_installations SET version = ?1 WHERE installation_id = ?2",
            vec!["1.0.0".into(), first.installation_id.to_string().into()],
        ))
        .await
        .unwrap();
    let replayed = ModuleInstaller::new(
        UnavailableRegistry,
        store.clone(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        registrar.clone(),
    )
    .admit(command.clone())
    .await
    .expect("registry-free replay completes pending permission registration");
    assert!(!replayed.created);
    assert_eq!(replayed.installation_id, first.installation_id);
    assert_eq!(
        replayed.permission_registration,
        ArtifactPermissionRegistrationStatus::Registered
    );
    assert_eq!(
        registrar.admissions.lock().expect("registrar lock").len(),
        1
    );
    assert_eq!(
        registrar.projections.lock().expect("registrar lock").len(),
        1
    );

    store
        .activate_artifact(activation)
        .await
        .expect("registered artifact activates");
    let replayed_again = ModuleInstaller::new(
        UnavailableRegistry,
        store,
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        UnavailableArtifactPermissionRegistrar,
    )
    .admit(command)
    .await
    .expect("completed permission registration does not need the registrar again");
    assert_eq!(
        replayed_again.permission_registration,
        ArtifactPermissionRegistrationStatus::Registered
    );
}

#[tokio::test]
async fn concurrent_admission_replay_rejects_a_conflicting_fetched_descriptor() {
    struct SynchronizedRegistry {
        package: ModuleArtifactPackage,
        ready: Arc<tokio::sync::Barrier>,
    }
    #[async_trait]
    impl ArtifactRegistry for SynchronizedRegistry {
        async fn fetch(
            &self,
            _reference: &OciArtifactReference,
            _limits: ArtifactAdmissionLimits,
        ) -> Result<ModuleArtifactPackage, ModuleInstallationError> {
            self.ready.wait().await;
            Ok(self.package.clone())
        }
    }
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
    // Model two inconsistent responses from a registry adapter to the same
    // pinned reference. The immutable payload is unchanged, but the metadata
    // must never be substituted for the winner's committed descriptor.
    let mut second_package = first_package.clone();
    second_package.descriptor.version = "2.0.0".into();
    let command = admission_command(
        first_package.reference.clone(),
        ModuleInstallationScope::Platform,
    );
    let ready = Arc::new(tokio::sync::Barrier::new(2));
    let registrar = RecordingArtifactPermissionRegistrar::default();
    let first = ModuleInstaller::new(
        SynchronizedRegistry {
            package: first_package,
            ready: ready.clone(),
        },
        store.clone(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        registrar.clone(),
    );
    let second = ModuleInstaller::new(
        SynchronizedRegistry {
            package: second_package,
            ready,
        },
        store,
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        registrar.clone(),
    );
    let (left, right) = tokio::join!(first.admit(command.clone()), second.admit(command));
    let (accepted, rejected) = match (left, right) {
        (Ok(result), Err(error)) | (Err(error), Ok(result)) => (result, error),
        other => panic!("expected one accepted admission and one conflict, got {other:?}"),
    };
    assert!(accepted.created);
    assert!(matches!(
        rejected,
        ModuleInstallationError::AdmissionRevisionConflict(reason)
            if reason.contains("concurrent admission replay does not match")
    ));
    assert_eq!(registrar.admissions.lock().unwrap().len(), 1);
    assert_eq!(registrar.projections.lock().unwrap().len(), 1);
    let receipts = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS count FROM module_artifact_admission_commands",
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(receipts.try_get::<i64>("", "count").unwrap(), 1);
}

#[tokio::test]
async fn m4_admission_denies_blank_signer_and_zero_policy_revision() {
    struct BlankSigner;
    #[async_trait]
    impl TrustVerifier for BlankSigner {
        async fn verify(
            &self,
            request: TrustVerificationRequest,
        ) -> Result<TrustVerificationDecision, TrustVerificationError> {
            let mut decision = AllowTrustVerifier.verify(request).await?;
            decision.signer_identity = " ".into();
            Ok(decision)
        }
    }
    let item = package(ArtifactPayloadKind::Rhai);
    let store = CapturingStore::default();
    let command = admission_command(item.reference.clone(), ModuleInstallationScope::Platform);
    let denied = ModuleInstaller::new(
        FixtureRegistry(item.clone()),
        store.clone(),
        InMemoryArtifactBlobStore::default(),
        Arc::new(BlankSigner),
        trust_policy(),
        AllowArtifactPermissionRegistrar,
    )
    .admit(command.clone())
    .await;
    assert!(matches!(
        denied,
        Err(ModuleInstallationError::VerificationMismatch(_))
    ));
    let denied = ModuleInstaller::new(
        FixtureRegistry(item),
        store.clone(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        TrustPolicyRevision {
            trust_policy_revision: 0,
            ..trust_policy()
        },
        AllowArtifactPermissionRegistrar,
    )
    .admit(command)
    .await;
    assert!(matches!(
        denied,
        Err(ModuleInstallationError::VerificationMismatch(_))
    ));
    assert!(store.0.lock().expect("store lock").is_empty());
}
