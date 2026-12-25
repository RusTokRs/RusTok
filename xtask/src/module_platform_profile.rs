use super::*;
use rustok_manifest::{
    deployment::{DeploymentPackage, validate_deployment_selection},
    parse_modules_manifest,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Component;

const WORKFLOW: &str = ".github/workflows/selected-composition-ci.yml";

/// A handoff to the existing reviewed CI, never a local platform test runner.
/// The manifest bytes, not a default package or inferred owner closure, select
/// the full composition. The release planner in CI derives the Cargo features.
#[derive(Debug, Serialize)]
pub(crate) struct PlatformTestPlan {
    slug: String,
    profile: &'static str,
    composition: String,
    manifest: &'static str,
    manifest_sha256: String,
    selected_owners: Vec<String>,
    declared_target: String,
    declared_build_profile: String,
    ci_workflow: &'static str,
    requires_separate_execution: bool,
    unresolved: Vec<&'static str>,
    commands: Vec<ModuleCommandPreview>,
}

pub(crate) fn build_platform_plan(
    manifest_path: &Path,
    project: &Manifest,
    slug: &str,
    composition: &str,
) -> Result<PlatformTestPlan> {
    // The accepted arguments are the explicit inputs of Selected Composition CI.
    let selected_name = match composition {
        "core" => "modules.browser-smoke.toml",
        "content" => "modules.content.toml",
        "digital-case" => "modules.digital-case.toml",
        _ => anyhow::bail!("Unknown reviewed Platform composition '{composition}'"),
    };
    let root = manifest_path.parent().unwrap_or_else(|| Path::new("."));
    let root = fs::canonicalize(if root.as_os_str().is_empty() {
        Path::new(".")
    } else {
        root
    })?;
    let path = root.join(selected_name);
    anyhow::ensure!(
        path.canonicalize()? == path,
        "Reviewed Platform manifest is redirected"
    );
    let raw = fs::read(&path).with_context(|| format!("Cannot read {}", path.display()))?;
    let selected = parse_modules_manifest(std::str::from_utf8(&raw)?)?;
    anyhow::ensure!(
        selected.modules.contains_key(slug),
        "Owner '{slug}' is absent from reviewed Platform composition '{composition}'"
    );
    let required = |manifest: &Manifest| {
        manifest
            .modules
            .iter()
            .filter(|(_, spec)| spec.required)
            .map(|(slug, spec)| (slug.clone(), spec.clone()))
            .collect::<BTreeMap<_, _>>()
    };
    anyhow::ensure!(
        required(&selected) == required(project),
        "Reviewed Platform composition does not match the project's required owners"
    );
    let mut packages = BTreeMap::new();
    for (owner, spec) in &selected.modules {
        let relative = spec
            .path
            .as_ref()
            .filter(|_| spec.source == "path")
            .with_context(|| format!("Platform owner '{owner}' is not materialized"))?;
        let relative = Path::new(relative);
        anyhow::ensure!(
            !relative.as_os_str().is_empty()
                && relative
                    .components()
                    .all(|part| matches!(part, Component::Normal(_))),
            "Platform owner '{owner}' package path is unsafe"
        );
        let package_path = root.join(relative).join("rustok-module.toml");
        let cargo_path = root.join(relative).join("Cargo.toml");
        anyhow::ensure!(
            package_path.canonicalize()? == package_path
                && cargo_path.canonicalize()? == cargo_path,
            "Platform owner '{owner}' package metadata is redirected"
        );
        let cargo = load_toml_value(&cargo_path)?;
        anyhow::ensure!(
            cargo
                .get("package")
                .and_then(|package| package.get("name"))
                .and_then(TomlValue::as_str)
                == Some(spec.crate_name.as_str()),
            "Platform owner '{owner}' crate identity mismatch"
        );
        packages.insert(
            owner.clone(),
            DeploymentPackage::parse(&fs::read_to_string(&package_path)?)?,
        );
    }
    validate_deployment_selection(&selected, &packages)?;
    let build = selected
        .build
        .as_ref()
        .context("Platform build topology is missing")?;
    let target = build
        .target
        .clone()
        .context("Platform build target is missing")?;
    let profile = build
        .profile
        .clone()
        .context("Platform build profile is missing")?;
    anyhow::ensure!(
        root.join(WORKFLOW).is_file(),
        "Selected Composition CI is missing"
    );

    Ok(PlatformTestPlan {
        slug: slug.to_owned(),
        profile: "platform",
        composition: composition.to_owned(),
        manifest: selected_name,
        manifest_sha256: hex::encode(Sha256::digest(&raw)),
        selected_owners: selected.modules.keys().cloned().collect(),
        declared_target: target,
        declared_build_profile: profile,
        ci_workflow: WORKFLOW,
        requires_separate_execution: true,
        unresolved: vec![
            "resolved_server_and_installer_features",
            "selected_composition_ci_execution",
            "compiled_migrations_and_mounted_clients",
            "installed_release_acceptance",
        ],
        commands: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_handoff_refuses_required_owner_drift() {
        let manifest_path = workspace_root().join("modules.toml");
        let mut project = load_manifest_from(&manifest_path).unwrap();
        project.modules.get_mut("auth").unwrap().required = false;

        let error = build_platform_plan(&manifest_path, &project, "auth", "core")
            .expect_err("the reviewed Core profile must match the project's required owners");
        assert!(error.to_string().contains("required owners"));
    }
}
