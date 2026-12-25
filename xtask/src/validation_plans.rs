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

    let mut cargo_targets = Vec::new();
    for (role, package, path) in module_test_package_targets(preview) {
        let cargo = load_toml_value(&path)?;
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
        cargo_targets.push(ModuleTestCargoTarget {
            package: package.to_owned(),
            role: role.to_owned(),
            manifest_path: path.display().to_string(),
            declared_default_features: default,
        });
    }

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
