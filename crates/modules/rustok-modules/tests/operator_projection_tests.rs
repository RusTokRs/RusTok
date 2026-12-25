//! Integration tests for the unified operator experience and command projections:
//! - Canonical status mapping and friendly labels
//! - Version coordinate immutability and multi-publisher rejection
//! - Blast radius and preview projection calculation
//! - Diagnostic support bundle aggregation over canonical state

use sea_orm::{ConnectionTrait, Database};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use rustok_api::ArtifactPermissionLocalization;
use rustok_core::MigrationSource;
use rustok_modules::{
    ArtifactModuleKind, ArtifactPayloadKind, ArtifactPermissionDescriptor,
    CanonicalPresentationState, MODULE_ARTIFACT_DESCRIPTOR_SCHEMA_VERSION,
    ModuleArtifactDescriptor, ModuleInstallationScope, ModuleOperatorError, ModuleOperatorService,
    ModuleReleaseCoordinate, ModulesModule, UpdateMode,
};
use rustok_sandbox::RHAI_SANDBOX_RUNTIME_ABI;

fn sha256_digest(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

async fn setup_test_db() -> sea_orm::DatabaseConnection {
    let db = Database::connect("sqlite::memory:")
        .await
        .expect("in-memory db connects");
    let schema_manager = SchemaManager::new(&db);
    rustok_outbox::SysEventsMigration
        .up(&schema_manager)
        .await
        .expect("outbox migration");
    rustok_modules::migrations::install_sqlite_platform_state_fixture(&db)
        .await
        .expect("platform composition fixture");
    for migration in ModulesModule.migrations() {
        migration
            .up(&schema_manager)
            .await
            .expect("migration succeeds");
    }
    db
}

fn sample_descriptor(slug: &str, version: &str, payload_digest: &str) -> ModuleArtifactDescriptor {
    ModuleArtifactDescriptor {
        schema_version: MODULE_ARTIFACT_DESCRIPTOR_SCHEMA_VERSION,
        slug: slug.to_string(),
        version: version.to_string(),
        module_kind: ArtifactModuleKind::Optional,
        payload_kind: ArtifactPayloadKind::Rhai,
        runtime_abi: RHAI_SANDBOX_RUNTIME_ABI.to_string(),
        artifact_digest: payload_digest.to_string(),
        platform_compatibility: "^0.1".to_string(),
        required_features: Vec::new(),
        entrypoint: "src/main.rhai".to_string(),
        capabilities: Vec::new(),
        bindings: Vec::new(),
        dependencies: Vec::new(),
        permissions: vec![ArtifactPermissionDescriptor {
            key: format!("{slug}.manage"),
            localizations: vec![ArtifactPermissionLocalization {
                locale: "en".to_string(),
                label: "Manage module".to_string(),
                description: "Manage module resources".to_string(),
            }],
        }],
        schema_documents: Vec::new(),
        settings_schema_digest: None,
        data_schema_digest: None,
        localization_catalogs: Vec::new(),
        ui_contributions: Vec::new(),
        persistence_contract: None,
    }
}

async fn admit_test_release(
    db: &sea_orm::DatabaseConnection,
    slug: &str,
    version: &str,
    script: &[u8],
    publisher: &str,
) -> String {
    let payload_digest = sha256_digest(script);
    let descriptor = sample_descriptor(slug, version, &payload_digest);
    let descriptor_json = serde_json::to_string(&descriptor).unwrap();
    let release_digest = sha256_digest(descriptor_json.as_bytes());

    let backend = db.get_database_backend();
    let placeholders = match backend {
        sea_orm::DbBackend::Postgres => (1..=17).map(|i| format!("${i}")).collect::<Vec<_>>(),
        _ => (1..=17).map(|i| format!("?{i}")).collect::<Vec<_>>(),
    };

    db.execute_raw(sea_orm::Statement::from_sql_and_values(
        backend,
        format!(
            "INSERT INTO module_admitted_oci_releases (\
                release_digest, scope_kind, scope_tenant_key, registry, repository, slug, version, \
                payload_digest, payload_media_type, payload_size_bytes, descriptor_json, \
                artifact_origin, actor_id, idempotency_key, trace_id, correlation_id, request_digest, admitted_at \
             ) VALUES ({}, datetime('now'))",
            placeholders.join(", ")
        ),
        vec![
            release_digest.clone().into(),
            "platform".into(),
            "platform".into(),
            "ghcr.io".into(),
            format!("rustok/{slug}").into(),
            slug.into(),
            version.into(),
            payload_digest.into(),
            "application/vnd.rustok.module.rhai.v1".into(),
            (script.len() as i64).into(),
            descriptor_json.into(),
            "oci_admitted".into(),
            Uuid::new_v4().to_string().into(),
            Uuid::new_v4().to_string().into(),
            "trace-operator-admit".into(),
            Uuid::new_v4().to_string().into(),
            sha256_digest(b"request").into(),
        ],
    ))
    .await
    .expect("admitted release insert succeeds");

    let ingress_placeholders = match backend {
        sea_orm::DbBackend::Postgres => (1..=11).map(|i| format!("${i}")).collect::<Vec<_>>(),
        _ => (1..=11).map(|i| format!("?{i}")).collect::<Vec<_>>(),
    };

    db.execute_raw(sea_orm::Statement::from_sql_and_values(
        backend,
        format!(
            "INSERT INTO module_external_prebuilt_ingress (\
                scope_kind, scope_tenant_key, release_digest, publisher_identity, lineage_reference, lineage_digest, signature_reference, \
                signature_digest, sbom_reference, sbom_digest, provenance_reference, provenance_digest, \
                policy_revision, license_policy_verified, vulnerability_policy_verified, abi_verified, \
                capability_verified, native_promotion_denied, ingress_at \
             ) VALUES ('platform', 'platform', {}, 1, 1, 1, 1, 1, datetime('now'))",
            ingress_placeholders.join(", ")
        ),
        vec![
            release_digest.clone().into(),
            publisher.into(),
            "git:commit:123456".into(),
            sha256_digest(b"lineage").into(),
            "cosign:sig:123456".into(),
            sha256_digest(b"sig").into(),
            "spdx:sbom:123456".into(),
            sha256_digest(b"sbom").into(),
            "slsa:prov:123456".into(),
            sha256_digest(b"prov").into(),
            1i64.into(),
        ],
    ))
    .await
    .expect("external prebuilt ingress insert succeeds");

    release_digest
}

/// Arranges the durable rows of a freshly installed, still inactive
/// installation at work generation 1 for an already admitted release.
async fn insert_inactive_installation(
    db: &sea_orm::DatabaseConnection,
    release_digest: &str,
    scope: &ModuleInstallationScope,
) -> Uuid {
    let backend = db.get_database_backend();
    let placeholder = match backend {
        sea_orm::DbBackend::Postgres => "$1",
        _ => "?1",
    };
    let release = db
        .query_one_raw(sea_orm::Statement::from_sql_and_values(
            backend,
            format!(
                "SELECT registry, repository, slug, version, descriptor_json, payload_digest, \
                        payload_media_type, payload_size_bytes \
                 FROM module_admitted_oci_releases WHERE scope_kind = 'platform' AND scope_tenant_key = 'platform' AND release_digest = {placeholder}"
            ),
            vec![release_digest.to_string().into()],
        ))
        .await
        .expect("release lookup succeeds")
        .expect("admitted release exists");
    let text = |column: &str| -> String {
        release
            .try_get("", column)
            .expect("release column is present")
    };
    let descriptor: ModuleArtifactDescriptor =
        serde_json::from_str(&text("descriptor_json")).expect("descriptor parses");
    let size_bytes: i64 = release
        .try_get("", "payload_size_bytes")
        .expect("payload size is present");

    let installation_id = Uuid::new_v4();
    let data_owner_id = Uuid::new_v4();
    let settings_instance_id = Uuid::new_v4();
    let (scope_kind, tenant_id) = match scope {
        ModuleInstallationScope::Platform => ("platform", None),
        ModuleInstallationScope::Tenant { tenant_id } => ("tenant", Some(*tenant_id)),
    };
    if let Some(tenant_id) = tenant_id {
        let (tenant, digest) = match backend {
            sea_orm::DbBackend::Postgres => ("$1", "$2"),
            _ => ("?1", "?2"),
        };
        db.execute_raw(sea_orm::Statement::from_sql_and_values(backend, format!(
            "INSERT INTO module_admitted_oci_releases (release_digest, scope_kind, scope_tenant_key, registry, repository, slug, version, payload_digest, payload_media_type, payload_size_bytes, descriptor_json, artifact_origin, actor_id, idempotency_key, trace_id, correlation_id, request_digest, admitted_at) SELECT release_digest, 'tenant', {tenant}, registry, repository, slug, version, payload_digest, payload_media_type, payload_size_bytes, descriptor_json, artifact_origin, actor_id, idempotency_key, trace_id, correlation_id, request_digest, admitted_at FROM module_admitted_oci_releases WHERE scope_kind = 'platform' AND scope_tenant_key = 'platform' AND release_digest = {digest} ON CONFLICT (scope_kind, scope_tenant_key, release_digest) DO NOTHING"), vec![tenant_id.to_string().into(), release_digest.to_string().into()])).await.expect("scoped release fixture");
        db.execute_raw(sea_orm::Statement::from_sql_and_values(backend, format!(
            "INSERT INTO module_external_prebuilt_ingress (scope_kind, scope_tenant_key, release_digest, publisher_identity, lineage_reference, lineage_digest, signature_reference, signature_digest, sbom_reference, sbom_digest, provenance_reference, provenance_digest, policy_revision, license_policy_verified, vulnerability_policy_verified, abi_verified, capability_verified, native_promotion_denied, ingress_at) SELECT 'tenant', {tenant}, release_digest, publisher_identity, lineage_reference, lineage_digest, signature_reference, signature_digest, sbom_reference, sbom_digest, provenance_reference, provenance_digest, policy_revision, license_policy_verified, vulnerability_policy_verified, abi_verified, capability_verified, native_promotion_denied, ingress_at FROM module_external_prebuilt_ingress WHERE scope_kind = 'platform' AND scope_tenant_key = 'platform' AND release_digest = {digest} ON CONFLICT (scope_kind, scope_tenant_key, release_digest) DO NOTHING"), vec![tenant_id.to_string().into(), release_digest.to_string().into()])).await.expect("scoped ingress fixture");
    }
    let uuid_value = |value: Uuid| -> sea_orm::Value {
        match backend {
            sea_orm::DbBackend::Postgres => value.into(),
            _ => value.to_string().into(),
        }
    };
    let optional_uuid_value = |value: Option<Uuid>| -> sea_orm::Value {
        match backend {
            sea_orm::DbBackend::Postgres => sea_orm::Value::Uuid(value),
            _ => match value {
                Some(value) => value.to_string().into(),
                None => sea_orm::Value::String(None),
            },
        }
    };
    let placeholders = |count: usize| -> Vec<String> {
        match backend {
            sea_orm::DbBackend::Postgres => (1..=count).map(|i| format!("${i}")).collect(),
            _ => (1..=count).map(|i| format!("?{i}")).collect(),
        }
    };
    let dependency_lock = format!(
        "{{\"graph_revision\":1,\"graph_digest\":\"{}\",\"nodes\":[]}}",
        sha256_digest(b"[]")
    );

    db.execute_raw(sea_orm::Statement::from_sql_and_values(
        backend,
        format!(
            "INSERT INTO module_artifact_installations (\
                installation_id, scope_kind, tenant_id, registry, repository, manifest_digest, \
                slug, version, payload_kind, runtime_abi, payload_digest, entrypoint, descriptor, \
                data_owner_id, settings_instance_id, dependency_graph_revision, \
                dependency_graph_digest, dependency_lock, previous_installation_id, \
                capability_grant_revision, installed_at\
             ) VALUES ({}, datetime('now'))",
            placeholders(20).join(", ")
        ),
        vec![
            uuid_value(installation_id),
            scope_kind.into(),
            optional_uuid_value(tenant_id),
            text("registry").into(),
            text("repository").into(),
            release_digest.to_string().into(),
            text("slug").into(),
            text("version").into(),
            descriptor.payload_kind.as_str().into(),
            descriptor.runtime_abi.clone().into(),
            text("payload_digest").into(),
            descriptor.entrypoint.clone().into(),
            text("descriptor_json").into(),
            uuid_value(data_owner_id),
            uuid_value(settings_instance_id),
            1i64.into(),
            sha256_digest(b"[]").into(),
            dependency_lock.into(),
            optional_uuid_value(None),
            1i64.into(),
        ],
    ))
    .await
    .expect("installation insert succeeds");

    db.execute_raw(sea_orm::Statement::from_sql_and_values(
        backend,
        format!(
            "INSERT INTO module_artifact_admissions (\
                stage_id, installation_id, payload_digest, media_type, size_bytes, \
                verification_evidence, status, revision, committed_at\
             ) VALUES ({}, datetime('now'))",
            placeholders(8).join(", ")
        ),
        vec![
            uuid_value(Uuid::new_v4()),
            uuid_value(installation_id),
            descriptor.artifact_digest.clone().into(),
            text("payload_media_type").into(),
            size_bytes.into(),
            "{}".into(),
            "inactive".into(),
            1i64.into(),
        ],
    ))
    .await
    .expect("admission insert succeeds");

    let not_retired = match backend {
        sea_orm::DbBackend::Postgres => "FALSE",
        _ => "0",
    };
    db.execute_raw(sea_orm::Statement::from_sql_and_values(
        backend,
        format!(
            "INSERT INTO module_artifact_work_generations (\
                installation_id, work_generation, retired, retired_at, updated_at\
             ) VALUES ({placeholder}, 1, {not_retired}, NULL, datetime('now'))"
        ),
        vec![uuid_value(installation_id)],
    ))
    .await
    .expect("work generation insert succeeds");

    installation_id
}

#[tokio::test]
async fn test_canonical_presentation_tokens_and_friendly_labels() {
    let states = [
        (CanonicalPresentationState::Ready, "ready", "Ready"),
        (CanonicalPresentationState::Running, "running", "Updating"),
        (
            CanonicalPresentationState::Observing,
            "observing",
            "Observing",
        ),
        (CanonicalPresentationState::Accepted, "accepted", "Active"),
        (
            CanonicalPresentationState::Recovering,
            "recovering",
            "Recovering",
        ),
        (
            CanonicalPresentationState::Recovered,
            "recovered",
            "Recovered",
        ),
        (CanonicalPresentationState::Rejected, "rejected", "Rejected"),
        (
            CanonicalPresentationState::Cancelled,
            "cancelled",
            "Cancelled",
        ),
        (
            CanonicalPresentationState::RecoveryRequired,
            "recovery_required",
            "Recovery required",
        ),
    ];

    for (state, expected_token, expected_label) in states {
        assert_eq!(state.as_str(), expected_token);
        assert_eq!(state.display_label(), expected_label);
    }
}

#[tokio::test]
async fn test_version_coordinate_immutability_rejection() {
    let db = setup_test_db().await;
    let operator = ModuleOperatorService::new(db.clone());

    let script1 = b"fn main() { print(\"version 1\"); }";
    let release_1 = admit_test_release(
        &db,
        "analytics_tracker",
        "1.0.0",
        script1,
        "trusted-analytics-corp",
    )
    .await;

    // 1. Same version, same release digest passes validation
    operator
        .validate_version_identity_immutability(
            &ModuleInstallationScope::Platform,
            "trusted-analytics-corp",
            "analytics_tracker",
            "1.0.0",
            &release_1,
        )
        .await
        .expect("identical release passes");

    // 2. Same version, different release digest is rejected with VersionConflict!
    let conflict_err = operator
        .validate_version_identity_immutability(
            &ModuleInstallationScope::Platform,
            "trusted-analytics-corp",
            "analytics_tracker",
            "1.0.0",
            "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        )
        .await
        .expect_err("mismatched digest for same version must be rejected");

    assert!(matches!(
        conflict_err,
        ModuleOperatorError::VersionConflict { .. }
    ));
}

#[tokio::test]
async fn test_transition_preview_projection_and_blast_radius() {
    let db = setup_test_db().await;
    let operator = ModuleOperatorService::new(db.clone());

    let script = b"fn main() { print(\"preview test\"); }";
    let release_digest =
        admit_test_release(&db, "billing_engine", "2.1.0", script, "billing-corp").await;

    let tenant_id = Uuid::new_v4();
    let scope = ModuleInstallationScope::Tenant { tenant_id };
    let operation_id = Uuid::new_v4();

    // Generate preview with candidate coordinate
    let candidate = ModuleReleaseCoordinate::Dynamic {
        publisher_identity: Some("billing-corp".to_string()),
        module_slug: "billing_engine".to_string(),
        version: "2.1.0".to_string(),
        release_digest: release_digest.clone(),
        payload_digest: sha256_digest(script),
    };

    let unadmitted = operator
        .generate_preview(
            operation_id,
            "billing_engine",
            &scope,
            Some(candidate.clone()),
            UpdateMode::Automatic,
            "Upgrade billing engine to 2.1.0",
        )
        .await
        .unwrap();
    assert!(!unadmitted.eligibility.eligible);
    assert!(
        unadmitted
            .eligibility
            .denial_reasons
            .iter()
            .any(|reason| reason.contains("no admitted descriptor"))
    );
    insert_inactive_installation(&db, &release_digest, &scope).await;
    let preview = operator
        .generate_preview(
            operation_id,
            "billing_engine",
            &scope,
            Some(candidate),
            UpdateMode::Automatic,
            "Upgrade billing engine to 2.1.0",
        )
        .await
        .expect("preview generation succeeds");

    assert_eq!(preview.operation_id, operation_id);
    assert_eq!(preview.module_slug, "billing_engine");
    assert_eq!(preview.mode, UpdateMode::Automatic);
    assert_eq!(preview.blast_radius.affected_tenants_count, Some(1));
    assert_ne!(preview.preview_digest, unadmitted.preview_digest);
    let changed_reason = operator
        .generate_preview(
            operation_id,
            "billing_engine",
            &scope,
            preview.candidate_identity.clone(),
            UpdateMode::Automatic,
            "Another reviewed reason",
        )
        .await
        .unwrap();
    assert_ne!(preview.preview_digest, changed_reason.preview_digest);
    let mut wrong_candidate = preview.candidate_identity.clone().unwrap();
    if let ModuleReleaseCoordinate::Dynamic { payload_digest, .. } = &mut wrong_candidate {
        *payload_digest = sha256_digest(b"wrong payload");
    }
    assert!(
        operator
            .generate_preview(
                operation_id,
                "billing_engine",
                &scope,
                Some(wrong_candidate),
                UpdateMode::Automatic,
                "Invalid identity"
            )
            .await
            .is_err()
    );
    assert!(preview.candidate_identity.is_some());
    assert!(preview.eligibility.eligible);
    assert!(preview.preview_digest.starts_with("sha256:"));
    assert!(!preview.fence_state.is_empty());
}

#[tokio::test]
async fn test_preview_denies_automatic_mode_for_schema_migrations() {
    let db = setup_test_db().await;
    let operator = ModuleOperatorService::new(db.clone());

    let static_candidate = ModuleReleaseCoordinate::Static {
        distribution_lineage: "core-monolith".to_string(),
        version_label: "v0.2.0".to_string(),
        distribution_release_id: Uuid::new_v4(),
        bundle_root_digest: sha256_digest(b"bundle-root-v2"),
        module_version_diffs: vec![rustok_modules::ModuleVersionDiff {
            module_slug: "commerce".to_string(),
            previous_version: Some("0.1.0".to_string()),
            candidate_version: "0.2.0".to_string(),
            previous_digest: Some(sha256_digest(b"commerce-v1")),
            candidate_digest: sha256_digest(b"commerce-v2"),
        }],
    };

    let scope = ModuleInstallationScope::Platform;

    // 1. In Automatic mode: denied due to schema migration!
    let preview_auto = operator
        .generate_preview(
            Uuid::new_v4(),
            "commerce",
            &scope,
            Some(static_candidate.clone()),
            UpdateMode::Automatic,
            "Upgrade core commerce distribution",
        )
        .await
        .expect("preview generation succeeds");

    assert!(!preview_auto.eligibility.eligible);
    assert_eq!(preview_auto.blast_radius.affected_tenants_count, None);
    assert!(preview_auto.blast_radius.has_schema_migration);
    assert!(preview_auto.point_of_no_return.is_some());
    assert!(
        preview_auto
            .eligibility
            .denial_reasons
            .iter()
            .any(|r| r.contains("Automatic mode denied"))
    );

    // 2. In Maintenance mode: eligible with explicit PointOfNoReturn checkpoint shown
    let preview_manual = operator
        .generate_preview(
            Uuid::new_v4(),
            "commerce",
            &scope,
            Some(static_candidate),
            UpdateMode::Maintenance,
            "Upgrade core commerce distribution with operator review",
        )
        .await
        .expect("preview generation succeeds");

    assert!(preview_manual.eligibility.eligible);
    assert!(preview_manual.blast_radius.has_schema_migration);
    assert!(preview_manual.point_of_no_return.is_some());
}

#[tokio::test]
async fn test_operator_status_reads_and_support_bundle_generation() {
    let db = setup_test_db().await;
    let operator = ModuleOperatorService::new(db.clone());

    let script = b"fn main() { print(\"status test\"); }";
    let release_digest =
        admit_test_release(&db, "inventory_sync", "1.0.0", script, "inventory-corp").await;

    let tenant_id = Uuid::new_v4();
    let scope = ModuleInstallationScope::Tenant { tenant_id };

    // 1. Status before install: Ready, uninstalled
    let status_initial = operator
        .get_status("inventory_sync", &scope)
        .await
        .expect("query status succeeds");
    assert_eq!(
        status_initial.presentation_state,
        CanonicalPresentationState::Ready
    );
    assert_eq!(status_initial.work_generation, 0);
    assert!(!status_initial.retired);

    // 2. Arrange an inactive installation at work generation 1
    let installation_id = insert_inactive_installation(&db, &release_digest, &scope).await;
    assert_eq!(status_initial.installation_id, None);

    // 3. Status after install: Inactive -> Ready with instructions to enable
    let status_installed = operator
        .get_status("inventory_sync", &scope)
        .await
        .expect("query status succeeds");
    assert_eq!(
        status_installed.presentation_state,
        CanonicalPresentationState::Ready
    );
    assert_eq!(status_installed.installation_id, Some(installation_id));
    assert_eq!(status_installed.work_generation, 1);
    assert!(!status_installed.retired);

    // 4. Generate support bundle
    let bundle = operator
        .generate_support_bundle("inventory_sync", &scope)
        .await
        .expect("generate support bundle succeeds");

    assert_eq!(bundle.module_slug, "inventory_sync");
    assert_eq!(bundle.installation_id, Some(installation_id));
    assert_eq!(bundle.presentation_state, CanonicalPresentationState::Ready);
    assert_eq!(bundle.work_generation, 1);
    assert!(!bundle.retired);
    assert!(!bundle.diagnostics.is_empty());
}

#[tokio::test]
async fn operator_retention_uses_the_serving_installation_and_exact_targets() {
    use chrono::{Duration, Utc};
    use rustok_modules::{
        RetentionHoldKind, RetentionHoldRecord, RetentionHoldStore, RetentionTarget,
    };
    use std::collections::BTreeSet;

    let db = setup_test_db().await;
    let operator = ModuleOperatorService::new(db.clone());
    let scope = ModuleInstallationScope::Tenant {
        tenant_id: Uuid::new_v4(),
    };
    let slug = "inventory_sync";
    let serving_script = b"fn main() { 1 }";
    let serving = admit_test_release(&db, slug, "1.0.0", serving_script, "inventory-corp").await;
    let serving_installation = insert_inactive_installation(&db, &serving, &scope).await;
    // Keep chain order explicit rather than depending on SQLite timestamp ties.
    db.execute_raw(sea_orm::Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE module_artifact_installations SET installed_at = '2026-01-01T00:00:00+00:00' \
         WHERE installation_id = ?1",
        [serving_installation.to_string().into()],
    ))
    .await
    .expect("set serving fixture order");
    db.execute_raw(sea_orm::Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE module_artifact_admissions SET status = 'active' WHERE installation_id = ?1",
        [serving_installation.to_string().into()],
    ))
    .await
    .expect("mark serving fixture active");
    let candidate =
        admit_test_release(&db, slug, "2.0.0", b"fn main() { 2 }", "inventory-corp").await;
    let candidate_installation = insert_inactive_installation(&db, &candidate, &scope).await;

    let now = Utc::now();
    let serving_payload = sha256_digest(serving_script);
    let expired = RetentionHoldKind::ActiveRolloutWindow {
        operation_id: Uuid::new_v4(),
        expires_at: now - Duration::minutes(1),
    };
    let indefinite = RetentionHoldKind::LegalHold {
        reference: "fixture protection".into(),
    };
    let ids = (0..6).map(|_| Uuid::new_v4()).collect::<Vec<_>>();
    for (hold_id, target, kind) in [
        (
            ids[0],
            RetentionTarget::OciManifest {
                digest: serving.clone(),
            },
            indefinite.clone(),
        ),
        (
            ids[1],
            RetentionTarget::AdmittedPayloadCas {
                digest: serving_payload.clone(),
            },
            indefinite.clone(),
        ),
        (
            ids[2],
            RetentionTarget::AdmittedPayloadCas {
                digest: serving_payload.clone(),
            },
            expired,
        ),
        (
            ids[3],
            RetentionTarget::OciManifest {
                digest: candidate.clone(),
            },
            indefinite.clone(),
        ),
        (
            ids[4],
            RetentionTarget::SourceCasBlob {
                digest: serving_payload,
            },
            indefinite.clone(),
        ),
        (
            ids[5],
            RetentionTarget::RecoveryPoint {
                snapshot_id: Uuid::new_v4(),
            },
            indefinite,
        ),
    ] {
        RetentionHoldStore::insert_hold(
            &db,
            &RetentionHoldRecord {
                hold_id,
                target,
                kind,
                created_at: now,
            },
        )
        .await
        .expect("seed exact, expired and unrelated holds");
    }
    db.execute_unprepared(
        "UPDATE module_retention_holds SET kind = 'unreadable fixture' WHERE target_type = 'recovery_point'",
    ).await.expect("corrupt only the unrelated fixture");
    assert!(RetentionHoldStore::list_active_holds(&db).await.is_err());

    let status = operator
        .get_status(slug, &scope)
        .await
        .expect("read scoped status");
    assert_eq!(status.installation_id, Some(serving_installation));
    assert_ne!(status.installation_id, Some(candidate_installation));
    assert!(matches!(status.current_identity,
        Some(ModuleReleaseCoordinate::Dynamic { release_digest, .. }) if release_digest == serving));
    assert_eq!(status.active_retention_holds_count, 2);

    let bundle = operator
        .generate_support_bundle(slug, &scope)
        .await
        .expect("read scoped bundle");
    assert_eq!(
        bundle.active_retention_holds.len(),
        status.active_retention_holds_count
    );
    assert_eq!(
        bundle
            .active_retention_holds
            .into_iter()
            .map(|hold| hold.hold_id)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([ids[0], ids[1]]),
    );

    db.execute_raw(sea_orm::Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE module_retention_holds SET target_identity = ?1 \
         WHERE target_type = 'oci_manifest' AND target_identity = ?2",
        [serving.into(), candidate.into()],
    ))
    .await
    .expect("simulate a mismatched indexed target");
    assert!(matches!(
        operator.generate_support_bundle(slug, &scope).await,
        Err(ModuleOperatorError::Database(message)) if message.contains("stored target key")
    ));
}

