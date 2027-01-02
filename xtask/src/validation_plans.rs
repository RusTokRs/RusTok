use super::*;
use rustok_manifest::deployment::{DeploymentPackage, validate_deployment_selection};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn build_module_test_plan(
    preview: &ModulePublishDryRunPreview,
    integration_test: Option<&str>,
) -> ModuleTestPlanPreview {
    let mut commands = vec![ModuleCommandPreview {
        label: "module validate".to_string(),
        argv: vec![
            "cargo".to_string(),
            "run".to_string(),
            "-p".to_string(),
            "xtask".to_string(),
            "--".to_string(),
            "module".to_string(),
            "validate".to_string(),
            preview.slug.clone(),
        ],
    }];

    commands.extend(build_compile_smoke_commands(preview));
    let mut test_argv = vec![
        "cargo".to_string(),
        "test".to_string(),
        "-p".to_string(),
        preview.crate_name.clone(),
        "--lib".to_string(),
    ];
    let test_label = if let Some(target) = integration_test {
        test_argv.extend(["--test".to_string(), target.to_string()]);
        "module library and integration tests"
    } else {
        "module library tests"
    };
    commands.push(ModuleCommandPreview {
        label: test_label.to_string(),
        argv: test_argv,
    });

    ModuleTestPlanPreview {
        slug: preview.slug.clone(),
        version: preview.version.clone(),
        scope: None,
        unit_case: None,
        integration_case: None,
        database_case: None,
        cargo_graphs: None,
        commands,
    }
}

pub(crate) fn build_module_validation_stage_run_preview(
    preview: &ModulePublishDryRunPreview,
    request_id: &str,
    stage: &str,
    detail_override: Option<String>,
) -> Result<ModuleValidationStageRunPreview> {
    let normalized_stage = normalize_executable_validation_stage(stage)?;
    let (commands, requires_manual_confirmation) = match normalized_stage {
        "compile_smoke" => (build_compile_smoke_commands(preview), false),
        "targeted_tests" => (build_module_test_plan(preview, None).commands, false),
        "security_policy_review" => (build_security_policy_review_commands(preview), true),
        _ => unreachable!(),
    };
    let running_detail = detail_override.unwrap_or_else(|| {
        executable_validation_stage_running_detail(normalized_stage, &preview.slug)
    });

    Ok(ModuleValidationStageRunPreview {
        action: "validation_stage_run".to_string(),
        slug: preview.slug.clone(),
        request_id: request_id.to_string(),
        stage: normalized_stage.to_string(),
        requires_manual_confirmation,
        running_detail,
        success_detail: executable_validation_stage_success_detail(normalized_stage, &preview.slug),
        failure_detail_prefix: executable_validation_stage_failure_prefix(normalized_stage),
        commands,
    })
}

fn module_test_package_targets(preview: &ModulePublishDryRunPreview) -> Vec<(&str, &str, PathBuf)> {
    let mut targets = vec![(
        "module crate",
        preview.crate_name.as_str(),
        Path::new(&preview.package_manifest_path).with_file_name("Cargo.toml"),
    )];
    for (role, package) in [
        ("admin ui crate", preview.ui_packages.admin.as_ref()),
        (
            "storefront ui crate",
            preview.ui_packages.storefront.as_ref(),
        ),
    ] {
        if let Some(package) = package {
            targets.push((
                role,
                package.crate_name.as_str(),
                PathBuf::from(&package.manifest_path),
            ));
        }
    }
    targets
}

fn build_compile_smoke_commands(preview: &ModulePublishDryRunPreview) -> Vec<ModuleCommandPreview> {
    module_test_package_targets(preview)
        .into_iter()
        .map(|(role, package, _)| package_check_command(role, package))
        .collect()
}

