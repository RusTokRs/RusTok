use rustok_build::NoopBuildEventPublisher;
use rustok_build::build::Entity as BuildEntity;
use rustok_core::ModuleRegistry;
use rustok_modules::{ModuleCommandContext, ModuleCompositionError, ModuleControlPlane};
use rustok_outbox::SysEventsMigration;
use rustok_server::modules::{ManifestDiff, ManifestError, ManifestModuleSpec, ModulesManifest};
use rustok_server::services::platform_composition::{
    PlatformCompositionBuildCommand, PlatformCompositionBuildError,
    PlatformCompositionBuildService, PlatformCompositionError, PlatformCompositionModuleChange,
    PlatformCompositionModuleMutation, PlatformCompositionService,
};
use sea_orm::{ConnectionTrait, Database, DatabaseConnection, DbBackend, EntityTrait, Statement};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use std::sync::Arc;
use uuid::Uuid;

async fn setup_db(include_builds: bool) -> DatabaseConnection {
    setup_db_with_manifest(include_builds, &ModulesManifest::default()).await
}

async fn setup_db_with_manifest(
    include_builds: bool,
    manifest: &ModulesManifest,
) -> DatabaseConnection {
    let db = Database::connect("sqlite::memory:")
        .await
        .expect("db connect");

    db.execute_raw(Statement::from_string(
        DbBackend::Sqlite,
        r#"
        CREATE TABLE platform_state (
            id TEXT PRIMARY KEY,
            revision INTEGER NOT NULL,
            manifest_json TEXT NOT NULL,
            manifest_hash TEXT NOT NULL,
            updated_by TEXT NULL,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        );
        "#,
    ))
    .await
    .expect("create platform_state");

    let snapshot = PlatformCompositionService::manifest_snapshot_json(manifest)
        .expect("encode the composition fixture");
    ModuleControlPlane::new(db.clone())
        .composition()
        .ensure_active_snapshot(&snapshot, "test-bootstrap")
        .await
        .expect("seed the composition fixture");

    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .expect("create owner operation receipt table");

    if include_builds {
        db.execute_raw(Statement::from_string(
            DbBackend::Sqlite,
            r#"
            CREATE TABLE builds (
                id TEXT PRIMARY KEY,
                status TEXT NOT NULL,
                stage TEXT NOT NULL,
                progress INTEGER NOT NULL,
                profile TEXT NOT NULL,
                manifest_ref TEXT NOT NULL,
                manifest_hash TEXT NOT NULL,
                manifest_revision INTEGER NOT NULL,
                manifest_snapshot TEXT NOT NULL,
                modules_delta TEXT NULL,
                requested_by TEXT NOT NULL,
                reason TEXT NULL,
                logs_url TEXT NULL,
                error_message TEXT NULL,
                started_at TEXT NULL,
                finished_at TEXT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            "#,
        ))
        .await
        .expect("create builds");
    }

    db
}

fn build_command(
    expected_revision: i64,
    manifest: ModulesManifest,
    manifest_diff: ManifestDiff,
    reason: &str,
) -> PlatformCompositionBuildCommand {
    PlatformCompositionBuildCommand {
        context: platform_command_context(Uuid::new_v4(), Uuid::new_v4()),
        expected_revision,
        manifest,
        manifest_diff,
        reason: reason.to_string(),
    }
}

fn platform_command_context(actor_id: Uuid, idempotency_key: Uuid) -> ModuleCommandContext {
    ModuleCommandContext {
        actor_id,
        tenant_id: None,
        trace_id: "test:platform-composition".to_string(),
        correlation_id: idempotency_key,
        idempotency_key,
    }
}

async fn enqueue_default_manifest(
    db: &DatabaseConnection,
) -> rustok_server::services::platform_composition::PlatformCompositionBuildResult {
    let registry = ModuleRegistry::new();
    let publisher = Arc::new(NoopBuildEventPublisher);
    let manifest = ModulesManifest::default();

    let seeded = PlatformCompositionService::active_snapshot(db)
        .await
        .expect("seed active snapshot");

    PlatformCompositionBuildService::update_manifest_and_request_build(
        db,
        publisher,
        &registry,
        build_command(
            seeded.revision,
            manifest,
            ManifestDiff::default(),
            "success case",
        ),
    )
    .await
    .expect("build request should succeed")
}

fn invalid_manifest_with_missing_dependency() -> ModulesManifest {
    let mut invalid_manifest = ModulesManifest::default();
    invalid_manifest.modules.insert(
        "catalog".to_string(),
        ManifestModuleSpec {
            source: "workspace".to_string(),
            crate_name: "rustok-catalog".to_string(),
            depends_on: vec!["missing-dependency".to_string()],
            ..ManifestModuleSpec::default()
        },
    );
    invalid_manifest
}

async fn assert_snapshot_unchanged(
    db: &DatabaseConnection,
    seeded: &rustok_server::services::platform_composition::PlatformCompositionSnapshot,
    context: &str,
) {
    let state_after = PlatformCompositionService::active_snapshot(db)
        .await
        .expect("load state after failed operation");
    assert_eq!(
        state_after.revision, seeded.revision,
        "revision must stay unchanged for {context}"
    );
    assert_eq!(
        state_after.manifest_hash, seeded.manifest_hash,
        "manifest hash must stay unchanged for {context}"
    );
    assert_eq!(
        PlatformCompositionService::manifest_snapshot_json(&state_after.manifest)
            .expect("serialize current manifest for comparison"),
        PlatformCompositionService::manifest_snapshot_json(&seeded.manifest)
            .expect("serialize seeded manifest for comparison"),
        "manifest payload must stay unchanged for {context}"
    );
}

async fn assert_no_builds_enqueued(db: &DatabaseConnection, context: &str) {
    let builds = BuildEntity::find().all(db).await.expect("list builds");
    assert!(builds.is_empty(), "no builds expected for {context}");
}

#[tokio::test]
async fn stale_revision_does_not_enqueue_build() {
    let db = setup_db(true).await;
    let registry = ModuleRegistry::new();
    let publisher = Arc::new(NoopBuildEventPublisher);
    let manifest = ModulesManifest::default();

    let seeded = PlatformCompositionService::active_snapshot(&db)
        .await
        .expect("seed active snapshot");
    let advanced = enqueue_default_manifest(&db).await;

    let err = match PlatformCompositionBuildService::update_manifest_and_request_build(
        &db,
        publisher,
        &registry,
        build_command(
            seeded.revision,
            manifest,
            ManifestDiff::default(),
            "stale revision case",
        ),
    )
    .await
    {
        Ok(_) => panic!("must fail with revision conflict"),
        Err(err) => err,
    };

    assert!(matches!(
        err,
        PlatformCompositionBuildError::Composition(
            rustok_server::services::platform_composition::PlatformCompositionError::Owner(
                ModuleCompositionError::RevisionConflict { .. }
            )
        )
    ));

    let state_after = PlatformCompositionService::active_snapshot(&db)
        .await
        .expect("load state after stale revision");
    assert_eq!(state_after.revision, advanced.snapshot.revision);

    let builds = BuildEntity::find().all(&db).await.expect("list builds");
    assert_eq!(
        builds.len(),
        1,
        "the stale command must not enqueue a build after the prior revision advanced"
    );
}

#[tokio::test]
async fn build_insert_error_rolls_back_platform_revision() {
    let db = setup_db(false).await;
    let registry = ModuleRegistry::new();
    let publisher = Arc::new(NoopBuildEventPublisher);
    let manifest = ModulesManifest::default();

    let seeded = PlatformCompositionService::active_snapshot(&db)
        .await
        .expect("seed active snapshot");

    let err = match PlatformCompositionBuildService::update_manifest_and_request_build(
        &db,
        publisher,
        &registry,
        build_command(
            seeded.revision,
            manifest,
            ManifestDiff::default(),
            "missing builds table",
        ),
    )
    .await
    {
        Ok(_) => panic!("build insert must fail without builds table"),
        Err(err) => err,
    };

    assert!(matches!(
        err,
        PlatformCompositionBuildError::Composition(
            rustok_server::services::platform_composition::PlatformCompositionError::Owner(
                ModuleCompositionError::BuildEnqueue(_)
            )
        )
    ));

    let state_after = PlatformCompositionService::active_snapshot(&db)
        .await
        .expect("load state after rollback");
    assert_eq!(
        state_after.revision, seeded.revision,
        "revision must be rolled back when build enqueue fails"
    );
}

#[tokio::test]
async fn manifest_validation_error_does_not_update_state_or_enqueue_build() {
    let db = setup_db(true).await;
    let registry = ModuleRegistry::new();
    let publisher = Arc::new(NoopBuildEventPublisher);

    let seeded = PlatformCompositionService::active_snapshot(&db)
        .await
        .expect("seed active snapshot");

    let invalid_manifest = invalid_manifest_with_missing_dependency();

    let err = match PlatformCompositionBuildService::update_manifest_and_request_build(
        &db,
        publisher,
        &registry,
        build_command(
            seeded.revision,
            invalid_manifest,
            ManifestDiff::default(),
            "invalid manifest should fail validation",
        ),
    )
    .await
    {
        Ok(_) => panic!("manifest validation should fail before transaction update"),
        Err(err) => err,
    };

    assert!(matches!(
        err,
        PlatformCompositionBuildError::Composition(
            rustok_server::services::platform_composition::PlatformCompositionError::Manifest(_)
        )
    ));

    assert_snapshot_unchanged(&db, &seeded, "manifest validation failure (build path)").await;
    assert_no_builds_enqueued(&db, "manifest validation failure (build path)").await;
}

#[tokio::test]
async fn unavailable_native_versions_leave_the_serving_snapshot_and_build_queue_unchanged() {
    for upgrade in [false, true] {
        let mut manifest: ModulesManifest =
            toml::from_str(include_str!("../../../modules.toml")).unwrap();
        let module_slug = "forum".to_owned();
        let version = "9.9.9".to_owned();
        let change = if upgrade {
            PlatformCompositionModuleChange::Upgrade {
                module_slug,
                version,
            }
        } else {
            manifest.modules.remove(&module_slug).unwrap();
            manifest
                .settings
                .default_enabled
                .retain(|slug| slug != &module_slug);
            PlatformCompositionModuleChange::Install {
                module_slug,
                version,
            }
        };
        let db = setup_db_with_manifest(true, &manifest).await;
        let base = PlatformCompositionService::active_snapshot(&db)
            .await
            .unwrap();
        let result = PlatformCompositionBuildService::apply_module_mutation_and_request_build(
            &db,
            Arc::new(NoopBuildEventPublisher),
            &preset_fixture_registry(&manifest),
            PlatformCompositionModuleMutation {
                context: platform_command_context(Uuid::new_v4(), Uuid::new_v4()),
                expected_revision: base.revision,
                change,
            },
        )
        .await;
        assert!(matches!(
            result,
            Err(PlatformCompositionBuildError::Composition(
                PlatformCompositionError::Manifest(
                    ManifestError::RequestedModuleVersionUnavailable { .. }
                )
            ))
        ));
        assert_snapshot_unchanged(&db, &base, "unavailable native package version").await;
        assert_no_builds_enqueued(&db, "unavailable native package version").await;
    }
}

#[tokio::test]
async fn native_version_upgrade_queues_a_candidate_without_changing_serving_version() {
    // Membership support is not a version-upgrade allowlist. Both managed
    // and retained native modules must use the candidate release boundary.
    for slug in ["forum", "media"] {
        let mut manifest: ModulesManifest =
            toml::from_str(include_str!("../../../modules.toml")).unwrap();
        manifest.modules.get_mut(slug).unwrap().version = Some("0.0.9".into());
        let db = setup_db_with_manifest(true, &manifest).await;
        let base = PlatformCompositionService::active_snapshot(&db)
            .await
            .unwrap();
        let registry = preset_fixture_registry(&manifest);
        let request = PlatformCompositionModuleMutation {
            context: platform_command_context(Uuid::new_v4(), Uuid::new_v4()),
            expected_revision: base.revision,
            change: PlatformCompositionModuleChange::Upgrade {
                module_slug: slug.into(),
                version: "0.1.0".into(),
            },
        };
        let stale = PlatformCompositionBuildService::apply_module_mutation_and_request_build(
            &db,
            Arc::new(NoopBuildEventPublisher),
            &registry,
            PlatformCompositionModuleMutation {
                context: platform_command_context(Uuid::new_v4(), Uuid::new_v4()),
                expected_revision: base.revision + 1,
                change: request.change.clone(),
            },
        )
        .await;
        assert!(matches!(
            stale,
            Err(PlatformCompositionBuildError::Composition(
                PlatformCompositionError::RevisionConflict { .. }
            ))
        ));
        assert_snapshot_unchanged(&db, &base, "stale version upgrade").await;
        assert_no_builds_enqueued(&db, "stale version upgrade").await;
        let enqueue = || {
            PlatformCompositionBuildService::apply_module_mutation_and_request_build(
                &db,
                Arc::new(NoopBuildEventPublisher),
                &registry,
                request.clone(),
            )
        };
        let outcome = enqueue().await.unwrap();
        assert_eq!(
            outcome.build.manifest_ref,
            format!("platform_candidate:{}", base.revision)
        );
        assert_eq!(outcome.build.manifest_revision, base.revision);
        assert_ne!(outcome.snapshot.manifest_hash, base.manifest_hash);
        let mut expected = manifest;
        expected.modules.get_mut(slug).unwrap().version = Some("0.1.0".into());
        assert_eq!(
            outcome.build.manifest_snapshot,
            PlatformCompositionService::manifest_snapshot_json(&expected).unwrap()
        );
        let binding = &outcome.build.modules_delta.as_ref().unwrap()["candidate_binding"];
        assert_eq!(binding["base_revision"], base.revision);
        assert_eq!(binding["base_manifest_hash"], base.manifest_hash);
        assert_eq!(
            binding["target_manifest_hash"],
            outcome.snapshot.manifest_hash
        );
        assert_snapshot_unchanged(&db, &base, "queued version upgrade").await;

        let builds = rustok_build::BuildService::with_event_publisher(
            db.clone(),
            Arc::new(NoopBuildEventPublisher),
        );
        let input = builds
            .read_candidate_release_input(outcome.build.id)
            .await
            .unwrap();
        let exported: toml::Value =
            toml::from_str(std::str::from_utf8(input.manifest_bytes()).unwrap()).unwrap();
        assert_eq!(exported["modules"][slug]["version"].as_str(), Some("0.1.0"));
        builds
            .claim_queued_build(outcome.build.id)
            .await
            .unwrap()
            .unwrap();
        if slug == "forum" {
            builds
                .update_build_status(
                    outcome.build.id,
                    rustok_build::build::BuildStatus::Success,
                    Some(rustok_build::build::BuildStage::Complete),
                    Some(100),
                )
                .await
                .unwrap();
        } else {
            builds
                .fail_build(outcome.build.id, "fixture compilation failure".into())
                .await
                .unwrap();
        }
        assert_snapshot_unchanged(&db, &base, "terminal version candidate build").await;
        let installed = PlatformCompositionService::installed_modules(&db)
            .await
            .unwrap();
        assert_eq!(
            installed
                .iter()
                .find(|module| module.slug == slug)
                .unwrap()
                .version
                .as_deref(),
            Some("0.0.9")
        );
        let replay = enqueue().await.unwrap();
        assert!(replay.replayed);
        assert_eq!(outcome.build.id, replay.build.id);
        assert_eq!(BuildEntity::find().all(&db).await.unwrap().len(), 1);
    }
}

#[tokio::test]
async fn native_version_upgrade_rejects_drift_in_an_explicit_retained_pin() {
    let mut manifest: ModulesManifest =
        toml::from_str(include_str!("../../../modules.toml")).unwrap();
    manifest.modules.get_mut("forum").unwrap().version = Some("0.0.9".into());
    manifest.modules.get_mut("media").unwrap().version = Some("0.0.8".into());
    let db = setup_db_with_manifest(true, &manifest).await;
    let base = PlatformCompositionService::active_snapshot(&db)
        .await
        .unwrap();
    let result = PlatformCompositionBuildService::apply_module_mutation_and_request_build(
        &db,
        Arc::new(NoopBuildEventPublisher),
        &preset_fixture_registry(&manifest),
        PlatformCompositionModuleMutation {
            context: platform_command_context(Uuid::new_v4(), Uuid::new_v4()),
            expected_revision: base.revision,
            change: PlatformCompositionModuleChange::Upgrade {
                module_slug: "forum".into(),
                version: "0.1.0".into(),
            },
        },
    )
    .await;
    assert!(matches!(
        result,
        Err(PlatformCompositionBuildError::Composition(
            PlatformCompositionError::Manifest(
                ManifestError::RequestedModuleVersionUnavailable { slug, requested, available }
            )
        )) if slug == "media" && requested == "0.0.8" && available == "0.1.0"
    ));
    assert_snapshot_unchanged(&db, &base, "retained version drift").await;
    assert_no_builds_enqueued(&db, "retained version drift").await;
}

#[tokio::test]
async fn raw_manifest_replacement_cannot_bypass_native_version_candidates() {
    let mut base: ModulesManifest = toml::from_str(include_str!("../../../modules.toml")).unwrap();
    base.modules.get_mut("forum").unwrap().version = Some("0.0.9".into());
    let db = setup_db_with_manifest(true, &base).await;
    let active = PlatformCompositionService::active_snapshot(&db)
        .await
        .unwrap();
    let registry = preset_fixture_registry(&base);
    let mut target = base;
    // The requested version is valid for the local package, yet changing the
    // serving entry via the generic adapter must still be rejected.
    let diff = rustok_server::modules::ManifestManager::upgrade_module(
        &mut target,
        "forum",
        "0.1.0".into(),
    )
    .unwrap();
    let result = PlatformCompositionBuildService::update_manifest_and_request_build(
        &db,
        Arc::new(NoopBuildEventPublisher),
        &registry,
        build_command(
            active.revision,
            target,
            diff,
            "unreviewed version replacement",
        ),
    )
    .await;
    assert!(matches!(
        result,
        Err(PlatformCompositionBuildError::Composition(
            PlatformCompositionError::Manifest(ManifestError::InvalidBuildSurface(message))
        )) if message == "Native module changes require a reviewed candidate build"
    ));
    assert_snapshot_unchanged(&db, &active, "raw version replacement").await;
    assert_no_builds_enqueued(&db, "raw version replacement").await;
}

#[tokio::test]
async fn managed_membership_buttons_queue_candidate_builds_without_mutating_the_serving_snapshot() {
    for (slug, currently_installed) in ["blog", "forum"]
        .into_iter()
        .flat_map(|slug| [false, true].map(|installed| (slug, installed)))
    {
        let mut manifest: ModulesManifest =
            toml::from_str(include_str!("../../../modules.toml")).unwrap();
        if !currently_installed {
            manifest.modules.remove(slug).unwrap();
            manifest
                .settings
                .default_enabled
                .retain(|selected| selected != slug);
        }
        let db = setup_db_with_manifest(true, &manifest).await;
        let base = PlatformCompositionService::active_snapshot(&db)
            .await
            .unwrap();
        let change = if currently_installed {
            PlatformCompositionModuleChange::Uninstall {
                module_slug: slug.into(),
            }
        } else {
            PlatformCompositionModuleChange::Install {
                module_slug: slug.into(),
                version: "0.1.0".into(),
            }
        };
        let request = PlatformCompositionModuleMutation {
            context: platform_command_context(Uuid::new_v4(), Uuid::new_v4()),
            expected_revision: base.revision,
            change,
        };
        let registry = preset_fixture_registry(&manifest);
        let enqueue = || {
            PlatformCompositionBuildService::apply_module_mutation_and_request_build(
                &db,
                Arc::new(NoopBuildEventPublisher),
                &registry,
                request.clone(),
            )
        };
        let outcome = enqueue().await.unwrap();
        assert_eq!(
            outcome.build.manifest_ref,
            format!("platform_candidate:{}", base.revision)
        );
        assert_eq!(outcome.build.manifest_revision, base.revision);
        assert_eq!(
            outcome.snapshot.manifest.modules.contains_key(slug),
            !currently_installed
        );
        assert!(outcome.snapshot.manifest.modules.contains_key("taxonomy"));
        let plan = rustok_build::parse_execution_plan(
            outcome.build.id,
            outcome.build.modules_delta.as_ref(),
        )
        .unwrap();
        let selected_feature = format!("mod-{slug}");
        assert_eq!(
            plan.cargo_features
                .iter()
                .any(|feature| feature == &selected_feature),
            !currently_installed
        );
        let binding = &outcome.build.modules_delta.as_ref().unwrap()["candidate_binding"];
        assert_eq!(binding["base_revision"], base.revision);
        assert_eq!(binding["base_manifest_hash"], base.manifest_hash);
        assert_eq!(
            binding["target_manifest_hash"],
            outcome.snapshot.manifest_hash
        );
        let replay = enqueue().await.unwrap();
        assert!(replay.replayed);
        assert_eq!(outcome.build.id, replay.build.id);
        let builds = rustok_build::BuildService::with_event_publisher(
            db.clone(),
            Arc::new(NoopBuildEventPublisher),
        );
        let release_input = builds
            .read_candidate_release_input(outcome.build.id)
            .await
            .unwrap();
        let exported: toml::Value =
            toml::from_str(std::str::from_utf8(release_input.manifest_bytes()).unwrap()).unwrap();
        assert_eq!(
            exported["modules"].get(slug).is_some(),
            !currently_installed,
        );
        assert_eq!(release_input.handoff().build_id, outcome.build.id);
        assert_eq!(release_input.handoff().binding.base_revision, base.revision);
        assert_eq!(
            release_input.handoff().binding.target_manifest_hash,
            outcome.snapshot.manifest_hash
        );
        let source_cas = tempfile::tempdir().unwrap();
        let base_code = format!("sha256:{}", "a".repeat(64));
        let overlay = release_input
            .publish_native_candidate_overlay(source_cas.path(), &base_code)
            .unwrap();
        assert_eq!(overlay.binding.candidate, release_input.handoff().binding);
        assert_eq!(
            release_input
                .read_native_candidate_overlay(
                    source_cas.path(),
                    &base_code,
                    &overlay.overlay_digest
                )
                .unwrap(),
            release_input.manifest_bytes()
        );
        assert_snapshot_unchanged(
            &db,
            &base,
            "export and CAS publication cannot activate a candidate",
        )
        .await;
        builds
            .claim_queued_build(outcome.build.id)
            .await
            .unwrap()
            .unwrap();
        builds
            .update_build_status(
                outcome.build.id,
                rustok_build::build::BuildStatus::Success,
                Some(rustok_build::build::BuildStage::Complete),
                Some(100),
            )
            .await
            .unwrap();
        assert_snapshot_unchanged(&db, &base, "successful compilation cannot activate itself")
            .await;
    }
}

#[tokio::test]
async fn successful_enqueue_sets_manifest_ref_to_platform_state_revision() {
    let db = setup_db(true).await;
    let seeded = PlatformCompositionService::active_snapshot(&db)
        .await
        .expect("seed active snapshot");
    let result = enqueue_default_manifest(&db).await;

    assert_eq!(result.snapshot.revision, seeded.revision + 1);
    assert_eq!(
        result.build.manifest_ref,
        format!("platform_state:{}", result.snapshot.revision)
    );
    assert_eq!(result.build.manifest_revision, result.snapshot.revision);

    let state_after = PlatformCompositionService::active_snapshot(&db)
        .await
        .expect("load state after success");
    assert_eq!(state_after.revision, result.snapshot.revision);
}

#[tokio::test]
async fn exact_idempotency_retry_replays_original_build_after_composition_changes() {
    let db = setup_db(true).await;
    let registry = ModuleRegistry::new();
    let publisher = Arc::new(NoopBuildEventPublisher);
    let seeded = PlatformCompositionService::active_snapshot(&db)
        .await
        .expect("seed active snapshot");
    let actor_id = Uuid::new_v4();
    let idempotency_key = Uuid::new_v4();

    let first = PlatformCompositionBuildService::update_manifest_and_request_build(
        &db,
        publisher.clone(),
        &registry,
        PlatformCompositionBuildCommand {
            context: platform_command_context(actor_id, idempotency_key),
            expected_revision: seeded.revision,
            manifest: ModulesManifest::default(),
            manifest_diff: ManifestDiff::default(),
            reason: "exact retry".to_string(),
        },
    )
    .await
    .expect("first build request succeeds");

    let replay = PlatformCompositionBuildService::update_manifest_and_request_build(
        &db,
        publisher,
        &registry,
        PlatformCompositionBuildCommand {
            context: platform_command_context(actor_id, idempotency_key),
            expected_revision: seeded.revision,
            manifest: ModulesManifest::default(),
            manifest_diff: ManifestDiff::default(),
            reason: "exact retry".to_string(),
        },
    )
    .await
    .expect("exact retry succeeds after the revision advances");

    assert!(!first.replayed);
    assert!(replay.replayed);
    assert_eq!(replay.snapshot.revision, first.snapshot.revision);
    assert_eq!(replay.build.id, first.build.id);
    let persisted = BuildEntity::find_by_id(first.build.id)
        .one(&db)
        .await
        .expect("load build")
        .expect("build exists");
    assert_eq!(
        first.build, persisted,
        "initial response must reflect the committed build"
    );
    assert_eq!(
        replay.build, first.build,
        "receipt replay must preserve the initial build result"
    );
    assert_eq!(first.build.reason.as_deref(), Some("exact retry"));
    let plan =
        rustok_build::parse_execution_plan(first.build.id, first.build.modules_delta.as_ref())
            .expect("receipt retains the queued execution plan");
    let projected = rustok_build::build_snapshot(&replay.build);
    assert_eq!(projected.reason.as_deref(), Some("exact retry"));
    assert_eq!(
        projected.build_command.as_deref(),
        Some(plan.cargo_command.as_str())
    );
    assert_eq!(
        BuildEntity::find()
            .all(&db)
            .await
            .expect("list persisted builds")
            .len(),
        1,
        "an exact retry must not enqueue another immutable build"
    );
}

#[tokio::test]
async fn successful_enqueue_keeps_canonical_composition_digest_with_its_snapshot() {
    let db = setup_db(true).await;
    let result = enqueue_default_manifest(&db).await;

    let expected_hash = PlatformCompositionService::manifest_hash(&result.snapshot.manifest)
        .expect("serialize manifest for hash comparison");
    assert_eq!(result.snapshot.manifest_hash, expected_hash);
    assert_eq!(
        result.build.manifest_snapshot,
        PlatformCompositionService::manifest_snapshot_json(&result.snapshot.manifest)
            .expect("serialize manifest for snapshot comparison")
    );
}

#[tokio::test]
async fn build_request_identity_is_distinct_from_the_composition_digest() {
    let db = setup_db(true).await;
    let result = enqueue_default_manifest(&db).await;

    let persisted_snapshot = result.build.manifest_snapshot.clone();
    let expected_snapshot =
        PlatformCompositionService::manifest_snapshot_json(&result.snapshot.manifest)
            .expect("serialize snapshot from platform state manifest");
    assert_eq!(persisted_snapshot, expected_snapshot);

    let expected_hash = rustok_api::manifest_hash::hash_manifest_snapshot(&persisted_snapshot);
    assert_eq!(result.snapshot.manifest_hash, expected_hash);
    assert_ne!(
        result.build.manifest_hash, expected_hash,
        "the build identity covers the complete immutable execution request"
    );
}

#[tokio::test]
async fn same_manifest_keeps_hash_and_snapshot_stable_across_revisions() {
    let db = setup_db(true).await;

    let first = enqueue_default_manifest(&db).await;
    let second = enqueue_default_manifest(&db).await;

    assert!(
        second.snapshot.revision > first.snapshot.revision,
        "revisions should advance for every successful enqueue"
    );
    assert_ne!(first.build.manifest_ref, second.build.manifest_ref);

    assert_eq!(first.snapshot.manifest_hash, second.snapshot.manifest_hash);
    assert_eq!(first.build.manifest_hash, second.build.manifest_hash);
    assert_eq!(
        first.build.manifest_snapshot,
        second.build.manifest_snapshot
    );
}

/// Models the shipped registry descriptors, not a running server or signed
/// release. The real preview still validates this registry against the base.
struct PresetFixtureModule {
    slug: &'static str,
    dependencies: Vec<&'static str>,
    core: bool,
}

impl rustok_core::MigrationSource for PresetFixtureModule {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        Vec::new()
    }
}

