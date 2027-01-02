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
async fn serving_closure_fences_corequisite_security_and_selection() {
    use crate::policy::{
        ModuleEffectivePolicyInstallationFact, ModuleEffectivePolicyQuery,
        ModuleEffectivePolicyRuntimeInput,
    };

    let db = Database::connect("sqlite::memory:").await.unwrap();
    db.execute_unprepared("CREATE TABLE tenants (id TEXT PRIMARY KEY NOT NULL); CREATE VIEW tenant_identity_keys AS SELECT id FROM tenants")
        .await.unwrap();
    rustok_outbox::SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    install_admission_platform_fixture(&db)
        .await
        .expect("platform composition fixture");
    for migration in crate::ModulesModule.migrations() {
        migration.up(&SchemaManager::new(&db)).await.unwrap();
    }
    let tenant_id = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO tenants (id) VALUES (?1)",
        vec![tenant_id.to_string().into()],
    ))
    .await
    .unwrap();

    let store = SeaOrmArtifactInstallationStore::new(db.clone());
    let mut selected = BTreeMap::new();
    let mut catalog = crate::ModuleDefinitionCatalog::default();
    let mut inputs = Vec::new();
    // Root sorts after its co-requisite; insertion/traversal order must
    // not determine the order of the transaction's selection locks.
    for (slug, marker) in [("z_root", 'a'), ("a_provider", 'b')] {
        let mut package = package(ArtifactPayloadKind::Rhai);
        package.reference.repository = format!("modules/{slug}");
        package.reference.digest = format!("sha256:{}", marker.to_string().repeat(64));
        package.descriptor.slug = slug.to_string();
        // The runtime release selector uses the descriptor's payload digest,
        // not the OCI manifest reference used for registry admission.
        let release = package.descriptor.release_ref();
        let mut command =
            admission_command(package.reference.clone(), ModuleInstallationScope::Platform);
        command.sandbox_policy.grants = vec![CapabilityGrant {
            name: CapabilityName::new("platform.events").unwrap(),
            constraints: json!({}),
        }];
        let installation = ModuleInstaller::new(
            FixtureRegistry(package),
            store.clone(),
            InMemoryArtifactBlobStore::default(),
            trust_verifier(),
            trust_policy(),
            AllowArtifactPermissionRegistrar,
        )
        .admit(command)
        .await
        .unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_artifact_admissions SET status = 'active' WHERE installation_id = ?1",
            vec![installation.installation_id.to_string().into()],
        ))
        .await
        .unwrap();
        let item = crate::ArtifactInstallationResolver::resolve(&store, &release, tenant_id)
            .await
            .unwrap();
        catalog
            .insert(crate::ModuleDefinition::from_artifact_descriptor(
                &item.descriptor,
            ))
            .unwrap();
        inputs.push(ModuleEffectivePolicyRuntimeInput {
            module_slug: slug.to_string(),
            installation: Some(ModuleEffectivePolicyInstallationFact {
                installation_id: item.installation_id,
                scope: item.scope.clone(),
                release_digest: item.release.digest.clone(),
                payload_kind: item.descriptor.payload_kind,
                dependency_graph_revision: item.dependency_lock.graph_revision,
                dependency_graph_digest: item.dependency_lock.graph_digest.clone(),
                capability_grant_revision: item.capability_grant_revision,
            }),
            capability_policy_revision: Some(item.capability_grant_revision),
            executor_available: true,
            security: Some(crate::ModuleArtifactSecuritySnapshot {
                release: item.release.clone(),
                revision: 0,
                status: crate::ModuleArtifactSecurityStatus::Clear,
                registry_status: crate::ModuleArtifactRegistryReleaseStatus::Unlisted,
                policy_revision: None,
                reason_code: None,
                reason_detail: None,
            }),
        });
        selected.insert(slug.to_string(), item);
    }
    catalog
        .insert(crate::ModuleDefinition {
            slug: "native_provider".into(),
            version: "1.0.0".into(),
            kind: crate::ModuleDefinitionKind::Optional,
            source: crate::ModuleDefinitionSource::PlatformNative {
                distribution_version: "1.0.0".into(),
            },
            dependencies: vec![],
            permissions: vec![],
            settings_schema_digest: None,
            schema_documents: vec![],
            bindings: vec![],
            ui: vec![],
            capabilities: vec![],
        })
        .unwrap();
    let policy = ModuleEffectivePolicyQuery::new(
        &catalog,
        [
            "z_root".to_string(),
            "a_provider".to_string(),
            "native_provider".to_string(),
        ],
        [],
        inputs,
    )
    .with_corequisites([
        crate::ModuleEffectivePolicyCoRequisite {
            module_slug: "z_root".to_string(),
            required_module_slug: "a_provider".to_string(),
            version_requirement: "^1.0".to_string(),
        },
        crate::ModuleEffectivePolicyCoRequisite {
            module_slug: "a_provider".into(),
            required_module_slug: "native_provider".into(),
            version_requirement: "^1.0".into(),
        },
    ])
    .execute()
    .unwrap();
    let root = &selected["z_root"];
    let provider = &selected["a_provider"];
    let closure = crate::ArtifactServingClosure::from_policy_selection(
        &db, tenant_id, root, &policy, &selected,
    )
    .await
    .unwrap();
    assert_eq!(closure.root_security_revision(root), Some(0));
    let mut missing = selected.clone();
    missing.remove("a_provider");
    assert!(
        crate::ArtifactServingClosure::from_policy_selection(
            &db, tenant_id, root, &policy, &missing,
        )
        .await
        .is_err()
    );

    let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
    assert!(
        closure.require_current_on(&tx).await.is_err(),
        "selection-only closure must not authorize serving effects"
    );
    closure.require_selection_current_on(&tx).await.unwrap();
    tx.rollback().await.unwrap();

    // Inherited native intent is absent at admission. Exercise the
    // same owner aggregate/override primitives used by toggle commits.
    for (revision, enabled) in [(0, Some(false)), (1, None)] {
        let key = Uuid::new_v4();
        let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        acquire_artifact_activation_lock(
            &tx,
            &ModuleInstallationScope::Platform,
            "native_provider",
        )
        .await
        .unwrap();
        crate::StaticTenantLifecycleStore::claim(&tx, tenant_id, "native_provider", revision, key)
            .await
            .unwrap();
        crate::recovery::apply_tenant_override_enabled(&tx, tenant_id, "native_provider", enabled)
            .await
            .unwrap();
        crate::StaticTenantLifecycleStore::advance(
            &tx,
            tenant_id,
            "native_provider",
            revision,
            key,
        )
        .await
        .unwrap();
        crate::StaticTenantLifecycleStore::release(&tx, tenant_id, "native_provider", key)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        assert!(closure.require_selection_current_on(&tx).await.is_err());
        tx.rollback().await.unwrap();
        if enabled == Some(false) {
            assert!(
                crate::ArtifactServingClosure::from_policy_selection(
                    &db, tenant_id, root, &policy, &selected,
                )
                .await
                .is_err(),
                "stale policy must not authorize newly recorded override"
            );
        }
    }
    // Clearing the override restores inherited intent, but not the
    // old revision. A new lease may use the restored native module.
    let closure = crate::ArtifactServingClosure::from_policy_selection(
        &db, tenant_id, root, &policy, &selected,
    )
    .await
    .unwrap();
    let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
    closure.require_selection_current_on(&tx).await.unwrap();
    tx.rollback().await.unwrap();

    // The root remains active while its co-requisite is quarantined.
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO module_artifact_security_states (module_slug, module_version, payload_digest, revision, status, policy_revision, reason_code, reason_detail, changed_by, changed_at) VALUES (?1, ?2, ?3, 1, 'quarantined', 'test', 'test', 'test', ?4, CURRENT_TIMESTAMP)",
        vec![provider.release.slug.clone().into(), provider.release.version.clone().into(),
            provider.release.digest.clone().into(), Uuid::new_v4().to_string().into()],
    )).await.unwrap();
    let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
    assert!(closure.require_selection_current_on(&tx).await.is_err());
    tx.rollback().await.unwrap();

    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "UPDATE module_artifact_security_states SET status = 'clear', revision = 2 WHERE module_slug = ?1",
        vec![provider.release.slug.clone().into()],
    )).await.unwrap();
    let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
    assert!(
        closure.require_selection_current_on(&tx).await.is_err(),
        "security ABA must not revive the lease"
    );
    tx.rollback().await.unwrap();

    // Refresh the policy evidence for a new lease, then invalidate its
    // exact dependency selection without changing the root.
    let mut inputs = Vec::new();
    for item in selected.values() {
        let security = crate::SeaOrmModuleArtifactSecurityResolver::new(db.clone())
            .resolve(&item.release)
            .await
            .unwrap();
        inputs.push(ModuleEffectivePolicyRuntimeInput {
            module_slug: item.release.slug.clone(),
            installation: Some(ModuleEffectivePolicyInstallationFact {
                installation_id: item.installation_id,
                scope: item.scope.clone(),
                release_digest: item.release.digest.clone(),
                payload_kind: item.descriptor.payload_kind,
                dependency_graph_revision: item.dependency_lock.graph_revision,
                dependency_graph_digest: item.dependency_lock.graph_digest.clone(),
                capability_grant_revision: item.capability_grant_revision,
            }),
            capability_policy_revision: Some(item.capability_grant_revision),
            executor_available: true,
            security: Some(security),
        });
    }
    let policy = ModuleEffectivePolicyQuery::new(
        &catalog,
        [
            "z_root".to_string(),
            "a_provider".to_string(),
            "native_provider".to_string(),
        ],
        [],
        inputs,
    )
    .with_corequisites([
        crate::ModuleEffectivePolicyCoRequisite {
            module_slug: "z_root".to_string(),
            required_module_slug: "a_provider".to_string(),
            version_requirement: "^1.0".to_string(),
        },
        crate::ModuleEffectivePolicyCoRequisite {
            module_slug: "a_provider".into(),
            required_module_slug: "native_provider".into(),
            version_requirement: "^1.0".into(),
        },
    ])
    .execute()
    .unwrap();
    let refreshed = crate::ArtifactServingClosure::from_policy_selection(
        &db, tenant_id, root, &policy, &selected,
    )
    .await
    .unwrap();
    let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
    refreshed.require_selection_current_on(&tx).await.unwrap();
    tx.rollback().await.unwrap();
    // Real lifecycle owner writes: the exact installation and clear
    // security revision return to the original values after re-enable.
    let before_generation =
        ArtifactSelectionGeneration::capture(&db, tenant_id, &provider.release.slug)
            .await
            .unwrap();
    let other_tenant = Uuid::new_v4();
    let other_generation =
        ArtifactSelectionGeneration::capture(&db, other_tenant, &provider.release.slug)
            .await
            .unwrap();
    let disable = ArtifactTenantDisableRequest {
        installation_id: provider.installation_id,
        tenant_id,
        expected_revision: 1,
        context: lifecycle_context(Some(tenant_id)),
        reason: "generation regression".into(),
    };
    let disabled = store
        .disable_artifact_for_tenant(disable.clone())
        .await
        .unwrap();
    let after_disable =
        ArtifactSelectionGeneration::capture(&db, tenant_id, &provider.release.slug)
            .await
            .unwrap();
    assert_ne!(before_generation, after_disable);
    assert_eq!(
        store.disable_artifact_for_tenant(disable).await.unwrap(),
        disabled
    );
    assert!(
        after_disable.is_current(&db).await.unwrap(),
        "receipt replay must not advance generation"
    );
    store
        .enable_artifact_for_tenant(ArtifactTenantEnableRequest {
            installation_id: provider.installation_id,
            tenant_id,
            expected_revision: disabled.revision,
            context: lifecycle_context(Some(tenant_id)),
            reason: "generation regression".into(),
        })
        .await
        .unwrap();
    assert!(
        other_generation.is_current(&db).await.unwrap(),
        "tenant mutation must not invalidate another tenant"
    );
    let restored =
        crate::ArtifactInstallationResolver::resolve(&store, &provider.release, tenant_id)
            .await
            .unwrap();
    assert_eq!(&restored, provider);
    let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
    assert!(
        refreshed.require_selection_current_on(&tx).await.is_err(),
        "disable/enable ABA must not revive a lease"
    );
    tx.rollback().await.unwrap();

    let renewed = crate::ArtifactServingClosure::from_policy_selection(
        &db, tenant_id, root, &policy, &selected,
    )
    .await
    .unwrap();
    let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
    renewed.require_selection_current_on(&tx).await.unwrap();
    tx.rollback().await.unwrap();

    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "UPDATE module_artifact_admissions SET status = 'inactive' WHERE installation_id = ?1",
        vec![provider.installation_id.to_string().into()],
    ))
    .await
    .unwrap();
    let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
    assert!(renewed.require_selection_current_on(&tx).await.is_err());
    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn active_resolution_selects_scope_before_release_and_rejects_ambiguity() {
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("database");
    database.execute_unprepared("CREATE TABLE tenants (id TEXT PRIMARY KEY NOT NULL); CREATE VIEW tenant_identity_keys AS SELECT id FROM tenants")
        .await.expect("tenant identity fixture");
    rustok_outbox::SysEventsMigration
        .up(&SchemaManager::new(&database))
        .await
        .expect("outbox migration");
    install_admission_platform_fixture(&database)
        .await
        .expect("platform composition fixture");
    for migration in crate::ModulesModule.migrations() {
        migration
            .up(&SchemaManager::new(&database))
            .await
            .expect("migration");
    }
    let store = SeaOrmArtifactInstallationStore::new(database.clone());
    let tenant_id = Uuid::new_v4();
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO tenants (id) VALUES (?1)",
            vec![tenant_id.to_string().into()],
        ))
        .await
        .expect("tenant fixture");
    let platform_package = package(ArtifactPayloadKind::Rhai);
    let mut tenant_package = platform_package.clone();
    tenant_package.reference.digest = format!("sha256:{}", "7".repeat(64));
    tenant_package.descriptor.version = "2.0.0".to_string();
    let mut duplicate_package = platform_package.clone();
    duplicate_package.reference.digest = format!("sha256:{}", "8".repeat(64));
    duplicate_package.descriptor.version = "3.0.0".to_string();
    let platform_release = platform_package.descriptor.release_ref();
    let tenant_release = tenant_package.descriptor.release_ref();
    let duplicate_release = duplicate_package.descriptor.release_ref();
    let mut installations = Vec::new();
    for (package, scope) in [
        (platform_package, ModuleInstallationScope::Platform),
        (
            tenant_package,
            ModuleInstallationScope::Tenant { tenant_id },
        ),
        (duplicate_package, ModuleInstallationScope::Platform),
    ] {
        let reference = package.reference.clone();
        let mut command = admission_command(reference.clone(), scope);
        command.sandbox_policy.grants = vec![CapabilityGrant {
            name: CapabilityName::new("platform.events").expect("capability"),
            constraints: json!({}),
        }];
        let installation = ModuleInstaller::new(
            FixtureRegistry(package),
            store.clone(),
            InMemoryArtifactBlobStore::default(),
            trust_verifier(),
            trust_policy(),
            AllowArtifactPermissionRegistrar,
        )
        .admit(command)
        .await
        .expect("admit fixture");
        installations.push(installation);
    }
    let update_status = |installation_id: Uuid, status: &str| {
        Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_artifact_admissions SET status = ?1 WHERE installation_id = ?2",
            vec![
                status.to_string().into(),
                installation_id.to_string().into(),
            ],
        )
    };
    for installation in &installations[..2] {
        database
            .execute_raw(update_status(installation.installation_id, "active"))
            .await
            .expect("activate fixture");
    }
    assert!(matches!(
        crate::ArtifactInstallationResolver::resolve(&store, &platform_release, tenant_id).await,
        Err(ArtifactInstallationResolveError::NotActiveSelection)
    ));
    assert!(matches!(
        crate::ArtifactInstallationResolver::resolve_exact(
            &store,
            installations[0].installation_id,
            &platform_release,
            tenant_id,
        )
        .await,
        Err(ArtifactInstallationResolveError::NotActiveSelection)
    ));
    let selected = crate::ArtifactInstallationResolver::resolve(&store, &tenant_release, tenant_id)
        .await
        .expect("tenant release selected");
    assert_eq!(selected.installation_id, installations[1].installation_id);

    let capability = CapabilityName::new("platform.events").expect("capability");
    let tx = crate::backend::begin_fenced_transaction(&database)
        .await
        .unwrap();
    assert!(
        crate::lock_granted_artifact_capability_on(&tx, &selected, tenant_id, &capability,)
            .await
            .is_ok()
    );
    tx.rollback().await.unwrap();

    // The standalone dynamic owner gate must also deny quarantine, not
    // just the host-composed execution lease. A clearance permits fresh
    // eligibility, while the host's captured revision remains independent.
    let execution = crate::ArtifactCapabilityExecution {
        installation_id: selected.installation_id,
        tenant_id,
        slug: selected.release.slug.clone(),
        version: selected.release.version.clone(),
        digest: selected.release.digest.clone(),
    };
    assert!(
        crate::resolve_granted_artifact_capability(&database, &execution, &capability)
            .await
            .is_ok()
    );
    database.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO module_artifact_security_states (module_slug,module_version,payload_digest,revision,status,policy_revision,reason_code,reason_detail,changed_by) VALUES (?1,?2,?3,1,'quarantined','test','test','test',?4)",
        vec![execution.slug.clone().into(),execution.version.clone().into(),execution.digest.clone().into(),Uuid::new_v4().to_string().into()],
    )).await.unwrap();
    assert!(
        crate::resolve_granted_artifact_capability(&database, &execution, &capability)
            .await
            .is_err()
    );
    let tx = crate::backend::begin_fenced_transaction(&database)
        .await
        .unwrap();
    assert!(
        crate::lock_granted_artifact_capability_on(&tx, &selected, tenant_id, &capability)
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
    database.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
        "UPDATE module_artifact_security_states SET revision=2,status='clear' WHERE module_slug=?1 AND module_version=?2 AND payload_digest=?3",
        vec![execution.slug.clone().into(),execution.version.clone().into(),execution.digest.clone().into()],
    )).await.unwrap();
    assert!(
        crate::resolve_granted_artifact_capability(&database, &execution, &capability)
            .await
            .is_ok()
    );

    // An admitted but not necessarily active installation is consumed by
    // transition staging. Its admission payload must agree as well.
    assert!(
        store
            .load_admitted_installation_exact(selected.installation_id, &selected.scope)
            .await
            .is_ok()
    );
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_artifact_admissions SET payload_digest=?1 WHERE installation_id=?2",
            vec![
                format!("sha256:{}", "f".repeat(64)).into(),
                selected.installation_id.to_string().into(),
            ],
        ))
        .await
        .unwrap();
    assert!(matches!(
        store
            .load_admitted_installation_exact(selected.installation_id, &selected.scope)
            .await,
        Err(ArtifactInstallationResolveError::Invariant(_))
    ));
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_artifact_admissions SET payload_digest=?1 WHERE installation_id=?2",
            vec![
                selected.release.digest.clone().into(),
                selected.installation_id.to_string().into(),
            ],
        ))
        .await
        .unwrap();

    let mut stale_grant = selected.clone();
    stale_grant.capability_grant_revision += 1;
    let tx = crate::backend::begin_fenced_transaction(&database)
        .await
        .unwrap();
    assert!(
        crate::lock_granted_artifact_capability_on(&tx, &stale_grant, tenant_id, &capability,)
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();

    let mut stale_installation = selected.clone();
    stale_installation.installation_id = installations[0].installation_id;
    let tx = crate::backend::begin_fenced_transaction(&database)
        .await
        .unwrap();
    assert!(
        crate::lock_granted_artifact_capability_on(
            &tx,
            &stale_installation,
            tenant_id,
            &capability,
        )
        .await
        .is_err()
    );
    tx.rollback().await.unwrap();

    // A committed grant-revision change must invalidate the
    // original execution authority.
    database.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "UPDATE module_artifact_installations SET capability_grant_revision = capability_grant_revision + 1 WHERE installation_id = ?1",
        vec![selected.installation_id.to_string().into()],
    )).await.unwrap();
    let tx = crate::backend::begin_fenced_transaction(&database)
        .await
        .unwrap();
    assert!(
        crate::lock_granted_artifact_capability_on(&tx, &selected, tenant_id, &capability,)
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
    database.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "UPDATE module_artifact_installations SET capability_grant_revision = capability_grant_revision - 1 WHERE installation_id = ?1",
        vec![selected.installation_id.to_string().into()],
    )).await.unwrap();

    // A catalog built before a tenant override must not acquire a
    // lifecycle claim for the now-shadowed platform release.
    let definition = crate::ModuleDefinition::from_artifact_descriptor(&selected.descriptor);
    let mut stale = definition.clone();
    stale.version = platform_release.version.clone();
    stale.source = crate::ModuleDefinitionSource::Artifact {
        release: platform_release.clone(),
    };
    let key = Uuid::new_v4();
    assert!(matches!(
        crate::lifecycle_transition_fence::claim(
            &database,
            tenant_id,
            &tenant_release.slug,
            &stale,
            0,
            key,
            false,
            None,
        )
        .await,
        Err(crate::lifecycle_transition_fence::LifecycleAdmissionError::StaleDefinition)
    ));
    assert!(
        crate::StaticTenantLifecycleStore::snapshot(&database, tenant_id, &tenant_release.slug)
            .await
            .unwrap()
            .active_idempotency_key
            .is_none()
    );
    // Matching release tuple is insufficient if metadata was substituted.
    let mut substituted = definition.clone();
    substituted.capabilities.push("substituted".to_string());
    assert!(matches!(
        crate::lifecycle_transition_fence::claim(
            &database,
            tenant_id,
            &tenant_release.slug,
            &substituted,
            0,
            key,
            false,
            None,
        )
        .await,
        Err(crate::lifecycle_transition_fence::LifecycleAdmissionError::StaleDefinition)
    ));
    assert!(
        crate::StaticTenantLifecycleStore::snapshot(&database, tenant_id, &tenant_release.slug)
            .await
            .unwrap()
            .active_idempotency_key
            .is_none()
    );
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_artifact_admissions SET payload_digest = ?1 WHERE installation_id = ?2",
            vec![
                format!("sha256:{}", "f".repeat(64)).into(),
                installations[1].installation_id.to_string().into(),
            ],
        ))
        .await
        .expect("corrupt admission payload fixture");
    assert!(matches!(
        crate::ArtifactInstallationResolver::resolve(&store, &tenant_release, tenant_id).await,
        Err(ArtifactInstallationResolveError::Invariant(_))
    ));
    assert!(matches!(
        crate::lifecycle_transition_fence::claim(
            &database,
            tenant_id,
            &tenant_release.slug,
            &definition,
            0,
            key,
            false,
            None,
        )
        .await,
        Err(crate::lifecycle_transition_fence::LifecycleAdmissionError::Database(_))
    ));
    assert!(
        crate::StaticTenantLifecycleStore::snapshot(&database, tenant_id, &tenant_release.slug)
            .await
            .unwrap()
            .active_idempotency_key
            .is_none()
    );
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_artifact_admissions SET payload_digest = ?1 WHERE installation_id = ?2",
            vec![
                tenant_release.digest.clone().into(),
                installations[1].installation_id.to_string().into(),
            ],
        ))
        .await
        .expect("restore admission payload fixture");
    crate::lifecycle_transition_fence::claim(
        &database,
        tenant_id,
        &tenant_release.slug,
        &definition,
        0,
        key,
        false,
        None,
    )
    .await
    .expect("current definition admitted");
    assert_eq!(
        crate::StaticTenantLifecycleStore::snapshot(&database, tenant_id, &tenant_release.slug)
            .await
            .unwrap()
            .active_idempotency_key,
        Some(key)
    );
    crate::StaticTenantLifecycleStore::release(&database, tenant_id, &tenant_release.slug, key)
        .await
        .expect("release claim");

    let batch = store
        .resolve_active_many(
            &[
                platform_release.clone(),
                tenant_release.clone(),
                platform_release.clone(),
            ],
            tenant_id,
        )
        .await
        .expect("batch query");
    assert!(matches!(
        &batch[0],
        Err(ArtifactInstallationResolveError::NotActiveSelection)
    ));
    assert_eq!(
        batch[1].as_ref().unwrap().installation_id,
        installations[1].installation_id
    );
    assert!(matches!(
        &batch[2],
        Err(ArtifactInstallationResolveError::NotActiveSelection)
    ));
    let other =
        crate::ArtifactInstallationResolver::resolve(&store, &platform_release, Uuid::new_v4())
            .await
            .expect("other tenant uses platform selection");
    assert_eq!(other.installation_id, installations[0].installation_id);

    database
        .execute_raw(update_status(installations[2].installation_id, "active"))
        .await
        .expect("introduce conflicting platform selection");
    let still_tenant =
        crate::ArtifactInstallationResolver::resolve(&store, &tenant_release, tenant_id)
            .await
            .expect("tenant selection shadows both platform candidates");
    assert_eq!(
        still_tenant.installation_id,
        installations[1].installation_id
    );
    database
        .execute_raw(update_status(installations[1].installation_id, "inactive"))
        .await
        .expect("remove tenant selection");
    let tx = crate::backend::begin_fenced_transaction(&database)
        .await
        .unwrap();
    assert!(
        crate::lock_granted_artifact_capability_on(&tx, &selected, tenant_id, &capability,)
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
    for release in [&platform_release, &duplicate_release] {
        assert!(matches!(
            crate::ArtifactInstallationResolver::resolve(&store, release, tenant_id).await,
            Err(ArtifactInstallationResolveError::Invariant(_))
        ));
    }
    let batch = store
        .resolve_active_many(&[platform_release.clone(), duplicate_release], tenant_id)
        .await
        .expect("batch query");
    assert!(
        batch
            .iter()
            .all(|result| matches!(result, Err(ArtifactInstallationResolveError::Invariant(_))))
    );
    database
        .execute_raw(update_status(installations[2].installation_id, "inactive"))
        .await
        .expect("remove conflicting selection");
    let restored =
        crate::ArtifactInstallationResolver::resolve(&store, &platform_release, tenant_id)
            .await
            .expect("platform selection restored");
    assert_eq!(restored.installation_id, installations[0].installation_id);
    let mut many = (0..205)
        .map(|index| ArtifactReleaseRef {
            slug: format!("fixture_{index:03}"),
            version: "1.0.0".to_string(),
            digest: format!("sha256:{}", "a".repeat(64)),
        })
        .collect::<Vec<_>>();
    many.insert(0, platform_release.clone());
    many.push(platform_release.clone());
    let many_results = store
        .resolve_active_many(&many, tenant_id)
        .await
        .expect("chunked query");
    assert_eq!(many_results.len(), many.len());
    assert_eq!(
        many_results[0].as_ref().unwrap().installation_id,
        installations[0].installation_id
    );
    assert!(
        many_results[1..many_results.len() - 1]
            .iter()
            .all(|result| matches!(result, Err(ArtifactInstallationResolveError::Unavailable)))
    );
    assert_eq!(
        many_results
            .last()
            .unwrap()
            .as_ref()
            .unwrap()
            .installation_id,
        installations[0].installation_id
    );
    assert!(matches!(
        crate::ArtifactInstallationResolver::resolve(&store, &platform_release, Uuid::nil()).await,
        Err(ArtifactInstallationResolveError::InvalidRequest(_))
    ));
}