/// Build the declared owner closure independently of the full platform
/// selection. Co-requisites constrain membership without ordering cycles.
/// The command targets below remain the actual selected owner/UI packages.
pub(crate) fn build_module_test_scope(
    manifest_path: &Path,
    manifest: &Manifest,
    preview: &ModulePublishDryRunPreview,
) -> Result<ModuleTestScopePreview> {
    let mut selected = manifest.clone();
    selected.modules.clear();
    selected.settings = None;

    let mut pending = BTreeSet::from([preview.slug.clone()]);
    let mut packages = BTreeMap::new();
    let mut owners = Vec::new();
    let mut edges = Vec::new();
    while let Some(slug) = pending.pop_first() {
        if packages.contains_key(&slug) {
            continue;
        }
        let spec = manifest
            .modules
            .get(&slug)
            .with_context(|| format!("Required owner '{slug}' is absent from the project"))?;
        let path = module_package_manifest_path(manifest_path, spec)
            .with_context(|| format!("Required owner '{slug}' has no materialized package"))?;
        let raw = fs::read_to_string(&path)
            .with_context(|| format!("Failed to read {}", path.display()))?;
        let package = DeploymentPackage::parse(&raw)
            .with_context(|| format!("Failed to parse {}", path.display()))?;
        for (provider, contract) in &package.manifest.dependencies {
            pending.insert(provider.clone());
            edges.push(ModuleTestOwnerEdge {
                consumer: slug.clone(),
                provider: provider.clone(),
                kind: "dependency",
                version_requirement: contract.version_req.clone(),
            });
        }
        for (provider, requirement) in &package.corequisites {
            pending.insert(provider.clone());
            edges.push(ModuleTestOwnerEdge {
                consumer: slug.clone(),
                provider: provider.clone(),
                kind: "deployment_corequisite",
                version_requirement: Some(requirement.clone()),
            });
        }
        let root = path
            .parent()
            .context("Required owner package has no directory")?;
        let migration_sources = module_test_migration_sources(root)?;
        owners.push(ModuleTestOwnerPreview {
            slug: slug.clone(),
            crate_name: spec.crate_name.clone(),
            version: package.manifest.module.version.clone(),
            migration_sources,
        });
        selected.modules.insert(slug.clone(), spec.clone());
        packages.insert(slug, package);
    }
    validate_deployment_selection(&selected, &packages)?;
    owners.sort_by(|left, right| left.slug.cmp(&right.slug));
    edges.sort_by(|left, right| {
        (&left.consumer, &left.provider, left.kind).cmp(&(
            &right.consumer,
            &right.provider,
            right.kind,
        ))
    });

    let cargo_targets = module_test_package_targets(preview)
        .into_iter()
        .map(|(role, package, path)| module_test_cargo_target(role, package, &path))
        .collect::<Result<Vec<_>>>()?;

    Ok(ModuleTestScopePreview {
        selected_owners: owners,
        required_edges: edges,
        cargo_targets,
        starts_host: false,
        starts_services: false,
        explicit_wasm_target: false,
        unresolved: vec![
            "resolved_transitive_cargo_packages_and_features",
            "test_specific_service_prerequisites",
            "executed_migrations",
            "mounted_ui_and_wasm_execution",
        ],
    })
}

pub(crate) fn module_test_migration_sources(root: &Path) -> Result<Vec<String>> {
    let mut migration_sources = Vec::new();
    for relative in ["src/migrations.rs", "src/migrations/mod.rs"] {
        let source = root.join(relative);
        if source.try_exists()? {
            anyhow::ensure!(
                source.is_file(),
                "Migration source is not a file: {}",
                source.display()
            );
            migration_sources.push(source.display().to_string());
        }
    }
    Ok(migration_sources)
}

pub(crate) fn module_test_cargo_target(
    role: &str,
    package: &str,
    path: &Path,
) -> Result<ModuleTestCargoTarget> {
    let cargo = load_toml_value(path)?;
    let default = cargo
        .get("features")
        .and_then(|features| features.get("default"))
        .map(|features| {
            features
                .as_array()
                .context("Cargo default features must be an array")?
                .iter()
                .map(|feature| {
                    feature
                        .as_str()
                        .map(str::to_owned)
                        .context("Cargo default feature must be a string")
                })
                .collect::<Result<Vec<_>>>()
        })
        .transpose()?
        .unwrap_or_default();
    Ok(ModuleTestCargoTarget {
        package: package.to_owned(),
        role: role.to_owned(),
        manifest_path: path.display().to_string(),
        declared_default_features: default,
    })
}