#[async_trait::async_trait]
impl rustok_core::RusToKModule for PresetFixtureModule {
    fn slug(&self) -> &'static str {
        self.slug
    }

    fn name(&self) -> &'static str {
        self.slug
    }

    fn description(&self) -> &'static str {
        "Preset smoke-test registry descriptor"
    }

    fn version(&self) -> &'static str {
        "0.1.0"
    }

    fn kind(&self) -> rustok_core::ModuleKind {
        if self.core {
            rustok_core::ModuleKind::Core
        } else {
            rustok_core::ModuleKind::Optional
        }
    }

    fn dependencies(&self) -> &[&'static str] {
        &self.dependencies
    }
}

fn preset_fixture_registry(base: &ModulesManifest) -> ModuleRegistry {
    use rustok_server::modules::ManifestManager;
    use std::{collections::BTreeSet, path::Path};

    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    base.modules
        .iter()
        .fold(ModuleRegistry::new(), |registry, (slug, spec)| {
            let package = ManifestManager::read_module_package_manifest(
                repository
                    .join(spec.path.as_ref().unwrap())
                    .join("rustok-module.toml"),
            )
            .unwrap();
            let core = spec.required
                || package
                    .module
                    .runtime
                    .as_deref()
                    .or(spec.runtime.as_deref())
                    == Some("extension");
            let dependencies = spec
                .depends_on
                .iter()
                .chain(package.dependencies.keys())
                .map(|dependency| dependency.as_str())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .map(|dependency| &*dependency.to_owned().leak())
                .collect();
            registry.register(PresetFixtureModule {
                slug: slug.clone().leak(),
                dependencies,
                core,
            })
        })
}