#[tokio::test]
async fn runtime_resolver_prefers_tenant_artifact_and_honors_tenant_disable() {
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
    let release = package.descriptor.release_ref();
    let tenant_id = Uuid::new_v4();
    let store = SeaOrmArtifactInstallationStore::new(database.clone());
    let platform = ModuleInstaller::new(
        FixtureRegistry(package.clone()),
        store.clone(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        AllowArtifactPermissionRegistrar,
    )
    .admit(admission_command(
        package.reference.clone(),
        ModuleInstallationScope::Platform,
    ))
    .await
    .expect("platform admission");
    let tenant = ModuleInstaller::new(
        FixtureRegistry(package.clone()),
        store.clone(),
        InMemoryArtifactBlobStore::default(),
        trust_verifier(),
        trust_policy(),
        AllowArtifactPermissionRegistrar,
    )
    .admit(admission_command(
        package.reference.clone(),
        ModuleInstallationScope::Tenant { tenant_id },
    ))
    .await
    .expect("tenant admission");
    database
        .execute_raw(Statement::from_string(
            DbBackend::Sqlite,
            "UPDATE module_artifact_admissions SET status = 'active'".to_string(),
        ))
        .await
        .expect("activate admissions");

    let selected = crate::ArtifactInstallationResolver::resolve(&store, &release, tenant_id)
        .await
        .expect("tenant resolution");
    assert_eq!(selected.installation_id, tenant.installation_id);
    let catalog = store.list_active_for_tenant(tenant_id).await.unwrap();
    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog[0].installation_id, tenant.installation_id);
    assert_eq!(
        selected.scope,
        ModuleInstallationScope::Tenant { tenant_id }
    );
    let policies = SeaOrmArtifactSandboxPolicyResolver::new(database.clone());
    let policy = crate::ArtifactSandboxPolicyResolver::resolve(&policies, &selected, tenant_id)
        .await
        .expect("tenant sandbox policy");
    assert!(policy.grants.is_empty());
    use rustok_modules_ports::AlloyImportedDraftPolicyProvider;
    let evidence = policies.resolve_policy(tenant_id, &release).await.unwrap();
    assert!(evidence.matches_parent(tenant_id, &release));
    assert_eq!(evidence.installation_id, tenant.installation_id);
    assert_eq!(evidence.installation_tenant_id, Some(tenant_id));
    assert_eq!(evidence.policy_tenant_id, Some(tenant_id));
    assert_eq!(evidence.policy, policy);
    assert_eq!(
        evidence.policy_grant_revision,
        selected.capability_grant_revision
    );
    let wrong_release = crate::ArtifactReleaseRef {
        version: "9.0.0".into(),
        ..release.clone()
    };
    assert!(
        policies
            .resolve_policy(tenant_id, &wrong_release)
            .await
            .is_err()
    );
    assert!(
        policies
            .resolve_policy(Uuid::nil(), &release)
            .await
            .is_err()
    );

    store
        .disable_artifact_for_tenant(ArtifactTenantDisableRequest {
            installation_id: tenant.installation_id,
            tenant_id,
            expected_revision: 1,
            context: lifecycle_context(Some(tenant_id)),
            reason: "tenant supersedes this artifact".to_string(),
        })
        .await
        .expect("disable tenant artifact");
    let selected = crate::ArtifactInstallationResolver::resolve(&store, &release, tenant_id)
        .await
        .expect("platform fallback");
    assert_eq!(selected.installation_id, platform.installation_id);
    let catalog = store.list_active_for_tenant(tenant_id).await.unwrap();
    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog[0].installation_id, platform.installation_id);
    assert!(
        crate::ArtifactSandboxPolicyResolver::resolve(&policies, &selected, tenant_id)
            .await
            .is_ok()
    );

    let platform_evidence = policies.resolve_policy(tenant_id, &release).await.unwrap();
    assert_eq!(platform_evidence.installation_id, platform.installation_id);
    assert_eq!(platform_evidence.installation_tenant_id, None);
    assert_eq!(platform_evidence.policy_tenant_id, None);
    assert!(platform_evidence.matches_parent(tenant_id, &release));

    store
        .disable_artifact_for_tenant(ArtifactTenantDisableRequest {
            installation_id: platform.installation_id,
            tenant_id,
            expected_revision: 1,
            context: lifecycle_context(Some(tenant_id)),
            reason: "tenant disables the platform artifact".to_string(),
        })
        .await
        .expect("disable platform artifact");
    assert!(
        crate::ArtifactInstallationResolver::resolve(&store, &release, tenant_id)
            .await
            .is_err()
    );
    assert!(policies.resolve_policy(tenant_id, &release).await.is_err());
    assert!(
        store
            .list_active_for_tenant(tenant_id)
            .await
            .unwrap()
            .is_empty()
    );
}