fn valid_exact_library_case(case: &str) -> bool {
    case.contains("::")
        && case.split("::").all(|segment| {
            !segment.is_empty()
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        })
}

#[derive(Clone, Copy)]
pub(crate) enum ExactModuleTestProfile {
    Unit,
    Integration,
}

impl ExactModuleTestProfile {
    fn label(self) -> &'static str {
        match self {
            Self::Unit => "reviewed exact owner unit case",
            Self::Integration => "reviewed exact owner integration case",
        }
    }
}

fn require_reviewed_unit_case(metadata: &TomlValue, slug: &str, case: &str) -> Result<()> {
    let cases = metadata
        .get("unit-cases")
        .and_then(TomlValue::as_array)
        .with_context(|| format!("Owner '{slug}' has no reviewed unit cases"))?;
    let mut reviewed = BTreeSet::new();
    for item in cases {
        let name = item.as_str().context("Unit case must be a string")?;
        anyhow::ensure!(
            valid_exact_library_case(name) && reviewed.insert(name),
            "Invalid or duplicated reviewed unit case '{name}'"
        );
    }
    anyhow::ensure!(
        reviewed.contains(case),
        "Unit case '{case}' is not reviewed for owner '{slug}'"
    );
    Ok(())
}

fn validate_integration_fixture(fixture: &ModuleIntegrationFixture, slug: &str) -> Result<()> {
    anyhow::ensure!(
        matches!(fixture.transport.as_str(), "http" | "graphql" | "port"),
        "Unsupported integration transport"
    );
    anyhow::ensure!(
        fixture.database == "sqlite-memory" && fixture.external_services.is_empty(),
        "Integration fixture requires an unsupported database or external service"
    );
    anyhow::ensure!(
        fixture.migration_owners.len() == 1 && fixture.migration_owners[0] == slug,
        "Integration fixture requires an unsupported migration owner"
    );
    let mut providers = BTreeSet::new();
    anyhow::ensure!(
        !fixture.fixture_providers.is_empty()
            && fixture
                .fixture_providers
                .iter()
                .all(|provider| !provider.trim().is_empty() && providers.insert(provider)),
        "Integration fixture must declare distinct providers"
    );
    Ok(())
}

fn reviewed_integration_case(
    metadata: &TomlValue,
    slug: &str,
    case: &str,
) -> Result<ModuleIntegrationCasePreview> {
    let recipe = metadata
        .get("integration-cases")
        .and_then(|cases| cases.get(case))
        .with_context(|| format!("Integration case '{case}' is not reviewed for owner '{slug}'"))?;
    let fixture: ModuleIntegrationFixture = recipe
        .clone()
        .try_into()
        .context("Invalid integration fixture metadata")?;
    validate_integration_fixture(&fixture, slug)?;
    Ok(ModuleIntegrationCasePreview {
        case: case.to_owned(),
        fixture,
    })
}

pub(crate) fn load_exact_profile_owner(
    manifest_path: &Path,
    slug: &str,
    spec: &ModuleSpec,
    workspace: &TomlValue,
) -> Result<(PathBuf, ResolvedCargoPackage)> {
    let package_path = module_package_manifest_path(manifest_path, spec)
        .context("Exact profile requires a local path owner")?;
    let owner = load_module_package_manifest(&package_path)?;
    let cargo_path = package_path.with_file_name("Cargo.toml");
    let package = load_resolved_cargo_package(&cargo_path, workspace)?;
    anyhow::ensure!(
        owner.module.slug == slug
            && package.name == spec.crate_name
            && owner.module.version == package.version,
        "Exact profile owner package identity or version mismatch for '{slug}'"
    );
    Ok((package_path, package))
}