#[tokio::test]
async fn direct_and_preset_membership_reject_the_same_unreviewed_blog_closure() {
    use rustok_modules::ModulePresetSelection;
    use rustok_server::services::platform_composition::PlatformPresetMutation;

    let mut manifest: ModulesManifest =
        toml::from_str(include_str!("../../../modules.toml")).unwrap();
    manifest.modules.retain(|_, spec| spec.required);
    manifest.settings.default_enabled.clear();
    let registry = preset_fixture_registry(&manifest);
    let db = setup_db_with_manifest(true, &manifest).await;
    let active = PlatformCompositionService::active_snapshot(&db)
        .await
        .unwrap();
    let selection = ModulePresetSelection {
        presets: Default::default(),
        include: ["blog".to_owned()].into_iter().collect(),
        exclude: Default::default(),
        version_pins: Default::default(),
    };
    let reviewed = PlatformCompositionService::preview_additive_presets(&db, &registry, &selection)
        .await
        .unwrap();
    let expected = reviewed.preview.build_blocker.as_ref().unwrap().to_string();
    assert!(expected.contains("Native membership candidate support is missing"));
    assert!(expected.contains("content") && expected.contains("taxonomy"));
    assert!(reviewed.preview.added_modules.contains("blog"));
    assert_no_builds_enqueued(&db, "blocked preset preview").await;

    let direct_context = platform_command_context(Uuid::new_v4(), Uuid::new_v4());
    let direct = PlatformCompositionModuleMutation {
        context: direct_context,
        expected_revision: active.revision,
        change: PlatformCompositionModuleChange::Install {
            module_slug: "blog".into(),
            version: "0.1.0".into(),
        },
    };
    for replay in [false, true] {
        let result = PlatformCompositionBuildService::apply_module_mutation_and_request_build(
            &db,
            Arc::new(NoopBuildEventPublisher),
            &registry,
            direct.clone(),
        )
        .await;
        let actual = result
            .err()
            .expect("unreviewed closure must fail")
            .to_string();
        if replay {
            assert!(actual.contains(&expected), "replayed error: {actual}");
        } else {
            assert_eq!(actual, expected);
        }
        assert_snapshot_unchanged(&db, &active, "blocked direct admission").await;
        assert_no_builds_enqueued(&db, "blocked direct admission").await;
    }

    let preset = PlatformPresetMutation {
        context: platform_command_context(Uuid::new_v4(), Uuid::new_v4()),
        expected_revision: active.revision,
        expected_manifest_hash: active.manifest_hash.clone(),
        expected_review_hash: reviewed.preview.review_hash,
        selection,
    };
    let result = PlatformCompositionBuildService::apply_preset_mutation_and_request_build(
        &db,
        Arc::new(NoopBuildEventPublisher),
        &registry,
        preset,
    )
    .await;
    assert_eq!(
        result.err().expect("preset blocker must fail").to_string(),
        expected
    );
    assert_snapshot_unchanged(&db, &active, "blocked preset admission").await;
    assert_no_builds_enqueued(&db, "blocked preset admission").await;
}