#[tokio::test]
async fn operator_projection_requires_unique_active_identity_and_exact_predecessor() {
    use rustok_modules::ModuleArtifactSecurityStatus;
    use sea_orm::{DbBackend, Statement};
    let db = setup_test_db().await;
    let operator = ModuleOperatorService::new(db.clone());
    let tenant = Uuid::new_v4();
    let scope = ModuleInstallationScope::Tenant { tenant_id: tenant };
    let slug = "exact_predecessor";
    let old = admit_test_release(&db, slug, "1.0.0", b"old", "publisher").await;
    let middle = admit_test_release(&db, slug, "2.0.0", b"middle", "publisher").await;
    let candidate = admit_test_release(&db, slug, "3.0.0", b"candidate", "publisher").await;
    let old_id = insert_inactive_installation(&db, &old, &scope).await;
    let middle_id = insert_inactive_installation(&db, &middle, &scope).await;
    let active_id = insert_inactive_installation(&db, &candidate, &scope).await;
    for (id, date) in [
        (old_id, "2026-01-01T00:00:00Z"),
        (middle_id, "2026-02-01T00:00:00Z"),
        (active_id, "2026-03-01T00:00:00Z"),
    ] {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_artifact_installations SET installed_at=?1 WHERE installation_id=?2",
            [date.into(), id.to_string().into()],
        ))
        .await
        .unwrap();
    }
    db.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
        "UPDATE module_artifact_installations SET previous_installation_id=?1 WHERE installation_id=?2",
        [old_id.to_string().into(),active_id.to_string().into()])).await.unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "UPDATE module_artifact_admissions SET status='active' WHERE installation_id=?1",
        [active_id.to_string().into()],
    ))
    .await
    .unwrap();
    let status = operator.get_status(slug, &scope).await.unwrap();
    assert_eq!(status.installation_id, Some(active_id));
    assert!(
        matches!(status.predecessor_identity, Some(ModuleReleaseCoordinate::Dynamic { ref release_digest, .. }) if release_digest == &old)
    );
    assert_eq!(
        status.security_status,
        Some(ModuleArtifactSecurityStatus::Clear)
    );
    db.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
        "INSERT INTO module_artifact_tenant_lifecycle (installation_id,tenant_id,enabled,revision,expected_revision,actor_id,trace_id,correlation_id,reason,updated_at)
         VALUES (?1,?2,0,1,1,?3,'fixture',?4,'fixture','2026-03-01T00:00:00Z')",
        [active_id.to_string().into(),tenant.to_string().into(),Uuid::new_v4().to_string().into(),Uuid::new_v4().to_string().into()])).await.unwrap();
    let disabled = operator.get_status(slug, &scope).await.unwrap();
    assert_eq!(disabled.tenant_enabled, Some(false));
    assert_eq!(disabled.display_label, "Disabled for tenant");

    let payload_digest = sha256_digest(b"candidate");
    db.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
        "INSERT INTO module_artifact_security_states (module_slug,module_version,payload_digest,revision,status,policy_revision,reason_code,reason_detail,changed_by)
         VALUES (?1,'3.0.0',?2,1,'quarantined','fixture','fixture','private detail',?3)",
        [slug.into(),payload_digest.clone().into(),Uuid::new_v4().to_string().into()])).await.unwrap();
    let quarantined = operator.get_status(slug, &scope).await.unwrap();
    assert_eq!(
        quarantined.presentation_state,
        CanonicalPresentationState::Accepted
    );
    assert_eq!(
        quarantined.security_status,
        Some(ModuleArtifactSecurityStatus::Quarantined)
    );
    assert_eq!(quarantined.display_label, "Quarantined");
    assert!(
        !quarantined
            .diagnostics
            .iter()
            .any(|diag| diag.contains("private detail"))
    );
    let preview = operator
        .generate_preview(
            Uuid::new_v4(),
            slug,
            &scope,
            Some(ModuleReleaseCoordinate::Dynamic {
                publisher_identity: Some("publisher".into()),
                module_slug: slug.into(),
                version: "3.0.0".into(),
                release_digest: candidate,
                payload_digest,
            }),
            UpdateMode::Maintenance,
            "quarantine fixture",
        )
        .await
        .unwrap();
    assert!(!preview.eligibility.eligible);

    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "UPDATE module_artifact_admissions SET status='active' WHERE installation_id=?1",
        [middle_id.to_string().into()],
    ))
    .await
    .unwrap();
    assert!(operator.get_status(slug, &scope).await.is_err());
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "UPDATE module_artifact_admissions SET status='inactive' WHERE installation_id=?1",
        [middle_id.to_string().into()],
    ))
    .await
    .unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "UPDATE module_artifact_admissions SET payload_digest=?1 WHERE installation_id=?2",
        [sha256_digest(b"wrong").into(), active_id.to_string().into()],
    ))
    .await
    .unwrap();
    assert!(operator.get_status(slug, &scope).await.is_err());
}