/// An explicit profile executes only a source-reviewed owner library case,
/// not the whole deployment closure or the generic smoke command.
pub(crate) fn build_module_exact_test_plan(
    manifest_path: &Path,
    slug: &str,
    spec: &ModuleSpec,
    workspace: &TomlValue,
    profile: ExactModuleTestProfile,
    case: &str,
) -> Result<ModuleTestPlanPreview> {
    anyhow::ensure!(
        valid_exact_library_case(case),
        "Exact case must be a fully qualified test name"
    );
    let (package_path, package) = load_exact_profile_owner(manifest_path, slug, spec, workspace)?;
    let cargo_path = package_path.with_file_name("Cargo.toml");
    let cargo = load_toml_value(&cargo_path)?;
    let metadata = cargo
        .get("package")
        .and_then(|package| package.get("metadata"))
        .and_then(|metadata| metadata.get("rustok"))
        .with_context(|| format!("Owner '{slug}' has no reviewed exact cases"))?;
    let (unit_case, integration_case) = match profile {
        ExactModuleTestProfile::Unit => {
            require_reviewed_unit_case(metadata, slug, case)?;
            (Some(case.to_owned()), None)
        }
        ExactModuleTestProfile::Integration => {
            (None, Some(reviewed_integration_case(metadata, slug, case)?))
        }
    };
    let target = module_test_cargo_target("module crate", &package.name, &cargo_path)?;
    let migration_sources = module_test_migration_sources(
        package_path
            .parent()
            .context("Exact profile owner has no package directory")?,
    )?;
    anyhow::ensure!(
        integration_case.is_none() || !migration_sources.is_empty(),
        "Integration fixture requires owner migration sources"
    );
    let scope = ModuleTestScopePreview {
        selected_owners: vec![ModuleTestOwnerPreview {
            slug: slug.to_owned(),
            crate_name: package.name.clone(),
            version: package.version.clone(),
            migration_sources,
        }],
        required_edges: Vec::new(),
        cargo_targets: vec![target],
        starts_host: false,
        starts_services: false,
        explicit_wasm_target: false,
        unresolved: vec!["resolved_transitive_cargo_packages_and_features"],
    };
    Ok(ModuleTestPlanPreview {
        slug: slug.to_owned(),
        version: package.version,
        scope: Some(scope),
        unit_case,
        integration_case,
        database_case: None,
        cargo_graphs: None,
        commands: vec![ModuleCommandPreview {
            label: profile.label().to_owned(),
            argv: vec![
                "cargo".into(),
                "test".into(),
                "--locked".into(),
                "-p".into(),
                package.name,
                "--lib".into(),
                case.to_owned(),
                "--".into(),
                "--exact".into(),
            ],
        }],
    })
}

pub(crate) fn exact_test_identifier(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn validate_database_fixture(fixture: &ModuleDatabaseFixture, slug: &str) -> Result<()> {
    anyhow::ensure!(
        exact_test_identifier(&fixture.test_target),
        "Database profile requires a named local Cargo integration test"
    );
    let prefix = format!(
        "RUSTOK_{}_TEST_",
        slug.to_ascii_uppercase().replace('-', "_")
    );
    anyhow::ensure!(
        fixture.owner_url_env == format!("{prefix}DATABASE_URL")
            || fixture.owner_url_env == format!("{prefix}POSTGRES_URL"),
        "Database profile requires an owner-specific PostgreSQL fixture environment variable"
    );
    anyhow::ensure!(
        fixture.supervisor == "rustok-test-utils::postgres_fixture",
        "Database profile requires the canonical disposable database supervisor"
    );
    anyhow::ensure!(
        fixture.migration_selections.contains_key(slug)
            && fixture
                .migration_selections
                .iter()
                .all(|(owner, migrations)| {
                    let mut unique = BTreeSet::new();
                    !owner.trim().is_empty()
                        && !migrations.is_empty()
                        && (!migrations.iter().any(|name| name == "all") || migrations.len() == 1)
                        && migrations
                            .iter()
                            .all(|name| exact_test_identifier(name) && unique.insert(name))
                }),
        "Database fixture must declare nonempty migration selections including the selected owner"
    );
    let mut foundation = BTreeSet::new();
    anyhow::ensure!(
        !fixture.foundation_migrations.is_empty()
            && fixture
                .foundation_migrations
                .iter()
                .all(|source| { !source.trim().is_empty() && foundation.insert(source) }),
        "Database fixture must declare its distinct foundation migration sources"
    );
    let mut providers = BTreeSet::new();
    anyhow::ensure!(
        !fixture.fixture_providers.is_empty()
            && fixture
                .fixture_providers
                .iter()
                .all(|provider| !provider.trim().is_empty() && providers.insert(provider)),
        "Database fixture must declare distinct providers"
    );
    Ok(())
}

/// Check every module that supplies a migration, without building its host.
pub(crate) fn exact_fixture_scope<'a>(
    manifest_path: &Path,
    manifest: &Manifest,
    workspace: &TomlValue,
    package: &str,
    cargo_path: &Path,
    migration_owners: impl IntoIterator<Item = &'a String>,
) -> Result<ModuleTestScopePreview> {
    let mut owners = Vec::new();
    for owner_slug in migration_owners {
        let owner_spec = manifest.modules.get(owner_slug).with_context(|| {
            format!("Required migration owner '{owner_slug}' is absent from the project")
        })?;
        let (owner_path, owner_package) =
            load_exact_profile_owner(manifest_path, owner_slug, owner_spec, workspace)?;
        let migration_sources = module_test_migration_sources(
            owner_path
                .parent()
                .context("Migration owner has no package directory")?,
        )?;
        anyhow::ensure!(
            !migration_sources.is_empty(),
            "Required migration owner '{owner_slug}' has no migration sources"
        );
        owners.push(ModuleTestOwnerPreview {
            slug: owner_slug.clone(),
            crate_name: owner_package.name,
            version: owner_package.version,
            migration_sources,
        });
    }
    owners.sort_by(|left, right| left.slug.cmp(&right.slug));
    let target = module_test_cargo_target("module crate", package, cargo_path)?;
    Ok(ModuleTestScopePreview {
        selected_owners: owners,
        required_edges: Vec::new(),
        cargo_targets: vec![target],
        starts_host: false,
        starts_services: false,
        explicit_wasm_target: false,
        unresolved: vec!["resolved_transitive_cargo_packages_and_features"],
    })
}

