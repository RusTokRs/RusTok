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
    crate::migrations::install_sqlite_platform_state_fixture(&db)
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
    crate::migrations::install_sqlite_platform_state_fixture(&database)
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
    crate::migrations::install_sqlite_platform_state_fixture(&database)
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
    assert!(
        store
            .list_active_for_tenant(tenant_id)
            .await
            .unwrap()
            .is_empty()
    );
}