#[tokio::test]
#[ignore = "requires disposable RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL role/schema privileges"]
async fn postgres_operator_uses_explicit_tenant_rls_snapshot() {
    let mut options =
        sea_orm::ConnectOptions::new(std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap());
    options.max_connections(1).min_connections(1);
    let db = Database::connect(options).await.unwrap();
    assert_eq!(db.get_database_backend(), sea_orm::DbBackend::Postgres);
    let suffix = Uuid::new_v4().simple();
    let schema = format!("operator_scope_{suffix}");
    let role = format!("operator_reader_{suffix}");
    let tenant = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    let id = Uuid::new_v4();
    let manifest = sha256_digest(b"manifest");
    let digest = sha256_digest(b"test");
    let desc = serde_json::to_value(sample_descriptor("operator_scope", "1.0.0", &digest)).unwrap();
    db.execute_unprepared(&format!(
        "CREATE SCHEMA {schema}; SET search_path TO {schema};
         CREATE TABLE module_artifact_installations(installation_id UUID PRIMARY KEY, previous_installation_id UUID, scope_kind TEXT, tenant_id UUID, slug TEXT, version TEXT, manifest_digest TEXT, payload_digest TEXT, data_owner_id UUID, settings_instance_id UUID, descriptor JSONB, installed_at TIMESTAMPTZ);
         CREATE TABLE module_artifact_admissions(installation_id UUID PRIMARY KEY, payload_digest TEXT, status TEXT);
         CREATE TABLE module_artifact_tenant_lifecycle(installation_id UUID, tenant_id UUID, enabled BOOLEAN);
         CREATE TABLE module_artifact_uninstall_operations(installation_id UUID);
         CREATE TABLE module_artifact_work_generations(installation_id UUID, work_generation BIGINT, retired BOOLEAN);
         CREATE TABLE module_external_prebuilt_ingress(release_digest TEXT, scope_kind TEXT, scope_tenant_key TEXT, publisher_identity TEXT);
         CREATE TABLE module_artifact_security_states(module_slug TEXT, module_version TEXT, payload_digest TEXT, revision BIGINT, status TEXT, policy_revision TEXT, reason_code TEXT, reason_detail TEXT);
         CREATE TABLE registry_module_releases(slug TEXT, version TEXT, checksum_sha256 TEXT, status TEXT, id TEXT);
         CREATE TABLE registry_module_release_artifacts(release_id TEXT PRIMARY KEY, artifact JSONB);
         CREATE TABLE module_retention_holds(hold_id UUID PRIMARY KEY, target_type TEXT, target_identity TEXT, target JSONB, kind JSONB, created_at TIMESTAMPTZ);
         ALTER TABLE module_artifact_installations ENABLE ROW LEVEL SECURITY;
         CREATE POLICY installation_scope ON module_artifact_installations USING (tenant_id::text = current_setting('rustok.tenant_id',true));
         ALTER TABLE module_artifact_admissions ENABLE ROW LEVEL SECURITY;
         CREATE POLICY admission_scope ON module_artifact_admissions USING (EXISTS(SELECT 1 FROM module_artifact_installations i WHERE i.installation_id = module_artifact_admissions.installation_id));
         CREATE ROLE {role} NOLOGIN; GRANT {role} TO CURRENT_USER; GRANT USAGE ON SCHEMA {schema} TO {role};
         GRANT SELECT ON ALL TABLES IN SCHEMA {schema} TO {role};"
    )).await.unwrap();
    db.execute_raw(sea_orm::Statement::from_sql_and_values(sea_orm::DbBackend::Postgres,
        "INSERT INTO module_artifact_installations VALUES ($1,NULL,'tenant',$2,'operator_scope','1.0.0',$3,$4,$5,$6,$7,now())",
        vec![id.into(),tenant.into(),manifest.into(),digest.clone().into(),Uuid::new_v4().into(),Uuid::new_v4().into(),sea_orm::Value::Json(Some(Box::new(desc)))],
    )).await.unwrap();
    db.execute_raw(sea_orm::Statement::from_sql_and_values(
        sea_orm::DbBackend::Postgres,
        "INSERT INTO module_artifact_admissions VALUES ($1,$2,'active')",
        vec![id.into(), digest.into()],
    ))
    .await
    .unwrap();
    db.execute_raw(sea_orm::Statement::from_sql_and_values(
        sea_orm::DbBackend::Postgres,
        "INSERT INTO module_artifact_work_generations VALUES ($1,3,false)",
        vec![id.into()],
    ))
    .await
    .unwrap();
    db.execute_unprepared(&format!(
        "SET ROLE {role}; SELECT set_config('rustok.tenant_id','{foreign}',false)"
    ))
    .await
    .unwrap();
    let operator = ModuleOperatorService::new(db.clone());
    let status = operator
        .get_status(
            "operator_scope",
            &ModuleInstallationScope::Tenant { tenant_id: tenant },
        )
        .await
        .unwrap();
    assert_eq!(status.installation_id, Some(id));
    assert_eq!(status.work_generation, 3);
    assert_eq!(
        status.presentation_state,
        CanonicalPresentationState::Accepted
    );
    let ambient = db
        .query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DbBackend::Postgres,
            "SELECT current_setting('rustok.tenant_id',true) AS tenant",
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        ambient.try_get::<String>("", "tenant").unwrap(),
        foreign.to_string()
    );
    db.execute_unprepared(&format!(
        "RESET ROLE; DROP SCHEMA {schema} CASCADE; DROP ROLE {role}"
    ))
    .await
    .unwrap();
}