/// The reviewed database case owns exclusive creation, fixture execution and
/// shutdown through rustok-test-utils. This planner never creates a database
/// itself, or accepts the platform runtime DATABASE_URL as fixture input.
pub(crate) fn build_module_database_test_plan(
    manifest_path: &Path,
    manifest: &Manifest,
    slug: &str,
    spec: &ModuleSpec,
    workspace: &TomlValue,
    case: &str,
) -> Result<ModuleTestPlanPreview> {
    anyhow::ensure!(
        case.split("::").all(exact_test_identifier),
        "Database case must name one exact test"
    );
    let (package_path, package) = load_exact_profile_owner(manifest_path, slug, spec, workspace)?;
    let cargo_path = package_path.with_file_name("Cargo.toml");
    let cargo = load_toml_value(&cargo_path)?;
    let recipe = cargo
        .get("package")
        .and_then(|package| package.get("metadata"))
        .and_then(|metadata| metadata.get("rustok"))
        .and_then(|rustok| rustok.get("database-cases"))
        .and_then(|cases| cases.get(case))
        .with_context(|| format!("Database case '{case}' is not reviewed for owner '{slug}'"))?;
    let fixture: ModuleDatabaseFixture = recipe
        .clone()
        .try_into()
        .context("Invalid database fixture metadata")?;
    validate_database_fixture(&fixture, slug)?;
    let test_path = package_path
        .parent()
        .context("Database owner has no package directory")?
        .join("tests")
        .join(&fixture.test_target);
    anyhow::ensure!(
        test_path.with_extension("rs").is_file() ^ test_path.join("main.rs").is_file(),
        "Reviewed database test target is unavailable or ambiguous"
    );
    let mut unique_features = BTreeSet::new();
    anyhow::ensure!(
        fixture.features.iter().all(|feature| {
            !feature.is_empty()
                && !feature.starts_with('-')
                && feature
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                && unique_features.insert(feature)
                && cargo
                    .get("features")
                    .is_some_and(|table| table.get(feature).is_some())
        }),
        "Database fixture selects duplicate or undeclared Cargo features"
    );

    let scope = exact_fixture_scope(
        manifest_path,
        manifest,
        workspace,
        &package.name,
        &cargo_path,
        fixture.migration_selections.keys(),
    )?;
    let mut argv = vec![
        "cargo".into(),
        "test".into(),
        "--locked".into(),
        "-p".into(),
        package.name,
    ];
    if !fixture.features.is_empty() {
        argv.extend([
            "--no-default-features".into(),
            "--features".into(),
            fixture.features.join(","),
        ]);
    }
    argv.extend([
        "--test".into(),
        fixture.test_target.clone(),
        case.to_owned(),
        "--".into(),
        "--ignored".into(),
        "--exact".into(),
    ]);
    let commands = vec![ModuleCommandPreview {
        label: "reviewed exact disposable PostgreSQL case".to_owned(),
        argv,
    }];
    Ok(ModuleTestPlanPreview {
        slug: slug.to_owned(),
        version: package.version,
        scope: Some(scope),
        unit_case: None,
        integration_case: None,
        database_case: Some(ModuleDatabaseCasePreview {
            case: case.to_owned(),
            fixture,
            disposable_postgres_url_env: DISPOSABLE_POSTGRES_URL_ENV,
        }),
        cargo_graphs: None,
        commands,
    })
}