#[tokio::test]
async fn unavailable_native_membership_root_never_replaces_the_serving_snapshot() {
    use rustok_server::modules::ManifestManager;

    for installed in [false, true] {
        let mut manifest: ModulesManifest =
            toml::from_str(include_str!("../../../modules.toml")).unwrap();
        manifest.modules.retain(|_, spec| spec.required);
        manifest.settings.default_enabled.clear();
        if installed {
            ManifestManager::install_builtin_module(&mut manifest, "media", None).unwrap();
        }
        let registry = preset_fixture_registry(&manifest);
        let db = setup_db_with_manifest(true, &manifest).await;
        let active = PlatformCompositionService::active_snapshot(&db)
            .await
            .unwrap();
        let change = if installed {
            PlatformCompositionModuleChange::Uninstall {
                module_slug: "media".into(),
            }
        } else {
            PlatformCompositionModuleChange::Install {
                module_slug: "media".into(),
                version: "0.1.0".into(),
            }
        };
        let result = PlatformCompositionBuildService::apply_module_mutation_and_request_build(
            &db,
            Arc::new(NoopBuildEventPublisher),
            &registry,
            PlatformCompositionModuleMutation {
                context: platform_command_context(Uuid::new_v4(), Uuid::new_v4()),
                expected_revision: active.revision,
                change,
            },
        )
        .await;
        assert!(matches!(
            result,
            Err(PlatformCompositionBuildError::Composition(
                PlatformCompositionError::Manifest(ManifestError::InvalidBuildSurface(message))
            )) if message == "Native membership candidate support is missing for: media"
        ));
        assert_snapshot_unchanged(&db, &active, "unsupported membership root").await;
        assert_no_builds_enqueued(&db, "unsupported membership root").await;
    }
}