async fn dependency_review_fixture()
-> (sea_orm::DatabaseConnection, crate::ModuleControlPlane, Uuid) {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    db.execute_unprepared("CREATE TABLE tenants (id TEXT PRIMARY KEY NOT NULL); CREATE VIEW tenant_identity_keys AS SELECT id FROM tenants").await.unwrap();
    rustok_outbox::SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    crate::migrations::install_sqlite_platform_state_fixture(&db)
        .await
        .unwrap();
    crate::ModuleControlPlane::new(db.clone())
        .composition()
        .ensure_active_snapshot(
            &json!({"modules": {"native_reserved": {}}}),
            "review-fixture",
        )
        .await
        .unwrap();
    for migration in crate::ModulesModule.migrations() {
        migration.up(&SchemaManager::new(&db)).await.unwrap();
    }
    let tenant_id = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO tenants (id) VALUES (?1)",
        vec![tenant_id.to_string().into()],
    ))
    .await
    .unwrap();
    (db.clone(), crate::ModuleControlPlane::new(db), tenant_id)
}

fn dependency_review_package(
    slug: &str,
    marker: char,
    dependencies: &[&str],
) -> ModuleArtifactPackage {
    let mut item = package(ArtifactPayloadKind::Rhai);
    item.reference.repository = format!("modules/{slug}");
    item.reference.digest = format!("sha256:{}", marker.to_string().repeat(64));
    item.descriptor.slug = slug.into();
    item.descriptor.dependencies = dependencies
        .iter()
        .map(|slug| crate::ModuleDependencyConstraint {
            slug: (*slug).into(),
            version_requirement: "=1.0.0".into(),
        })
        .collect();
    item
}

fn dependency_review_request(
    item: &ModuleArtifactPackage,
    scope: ModuleInstallationScope,
) -> crate::ArtifactDependencyReviewRequest {
    crate::ArtifactDependencyReviewRequest {
        reference: item.reference.clone(),
        descriptor: item.descriptor.clone(),
        scope,
        graph_revision: 1,
        platform_version: env!("CARGO_PKG_VERSION").into(),
        trust_policy: trust_policy(),
    }
}

async fn reviewed_admission_command(
    owner: &crate::ModuleControlPlane,
    item: &ModuleArtifactPackage,
    scope: ModuleInstallationScope,
) -> ArtifactAdmissionCommand {
    let request = dependency_review_request(item, scope.clone());
    let review = owner.review_artifact_dependencies(request).await.unwrap();
    let mut command = admission_command(item.reference.clone(), scope);
    command.dependency_lock = review.dependency_lock;
    command.dependency_review_digest = Some(review.review_digest);
    command
}

async fn admit_reviewed_fixture(
    owner: &crate::ModuleControlPlane,
    item: ModuleArtifactPackage,
    command: ArtifactAdmissionCommand,
) -> Result<ArtifactAdmissionResult, ModuleInstallationError> {
    owner
        .artifact_installer(
            FixtureRegistry(item),
            InMemoryArtifactBlobStore::default(),
            trust_verifier(),
            trust_policy(),
            AllowArtifactPermissionRegistrar,
        )
        .admit(command)
        .await
}