fn build_security_policy_review_commands(
    preview: &ModulePublishDryRunPreview,
) -> Vec<ModuleCommandPreview> {
    vec![
        ModuleCommandPreview {
            label: "module validate".to_string(),
            argv: vec![
                "cargo".to_string(),
                "run".to_string(),
                "-p".to_string(),
                "xtask".to_string(),
                "--".to_string(),
                "module".to_string(),
                "validate".to_string(),
                preview.slug.clone(),
            ],
        },
        ModuleCommandPreview {
            label: "module test dry-run".to_string(),
            argv: vec![
                "cargo".to_string(),
                "run".to_string(),
                "-p".to_string(),
                "xtask".to_string(),
                "--".to_string(),
                "module".to_string(),
                "test".to_string(),
                preview.slug.clone(),
                "--dry-run".to_string(),
            ],
        },
    ]
}

fn package_check_command(label: &str, package: &str) -> ModuleCommandPreview {
    ModuleCommandPreview {
        label: label.to_string(),
        argv: vec![
            "cargo".to_string(),
            "check".to_string(),
            "-p".to_string(),
            package.to_string(),
        ],
    }
}

#[cfg(test)]
mod module_scope_tests {
    use super::*;

    #[test]
    fn reviewed_accounting_unit_plan_runs_only_exact_owner_case() {
        let path = workspace_root().join("modules.toml");
        let manifest = load_manifest_from(&path).unwrap();
        let workspace = load_workspace_manifest().unwrap();
        let case = "domain::posting::tests::test_balanced_transaction";
        let plan = build_module_exact_test_plan(
            &path,
            "accounting",
            &manifest.modules["accounting"],
            &workspace,
            ExactModuleTestProfile::Unit,
            case,
        )
        .unwrap();
        assert_eq!(plan.unit_case.as_deref(), Some(case));
        assert_eq!(plan.commands.len(), 1);
        assert_eq!(
            plan.commands[0].argv.join(" "),
            format!("cargo test --locked -p rustok-accounting --lib {case} -- --exact")
        );
        let scope = plan.scope.unwrap();
        assert_eq!(scope.selected_owners.len(), 1);
        assert_eq!(scope.cargo_targets.len(), 1);
        assert!(!scope.starts_host && !scope.starts_services && !scope.explicit_wasm_target);
        for unreviewed in [
            "test_balanced_transaction",
            "domain::posting::tests::missing_case",
        ] {
            assert!(
                build_module_exact_test_plan(
                    &path,
                    "accounting",
                    &manifest.modules["accounting"],
                    &workspace,
                    ExactModuleTestProfile::Unit,
                    unreviewed,
                )
                .is_err()
            );
        }
    }