#[tokio::test]
async fn membership_command_does_not_bootstrap_a_missing_active_composition() {
    let db = setup_db(true).await;
    db.execute_unprepared("DELETE FROM platform_state")
        .await
        .unwrap();
    let result = PlatformCompositionBuildService::apply_module_mutation_and_request_build(
        &db,
        Arc::new(NoopBuildEventPublisher),
        &ModuleRegistry::new(),
        PlatformCompositionModuleMutation {
            context: platform_command_context(Uuid::new_v4(), Uuid::new_v4()),
            expected_revision: 1,
            change: PlatformCompositionModuleChange::Install {
                module_slug: "blog".into(),
                version: "0.1.0".into(),
            },
        },
    )
    .await;
    assert!(matches!(
        result,
        Err(PlatformCompositionBuildError::Composition(
            PlatformCompositionError::Owner(ModuleCompositionError::MissingActiveComposition)
        ))
    ));
    assert!(matches!(
        ModuleControlPlane::new(db.clone())
            .composition()
            .active_snapshot()
            .await,
        Err(ModuleCompositionError::MissingActiveComposition)
    ));
    assert_no_builds_enqueued(&db, "missing active composition").await;
}

#[tokio::test]
async fn raw_manifest_replacement_cannot_bypass_native_membership_candidates() {
    use rustok_server::modules::ManifestManager;

    let mut base: ModulesManifest = toml::from_str(include_str!("../../../modules.toml")).unwrap();
    base.modules.retain(|_, spec| spec.required);
    base.settings.default_enabled.clear();
    let db = setup_db_with_manifest(true, &base).await;
    let active = PlatformCompositionService::active_snapshot(&db)
        .await
        .unwrap();

    let mut target = base;
    let diff = ManifestManager::install_builtin_module(&mut target, "media", None).unwrap();
    // Even a registry that can represent the target cannot authorize an
    // immediate membership change through the generic replacement adapter.
    let registry = preset_fixture_registry(&target);
    let result = PlatformCompositionBuildService::update_manifest_and_request_build(
        &db,
        Arc::new(NoopBuildEventPublisher),
        &registry,
        build_command(
            active.revision,
            target,
            diff,
            "unreviewed membership replacement",
        ),
    )
    .await;
    assert!(matches!(
        result,
        Err(PlatformCompositionBuildError::Composition(
            PlatformCompositionError::Manifest(ManifestError::InvalidBuildSurface(message))
        )) if message == "Native module changes require a reviewed candidate build"
    ));
    assert_snapshot_unchanged(&db, &active, "raw replacement").await;
    assert_no_builds_enqueued(&db, "raw replacement").await;
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL via RUSTOK_PRESET_TEST_DATABASE_URL"]
async fn postgres_blog_and_forum_preset_reuses_shared_dependencies_and_replays_build() {
    use rustok_modules::{ModulePresetReason, ModulePresetSelection};
    use rustok_server::services::platform_composition::PlatformPresetMutation;
    use sea_orm::{ConnectOptions, TransactionTrait};
    use sea_orm_migration::MigratorTrait;
    use std::collections::BTreeSet;

    const ADDED: [&str; 2] = ["blog", "forum"];
    let mut base: ModulesManifest = toml::from_str(include_str!("../../../modules.toml")).unwrap();
    for slug in ADDED {
        assert!(base.modules.remove(slug).is_some());
    }
    base.settings
        .default_enabled
        .retain(|slug| !ADDED.contains(&slug.as_str()));

    let registry = preset_fixture_registry(&base);

    let url = std::env::var("RUSTOK_PRESET_TEST_DATABASE_URL").expect("disposable PostgreSQL URL");
    let admin = Database::connect(&url).await.unwrap();
    assert_eq!(admin.get_database_backend(), DbBackend::Postgres);
    let schema = format!("native_preset_probe_{}", Uuid::new_v4().simple());
    admin
        .execute_unprepared(&format!("CREATE SCHEMA {schema}"))
        .await
        .unwrap();
    let mut options = ConnectOptions::new(url);
    options
        .max_connections(4)
        .min_connections(2)
        .set_schema_search_path(&schema)
        .sqlx_logging(false);
    let db = Database::connect(options).await.unwrap();
    let tx = db.begin().await.unwrap();
    let manager = SchemaManager::new(&tx);
    let migrations = rustok_migrations::Migrator::migrations();
    for name in [
        "m20250212_000001_create_builds",
        "m20260501_000001_create_platform_composition_state",
    ] {
        let migration = migrations
            .iter()
            .find(|migration| migration.name() == name)
            .unwrap();
        migration.up(&manager).await.unwrap();
    }
    SysEventsMigration.up(&manager).await.unwrap();
    tx.commit().await.unwrap();

    let payload = PlatformCompositionService::manifest_snapshot_json(&base).unwrap();
    ModuleControlPlane::new(db.clone())
        .composition()
        .ensure_active_snapshot(&payload, "test-bootstrap")
        .await
        .unwrap();
    let serving = PlatformCompositionService::active_snapshot(&db)
        .await
        .unwrap();
    let selection = ModulePresetSelection {
        presets: Default::default(),
        include: BTreeSet::from(["blog".to_owned(), "forum".to_owned()]),
        exclude: Default::default(),
        version_pins: Default::default(),
    };
    let reviewed = PlatformCompositionService::preview_additive_presets(&db, &registry, &selection)
        .await
        .unwrap();
    assert!(
        reviewed.preview.build_blocker.is_none(),
        "{:?}",
        reviewed.preview.build_blocker
    );
    assert_eq!(
        reviewed.preview.added_modules,
        BTreeSet::from(ADDED.map(str::to_owned))
    );
    for slug in ["content", "events", "taxonomy"] {
        assert!(reviewed.preview.retained_modules.contains(slug));
        let reasons = &reviewed.preview.reasons[slug];
        assert!(
            reasons.contains(&ModulePresetReason::Dependency("blog".to_owned())),
            "{slug}: {reasons:?}"
        );
        assert!(
            reasons.contains(&ModulePresetReason::Dependency("forum".to_owned())),
            "{slug}: {reasons:?}"
        );
        assert_eq!(
            serde_json::to_value(&reviewed.preview.modules[slug]).unwrap(),
            serde_json::to_value(&base.modules[slug]).unwrap()
        );
    }
    assert_no_builds_enqueued(&db, "preview").await;

    let request = PlatformPresetMutation {
        context: platform_command_context(Uuid::new_v4(), Uuid::new_v4()),
        expected_revision: reviewed.revision,
        expected_manifest_hash: reviewed.manifest_hash,
        expected_review_hash: reviewed.preview.review_hash,
        selection,
    };
    let enqueue = |request| {
        PlatformCompositionBuildService::apply_preset_mutation_and_request_build(
            &db,
            Arc::new(NoopBuildEventPublisher),
            &registry,
            request,
        )
    };

    let fresh_request = || PlatformPresetMutation {
        context: platform_command_context(request.context.actor_id, Uuid::new_v4()),
        ..request.clone()
    };
    let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(15), async {
        tokio::join!(enqueue(request.clone()), enqueue(fresh_request()))
    })
    .await
    .expect("concurrent confirmations must not deadlock");
    let queued = first.unwrap();
    let equivalent = second.unwrap();
    assert!(!queued.replayed);
    assert!(
        !equivalent.replayed,
        "different command receipts are not exact retries"
    );
    assert_eq!(queued.build.id, equivalent.build.id);
    assert_eq!(
        enqueue(fresh_request()).await.unwrap().build.id,
        queued.build.id
    );
    let replay = enqueue(request.clone()).await.unwrap();
    assert!(replay.replayed);
    assert_eq!(queued.build.id, replay.build.id);
    assert_eq!(queued.build.status, rustok_build::BuildStatus::Queued);
    assert_eq!(BuildEntity::find().all(&db).await.unwrap().len(), 1);
    assert_snapshot_unchanged(&db, &serving, "candidate queue and exact retry").await;

    let builds = rustok_build::BuildService::with_event_publisher(
        db.clone(),
        Arc::new(NoopBuildEventPublisher),
    );
    assert!(
        builds
            .read_candidate_handoff(queued.build.id)
            .await
            .is_err(),
        "a queued build cannot claim a completed compilation"
    );
    let handoff = builds
        .read_candidate_release_input(queued.build.id)
        .await
        .unwrap();
    let target: ModulesManifest =
        toml::from_str(std::str::from_utf8(handoff.manifest_bytes()).unwrap()).unwrap();
    assert_eq!(target.modules.len(), base.modules.len() + ADDED.len());
    for slug in ADDED {
        assert!(target.modules.contains_key(slug), "{slug}");
    }
    for slug in ["content", "events", "taxonomy"] {
        assert_eq!(
            serde_json::to_value(&target.modules[slug]).unwrap(),
            serde_json::to_value(&base.modules[slug]).unwrap()
        );
    }
    assert_eq!(
        target.settings.default_enabled,
        base.settings.default_enabled
    );
    let features = &handoff.execution_plan().cargo_features;
    for feature in ["mod-blog", "mod-forum"] {
        assert_eq!(
            features
                .iter()
                .filter(|item| item.as_str() == feature)
                .count(),
            1
        );
    }
    builds
        .claim_queued_build(queued.build.id)
        .await
        .unwrap()
        .unwrap();
    let running = enqueue(fresh_request()).await.unwrap();
    assert_eq!(running.build.id, queued.build.id);
    assert_eq!(running.build.status, rustok_build::BuildStatus::Running);
    assert_eq!(BuildEntity::find().all(&db).await.unwrap().len(), 1);
    builds
        .fail_build(queued.build.id, "test executor failure".to_owned())
        .await
        .unwrap();

    let replacement = enqueue(fresh_request()).await.unwrap();
    assert_ne!(replacement.build.id, queued.build.id);
    assert_eq!(replacement.build.manifest_hash, queued.build.manifest_hash);
    assert_eq!(replacement.build.status, rustok_build::BuildStatus::Queued);
    assert_eq!(
        enqueue(fresh_request()).await.unwrap().build.id,
        replacement.build.id
    );
    assert_eq!(
        enqueue(request.clone()).await.unwrap().build.id,
        queued.build.id
    );
    assert_eq!(BuildEntity::find().all(&db).await.unwrap().len(), 2);
    builds
        .update_build_status(
            replacement.build.id,
            rustok_build::BuildStatus::Cancelled,
            None,
            None,
        )
        .await
        .unwrap();
    let final_attempt = enqueue(fresh_request()).await.unwrap();
    assert_ne!(final_attempt.build.id, replacement.build.id);
    assert_eq!(
        final_attempt.build.manifest_hash,
        queued.build.manifest_hash
    );
    assert_eq!(BuildEntity::find().all(&db).await.unwrap().len(), 3);

    // Exercise queue reuse at every reusable status without publishing a
    // release or claiming a real artifact was built by this fixture.
    builds
        .claim_queued_build(final_attempt.build.id)
        .await
        .unwrap()
        .unwrap();
    builds
        .update_build_status(
            final_attempt.build.id,
            rustok_build::BuildStatus::Success,
            Some(rustok_build::BuildStage::Complete),
            Some(100),
        )
        .await
        .unwrap();
    let reused = enqueue(fresh_request()).await.unwrap();
    assert_eq!(reused.build.id, final_attempt.build.id);
    assert_eq!(reused.build.status, rustok_build::BuildStatus::Success);
    assert_eq!(BuildEntity::find().all(&db).await.unwrap().len(), 3);

    assert_snapshot_unchanged(&db, &serving, "candidate export").await;
    db.close().await.unwrap();
    admin
        .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await
        .unwrap();
}