async fn activate_reviewed_fixture(
    owner: &crate::ModuleControlPlane,
    installation_id: Uuid,
    scope: ModuleInstallationScope,
    expected_revision: u64,
) -> ArtifactActivationResult {
    let tenant = match scope {
        ModuleInstallationScope::Platform => None,
        ModuleInstallationScope::Tenant { tenant_id } => Some(tenant_id),
    };
    owner
        .installation()
        .activate_artifact(ArtifactActivationRequest {
            installation_id,
            scope,
            expected_revision,
            context: lifecycle_context(tenant),
            reason: "activate dependency fixture".into(),
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn m4_dependency_review_binds_transitive_serving_graph_and_replays() {
    let (db, owner, tenant) = dependency_review_fixture().await;
    let scope = ModuleInstallationScope::Platform;
    let leaf = dependency_review_package("leaf", 'a', &[]);
    let leaf_command = reviewed_admission_command(&owner, &leaf, scope.clone()).await;
    let leaf_id = admit_reviewed_fixture(&owner, leaf, leaf_command)
        .await
        .unwrap()
        .installation_id;
    activate_reviewed_fixture(&owner, leaf_id, scope.clone(), 1).await;
    let middle = dependency_review_package("middle", 'b', &["leaf"]);
    let middle_command = reviewed_admission_command(&owner, &middle, scope.clone()).await;
    let middle_id = admit_reviewed_fixture(&owner, middle, middle_command)
        .await
        .unwrap()
        .installation_id;
    activate_reviewed_fixture(&owner, middle_id, scope.clone(), 1).await;

    let root = dependency_review_package("root", 'c', &["middle"]);
    let command = reviewed_admission_command(&owner, &root, scope.clone()).await;
    assert_eq!(
        command
            .dependency_lock
            .nodes
            .iter()
            .map(|node| node.slug.as_str())
            .collect::<Vec<_>>(),
        ["leaf", "middle"]
    );
    assert_eq!(command.dependency_lock.nodes[1].dependencies, ["leaf"]);
    // A graph without its current owner review cannot cross admission.
    let mut unreviewed = command.clone();
    unreviewed.dependency_review_digest = None;
    assert!(matches!(
        admit_reviewed_fixture(&owner, root.clone(), unreviewed).await,
        Err(ModuleInstallationError::DependencyLock(_))
    ));
    // A valid graph hash alone is not proof of a catalog review.
    let mut forged = command.clone();
    forged.dependency_review_digest = Some(format!("sha256:{}", "f".repeat(64)));
    assert!(matches!(
        admit_reviewed_fixture(&owner, root.clone(), forged).await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    let admitted = admit_reviewed_fixture(&owner, root.clone(), command.clone())
        .await
        .unwrap();
    let stored = owner
        .installation()
        .load_admitted_installation_exact(admitted.installation_id, &scope)
        .await
        .unwrap();
    assert_eq!(stored.dependency_lock, command.dependency_lock);

    // Platform selection cannot be silently borrowed by a tenant-owned graph.
    assert!(
        owner
            .review_artifact_dependencies(dependency_review_request(
                &root,
                ModuleInstallationScope::Tenant { tenant_id: tenant }
            ))
            .await
            .is_err()
    );
    let mut stale_policy = dependency_review_request(&root, scope.clone());
    stale_policy.trust_policy.trust_policy_revision += 1;
    assert!(
        owner
            .review_artifact_dependencies(stale_policy)
            .await
            .is_err()
    );

    // Same active release, but a new serving incarnation invalidates old
    // review authority even when the content graph has not changed.
    let next = dependency_review_package("next_root", 'd', &["middle"]);
    let stale = reviewed_admission_command(&owner, &next, scope.clone()).await;
    let deactivated = owner
        .installation()
        .deactivate_artifact(ArtifactDeactivationRequest {
            installation_id: middle_id,
            scope: scope.clone(),
            expected_revision: 2,
            context: lifecycle_context(None),
            reason: "retire reviewed incarnation".into(),
        })
        .await
        .unwrap();
    let reactivated =
        activate_reviewed_fixture(&owner, middle_id, scope.clone(), deactivated.revision).await;
    let current = reviewed_admission_command(&owner, &next, scope.clone()).await;
    assert_eq!(stale.dependency_lock, current.dependency_lock);
    assert_ne!(
        stale.dependency_review_digest,
        current.dependency_review_digest
    );
    assert!(matches!(
        admit_reviewed_fixture(&owner, next.clone(), stale).await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    let rejected = db
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS count FROM module_artifact_installations WHERE slug = 'next_root'",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get::<i64>("", "count")
        .unwrap();
    assert_eq!(rejected, 0);
    assert!(
        admit_reviewed_fixture(&owner, next, current)
            .await
            .unwrap()
            .created
    );

    // Exact committed replay does not fetch or require mutable dependencies.
    let replay = owner
        .artifact_installer(
            UnavailableRegistry,
            InMemoryArtifactBlobStore::default(),
            trust_verifier(),
            trust_policy(),
            AllowArtifactPermissionRegistrar,
        )
        .admit(command)
        .await
        .unwrap();
    assert!(!replay.created);
    assert_eq!(replay.installation_id, admitted.installation_id);

    // A new local package with the same SemVer/payload but different OCI
    // manifest cannot silently replace the middle module's frozen leaf.
    // Serving lifecycle correctly refuses to deactivate the leaf while
    // middle is active. Retire middle first, replace leaf, and exercise
    // the old middle's exact frozen lock when it is selected again.
    let retired_middle = owner
        .installation()
        .deactivate_artifact(ArtifactDeactivationRequest {
            installation_id: middle_id,
            scope: scope.clone(),
            expected_revision: reactivated.installation_revision,
            context: lifecycle_context(None),
            reason: "prepare dependency replacement fixture".into(),
        })
        .await
        .unwrap();
    let replaced_leaf = dependency_review_package("leaf", 'e', &[]);
    let replacement_command =
        reviewed_admission_command(&owner, &replaced_leaf, scope.clone()).await;
    let replaced_id = admit_reviewed_fixture(&owner, replaced_leaf, replacement_command)
        .await
        .unwrap()
        .installation_id;
    activate_reviewed_fixture(&owner, replaced_id, scope.clone(), 1).await;
    assert!(matches!(
        owner
            .installation()
            .activate_artifact(ArtifactActivationRequest {
                installation_id: middle_id,
                scope: scope.clone(),
                expected_revision: retired_middle.revision,
                context: lifecycle_context(None),
                reason: "reject stale transitive lock".into(),
            })
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    // Emulate an old writer that selected a stale graph. The dependency
    // review must still reject it even when the new activation gate was
    // not responsible for the historical serving state.
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "UPDATE module_artifact_admissions SET status = 'active' WHERE installation_id = ?1",
        vec![middle_id.to_string().into()],
    ))
    .await
    .unwrap();
    assert!(
        owner
            .review_artifact_dependencies(dependency_review_request(&root, scope))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn m4_dependency_review_denies_quarantined_and_cross_scope_dependencies() {
    let (db, owner, tenant_id) = dependency_review_fixture().await;
    let scope = ModuleInstallationScope::Tenant { tenant_id };
    let reserved = dependency_review_package("native_reserved", 'f', &[]);
    assert!(
        owner
            .review_artifact_dependencies(dependency_review_request(&reserved, scope.clone()))
            .await
            .is_err()
    );
    let unreviewed = admission_command(reserved.reference.clone(), scope.clone());
    assert!(
        admit_reviewed_fixture(&owner, reserved, unreviewed)
            .await
            .is_err()
    );
    let leaf = dependency_review_package("tenant_leaf", 'a', &[]);
    let release = leaf.descriptor.release_ref();
    let command = reviewed_admission_command(&owner, &leaf, scope.clone()).await;
    let leaf_id = admit_reviewed_fixture(&owner, leaf, command)
        .await
        .unwrap()
        .installation_id;
    activate_reviewed_fixture(&owner, leaf_id, scope.clone(), 1).await;
    let root = dependency_review_package("tenant_root", 'b', &["tenant_leaf"]);
    let reviewed = reviewed_admission_command(&owner, &root, scope.clone()).await;
    assert!(
        owner
            .review_artifact_dependencies(dependency_review_request(
                &root,
                ModuleInstallationScope::Platform
            ))
            .await
            .is_err()
    );

    // Inject a durable security change after review, simulating emergency
    // quarantine before the real admission transaction takes its fences.
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO module_artifact_security_states (module_slug, module_version, payload_digest, revision, status, policy_revision, reason_code, reason_detail, changed_by, changed_at) VALUES (?1, ?2, ?3, 1, 'quarantined', 'test', 'test', 'test', ?4, CURRENT_TIMESTAMP)",
        vec![release.slug.into(), release.version.into(), release.digest.into(), Uuid::new_v4().to_string().into()],
    )).await.unwrap();
    assert!(
        owner
            .review_artifact_dependencies(dependency_review_request(&root, scope))
            .await
            .is_err()
    );
    assert!(
        admit_reviewed_fixture(&owner, root, reviewed)
            .await
            .is_err()
    );
    let count = db.query_one_raw(Statement::from_string(DbBackend::Sqlite,
        "SELECT COUNT(*) AS count FROM module_artifact_installations WHERE slug = 'tenant_root'"))
        .await.unwrap().unwrap().try_get::<i64>("", "count").unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn m4_dependency_review_fences_native_catalog_and_root_compatibility() {
    let (db, owner, _) = dependency_review_fixture().await;
    let scope = ModuleInstallationScope::Platform;
    let root = dependency_review_package("root_only", 'a', &[]);
    let stale = reviewed_admission_command(&owner, &root, scope.clone()).await;
    // Simulate a concurrent owner revision advance with the same manifest.
    db.execute_raw(Statement::from_string(
        DbBackend::Sqlite,
        "UPDATE platform_state SET revision = revision + 1 WHERE id = 'active'",
    ))
    .await
    .unwrap();
    assert!(matches!(
        admit_reviewed_fixture(&owner, root.clone(), stale).await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    let current = reviewed_admission_command(&owner, &root, scope.clone()).await;
    assert!(
        admit_reviewed_fixture(&owner, root, current)
            .await
            .unwrap()
            .created
    );

    let mut incompatible = dependency_review_package("incompatible", 'b', &[]);
    incompatible.descriptor.platform_compatibility = "^9.0.0".into();
    assert!(
        owner
            .review_artifact_dependencies(dependency_review_request(&incompatible, scope.clone()))
            .await
            .is_err()
    );
    let command = admission_command(incompatible.reference.clone(), scope);
    assert!(matches!(
        admit_reviewed_fixture(&owner, incompatible, command).await,
        Err(ModuleInstallationError::DependencyLock(_))
    ));
}

async fn admit_selection_fixture(
    owner: &crate::ModuleControlPlane,
    item: ModuleArtifactPackage,
    scope: ModuleInstallationScope,
) -> Uuid {
    let command = reviewed_admission_command(owner, &item, scope).await;
    admit_reviewed_fixture(owner, item, command)
        .await
        .unwrap()
        .installation_id
}

async fn assert_selection_status(
    db: &sea_orm::DatabaseConnection,
    installation_id: Uuid,
    status: &str,
    revision: u64,
) {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT status, revision FROM module_artifact_admissions WHERE installation_id = ?1",
            vec![installation_id.to_string().into()],
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.try_get::<String>("", "status").unwrap(), status);
    assert_eq!(row.try_get::<i64>("", "revision").unwrap(), revision as i64);
}

#[tokio::test]
async fn selection_dependency_activation_preserves_graph_and_active_dependents() {
    let (db, owner, tenant_id) = dependency_review_fixture().await;
    let scope = ModuleInstallationScope::Platform;
    let original = admit_selection_fixture(
        &owner,
        dependency_review_package("selection_leaf", 'a', &[]),
        scope.clone(),
    )
    .await;
    activate_reviewed_fixture(&owner, original, scope.clone(), 1).await;

    let old_parent = admit_selection_fixture(
        &owner,
        dependency_review_package("selection_parent", 'b', &["selection_leaf"]),
        scope.clone(),
    )
    .await;
    let replacement = admit_selection_fixture(
        &owner,
        dependency_review_package("selection_leaf", 'c', &[]),
        scope.clone(),
    )
    .await;
    let selected = activate_reviewed_fixture(&owner, replacement, scope.clone(), 1).await;
    let old_parent_activation = ArtifactActivationRequest {
        installation_id: old_parent,
        scope: scope.clone(),
        expected_revision: 1,
        context: lifecycle_context(None),
        reason: "activate old parent".into(),
    };
    assert!(matches!(
        owner
            .installation()
            .activate_artifact(old_parent_activation.clone())
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    assert_selection_status(&db, old_parent, "admitted", 1).await;

    let parent = admit_selection_fixture(
        &owner,
        dependency_review_package("selection_current", 'd', &["selection_leaf"]),
        scope.clone(),
    )
    .await;
    let parent_selected = activate_reviewed_fixture(&owner, parent, scope.clone(), 1).await;
    let rollback = ArtifactRollbackRequest {
        installation_id: replacement,
        scope: scope.clone(),
        expected_revision: selected.installation_revision,
        context: lifecycle_context(None),
        reason: "rollback dependency".into(),
        target_capability_grant_revision: 1,
    };
    assert!(matches!(
        owner
            .installation()
            .rollback_artifact(rollback.clone())
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    assert!(matches!(
        owner
            .installation()
            .rollback_transition_operation(TransitionRollbackRequest {
                operation_id: selected.operation_id,
                expected_checkpoint_revision: None,
                scope: scope.clone(),
                context: lifecycle_context(None),
                reason: "rollback dependent release".into(),
            })
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    let third = admit_selection_fixture(
        &owner,
        dependency_review_package("selection_leaf", 'e', &[]),
        scope.clone(),
    )
    .await;
    assert!(matches!(
        owner
            .installation()
            .activate_artifact(ArtifactActivationRequest {
                installation_id: third,
                scope: scope.clone(),
                expected_revision: 1,
                context: lifecycle_context(None),
                reason: "replace dependency".into(),
            })
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    assert_selection_status(&db, replacement, "active", selected.installation_revision).await;
    assert_selection_status(&db, third, "admitted", 1).await;

    // A tenant candidate of the same slug cannot shadow the exact platform
    // release selected by an active platform dependent.
    let tenant_scope = ModuleInstallationScope::Tenant { tenant_id };
    let shadow = admit_selection_fixture(
        &owner,
        dependency_review_package("selection_leaf", 'f', &[]),
        tenant_scope.clone(),
    )
    .await;
    assert!(matches!(
        owner
            .installation()
            .activate_artifact(ArtifactActivationRequest {
                installation_id: shadow,
                scope: tenant_scope,
                expected_revision: 1,
                context: lifecycle_context(Some(tenant_id)),
                reason: "shadow platform dependency".into(),
            })
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    assert_selection_status(&db, shadow, "admitted", 1).await;

    owner
        .installation()
        .deactivate_artifact(ArtifactDeactivationRequest {
            installation_id: parent,
            scope: scope.clone(),
            expected_revision: parent_selected.installation_revision,
            context: lifecycle_context(None),
            reason: "remove active dependent".into(),
        })
        .await
        .unwrap();
    let recovered = owner
        .installation()
        .rollback_artifact(rollback.clone())
        .await
        .unwrap();
    assert_eq!(recovered.target_installation_id, original);
    let activated = owner
        .installation()
        .activate_artifact(old_parent_activation.clone())
        .await
        .unwrap();
    // Terminal replay remains independent of the current selection checks.
    assert_eq!(
        owner
            .installation()
            .activate_artifact(old_parent_activation)
            .await
            .unwrap(),
        activated
    );
    assert_eq!(
        owner
            .installation()
            .rollback_artifact(rollback)
            .await
            .unwrap(),
        recovered
    );
}

#[tokio::test]
async fn selection_dependency_rollback_rejects_stale_predecessor_closure() {
    let (db, owner, _) = dependency_review_fixture().await;
    let scope = ModuleInstallationScope::Platform;
    let leaf = admit_selection_fixture(
        &owner,
        dependency_review_package("rollback_leaf", 'a', &[]),
        scope.clone(),
    )
    .await;
    activate_reviewed_fixture(&owner, leaf, scope.clone(), 1).await;
    let old = admit_selection_fixture(
        &owner,
        dependency_review_package("rollback_root", 'b', &["rollback_leaf"]),
        scope.clone(),
    )
    .await;
    activate_reviewed_fixture(&owner, old, scope.clone(), 1).await;
    let new = admit_selection_fixture(
        &owner,
        dependency_review_package("rollback_root", 'c', &[]),
        scope.clone(),
    )
    .await;
    let selected = activate_reviewed_fixture(&owner, new, scope.clone(), 1).await;
    let newer_leaf = admit_selection_fixture(
        &owner,
        dependency_review_package("rollback_leaf", 'd', &[]),
        scope.clone(),
    )
    .await;
    let leaf_selected = activate_reviewed_fixture(&owner, newer_leaf, scope.clone(), 1).await;

    let rollback = ArtifactRollbackRequest {
        installation_id: new,
        scope: scope.clone(),
        expected_revision: selected.installation_revision,
        context: lifecycle_context(None),
        reason: "restore stale predecessor".into(),
        target_capability_grant_revision: 1,
    };
    assert!(matches!(
        owner
            .installation()
            .rollback_artifact(rollback.clone())
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    assert!(matches!(
        owner
            .installation()
            .rollback_transition_operation(TransitionRollbackRequest {
                operation_id: selected.operation_id,
                expected_checkpoint_revision: None,
                scope: scope.clone(),
                context: lifecycle_context(None),
                reason: "restore stale transition predecessor".into(),
            })
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    assert_selection_status(&db, new, "active", selected.installation_revision).await;
    assert_selection_status(&db, old, "inactive", 3).await;

    owner
        .installation()
        .rollback_artifact(ArtifactRollbackRequest {
            installation_id: newer_leaf,
            scope: scope.clone(),
            expected_revision: leaf_selected.installation_revision,
            context: lifecycle_context(None),
            reason: "restore exact dependency".into(),
            target_capability_grant_revision: 1,
        })
        .await
        .unwrap();
    let restored = owner
        .installation()
        .rollback_artifact(rollback)
        .await
        .unwrap();
    assert_eq!(restored.target_installation_id, old);
}

#[tokio::test]
async fn selection_dependency_denies_quarantine_after_admission() {
    let (db, owner, _) = dependency_review_fixture().await;
    let scope = ModuleInstallationScope::Platform;
    let leaf_package = dependency_review_package("quarantine_leaf", 'a', &[]);
    let leaf_release = leaf_package.descriptor.release_ref();
    let leaf = admit_selection_fixture(&owner, leaf_package, scope.clone()).await;
    activate_reviewed_fixture(&owner, leaf, scope.clone(), 1).await;
    let root = admit_selection_fixture(
        &owner,
        dependency_review_package("quarantine_root", 'b', &["quarantine_leaf"]),
        scope.clone(),
    )
    .await;

    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO module_artifact_security_states (module_slug, module_version, payload_digest, revision, status, policy_revision, reason_code, reason_detail, changed_by, changed_at) VALUES (?1, ?2, ?3, 1, 'quarantined', 'test', 'test', 'test', ?4, CURRENT_TIMESTAMP)",
        vec![leaf_release.slug.into(), leaf_release.version.into(), leaf_release.digest.into(), Uuid::new_v4().to_string().into()],
    )).await.unwrap();
    assert!(matches!(
        owner
            .installation()
            .activate_artifact(ArtifactActivationRequest {
                installation_id: root,
                scope,
                expected_revision: 1,
                context: lifecycle_context(None),
                reason: "activate with quarantined dependency".into(),
            })
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    assert_selection_status(&db, root, "admitted", 1).await;
}

#[tokio::test]
async fn selection_dependency_tenant_intent_preserves_transitive_graph_and_replay() {
    let (db, owner, tenant_id) = dependency_review_fixture().await;
    let scope = ModuleInstallationScope::Platform;
    let store = owner.installation();
    let mut ids = Vec::new();
    for (slug, digest, dependencies) in [
        ("intent_leaf", 'a', &[][..]),
        ("intent_middle", 'b', &["intent_leaf"][..]),
        ("intent_root", 'c', &["intent_middle"][..]),
    ] {
        let id = admit_selection_fixture(
            &owner,
            dependency_review_package(slug, digest, dependencies),
            scope.clone(),
        )
        .await;
        activate_reviewed_fixture(&owner, id, scope.clone(), 1).await;
        ids.push(id);
    }
    let [leaf, middle, root] = ids.as_slice() else {
        panic!("fixture graph")
    };
    let disable = |id| ArtifactTenantDisableRequest {
        installation_id: id,
        tenant_id,
        expected_revision: 1,
        context: lifecycle_context(Some(tenant_id)),
        reason: "disable fixture".into(),
    };
    let leaf_disable = disable(*leaf);
    assert!(matches!(
        store
            .disable_artifact_for_tenant(leaf_disable.clone())
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    assert_eq!(
        store
            .artifact_tenant_lifecycle_snapshot(*leaf, tenant_id)
            .await
            .unwrap()
            .revision,
        0
    );
    let rejected = db.query_one_raw(Statement::from_string(
        DbBackend::Sqlite,
        "SELECT (SELECT COUNT(*) FROM module_artifact_tenant_lifecycle_operations) AS operations, (SELECT COUNT(*) FROM sys_events WHERE event_type = 'module.artifact.tenant_disabled') AS events",
    )).await.unwrap().unwrap();
    assert_eq!(rejected.try_get::<i64>("", "operations").unwrap(), 0);
    assert_eq!(rejected.try_get::<i64>("", "events").unwrap(), 0);
    let root_disable = disable(*root);
    let root_disabled = store
        .disable_artifact_for_tenant(root_disable.clone())
        .await
        .unwrap();
    // The still-enabled middle independently protects the leaf.
    assert!(
        store
            .disable_artifact_for_tenant(leaf_disable.clone())
            .await
            .is_err()
    );
    let middle_disabled = store
        .disable_artifact_for_tenant(disable(*middle))
        .await
        .unwrap();
    let leaf_disabled = store
        .disable_artifact_for_tenant(leaf_disable.clone())
        .await
        .unwrap();

    let enable = |installation_id, expected_revision| ArtifactTenantEnableRequest {
        installation_id,
        tenant_id,
        expected_revision,
        context: lifecycle_context(Some(tenant_id)),
        reason: "enable fixture".into(),
    };
    let root_enable = enable(*root, root_disabled.revision);
    assert!(matches!(
        store.enable_artifact_for_tenant(root_enable.clone()).await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    assert!(
        !store
            .artifact_tenant_lifecycle_snapshot(*root, tenant_id)
            .await
            .unwrap()
            .enabled
    );
    store
        .enable_artifact_for_tenant(enable(*leaf, leaf_disabled.revision))
        .await
        .unwrap();
    store
        .enable_artifact_for_tenant(enable(*middle, middle_disabled.revision))
        .await
        .unwrap();
    let restored = store
        .enable_artifact_for_tenant(root_enable.clone())
        .await
        .unwrap();
    assert_eq!(
        store.enable_artifact_for_tenant(root_enable).await.unwrap(),
        restored
    );
    assert_eq!(
        store
            .disable_artifact_for_tenant(root_disable)
            .await
            .unwrap(),
        root_disabled
    );
    assert_eq!(
        store
            .disable_artifact_for_tenant(leaf_disable)
            .await
            .unwrap(),
        leaf_disabled
    );
    assert!(
        store
            .artifact_tenant_lifecycle_snapshot(*leaf, tenant_id)
            .await
            .unwrap()
            .enabled
    );
    let committed = db.query_one_raw(Statement::from_string(
        DbBackend::Sqlite,
        "SELECT (SELECT COUNT(*) FROM module_artifact_tenant_lifecycle_operations) AS operations, (SELECT COUNT(*) FROM sys_events WHERE event_type = 'module.artifact.tenant_disabled') AS disabled, (SELECT COUNT(*) FROM sys_events WHERE event_type = 'module.artifact.tenant_enabled') AS enabled",
    )).await.unwrap().unwrap();
    assert_eq!(committed.try_get::<i64>("", "operations").unwrap(), 6);
    assert_eq!(committed.try_get::<i64>("", "disabled").unwrap(), 3);
    assert_eq!(committed.try_get::<i64>("", "enabled").unwrap(), 3);
    assert_selection_status(&db, *leaf, "active", 2).await;
    assert_selection_status(&db, *root, "active", 2).await;
}

#[tokio::test]
async fn selection_dependency_removal_preserves_exact_tenant_fallback() {
    let (db, owner, tenant_id) = dependency_review_fixture().await;
    let platform = ModuleInstallationScope::Platform;
    let tenant = ModuleInstallationScope::Tenant { tenant_id };
    let store = owner.installation();
    let package = dependency_review_package("fallback_leaf", 'a', &[]);
    let global = admit_selection_fixture(&owner, package.clone(), platform.clone()).await;
    activate_reviewed_fixture(&owner, global, platform.clone(), 1).await;
    let local = admit_selection_fixture(&owner, package, tenant.clone()).await;
    activate_reviewed_fixture(&owner, local, tenant.clone(), 1).await;
    let parent = admit_selection_fixture(
        &owner,
        dependency_review_package("fallback_parent", 'b', &["fallback_leaf"]),
        tenant.clone(),
    )
    .await;
    activate_reviewed_fixture(&owner, parent, tenant.clone(), 1).await;

    // Removing the local provider can expose an existing byte/manifest-identical
    // platform provider. The subsequent platform removal cannot strand the tenant.
    let deactivate =
        |installation_id, scope: ModuleInstallationScope, tenant_id| ArtifactDeactivationRequest {
            installation_id,
            scope,
            expected_revision: 2,
            context: lifecycle_context(tenant_id),
            reason: "remove selection".into(),
        };
    // A tenant-local exact provider remains selected when the platform copy
    // is retired. Do not block unrelated consumers of the same release.
    let retired = store
        .deactivate_artifact(deactivate(global, platform.clone(), None))
        .await
        .unwrap();
    let restored =
        activate_reviewed_fixture(&owner, global, platform.clone(), retired.revision).await;
    let local_request = deactivate(local, tenant.clone(), Some(tenant_id));
    let local_result = store
        .deactivate_artifact(local_request.clone())
        .await
        .unwrap();
    let global_request = ArtifactDeactivationRequest {
        expected_revision: restored.installation_revision,
        ..deactivate(global, platform.clone(), None)
    };
    assert!(matches!(
        store.deactivate_artifact(global_request.clone()).await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    assert_selection_status(&db, global, "active", restored.installation_revision).await;
    assert_eq!(
        store.deactivate_artifact(local_request).await.unwrap(),
        local_result
    );
    // Uninstalling the inactive local installation does not remove the exact
    // active platform fallback. It is not a rollback predecessor.
    let uninstall = ArtifactUninstallRequest {
        installation_id: local,
        scope: tenant.clone(),
        expected_revision: local_result.revision,
        context: lifecycle_context(Some(tenant_id)),
        reason: "remove inactive selection".into(),
    };
    let removed = store.uninstall_artifact(uninstall.clone()).await.unwrap();
    assert_eq!(store.uninstall_artifact(uninstall).await.unwrap(), removed);
    store
        .deactivate_artifact(deactivate(parent, tenant, Some(tenant_id)))
        .await
        .unwrap();
    store.deactivate_artifact(global_request).await.unwrap();
    assert_selection_status(&db, global, "inactive", restored.installation_revision + 1).await;
}

#[tokio::test]
async fn selection_dependency_tenant_fallback_must_have_current_outgoing_graph() {
    let (db, owner, tenant_id) = dependency_review_fixture().await;
    let platform = ModuleInstallationScope::Platform;
    let tenant = ModuleInstallationScope::Tenant { tenant_id };
    let store = owner.installation();
    let leaf = admit_selection_fixture(
        &owner,
        dependency_review_package("reveal_leaf", 'a', &[]),
        platform.clone(),
    )
    .await;
    activate_reviewed_fixture(&owner, leaf, platform.clone(), 1).await;
    let fallback = admit_selection_fixture(
        &owner,
        dependency_review_package("reveal_root", 'b', &["reveal_leaf"]),
        platform.clone(),
    )
    .await;
    activate_reviewed_fixture(&owner, fallback, platform, 1).await;
    let shadow = admit_selection_fixture(
        &owner,
        dependency_review_package("reveal_root", 'c', &[]),
        tenant.clone(),
    )
    .await;
    activate_reviewed_fixture(&owner, shadow, tenant.clone(), 1).await;
    let disable = |installation_id| ArtifactTenantDisableRequest {
        installation_id,
        tenant_id,
        expected_revision: 1,
        context: lifecycle_context(Some(tenant_id)),
        reason: "disable selection".into(),
    };
    let disabled = store
        .disable_artifact_for_tenant(disable(leaf))
        .await
        .unwrap();
    let reveal = disable(shadow);
    assert!(matches!(
        store.disable_artifact_for_tenant(reveal.clone()).await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    let deactivate = ArtifactDeactivationRequest {
        installation_id: shadow,
        scope: tenant,
        expected_revision: 2,
        context: lifecycle_context(Some(tenant_id)),
        reason: "retire shadow".into(),
    };
    assert!(matches!(
        store.deactivate_artifact(deactivate.clone()).await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    assert_selection_status(&db, shadow, "active", 2).await;
    assert_eq!(
        store
            .artifact_tenant_lifecycle_snapshot(shadow, tenant_id)
            .await
            .unwrap()
            .revision,
        0
    );
    store
        .enable_artifact_for_tenant(ArtifactTenantEnableRequest {
            installation_id: leaf,
            tenant_id,
            expected_revision: disabled.revision,
            context: lifecycle_context(Some(tenant_id)),
            reason: "restore fallback graph".into(),
        })
        .await
        .unwrap();
    store.disable_artifact_for_tenant(reveal).await.unwrap();
    store.deactivate_artifact(deactivate).await.unwrap();
    assert_selection_status(&db, fallback, "active", 2).await;
}

#[tokio::test]
async fn published_admission_binds_exact_oci_and_runtime_payload_before_commit() {
    let (db, owner, _) = dependency_review_fixture().await;
    let scope = ModuleInstallationScope::Platform;
    let package = package(ArtifactPayloadKind::WasmComponent);
    let descriptor = &package.descriptor;
    let source_digest = format!("sha256:{}", "f".repeat(64));
    let evidence = [
        crate::ModuleMarketplaceEvidenceKind::AuthorSignature,
        crate::ModuleMarketplaceEvidenceKind::BuildServiceAttestation,
        crate::ModuleMarketplaceEvidenceKind::Sbom,
        crate::ModuleMarketplaceEvidenceKind::Provenance,
        crate::ModuleMarketplaceEvidenceKind::PlatformAdmission,
        crate::ModuleMarketplaceEvidenceKind::MarketplaceApproval,
    ]
    .into_iter()
    .enumerate()
    .map(|(index, kind)| crate::ModuleMarketplaceEvidenceReference {
        kind,
        reference: format!("evidence://published/{index}"),
        digest: format!(
            "sha256:{}",
            char::from(b'a' + index as u8).to_string().repeat(64)
        ),
    })
    .collect();
    let artifact = crate::ModuleMarketplaceArtifactRelease {
        registry_id: "local".into(),
        repository: package.reference.repository.clone(),
        origin: crate::ModuleMarketplaceArtifactOrigin::PlatformBuilt,
        runtime_kind: crate::ModuleMarketplaceRuntimeKind::WasmComponent,
        oci_manifest_digest: package.reference.digest.clone(),
        payload_digest: descriptor.artifact_digest.clone(),
        descriptor_digest: crate::canonical_artifact_descriptor_digest(descriptor),
        source_reference: "source://reviewed".into(),
        source_digest: source_digest.clone(),
        evidence,
    };
    let lineage = crate::ArtifactSourceLineage {
        origin: crate::ArtifactOrigin::Marketplace,
        source_digest: source_digest.clone(),
        parent_release: None,
    };
    // The release publication test exercises the governance writer. Here
    // isolate its already-published read-side facts, while keeping every
    // actual installation, dependency, CAS/outbox and lifecycle migration.
    // SQLite memory fixtures use a single connection.
    db.execute_unprepared(
        "CREATE TEMP TABLE registry_module_releases (id TEXT PRIMARY KEY, request_id TEXT, slug TEXT, version TEXT, artifact_origin TEXT, checksum_sha256 TEXT, status TEXT, published_at TEXT);
         CREATE TEMP TABLE registry_module_release_artifacts (release_id TEXT PRIMARY KEY, request_id TEXT, artifact JSON, descriptor JSON, lineage JSON);
         CREATE TEMP TABLE registry_publish_platform_admissions (request_id TEXT, registry_id TEXT, registry TEXT, repository TEXT, manifest_digest TEXT, payload_digest TEXT, descriptor_digest TEXT, descriptor JSON, runtime_kind TEXT, media_type TEXT, admission_digest TEXT);
         CREATE TEMP TABLE registry_release_authority_revisions (slug TEXT, version TEXT, revision INTEGER);"
    ).await.unwrap();
    db.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
        "INSERT INTO registry_module_releases VALUES ('release-1','request-1',?1,?2,'platform_built',?3,'active',CURRENT_TIMESTAMP)",
        vec![descriptor.slug.clone().into(), descriptor.version.clone().into(), source_digest.trim_start_matches("sha256:").into()],
    )).await.unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO registry_module_release_artifacts VALUES ('release-1','request-1',?1,?2,?3)",
        vec![
            serde_json::to_string(&artifact).unwrap().into(),
            serde_json::to_string(descriptor).unwrap().into(),
            serde_json::to_string(&lineage).unwrap().into(),
        ],
    ))
    .await
    .unwrap();
    db.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
        "INSERT INTO registry_publish_platform_admissions VALUES ('request-1','local',?1,?2,?3,?4,?5,?6,'wasm_component',?7,?8)",
        vec![package.reference.registry.clone().into(), package.reference.repository.clone().into(),
             package.reference.digest.clone().into(), artifact.payload_digest.clone().into(),
             artifact.descriptor_digest.clone().into(), serde_json::to_string(descriptor).unwrap().into(),
             package.media_type.clone().into(), "e".repeat(64).into()],
    )).await.unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO registry_release_authority_revisions VALUES (?1,?2,1)",
        vec![
            descriptor.slug.clone().into(),
            descriptor.version.clone().into(),
        ],
    ))
    .await
    .unwrap();

    let review = owner
        .review_published_artifact_dependencies(
            &descriptor.slug,
            &descriptor.version,
            scope.clone(),
            1,
            trust_policy(),
        )
        .await
        .unwrap();
    assert_eq!(review.reference, package.reference);
    assert_eq!(review.descriptor, *descriptor);
    assert_eq!(review.payload_media_type, package.media_type);
    assert_eq!(review.registry_id, "local");
    assert!(review.dependency_review.dependency_lock.nodes.is_empty());
    let security = crate::SeaOrmModuleArtifactSecurityResolver::new(db.clone());
    assert_eq!(
        security
            .resolve(&descriptor.release_ref())
            .await
            .unwrap()
            .registry_status,
        crate::ModuleArtifactRegistryReleaseStatus::Active
    );
    let source = crate::ArtifactReleaseRef {
        digest: source_digest,
        ..descriptor.release_ref()
    };
    assert_eq!(
        security.resolve(&source).await.unwrap().registry_status,
        crate::ModuleArtifactRegistryReleaseStatus::Unlisted
    );

    let command = admission_command(package.reference.clone(), scope.clone());
    assert!(matches!(
        admit_reviewed_fixture(&owner, package.clone(), command.clone()).await,
        Err(ModuleInstallationError::DependencyLock(_))
    ));
    let mut reviewed = command;
    reviewed.dependency_lock = review.dependency_review.dependency_lock;
    reviewed.dependency_review_digest = Some(review.dependency_review.review_digest);
    let mut wrong_host = package.clone();
    wrong_host.reference.registry = "other.example".into();
    assert!(
        owner
            .review_artifact_dependencies(dependency_review_request(&wrong_host, scope.clone()))
            .await
            .is_err()
    );
    let mut wrong = reviewed.clone();
    wrong.reference = wrong_host.reference.clone();
    assert!(matches!(
        admit_reviewed_fixture(&owner, wrong_host, wrong).await,
        Err(ModuleInstallationError::DependencyLock(_))
    ));
    let mut wrong_manifest = package.clone();
    wrong_manifest.reference.digest = format!("sha256:{}", "c".repeat(64));
    assert!(
        owner
            .review_artifact_dependencies(dependency_review_request(&wrong_manifest, scope.clone()))
            .await
            .is_err()
    );

    // Yanking and unyanking change the authority revision even if the exact
    // content is unchanged; an old approved preview is not a new admission.
    db.execute_unprepared("UPDATE registry_module_releases SET status='yanked'; UPDATE registry_release_authority_revisions SET revision=2").await.unwrap();
    assert!(
        owner
            .review_published_artifact_dependencies(
                &descriptor.slug,
                &descriptor.version,
                scope.clone(),
                1,
                trust_policy()
            )
            .await
            .is_err()
    );
    assert_eq!(
        security
            .resolve(&descriptor.release_ref())
            .await
            .unwrap()
            .registry_status,
        crate::ModuleArtifactRegistryReleaseStatus::Yanked
    );
    assert!(
        admit_reviewed_fixture(&owner, package.clone(), reviewed.clone())
            .await
            .is_err()
    );
    db.execute_unprepared("UPDATE registry_module_releases SET status='active'; UPDATE registry_release_authority_revisions SET revision=3").await.unwrap();
    assert!(matches!(
        admit_reviewed_fixture(&owner, package.clone(), reviewed.clone()).await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    let fresh = owner
        .review_published_artifact_dependencies(
            &descriptor.slug,
            &descriptor.version,
            scope.clone(),
            1,
            trust_policy(),
        )
        .await
        .unwrap();
    reviewed.dependency_review_digest = Some(fresh.dependency_review.review_digest);
    let authorizer = Arc::new(InitialAdmissionTestAuthorizer::default());
    let committed = owner
        .authorized_artifact_installer(
            FixtureRegistry(package.clone()),
            InMemoryArtifactBlobStore::default(),
            trust_verifier(),
            trust_policy(),
            AllowArtifactPermissionRegistrar,
            authorizer.clone(),
        )
        .admit(reviewed.clone())
        .await
        .unwrap();
    assert!(committed.created);
    db.execute_unprepared("UPDATE registry_module_releases SET status='yanked'; UPDATE registry_release_authority_revisions SET revision=4").await.unwrap();
    let receipt = crate::ArtifactAdmissionReceiptRequest {
        scope,
        context: reviewed.context.clone(),
        slug: descriptor.slug.clone(),
        version: descriptor.version.clone(),
        request_digest: reviewed.request_digest().unwrap(),
    };
    let replay = owner
        .replay_published_artifact_admission(receipt, AllowArtifactPermissionRegistrar, authorizer)
        .await
        .unwrap()
        .unwrap();
    assert!(!replay.created);
    assert_eq!(replay.installation_id, committed.installation_id);
}

#[derive(Default)]
struct InitialAdmissionTestAuthorizer {
    deny_commit: bool,
    deny_replay: bool,
    identities: std::sync::atomic::AtomicUsize,
    authorizations: std::sync::atomic::AtomicUsize,
}

#[async_trait]
impl crate::ArtifactOperatorAuthorizer for InitialAdmissionTestAuthorizer {
    async fn authorize_identity(
        &self,
        _tx: &sea_orm::DatabaseTransaction,
        scope: &ModuleInstallationScope,
        context: &crate::ModuleCommandContext,
    ) -> Result<(), ModuleInstallationError> {
        assert_eq!(
            context.tenant_id,
            match scope {
                ModuleInstallationScope::Tenant { tenant_id } => Some(*tenant_id),
                ModuleInstallationScope::Platform => None,
            }
        );
        self.identities
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    async fn authorize_operator(
        &self,
        _tx: &sea_orm::DatabaseTransaction,
        _scope: &ModuleInstallationScope,
        _context: &crate::ModuleCommandContext,
    ) -> Result<(), ModuleInstallationError> {
        let n = self
            .authorizations
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        assert!(self.identities.load(std::sync::atomic::Ordering::SeqCst) > n);
        if self.deny_replay {
            return Err(ModuleInstallationError::OperatorAuthorizationDenied);
        }
        Ok(())
    }

    async fn ensure_authority_at_commit(
        &self,
        tx: &sea_orm::DatabaseTransaction,
        _scope: &ModuleInstallationScope,
        _context: &crate::ModuleCommandContext,
    ) -> Result<(), ModuleInstallationError> {
        let row = tx
            .query_one_raw(Statement::from_string(
                tx.get_database_backend(),
                "SELECT COUNT(*) AS count FROM module_artifact_admissions",
            ))
            .await
            .unwrap()
            .unwrap();
        if self.deny_commit && row.try_get::<i64>("", "count").unwrap() > 0 {
            return Err(ModuleInstallationError::OperatorAuthorizationDenied);
        }
        Ok(())
    }
}

#[tokio::test]
async fn artifact_initial_admission_authorizes_commit_and_receipt_without_registry() {
    verify_authorized_admission(false).await;
}

#[tokio::test]
async fn artifact_initial_admission_platform_authorizes_commit_and_receipt_without_registry() {
    verify_authorized_admission(true).await;
}

async fn verify_authorized_admission(platform: bool) {
    let (db, owner, tenant_id) = dependency_review_fixture().await;
    let scope = if platform {
        ModuleInstallationScope::Platform
    } else {
        ModuleInstallationScope::Tenant { tenant_id }
    };
    let item = dependency_review_package("authorized_admission", 'a', &[]);
    let command = reviewed_admission_command(&owner, &item, scope.clone()).await;
    let receipt_request = crate::ArtifactAdmissionReceiptRequest {
        scope,
        context: command.context.clone(),
        slug: item.descriptor.slug.clone(),
        version: item.descriptor.version.clone(),
        request_digest: command.request_digest().unwrap(),
    };
    let denied = Arc::new(InitialAdmissionTestAuthorizer {
        deny_commit: true,
        ..Default::default()
    });
    let result = owner
        .authorized_artifact_installer(
            FixtureRegistry(item.clone()),
            InMemoryArtifactBlobStore::default(),
            trust_verifier(),
            trust_policy(),
            AllowArtifactPermissionRegistrar,
            denied.clone(),
        )
        .admit(command.clone())
        .await;
    assert!(matches!(
        result,
        Err(ModuleInstallationError::OperatorAuthorizationDenied)
    ));
    assert!(
        denied
            .authorizations
            .load(std::sync::atomic::Ordering::SeqCst)
            >= 2
    );
    let counts = db.query_one_raw(Statement::from_string(DbBackend::Sqlite,
        "SELECT (SELECT COUNT(*) FROM module_artifact_admissions) AS admitted, (SELECT COUNT(*) FROM module_artifact_admission_commands) AS receipts, (SELECT COUNT(*) FROM sys_events WHERE event_type='module.artifact.admitted') AS events"
    )).await.unwrap().unwrap();
    for field in ["admitted", "receipts", "events"] {
        assert_eq!(counts.try_get::<i64>("", field).unwrap(), 0, "{field}");
    }

    let allowed = Arc::new(InitialAdmissionTestAuthorizer::default());
    let committed = owner
        .authorized_artifact_installer(
            FixtureRegistry(item),
            InMemoryArtifactBlobStore::default(),
            trust_verifier(),
            trust_policy(),
            AllowArtifactPermissionRegistrar,
            allowed.clone(),
        )
        .admit(command)
        .await
        .unwrap();
    assert!(committed.created);
    // Admission is not an active binding in either scope.
    assert!(
        owner
            .installation()
            .list_active_for_tenant(tenant_id)
            .await
            .unwrap()
            .is_empty()
    );
    let counts = db.query_one_raw(Statement::from_string(DbBackend::Sqlite,
        "SELECT (SELECT COUNT(*) FROM module_artifact_admission_commands) AS receipts, (SELECT COUNT(*) FROM sys_events WHERE event_type='module.artifact.admitted') AS events, (SELECT COUNT(*) FROM module_artifact_admissions WHERE status = 'active') AS active"
    )).await.unwrap().unwrap();
    assert_eq!(counts.try_get::<i64>("", "receipts").unwrap(), 1);
    assert_eq!(counts.try_get::<i64>("", "events").unwrap(), 1);
    assert_eq!(counts.try_get::<i64>("", "active").unwrap(), 0);
    let mut foreign_scope = receipt_request.clone();
    foreign_scope.scope = if platform {
        ModuleInstallationScope::Tenant { tenant_id }
    } else {
        ModuleInstallationScope::Platform
    };
    foreign_scope.context.tenant_id = if platform { Some(tenant_id) } else { None };
    assert!(
        owner
            .replay_published_artifact_admission(
                foreign_scope,
                AllowArtifactPermissionRegistrar,
                Arc::new(InitialAdmissionTestAuthorizer::default())
            )
            .await
            .unwrap()
            .is_none()
    );

    assert!(matches!(
        owner
            .replay_published_artifact_admission(
                receipt_request.clone(),
                AllowArtifactPermissionRegistrar,
                Arc::new(InitialAdmissionTestAuthorizer {
                    deny_replay: true,
                    ..Default::default()
                }),
            )
            .await,
        Err(ModuleInstallationError::OperatorAuthorizationDenied)
    ));
    let mut wrong = receipt_request.clone();
    wrong.slug = "other_module".into();
    assert!(matches!(
        owner
            .replay_published_artifact_admission(
                wrong,
                AllowArtifactPermissionRegistrar,
                allowed.clone()
            )
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    let mut wrong = receipt_request.clone();
    wrong.request_digest = format!("sha256:{}", "e".repeat(64));
    assert!(matches!(
        owner
            .replay_published_artifact_admission(
                wrong,
                AllowArtifactPermissionRegistrar,
                allowed.clone()
            )
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    let result = owner
        .replay_published_artifact_admission(
            receipt_request,
            AllowArtifactPermissionRegistrar,
            allowed,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.installation_id, committed.installation_id);
    assert!(!result.created);
}

struct ServingPolicyFixture {
    deny_slug: Option<String>,
    seen: Mutex<Vec<String>>,
}

impl crate::ArtifactServingPolicy for ServingPolicyFixture {
    fn authorize_selection(
        &self,
        artifact: &InstalledModuleArtifact,
        evidence: &ArtifactVerificationEvidence,
        policy: &SandboxPolicy,
    ) -> Result<(), ModuleInstallationError> {
        assert_eq!(artifact.reference.digest, evidence.manifest_digest);
        assert_eq!(artifact.release.digest, evidence.payload_digest);
        assert!(policy.limits.wall_clock_ms > 0);
        self.seen
            .lock()
            .unwrap()
            .push(artifact.release.slug.clone());
        if self.deny_slug.as_deref() == Some(artifact.release.slug.as_str()) {
            return Err(ModuleInstallationError::ServingPolicyDenied);
        }
        Ok(())
    }
}

fn serving_authority(
    deny_slug: Option<&str>,
    deny_operator: bool,
    deny_commit: bool,
) -> crate::ArtifactServingAuthorization {
    crate::ArtifactServingAuthorization {
        operator: Arc::new(InitialAdmissionTestAuthorizer {
            deny_commit,
            deny_replay: deny_operator,
            ..Default::default()
        }),
        policy: Some(Arc::new(ServingPolicyFixture {
            deny_slug: deny_slug.map(str::to_owned),
            seen: Mutex::new(Vec::new()),
        })),
    }
}

#[tokio::test]
async fn artifact_serving_policy_authorizes_root_dependencies_and_terminal_replay() {
    let (db, owner, tenant) = dependency_review_fixture().await;
    let scope = ModuleInstallationScope::Tenant { tenant_id: tenant };
    let leaf = dependency_review_package("approval_leaf", 'a', &[]);
    let command = reviewed_admission_command(&owner, &leaf, scope.clone()).await;
    let leaf_id = admit_reviewed_fixture(&owner, leaf, command)
        .await
        .unwrap()
        .installation_id;
    activate_reviewed_fixture(&owner, leaf_id, scope.clone(), 1).await;
    let root = dependency_review_package("approval_root", 'b', &["approval_leaf"]);
    let command = reviewed_admission_command(&owner, &root, scope.clone()).await;
    let root_id = admit_reviewed_fixture(&owner, root, command)
        .await
        .unwrap()
        .installation_id;
    let other = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO tenants (id) VALUES (?1)",
        vec![other.to_string().into()],
    ))
    .await
    .unwrap();
    let foreign_scope = ModuleInstallationScope::Tenant { tenant_id: other };
    let foreign = dependency_review_package("approval_root", 'c', &[]);
    let command = reviewed_admission_command(&owner, &foreign, foreign_scope.clone()).await;
    let foreign_id = admit_reviewed_fixture(&owner, foreign, command)
        .await
        .unwrap()
        .installation_id;

    let read_context = lifecycle_context(Some(tenant));
    let read_store = owner.authorized_artifact_serving(serving_authority(None, false, false));
    let inventory = read_store
        .tenant_artifact_inventory(tenant, &read_context)
        .await
        .unwrap();
    assert_eq!(inventory.len(), 2);
    assert!(inventory.iter().any(|item| item.installation_id == root_id
        && item.status == "admitted"
        && item.revision == "1"));
    let root_row = inventory
        .iter()
        .find(|item| item.installation_id == root_id)
        .unwrap();
    let intent = root_row.tenant_intent.as_ref().unwrap();
    assert!(intent.enabled);
    assert_eq!(intent.revision, "0");
    assert_eq!(intent.expected_revision, "1");
    assert_eq!(
        root_row.capability_grant_revision,
        trust_policy().capability_grant_revision.to_string()
    );
    assert_eq!(root_row.previous_installation_id, None);
    assert!(!root_row.rollback_prohibited);
    assert!(
        inventory
            .iter()
            .any(|item| item.installation_id == leaf_id && item.status == "active")
    );
    assert!(
        !inventory
            .iter()
            .any(|item| item.installation_id == foreign_id)
    );
    assert!(matches!(
        read_store
            .tenant_artifact_inventory(other, &read_context)
            .await,
        Err(ModuleInstallationError::OperatorAuthorizationDenied)
    ));

    let request = ArtifactActivationRequest {
        installation_id: root_id,
        scope: scope.clone(),
        expected_revision: 1,
        context: lifecycle_context(Some(tenant)),
        reason: "Current serving review".into(),
    };
    for (auth, policy_denied) in [
        (serving_authority(Some("approval_leaf"), false, false), true),
        (serving_authority(Some("approval_root"), false, false), true),
        (serving_authority(None, true, false), false),
        (serving_authority(None, false, true), false),
        (
            crate::ArtifactServingAuthorization {
                operator: Arc::new(InitialAdmissionTestAuthorizer::default()),
                policy: None,
            },
            true,
        ),
    ] {
        let result = owner
            .authorized_artifact_serving(auth)
            .activate_artifact(request.clone())
            .await;
        if policy_denied {
            assert!(matches!(
                result,
                Err(ModuleInstallationError::ServingPolicyDenied)
            ));
        } else {
            assert!(matches!(
                result,
                Err(ModuleInstallationError::OperatorAuthorizationDenied)
            ));
        }
        let inventory = owner
            .installation()
            .tenant_artifact_inventory(tenant, &read_context)
            .await
            .unwrap();
        assert!(inventory.iter().any(|item| item.installation_id == root_id
            && item.status == "admitted"
            && item.revision == "1"));
    }
    let policy = Arc::new(ServingPolicyFixture {
        deny_slug: None,
        seen: Mutex::new(Vec::new()),
    });
    let activated = owner
        .authorized_artifact_serving(crate::ArtifactServingAuthorization {
            operator: Arc::new(InitialAdmissionTestAuthorizer::default()),
            policy: Some(policy.clone()),
        })
        .activate_artifact(request.clone())
        .await
        .unwrap();
    assert_eq!(activated.installation_revision, 2);
    assert_eq!(
        policy.seen.lock().unwrap().as_slice(),
        &["approval_root", "approval_leaf"]
    );
    let replay = owner
        .authorized_artifact_serving(crate::ArtifactServingAuthorization {
            operator: Arc::new(InitialAdmissionTestAuthorizer::default()),
            policy: None,
        })
        .activate_artifact(request.clone())
        .await
        .unwrap();
    assert_eq!(replay, activated);
    let governed = owner.authorized_artifact_transitions(serving_authority(None, false, false));
    assert!(matches!(
        governed
            .replay_authorized_governed_activation(&request)
            .await,
        Err(crate::GovernedArtifactTransitionError::Conflict(_))
    ));
    assert!(matches!(
        owner
            .authorized_artifact_serving(serving_authority(None, true, false))
            .activate_artifact(request)
            .await,
        Err(ModuleInstallationError::OperatorAuthorizationDenied)
    ));
}

#[tokio::test]
async fn artifact_serving_policy_rechecks_retained_rollback_target() {
    let (_db, owner, tenant) = dependency_review_fixture().await;
    let scope = ModuleInstallationScope::Tenant { tenant_id: tenant };
    let old = dependency_review_package("approval_rollback", 'a', &[]);
    let command = reviewed_admission_command(&owner, &old, scope.clone()).await;
    let old_id = admit_reviewed_fixture(&owner, old, command)
        .await
        .unwrap()
        .installation_id;
    activate_reviewed_fixture(&owner, old_id, scope.clone(), 1).await;
    let mut new = dependency_review_package("approval_rollback", 'b', &[]);
    new.descriptor.version = "2.0.0".into();
    let command = reviewed_admission_command(&owner, &new, scope.clone()).await;
    let new_id = admit_reviewed_fixture(&owner, new, command)
        .await
        .unwrap()
        .installation_id;
    activate_reviewed_fixture(&owner, new_id, scope.clone(), 1).await;
    let inventory = owner
        .authorized_artifact_serving(serving_authority(None, false, false))
        .tenant_artifact_inventory(tenant, &lifecycle_context(Some(tenant)))
        .await
        .unwrap();
    let source = inventory
        .iter()
        .find(|item| item.installation_id == new_id)
        .unwrap();
    let target = inventory
        .iter()
        .find(|item| item.installation_id == old_id)
        .unwrap();
    assert_eq!(
        source.previous_installation_id,
        Some(target.installation_id)
    );
    assert_eq!(target.status, "inactive");
    assert_eq!(
        target.capability_grant_revision,
        trust_policy().capability_grant_revision.to_string()
    );
    let rollback = ArtifactRollbackRequest {
        installation_id: new_id,
        scope,
        expected_revision: 2,
        context: lifecycle_context(Some(tenant)),
        reason: "Restore reviewed predecessor".into(),
        target_capability_grant_revision: trust_policy().capability_grant_revision,
    };
    assert!(matches!(
        owner
            .authorized_artifact_serving(serving_authority(Some("approval_rollback"), false, false))
            .rollback_artifact(rollback.clone())
            .await,
        Err(ModuleInstallationError::ServingPolicyDenied)
    ));
    let receipt = owner
        .authorized_artifact_serving(serving_authority(None, false, false))
        .rollback_artifact(rollback.clone())
        .await
        .unwrap();
    assert_eq!(receipt.target_installation_id, old_id);
    let replay = owner
        .authorized_artifact_serving(crate::ArtifactServingAuthorization {
            operator: Arc::new(InitialAdmissionTestAuthorizer::default()),
            policy: None,
        })
        .rollback_artifact(rollback)
        .await
        .unwrap();
    assert_eq!(receipt, replay);
}

/// Smoke is an injected test port; actual selection, receipts, checkpoint
/// and recovery remain the real owner, using a migrated SQLite database.
struct PlatformLifecycleReadinessProbe {
    pool: crate::ExecutorPoolIdentity,
    kind: ArtifactPayloadKind,
    calls: std::sync::atomic::AtomicUsize,
    fail: std::sync::atomic::AtomicBool,
}
#[async_trait]
impl crate::ExecutorReadinessProbe for PlatformLifecycleReadinessProbe {
    fn pool_identity(&self) -> Result<crate::ExecutorPoolIdentity, crate::ExecutorReadinessError> {
        Ok(self.pool.clone())
    }
    fn supports_payload_kind(&self, kind: ArtifactPayloadKind) -> bool {
        self.kind == kind
    }
    fn has_capability_route(&self, _capability: &str) -> bool {
        true
    }
    async fn execute_smoke(
        &self,
        request: crate::ExecutorSmokeProbeRequest<'_>,
    ) -> Result<crate::ExecutorSmokeProbeOutcome, crate::ExecutorReadinessError> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(request.artifact.scope, ModuleInstallationScope::Platform);
        if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(crate::ExecutorReadinessError::SmokeExecutionFailed(
                "fixture smoke denied".into(),
            ));
        }
        Ok(crate::ExecutorSmokeProbeOutcome {
            binding_id: request.binding.id.clone(),
            output_digest: format!("sha256:{}", "e".repeat(64)),
        })
    }
}

#[tokio::test]
async fn platform_artifact_lifecycle_governed_checks_all_applicable_pools_and_rolls_back() {
    let (db, owner, _) = dependency_review_fixture().await;
    let scope = ModuleInstallationScope::Platform;
    let blobs = Arc::new(InMemoryArtifactBlobStore::default());
    let make = |marker, version: &str| {
        let mut item = dependency_review_package("platform_governed", marker, &[]);
        item.descriptor.version = version.into();
        let payload =
            format!("// fixture {version}\nlet result = input.value; result").into_bytes();
        item.descriptor.artifact_digest = crate::installation::sha256_digest(&payload);
        item.payload = ArtifactPayloadSource::Bytes(payload);
        let schema = serde_json::json!({"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object"});
        let digest = crate::canonical_schema_digest(&schema);
        item.descriptor.schema_documents = vec![crate::ArtifactSchemaDocument {
            digest: digest.clone(),
            document: schema,
        }];
        item.descriptor.permissions = vec![crate::ArtifactPermissionDescriptor {
            key: "platform_governed.read".into(),
            localizations: vec![rustok_api::ArtifactPermissionLocalization {
                locale: "en".into(),
                label: "Read".into(),
                description: "Read fixture".into(),
            }],
        }];
        item.descriptor.bindings = vec![crate::ModuleRuntimeBinding {
            id: "platform_governed.smoke".into(),
            kind: crate::ModuleRuntimeBindingKind::ActivationSmoke,
            entrypoint: "main".into(),
            input_schema_digest: digest.clone(),
            output_schema_digest: digest,
            permission: "platform_governed.read".into(),
            idempotency: crate::ModuleBindingIdempotency::None,
            limit_profile: "standard".into(),
            capabilities: vec![],
            event_topics: vec![],
            schedule: None,
            http: None,
        }];
        item
    };
    let mut ids = Vec::new();
    for item in [make('a', "1.0.0"), make('b', "2.0.0")] {
        if let ArtifactPayloadSource::Bytes(bytes) = &item.payload {
            blobs
                .put_verified(&item.descriptor.artifact_digest, bytes)
                .await
                .unwrap();
        } else {
            panic!("fixture requires byte payload");
        }
        ids.push(admit_selection_fixture(&owner, item, scope.clone()).await);
    }
    activate_reviewed_fixture(&owner, ids[0], scope.clone(), 1).await;
    let pool = |name: &str| crate::ExecutorPoolIdentity {
        pool_id: name.into(),
        pool_generation: 1,
        fingerprint: crate::RuntimeFingerprint {
            executor_binary_digest: format!("sha256:{}", "a".repeat(64)),
            engine_build_digest: format!("sha256:{}", "b".repeat(64)),
            engine_config_revision: "fixture".into(),
            isolated_worker_image_digest: None,
            target_cpu_contract: "x86_64".into(),
            runtime_abi: rustok_sandbox::RHAI_SANDBOX_RUNTIME_ABI.into(),
        },
        placement: rustok_sandbox::SandboxExecutorPlacement::InProcess,
        placement_attestation: None,
    };
    let pools = vec![pool("rhai-one"), pool("rhai-two"), pool("wasm-only")];
    let probes = pools
        .iter()
        .enumerate()
        .map(|(i, p)| {
            Arc::new(PlatformLifecycleReadinessProbe {
                pool: p.clone(),
                kind: if i == 2 {
                    ArtifactPayloadKind::WasmComponent
                } else {
                    ArtifactPayloadKind::Rhai
                },
                calls: std::sync::atomic::AtomicUsize::new(0),
                fail: std::sync::atomic::AtomicBool::new(false),
            })
        })
        .collect::<Vec<_>>();
    let services = probes
        .iter()
        .map(|probe| owner.executor_readiness(blobs.clone(), probe.clone()))
        .collect::<Vec<_>>();
    let command = crate::GovernedArtifactTransitionCommand {
        candidate_installation_id: ids[1],
        scope: scope.clone(),
        expected_candidate_revision: 1,
        context: lifecycle_context(None),
        reason: "reviewed scoped upgrade".into(),
        actor_can_manage_modules: true,
        placement_policy: crate::OwnerPlacementPolicy {
            policy_revision: 1,
            required_placement: rustok_sandbox::SandboxExecutorPlacement::InProcess,
            allow_in_process_fallback: false,
        },
        required_pools: pools,
        observation_duration: std::time::Duration::from_secs(60),
    };
    let transitions = owner.authorized_artifact_transitions(serving_authority(None, false, false));
    assert!(matches!(
        transitions
            .start_governed_automatic_artifact_transition(command.clone(), &services[..2])
            .await,
        Err(crate::GovernedArtifactTransitionError::InvalidCommand(_))
    ));
    assert_selection_status(&db, ids[0], "active", 2).await;
    assert_selection_status(&db, ids[1], "admitted", 1).await;
    probes[1]
        .fail
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(matches!(
        transitions
            .start_governed_automatic_artifact_transition(command.clone(), &services)
            .await,
        Err(crate::GovernedArtifactTransitionError::Readiness(
            crate::ExecutorReadinessError::SmokeExecutionFailed(_)
        ))
    ));
    assert_selection_status(&db, ids[0], "active", 2).await;
    assert_selection_status(&db, ids[1], "admitted", 1).await;
    probes[1]
        .fail
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let receipt = transitions
        .start_governed_automatic_artifact_transition(command.clone(), &services)
        .await
        .unwrap();
    assert_eq!(receipt.readiness_receipt_ids.len(), 4);
    assert_eq!(receipt.activation.predecessor_installation_id, Some(ids[0]));
    assert!(matches!(
        receipt.checkpoint.state,
        crate::ModuleTransitionState::Observing { .. }
    ));
    for (index, probe) in probes.iter().enumerate() {
        assert_eq!(
            probe.calls.load(std::sync::atomic::Ordering::SeqCst),
            match index {
                0 => 4,
                1 => 3,
                _ => 0,
            }
        );
    }
    let request = ArtifactActivationRequest {
        installation_id: ids[1],
        scope: scope.clone(),
        expected_revision: 1,
        context: command.context,
        reason: command.reason,
    };
    let replay = transitions
        .replay_authorized_governed_activation(&request)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(replay.activation, receipt.activation);
    assert!(replay.resumed);
    let rollback = TransitionRollbackRequest {
        operation_id: receipt.checkpoint.operation_id,
        expected_checkpoint_revision: Some(receipt.checkpoint.revision),
        scope,
        context: lifecycle_context(None),
        reason: "operator recovery".into(),
    };
    let restored = owner
        .authorized_artifact_serving(serving_authority(None, false, false))
        .rollback_transition_operation(rollback.clone())
        .await
        .unwrap();
    assert_eq!(restored.target_installation_id, ids[0]);
    assert_eq!(
        owner
            .authorized_artifact_serving(serving_authority(None, false, false))
            .rollback_transition_operation(rollback)
            .await
            .unwrap(),
        restored
    );
}

#[tokio::test]
async fn platform_artifact_lifecycle_preserves_withdrawal_and_scope_on_activation_rollback() {
    let (db, owner, tenant_id) = dependency_review_fixture().await;
    let platform = ModuleInstallationScope::Platform;
    let tenant = ModuleInstallationScope::Tenant { tenant_id };
    let old = admit_selection_fixture(
        &owner,
        dependency_review_package("platform_lifecycle", 'a', &[]),
        platform.clone(),
    )
    .await;
    let mut update = dependency_review_package("platform_lifecycle", 'b', &[]);
    update.descriptor.version = "2.0.0".into();
    let candidate = admit_selection_fixture(&owner, update, platform.clone()).await;
    let tenant_only = admit_selection_fixture(
        &owner,
        dependency_review_package("tenant_only", 'c', &[]),
        tenant.clone(),
    )
    .await;
    let store = owner.authorized_artifact_serving(serving_authority(None, false, false));
    let inventory = store
        .platform_artifact_inventory(&lifecycle_context(None))
        .await
        .unwrap();
    assert_eq!(inventory.len(), 2);
    assert!(
        inventory
            .iter()
            .all(|item| item.scope_kind == "platform" && item.tenant_intent.is_none())
    );
    assert!(
        !inventory
            .iter()
            .any(|item| item.installation_id == tenant_only)
    );
    assert!(
        owner
            .installation()
            .platform_artifact_inventory(&lifecycle_context(None))
            .await
            .is_err()
    );
    assert!(
        store
            .platform_artifact_inventory(&lifecycle_context(Some(tenant_id)))
            .await
            .is_err()
    );
    let activate = |id| ArtifactActivationRequest {
        installation_id: id,
        scope: platform.clone(),
        expected_revision: 1,
        context: lifecycle_context(None),
        reason: "reviewed platform fixture".into(),
    };
    let initial = activate(old);
    assert!(matches!(
        owner
            .authorized_artifact_serving(serving_authority(
                Some("platform_lifecycle"),
                false,
                false
            ))
            .activate_artifact(initial.clone())
            .await,
        Err(ModuleInstallationError::ServingPolicyDenied)
    ));
    store.activate_artifact(initial.clone()).await.unwrap();
    // This tenant opted out of the current platform default. An upgrade must
    // not silently resurrect it merely because the new release lacks a row.
    let disable = |id| ArtifactTenantDisableRequest {
        installation_id: id,
        tenant_id,
        expected_revision: 1,
        context: lifecycle_context(Some(tenant_id)),
        reason: "tenant withdrawal".into(),
    };
    store
        .disable_artifact_for_tenant(disable(old))
        .await
        .unwrap();
    let promote = activate(candidate);
    assert!(matches!(store.activate_artifact(promote.clone()).await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(message)) if message.contains("withdraw")));
    assert_selection_status(&db, old, "active", 2).await;
    assert_selection_status(&db, candidate, "admitted", 1).await;
    store
        .disable_artifact_for_tenant(disable(candidate))
        .await
        .unwrap();
    let receipt = store.activate_artifact(promote.clone()).await.unwrap();
    assert_eq!(receipt.predecessor_installation_id, Some(old));
    assert_eq!(store.activate_artifact(promote).await.unwrap(), receipt);
    assert!(
        owner
            .installation()
            .list_active_for_tenant(tenant_id)
            .await
            .unwrap()
            .is_empty()
    );
    let inventory = store
        .platform_artifact_inventory(&lifecycle_context(None))
        .await
        .unwrap();
    assert_eq!(
        inventory
            .iter()
            .find(|item| item.installation_id == candidate)
            .unwrap()
            .previous_installation_id,
        Some(old)
    );
    let rollback = ArtifactRollbackRequest {
        installation_id: candidate,
        scope: platform,
        expected_revision: 2,
        context: lifecycle_context(None),
        reason: "retained platform predecessor".into(),
        target_capability_grant_revision: trust_policy().capability_grant_revision,
    };
    assert!(matches!(
        owner
            .authorized_artifact_serving(serving_authority(
                Some("platform_lifecycle"),
                false,
                false
            ))
            .rollback_artifact(rollback.clone())
            .await,
        Err(ModuleInstallationError::ServingPolicyDenied)
    ));
    let restored = store.rollback_artifact(rollback.clone()).await.unwrap();
    assert_eq!(restored.target_installation_id, old);
    assert_eq!(store.rollback_artifact(rollback).await.unwrap(), restored);
    assert!(
        owner
            .installation()
            .list_active_for_tenant(tenant_id)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn artifact_tenant_intent_and_removal_require_current_operator_and_fallback_policy() {
    let (db, owner, tenant_id) = dependency_review_fixture().await;
    let tenant = ModuleInstallationScope::Tenant { tenant_id };
    let platform = ModuleInstallationScope::Platform;
    let leaf = admit_selection_fixture(
        &owner,
        dependency_review_package("approval_fallback_leaf", 'a', &[]),
        platform.clone(),
    )
    .await;
    activate_reviewed_fixture(&owner, leaf, platform.clone(), 1).await;
    let fallback = admit_selection_fixture(
        &owner,
        dependency_review_package("approval_fallback_root", 'b', &["approval_fallback_leaf"]),
        platform.clone(),
    )
    .await;
    activate_reviewed_fixture(&owner, fallback, platform, 1).await;
    let shadow = admit_selection_fixture(
        &owner,
        dependency_review_package("approval_fallback_root", 'c', &[]),
        tenant.clone(),
    )
    .await;
    activate_reviewed_fixture(&owner, shadow, tenant.clone(), 1).await;

    let inventory = owner
        .authorized_artifact_serving(serving_authority(None, false, false))
        .tenant_artifact_inventory(tenant_id, &lifecycle_context(Some(tenant_id)))
        .await
        .unwrap();
    let inherited = inventory
        .iter()
        .find(|item| item.installation_id == fallback)
        .unwrap();
    assert_eq!(inherited.scope_kind, "platform");
    assert!(inherited.tenant_intent.as_ref().unwrap().enabled);
    assert_eq!(inherited.previous_installation_id, None);
    assert!(inherited.rollback_prohibited);
    let tenant_row = inventory
        .iter()
        .find(|item| item.installation_id == shadow)
        .unwrap();
    assert_eq!(tenant_row.scope_kind, "tenant");

    let no_policy = || crate::ArtifactServingAuthorization {
        operator: Arc::new(InitialAdmissionTestAuthorizer::default()),
        policy: None,
    };
    let disable = ArtifactTenantDisableRequest {
        installation_id: shadow,
        tenant_id,
        expected_revision: 1,
        context: lifecycle_context(Some(tenant_id)),
        reason: "review the fallback".into(),
    };
    for authority in [
        serving_authority(Some("approval_fallback_leaf"), false, false),
        serving_authority(Some("approval_fallback_root"), false, false),
        no_policy(),
    ] {
        assert!(matches!(
            owner
                .authorized_artifact_serving(authority)
                .disable_artifact_for_tenant(disable.clone())
                .await,
            Err(ModuleInstallationError::ServingPolicyDenied)
        ));
    }
    for authority in [
        serving_authority(None, true, false),
        serving_authority(None, false, true),
    ] {
        assert!(matches!(
            owner
                .authorized_artifact_serving(authority)
                .disable_artifact_for_tenant(disable.clone())
                .await,
            Err(ModuleInstallationError::OperatorAuthorizationDenied)
        ));
    }
    assert_eq!(
        owner
            .installation()
            .artifact_tenant_lifecycle_snapshot(shadow, tenant_id)
            .await
            .unwrap()
            .revision,
        0
    );
    let deactivation = ArtifactDeactivationRequest {
        installation_id: shadow,
        scope: tenant.clone(),
        expected_revision: 2,
        context: lifecycle_context(Some(tenant_id)),
        reason: "retire reviewed shadow".into(),
    };
    assert!(matches!(
        owner
            .authorized_artifact_serving(serving_authority(
                Some("approval_fallback_leaf"),
                false,
                false
            ))
            .deactivate_artifact(deactivation.clone())
            .await,
        Err(ModuleInstallationError::ServingPolicyDenied)
    ));
    assert_selection_status(&db, shadow, "active", 2).await;
    // The execution resolver prefers a tenant-specific platform sandbox
    // policy. A stale override must not be masked by the approved base row.
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO module_artifact_sandbox_policies (installation_id, tenant_id, capability_grant_revision, policy, created_at)
         SELECT installation_id, ?1, capability_grant_revision + 1, policy, created_at
         FROM module_artifact_sandbox_policies WHERE installation_id = ?2 AND tenant_id IS NULL",
        vec![tenant_id.to_string().into(), leaf.to_string().into()],
    )).await.unwrap();
    assert!(matches!(
        owner
            .authorized_artifact_serving(serving_authority(None, false, false))
            .disable_artifact_for_tenant(disable.clone())
            .await,
        Err(ModuleInstallationError::ServingPolicyDenied)
    ));
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "DELETE FROM module_artifact_sandbox_policies WHERE installation_id = ?1 AND tenant_id = ?2",
        vec![leaf.to_string().into(), tenant_id.to_string().into()],
    )).await.unwrap();
    let receipt = owner
        .authorized_artifact_serving(serving_authority(None, false, false))
        .disable_artifact_for_tenant(disable.clone())
        .await
        .unwrap();
    assert_eq!(receipt.revision, 2);
    assert_eq!(
        owner
            .authorized_artifact_serving(no_policy())
            .disable_artifact_for_tenant(disable.clone())
            .await
            .unwrap(),
        receipt
    );
    assert!(matches!(
        owner
            .authorized_artifact_serving(serving_authority(None, true, false))
            .disable_artifact_for_tenant(disable.clone())
            .await,
        Err(ModuleInstallationError::OperatorAuthorizationDenied)
    ));
    let mut foreign_actor = disable.clone();
    foreign_actor.context.actor_id = Uuid::new_v4();
    assert!(matches!(
        owner
            .authorized_artifact_serving(no_policy())
            .disable_artifact_for_tenant(foreign_actor)
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    let mut enable = ArtifactTenantEnableRequest {
        installation_id: shadow,
        tenant_id,
        expected_revision: 1,
        context: lifecycle_context(Some(tenant_id)),
        reason: "restore shadow".into(),
    };
    // A distinct first-review command must not be admitted after revision 1
    // was consumed by the first write.
    assert!(matches!(
        owner
            .authorized_artifact_serving(serving_authority(None, false, false))
            .enable_artifact_for_tenant(enable.clone())
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    enable.expected_revision = receipt.revision;
    assert!(matches!(
        owner
            .authorized_artifact_serving(no_policy())
            .enable_artifact_for_tenant(enable.clone())
            .await,
        Err(ModuleInstallationError::ServingPolicyDenied)
    ));
    let enabled = owner
        .authorized_artifact_serving(serving_authority(None, false, false))
        .enable_artifact_for_tenant(enable)
        .await
        .unwrap();
    assert_eq!(enabled.revision, 3);
    // A fresh enable of the already-effective selection is not a receipt replay.
    assert!(matches!(
        owner
            .authorized_artifact_serving(no_policy())
            .enable_artifact_for_tenant(ArtifactTenantEnableRequest {
                installation_id: shadow,
                tenant_id,
                expected_revision: enabled.revision,
                context: lifecycle_context(Some(tenant_id)),
                reason: "review current enabled intent".into(),
            })
            .await,
        Err(ModuleInstallationError::ServingPolicyDenied)
    ));
    // A tenant may withdraw its unused fallback even with no deployment policy.
    owner
        .authorized_artifact_serving(no_policy())
        .disable_artifact_for_tenant(ArtifactTenantDisableRequest {
            installation_id: fallback,
            tenant_id,
            expected_revision: 1,
            context: lifecycle_context(Some(tenant_id)),
            reason: "withdraw inherited fallback".into(),
        })
        .await
        .unwrap();
    // Removing the only effective provider is safe without a replacement policy.
    assert!(matches!(
        owner
            .authorized_artifact_serving(serving_authority(None, false, true))
            .deactivate_artifact(deactivation.clone())
            .await,
        Err(ModuleInstallationError::OperatorAuthorizationDenied)
    ));
    assert_selection_status(&db, shadow, "active", 2).await;
    let deactivated = owner
        .authorized_artifact_serving(no_policy())
        .deactivate_artifact(deactivation.clone())
        .await
        .unwrap();
    assert_eq!(
        owner
            .authorized_artifact_serving(no_policy())
            .deactivate_artifact(deactivation)
            .await
            .unwrap(),
        deactivated
    );
    let uninstall = ArtifactUninstallRequest {
        installation_id: shadow,
        scope: tenant,
        expected_revision: deactivated.revision,
        context: lifecycle_context(Some(tenant_id)),
        reason: "remove inactive installation".into(),
    };
    for authority in [
        serving_authority(None, true, false),
        serving_authority(None, false, true),
    ] {
        assert!(matches!(
            owner
                .authorized_artifact_serving(authority)
                .uninstall_artifact(uninstall.clone())
                .await,
            Err(ModuleInstallationError::OperatorAuthorizationDenied)
        ));
    }
    assert_selection_status(&db, shadow, "inactive", deactivated.revision).await;
    let removed = owner
        .authorized_artifact_serving(no_policy())
        .uninstall_artifact(uninstall.clone())
        .await
        .unwrap();
    assert_eq!(
        owner
            .authorized_artifact_serving(no_policy())
            .uninstall_artifact(uninstall.clone())
            .await
            .unwrap(),
        removed
    );
    assert!(matches!(
        owner
            .authorized_artifact_serving(serving_authority(None, true, false))
            .uninstall_artifact(uninstall)
            .await,
        Err(ModuleInstallationError::OperatorAuthorizationDenied)
    ));
}

#[tokio::test]
async fn artifact_operator_finalize_checks_current_authority_and_replay() {
    let (db, owner, tenant) = dependency_review_fixture().await;
    let scope = ModuleInstallationScope::Tenant { tenant_id: tenant };
    let id = admit_selection_fixture(
        &owner,
        dependency_review_package("finalize_approval", 'a', &[]),
        scope.clone(),
    )
    .await;
    activate_reviewed_fixture(&owner, id, scope, 1).await;
    let operation_id = Uuid::new_v4();
    let now = chrono::Utc::now();
    let checkpoint = crate::ModuleTransitionCheckpoint {
        operation_id,
        revision: 1,
        module_slug: "finalize_approval".into(),
        tenant_id: Some(tenant),
        predecessor_digest: None,
        candidate_digest: format!("sha256:{}", "a".repeat(64)),
        state: crate::ModuleTransitionState::Observing {
            timeout_at: now + chrono::Duration::minutes(5),
        },
        security_epoch: crate::GlobalSecurityEpoch::INITIAL,
        fences: crate::ConflictFenceSet::new(Vec::new()),
        recovery_attempt_count: 0,
        created_at: now,
        updated_at: now,
    };
    TransitionCheckpointStore::save_checkpoint_for_test(&db, &checkpoint)
        .await
        .unwrap();
    let command = crate::ModuleTransitionFinalizeCommand {
        operation_id,
        expected_revision: 1,
        context: lifecycle_context(Some(tenant)),
        actor_can_manage_modules: true,
    };
    for auth in [
        serving_authority(None, true, false),
        serving_authority(None, false, true),
    ] {
        assert!(matches!(
            owner
                .authorized_artifact_transitions(auth)
                .finalize(command.clone())
                .await,
            Err(crate::ModuleTransitionServiceError::AuthorizationDenied)
        ));
        assert_eq!(
            owner
                .transitions()
                .checkpoint(operation_id, Some(tenant))
                .await
                .unwrap()
                .unwrap(),
            checkpoint
        );
    }
    let no_policy = || crate::ArtifactServingAuthorization {
        operator: Arc::new(InitialAdmissionTestAuthorizer::default()),
        policy: None,
    };
    let receipt = owner
        .authorized_artifact_transitions(no_policy())
        .finalize(command.clone())
        .await
        .unwrap();
    assert!(receipt.created);
    assert_eq!(receipt.checkpoint.revision, 2);
    let replay = owner
        .authorized_artifact_transitions(no_policy())
        .finalize(command.clone())
        .await
        .unwrap();
    assert!(!replay.created);
    assert_eq!(receipt.checkpoint, replay.checkpoint);
    assert!(matches!(
        owner
            .authorized_artifact_transitions(serving_authority(None, true, false))
            .finalize(command)
            .await,
        Err(crate::ModuleTransitionServiceError::AuthorizationDenied)
    ));
}

/// Two independent connections to a disposable database exercise the real
/// installation owner, with explicit registry/verifier/policy test ports.
#[tokio::test]
#[ignore = "requires disposable RUSTOK_MODULES_TEST_DATABASE_URL with CREATE DATABASE privileges"]
async fn postgres_artifact_replica_review_confirmation_replay_and_rollback() {
    use rustok_test_utils::{
        postgres_fixture::with_postgres_database, unique_postgres_database_name,
    };
    let admin_url = std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap();
    let name = unique_postgres_database_name("artifact_operator_replica");
    with_postgres_database(&admin_url, &name, |fixture| async move {
        let db = fixture.connection();
        db.execute_unprepared("CREATE TABLE tenants (id UUID PRIMARY KEY NOT NULL); CREATE VIEW tenant_identity_keys AS SELECT id FROM tenants; CREATE TABLE platform_state (id TEXT PRIMARY KEY, revision BIGINT NOT NULL, manifest_json JSONB NOT NULL, manifest_hash TEXT NOT NULL, updated_by TEXT, created_at TIMESTAMPTZ NOT NULL, updated_at TIMESTAMPTZ NOT NULL)").await?;
        rustok_outbox::SysEventsMigration.up(&SchemaManager::new(&db)).await?;
        crate::ModuleControlPlane::new(db.clone()).composition()
            .ensure_active_snapshot(&json!({"modules":{"native_reserved":{}}}), "replica-fixture").await.unwrap();
        // PostgreSQL migrations are transaction-bound just as in the host
        // migrator; several schema guards deliberately use LOCK TABLE.
        for migration in crate::ModulesModule.migrations() {
            let transaction = db.begin().await?;
            migration.up(&SchemaManager::new(&transaction)).await.unwrap_or_else(|error| panic!("migration {}: {error}", migration.name()));
            transaction.commit().await?;
        }
        let tenant_id = Uuid::new_v4();
        db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres, "INSERT INTO tenants (id) VALUES ($1)", vec![tenant_id.into()])).await?;
        let a = crate::ModuleControlPlane::new(fixture.connect().await?);
        let b = crate::ModuleControlPlane::new(fixture.connect().await?);
        let tenant = ModuleInstallationScope::Tenant { tenant_id };
        let package = dependency_review_package("replica_approval", 'a', &[]);
        let command = reviewed_admission_command(&a, &package, tenant.clone()).await;
        let receipt_request = crate::ArtifactAdmissionReceiptRequest {
            scope: tenant.clone(),
            context: command.context.clone(),
            slug: package.descriptor.slug.clone(),
            version: package.descriptor.version.clone(),
            request_digest: command.request_digest().unwrap(),
        };
        let installer = |owner: &crate::ModuleControlPlane| owner.authorized_artifact_installer(
            FixtureRegistry(package.clone()), InMemoryArtifactBlobStore::default(),
            trust_verifier(), trust_policy(), AllowArtifactPermissionRegistrar,
            Arc::new(InitialAdmissionTestAuthorizer::default())
        );
        let left = installer(&a);
        let right = installer(&b);
        let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            tokio::join!(left.admit(command.clone()), right.admit(command.clone()))
        }).await.expect("replicas finish without lock inversion");
        let first = first.unwrap();
        let second = second.unwrap();
        assert_eq!(first.installation_id, second.installation_id);
        assert_ne!(first.created, second.created);
        let replay = b.replay_published_artifact_admission(receipt_request,
            AllowArtifactPermissionRegistrar, Arc::new(InitialAdmissionTestAuthorizer::default()))
            .await.unwrap().unwrap();
        assert_eq!(replay.installation_id, first.installation_id);
        assert!(!replay.created);
        let counts = db.query_one_raw(Statement::from_string(DbBackend::Postgres,
            "SELECT (SELECT COUNT(*) FROM module_artifact_admissions) AS admitted, (SELECT COUNT(*) FROM module_artifact_admission_commands) AS receipts, (SELECT COUNT(*) FROM sys_events WHERE event_type = 'module.artifact.admitted') AS events, (SELECT COUNT(*) FROM module_artifact_admissions WHERE status = 'active') AS active"
        )).await?.unwrap();
        for field in ["admitted","receipts","events"] { assert_eq!(counts.try_get::<i64>("",field)?,1); }
        assert_eq!(counts.try_get::<i64>("","active")?,0);
        let activate = ArtifactActivationRequest { installation_id: first.installation_id, scope: tenant.clone(), expected_revision: 1, context: lifecycle_context(Some(tenant_id)), reason: "activate exact verified candidate".into() };
        let selected = b.authorized_artifact_serving(serving_authority(None,false,false)).activate_artifact(activate.clone()).await.unwrap();
        assert_eq!(a.authorized_artifact_serving(serving_authority(None,false,false)).activate_artifact(activate).await.unwrap(), selected);
        let mut next = dependency_review_package("replica_approval", 'b', &[]);
        next.descriptor.version = "2.0.0".into();
        let update = reviewed_admission_command(&a, &next, tenant.clone()).await;
        let new = b.authorized_artifact_installer(FixtureRegistry(next), InMemoryArtifactBlobStore::default(), trust_verifier(), trust_policy(), AllowArtifactPermissionRegistrar, Arc::new(InitialAdmissionTestAuthorizer::default())).admit(update).await.unwrap();
        a.authorized_artifact_serving(serving_authority(None,false,false)).activate_artifact(ArtifactActivationRequest {
            installation_id: new.installation_id, scope: tenant.clone(), expected_revision: 1,
            context: lifecycle_context(Some(tenant_id)), reason: "activate exact upgrade".into(),
        }).await.unwrap();
        let rollback = ArtifactRollbackRequest { installation_id: new.installation_id, scope: tenant, expected_revision: 2,
            context: lifecycle_context(Some(tenant_id)), reason: "restore retained predecessor".into(), target_capability_grant_revision: trust_policy().capability_grant_revision };
        assert!(matches!(b.authorized_artifact_serving(serving_authority(Some("replica_approval"),false,false)).rollback_artifact(rollback.clone()).await, Err(ModuleInstallationError::ServingPolicyDenied)));
        let restored = b.authorized_artifact_serving(serving_authority(None,false,false)).rollback_artifact(rollback.clone()).await.unwrap();
        assert_eq!(restored.target_installation_id, first.installation_id);
        assert_eq!(a.authorized_artifact_serving(serving_authority(None,false,false)).rollback_artifact(rollback).await.unwrap(), restored);
        let inventory = a.authorized_artifact_serving(serving_authority(None,false,false)).tenant_artifact_inventory(tenant_id, &lifecycle_context(Some(tenant_id))).await.unwrap();
        assert_eq!(inventory.iter().filter(|item| item.status == "active").count(),1);
        assert!(inventory.iter().any(|item| item.installation_id == first.installation_id && item.status == "active"));
        // A platform command has no synthetic tenant identity. Even reusing
        // a tenant command's actor and key cannot alias its receipt.
        let platform = ModuleInstallationScope::Platform;
        let platform_package = dependency_review_package("platform_replica_approval", 'c', &[]);
        let mut platform_command = reviewed_admission_command(&a, &platform_package, platform.clone()).await;
        platform_command.context.actor_id = command.context.actor_id;
        platform_command.context.idempotency_key = command.context.idempotency_key;
        let platform_receipt = crate::ArtifactAdmissionReceiptRequest {
            scope: platform.clone(), context: platform_command.context.clone(),
            slug: platform_package.descriptor.slug.clone(), version: platform_package.descriptor.version.clone(),
            request_digest: platform_command.request_digest().unwrap(),
        };
        let installer = |owner: &crate::ModuleControlPlane| owner.authorized_artifact_installer(
            FixtureRegistry(platform_package.clone()), InMemoryArtifactBlobStore::default(),
            trust_verifier(), trust_policy(), AllowArtifactPermissionRegistrar,
            Arc::new(InitialAdmissionTestAuthorizer::default())
        );
        let left = installer(&a);
        let right = installer(&b);
        let (first_platform, second_platform) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            tokio::join!(left.admit(platform_command.clone()), right.admit(platform_command.clone()))
        }).await.expect("platform replicas finish without lock inversion");
        let first_platform = first_platform.unwrap();
        let second_platform = second_platform.unwrap();
        assert_eq!(first_platform.installation_id, second_platform.installation_id);
        assert_ne!(first_platform.created, second_platform.created);
        assert_ne!(first_platform.installation_id, first.installation_id);
        let receipt = b.replay_published_artifact_admission(platform_receipt.clone(),
            AllowArtifactPermissionRegistrar, Arc::new(InitialAdmissionTestAuthorizer::default()))
            .await.unwrap().unwrap();
        assert_eq!(receipt.installation_id, first_platform.installation_id);
        let mut wrong_actor = platform_receipt.clone();
        wrong_actor.context.actor_id = Uuid::new_v4();
        assert!(a.replay_published_artifact_admission(wrong_actor,
            AllowArtifactPermissionRegistrar, Arc::new(InitialAdmissionTestAuthorizer::default()))
            .await.unwrap().is_none());
        assert!(matches!(a.replay_published_artifact_admission(platform_receipt,
            AllowArtifactPermissionRegistrar, Arc::new(InitialAdmissionTestAuthorizer { deny_replay: true, ..Default::default() }))
            .await, Err(ModuleInstallationError::OperatorAuthorizationDenied)));
        let platform_counts = db.query_one_raw(Statement::from_string(DbBackend::Postgres,
            "SELECT (SELECT COUNT(*) FROM module_artifact_admission_commands WHERE scope_kind = 'platform') AS receipts, (SELECT COUNT(*) FROM module_artifact_admissions a JOIN module_artifact_installations i ON a.installation_id = i.installation_id WHERE i.scope_kind = 'platform' AND a.status = 'active') AS active, (SELECT COUNT(*) FROM sys_events WHERE event_type = 'module.artifact.admitted' AND tenant_id IS NULL) AS events"
        )).await?.unwrap();
        assert_eq!(platform_counts.try_get::<i64>("", "receipts")?, 1);
        assert_eq!(platform_counts.try_get::<i64>("", "active")?, 0);
        assert_eq!(platform_counts.try_get::<i64>("", "events")?, 1);
        let inventory_after = b.authorized_artifact_serving(serving_authority(None,false,false)).tenant_artifact_inventory(tenant_id, &lifecycle_context(Some(tenant_id))).await.unwrap();
        assert!(!inventory_after.iter().any(|item| item.installation_id == first_platform.installation_id));
        // The same two independent pools now race global serving selection.
        // No tenant actor or synthetic tenant identity may select the default.
        let begin_platform = ArtifactActivationRequest {
            installation_id: first_platform.installation_id, scope: platform.clone(),
            expected_revision: 1, context: lifecycle_context(None), reason: "reviewed platform default".into(),
        };
        let left = a.authorized_artifact_serving(serving_authority(None,false,false));
        let right = b.authorized_artifact_serving(serving_authority(None,false,false));
        let (l,r) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            tokio::join!(left.activate_artifact(begin_platform.clone()),right.activate_artifact(begin_platform.clone()))
        }).await.expect("platform selection replicas complete");
        assert_eq!(l.unwrap(),r.unwrap());
        let selected = b.authorized_artifact_serving(serving_authority(None,false,false)).platform_artifact_inventory(&lifecycle_context(None)).await.unwrap();
        assert_eq!(selected.iter().filter(|item|item.status=="active").count(),1);
        let mut replacement = dependency_review_package("platform_replica_approval", 'd', &[]);
        replacement.descriptor.version = "2.0.0".into();
        let replacement = admit_selection_fixture(&a,replacement,platform.clone()).await;
        let disable = |installation_id| ArtifactTenantDisableRequest {
            installation_id, tenant_id, expected_revision:1, context:lifecycle_context(Some(tenant_id)),
            reason:"retained tenant withdrawal".into()
        };
        left.disable_artifact_for_tenant(disable(first_platform.installation_id)).await.unwrap();
        let select_replacement = ArtifactActivationRequest {
            installation_id:replacement,scope:platform.clone(),expected_revision:1,
            context:lifecycle_context(None),reason:"reviewed platform replacement".into()
        };
        assert!(matches!(right.activate_artifact(select_replacement.clone()).await,
            Err(ModuleInstallationError::AdmissionRevisionConflict(message)) if message.contains("withdraw")));
        right.disable_artifact_for_tenant(disable(replacement)).await.unwrap();
        let selected = right.activate_artifact(select_replacement).await.unwrap();
        assert_eq!(selected.predecessor_installation_id,Some(first_platform.installation_id));
        let rollback = ArtifactRollbackRequest { installation_id:replacement,scope:platform,expected_revision:2,
            context:lifecycle_context(None),reason:"reviewed platform predecessor recovery".into(),
            target_capability_grant_revision:trust_policy().capability_grant_revision };
        let restored = left.rollback_artifact(rollback.clone()).await.unwrap();
        assert_eq!(restored.target_installation_id,first_platform.installation_id);
        assert_eq!(right.rollback_artifact(rollback).await.unwrap(),restored);
        let effective = a.installation().list_active_for_tenant(tenant_id).await.unwrap();
        assert!(!effective.iter().any(|item|item.release.slug=="platform_replica_approval"));
        Ok::<(), sea_orm::DbErr>(())
    }).await.unwrap();
}