    #[test]
    fn integration_profile_reports_only_reviewed_fixture_and_refuses_escalation() {
        let path = workspace_root().join("modules.toml");
        let manifest = load_manifest_from(&path).unwrap();
        let workspace = load_workspace_manifest().unwrap();
        let case = "controllers::tests::chart_creation_requires_operator_permission_enabled_module_and_replay_key";
        let plan = build_module_exact_test_plan(
            &path,
            "accounting",
            &manifest.modules["accounting"],
            &workspace,
            ExactModuleTestProfile::Integration,
            case,
        )
        .unwrap();
        assert!(plan.unit_case.is_none());
        let mut integration = plan.integration_case.unwrap();
        assert_eq!(integration.case, case);
        assert_eq!(integration.fixture.transport, "http");
        assert_eq!(integration.fixture.database, "sqlite-memory");
        assert_eq!(integration.fixture.migration_owners, ["accounting"]);
        assert!(integration.fixture.external_services.is_empty());
        assert_eq!(plan.commands.len(), 1);
        assert_eq!(
            plan.commands[0].argv.join(" "),
            format!("cargo test --locked -p rustok-accounting --lib {case} -- --exact")
        );
        assert!(
            build_module_exact_test_plan(
                &path,
                "accounting",
                &manifest.modules["accounting"],
                &workspace,
                ExactModuleTestProfile::Unit,
                case,
            )
            .is_err()
        );
        integration
            .fixture
            .external_services
            .push("postgres".into());
        assert!(validate_integration_fixture(&integration.fixture, "accounting").is_err());
        integration.fixture.external_services.clear();
        integration.fixture.database = "postgres".into();
        assert!(validate_integration_fixture(&integration.fixture, "accounting").is_err());
        integration.fixture.database = "sqlite-memory".into();
        integration.fixture.migration_owners.push("blog".into());
        assert!(validate_integration_fixture(&integration.fixture, "accounting").is_err());
    }

    #[test]
    fn database_profile_selects_blog_fixture_and_rejects_missing_migration_owner() {
        let path = workspace_root().join("modules.toml");
        let mut manifest = load_manifest_from(&path).unwrap();
        let workspace = load_workspace_manifest().unwrap();
        let case = "creation_outbox_failure_rolls_back_and_allows_the_same_command";
        let plan = build_module_database_test_plan(
            &path,
            &manifest,
            "blog",
            &manifest.modules["blog"],
            &workspace,
            case,
        )
        .unwrap();
        assert!(plan.unit_case.is_none() && plan.integration_case.is_none());
        let fixture = plan.database_case.unwrap();
        assert_eq!(
            fixture.disposable_postgres_url_env,
            DISPOSABLE_POSTGRES_URL_ENV
        );
        assert_eq!(
            fixture.fixture.owner_url_env,
            "RUSTOK_BLOG_TEST_DATABASE_URL"
        );
        assert_eq!(fixture.fixture.migration_selections["auth"].len(), 6);
        assert_eq!(
            plan.commands[0].argv.join(" "),
            format!(
                "cargo test --locked -p rustok-blog --test post_creation_postgres {case} -- --ignored --exact"
            )
        );
        let scope = plan.scope.unwrap();
        assert_eq!(
            scope
                .selected_owners
                .iter()
                .map(|owner| owner.slug.as_str())
                .collect::<Vec<_>>(),
            ["auth", "blog", "channel", "content", "taxonomy"]
        );
        assert!(!scope.starts_host && !scope.starts_services && !scope.explicit_wasm_target);
        assert_eq!(scope.cargo_targets.len(), 1);
        manifest.modules.remove("auth");
        assert!(
            build_module_database_test_plan(
                &path,
                &manifest,
                "blog",
                &manifest.modules["blog"],
                &workspace,
                case,
            )
            .unwrap_err()
            .to_string()
            .contains("Required migration owner 'auth' is absent")
        );
    }

    #[test]
    fn isolated_blog_scope_refuses_missing_selected_owner_before_commands() {
        let path = workspace_root().join("modules.toml");
        let mut manifest = load_manifest_from(&path).unwrap();
        let workspace = load_workspace_manifest().unwrap();
        let preview =
            build_module_publish_preview(&path, "blog", &manifest.modules["blog"], &workspace)
                .unwrap();
        let scope = build_module_test_scope(&path, &manifest, &preview).unwrap();
        assert!(
            scope
                .selected_owners
                .iter()
                .any(|owner| owner.slug == "content")
        );
        assert!(
            !scope
                .selected_owners
                .iter()
                .any(|owner| owner.slug == "accounting")
        );
        manifest.modules.remove("content");
        let error = build_module_test_scope(&path, &manifest, &preview).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Required owner 'content' is absent")
        );
    }
}
