use super::*;
use rustok_manifest::deployment::{DeploymentPackage, validate_deployment_selection};
use std::collections::BTreeMap;

pub(crate) fn validate_module_semantics_contract(
    slug: &str,
    spec: &ModuleSpec,
    metadata: &ModulePackageMetadata,
) -> Result<()> {
    if spec.runtime.trim() != metadata.runtime.trim() {
        anyhow::bail!(
            "Module '{slug}' runtime mismatch between modules.toml ('{}') and rustok-module.toml ('{}')",
            spec.runtime,
            metadata.runtime
        );
    }

    let ownership = metadata.ownership.trim();
    let trust_level = metadata.trust_level.trim();

    if spec.source == "path" && ownership != "first_party" {
        anyhow::bail!(
            "Module '{slug}' uses source='path' and must declare ownership='first_party', got '{}'",
            ownership
        );
    }

    if spec.required && trust_level != "core" {
        anyhow::bail!(
            "Module '{slug}' is required in modules.toml and must declare trust_level='core', got '{}'",
            trust_level
        );
    }

    if !spec.required && trust_level == "core" {
        anyhow::bail!(
            "Module '{slug}' is optional in modules.toml and must not declare trust_level='core'"
        );
    }

    Ok(())
}

fn validate_declared_module_dependencies(
    slug: &str,
    spec: &ModuleSpec,
    manifest: &ModulePackageManifest,
) -> Result<HashSet<String>> {
    let manifest_dependencies = normalize_dependency_set(spec.depends_on.as_deref().unwrap_or(&[]));
    let package_dependencies = normalize_dependency_set(
        &manifest
            .dependencies
            .keys()
            .map(|dependency| dependency.to_string())
            .collect::<Vec<_>>(),
    );

    if manifest_dependencies != package_dependencies {
        anyhow::bail!(
            "Module '{slug}' dependency mismatch between modules.toml and rustok-module.toml: modules.toml={:?}, rustok-module.toml={:?}",
            manifest_dependencies,
            package_dependencies
        );
    }

    Ok(manifest_dependencies)
}

/// Check each reviewed project independently before using its package facts
/// in a workspace inventory. The inventory is never a dependency provider.
pub(crate) fn validate_project_package_dependencies(
    manifest_path: &Path,
    manifest: &Manifest,
) -> Result<()> {
    let packages = load_project_packages(manifest_path, manifest)?;
    validate_project_dependencies(manifest, &packages)
}

fn validate_project_module_source(slug: &str, spec: &ModuleSpec) -> Result<()> {
    match spec.source.as_str() {
        "path" => anyhow::ensure!(
            spec.path
                .as_ref()
                .is_some_and(|path| !path.trim().is_empty()),
            "Module '{slug}' has source='path' but no path specified"
        ),
        "git" => anyhow::ensure!(
            spec.git.as_ref().is_some_and(|git| !git.trim().is_empty()),
            "Module '{slug}' has source='git' but no git URL specified"
        ),
        "registry" | "crates-io" => anyhow::ensure!(
            spec.version
                .as_ref()
                .is_some_and(|version| !version.trim().is_empty()),
            "Module '{slug}' has source='{}' but no version specified",
            spec.source
        ),
        other => anyhow::bail!("Module '{slug}' has invalid source '{other}'"),
    }
    Ok(())
}

fn load_project_packages(
    manifest_path: &Path,
    manifest: &Manifest,
) -> Result<BTreeMap<String, DeploymentPackage>> {
    let mut packages = BTreeMap::new();
    for (slug, spec) in &manifest.modules {
        validate_project_module_source(slug, spec)?;
        if spec.source != "path" {
            continue;
        }
        let path = module_package_manifest_path(manifest_path, spec)
            .with_context(|| format!("Module '{slug}' has no package manifest path"))?;
        let raw = fs::read_to_string(&path)
            .with_context(|| format!("Failed to read {}", path.display()))?;
        let package = DeploymentPackage::parse(&raw)
            .with_context(|| format!("Failed to parse {}", path.display()))?;
        anyhow::ensure!(
            package.manifest.module.slug == *slug,
            "Module '{slug}' package identity mismatch: '{}'",
            package.manifest.module.slug
        );
        validate_module_package_metadata(slug, &package.manifest.module)?;
        validate_module_semantics_contract(slug, spec, &package.manifest.module)?;
        packages.insert(slug.clone(), package);
    }
    Ok(packages)
}

fn validate_project_dependencies(
    manifest: &Manifest,
    packages: &BTreeMap<String, DeploymentPackage>,
) -> Result<()> {
    if manifest.modules.values().all(|spec| spec.source == "path") {
        return Ok(validate_deployment_selection(manifest, packages)?);
    }

    // Mixed-source manifests retain the existing declaration-only check.
    // Actual remote package facts must be materialized before native admission.
    for (slug, spec) in &manifest.modules {
        if spec.source != "path" {
            continue;
        }
        let package = packages
            .get(slug)
            .with_context(|| format!("Module '{slug}' package metadata is unresolved"))?;
        validate_declared_module_dependencies(slug, spec, &package.manifest)?;
        for (dependency, contract) in &package.manifest.dependencies {
            let provider = manifest.modules.get(dependency).with_context(|| {
                format!("Module '{slug}' requires missing dependency '{dependency}'")
            })?;
            let Some(requirement) = contract.version_req.as_deref() else {
                continue;
            };
            let requirement = semver::VersionReq::parse(requirement).with_context(|| {
                format!("Module '{slug}' has invalid version requirement for '{dependency}'")
            })?;
            let version = packages
                .get(dependency)
                .map(|package| package.manifest.module.version.as_str())
                .or(provider.version.as_deref())
                .with_context(|| {
                    format!("Module '{slug}' cannot resolve selected version of '{dependency}'")
                })?;
            let version = Version::parse(version).with_context(|| {
                format!("Module '{slug}' cannot resolve selected version of '{dependency}'")
            })?;
            anyhow::ensure!(
                requirement.matches(&version),
                "Module '{slug}' requires '{dependency}' version {requirement}, selected {version}"
            );
        }
    }
    Ok(())
}

pub(crate) fn validate_module_dependency_contract(
    slug: &str,
    spec: &ModuleSpec,
    manifest: &ModulePackageManifest,
    module_root: &Path,
) -> Result<()> {
    let manifest_dependencies = validate_declared_module_dependencies(slug, spec, manifest)?;

    if let Some(runtime_dependencies) = extract_runtime_module_dependencies(module_root)?
        && manifest_dependencies != runtime_dependencies
    {
        anyhow::bail!(
            "Module '{slug}' dependency mismatch between modules.toml and RusToKModule::dependencies(): modules.toml={:?}, runtime={:?}",
            manifest_dependencies,
            runtime_dependencies
        );
    }

    Ok(())
}

pub(crate) fn validate_module_kind_contract(
    slug: &str,
    spec: &ModuleSpec,
    module_root: &Path,
) -> Result<()> {
    let Some(source) = load_runtime_module_source(module_root)? else {
        return Ok(());
    };

    let runtime_kind = extract_runtime_module_kind(&source.content);
    if spec.required {
        if runtime_kind != Some("Core") {
            anyhow::bail!(
                "Module '{slug}' is required in modules.toml and must declare fn kind(&self) -> ModuleKind {{ ModuleKind::Core }} in {}",
                source.path.display()
            );
        }
    } else if runtime_kind == Some("Core") {
        anyhow::bail!(
            "Module '{slug}' is optional in modules.toml and must not declare ModuleKind::Core in {}",
            source.path.display()
        );
    }

    Ok(())
}

pub(crate) fn normalize_dependency_set(dependencies: &[String]) -> HashSet<String> {
    dependencies
        .iter()
        .map(|dependency| dependency.trim())
        .filter(|dependency| !dependency.is_empty())
        .map(|dependency| dependency.to_string())
        .collect()
}

pub(crate) fn validate_module_ui_surface_contract(
    slug: &str,
    module_root: &Path,
    surface: &str,
    crate_name: Option<&str>,
) -> Result<()> {
    let manifest_path = module_root.join(surface).join("Cargo.toml");
    let has_subcrate = manifest_path.exists();
    let crate_name = crate_name.map(str::trim).filter(|value| !value.is_empty());

    if has_subcrate && crate_name.is_none() {
        // A future_ui module may carry an unmounted draft package before it
        // publishes a live UI surface or a reusable support crate. Keep the
        // package identity canonical without inventing provides metadata.
        let module_manifest_path = module_root.join("rustok-module.toml");
        let module_source = std::fs::read_to_string(&module_manifest_path).map_err(|error| {
            anyhow::anyhow!(
                "Failed to read {} while validating draft UI package: {error}",
                module_manifest_path.display()
            )
        })?;
        let module_manifest = toml::from_str::<toml::Value>(&module_source).map_err(|error| {
            anyhow::anyhow!(
                "Failed to parse {} while validating draft UI package: {error}",
                module_manifest_path.display()
            )
        })?;
        let classification = module_manifest
            .get("module")
            .and_then(|module| module.get("ui_classification"))
            .and_then(toml::Value::as_str)
            .unwrap_or_default()
            .trim();

        if classification == "future_ui" {
            let cargo_source = std::fs::read_to_string(&manifest_path).map_err(|error| {
                anyhow::anyhow!(
                    "Failed to read draft UI package {}: {error}",
                    manifest_path.display()
                )
            })?;
            let cargo_manifest = toml::from_str::<toml::Value>(&cargo_source).map_err(|error| {
                anyhow::anyhow!(
                    "Failed to parse draft UI package {}: {error}",
                    manifest_path.display()
                )
            })?;
            let package_name = cargo_manifest
                .get("package")
                .and_then(|package| package.get("name"))
                .and_then(toml::Value::as_str)
                .unwrap_or_default()
                .trim();
            let expected_name = format!("rustok-{}-{surface}", slug.replace('_', "-"));

            if package_name != expected_name {
                anyhow::bail!(
                    "Module '{slug}' future_ui draft {surface} package must declare package.name='{expected_name}', got '{package_name}'"
                );
            }

            return Ok(());
        }

        anyhow::bail!(
            "Module '{slug}' contains {}, but rustok-module.toml is missing [provides.{surface}_ui].leptos_crate or [provides.{surface}_support].leptos_crate",
            manifest_path.display()
        );
    }

    if !has_subcrate && crate_name.is_some() {
        anyhow::bail!(
            "Module '{slug}' declares [provides.{surface}_ui].leptos_crate or [provides.{surface}_support].leptos_crate, but {} is missing",
            manifest_path.display()
        );
    }

    Ok(())
}

pub(crate) fn validate_module_ui_package(
    slug: &str,
    module_root: &Path,
    surface: &str,
    section: &str,
    crate_name: Option<&str>,
    expected_version: &str,
    workspace_manifest: &TomlValue,
) -> Result<Option<ModuleUiPackagePreview>> {
    let Some(crate_name) = crate_name else {
        return Ok(None);
    };

    let manifest_path = module_root.join(surface).join("Cargo.toml");
    if !manifest_path.exists() {
        anyhow::bail!(
            "Module '{slug}' declares provides.{section}.leptos_crate='{crate_name}', but {} is missing",
            manifest_path.display()
        );
    }

    let package = load_resolved_cargo_package(&manifest_path, workspace_manifest)?;
    if package.name != crate_name {
        anyhow::bail!(
            "Module '{slug}' declares provides.{section}.leptos_crate='{crate_name}', but {} declares '{}'",
            manifest_path.display(),
            package.name
        );
    }
    if package.version != expected_version {
        anyhow::bail!(
            "Module '{slug}' {surface} package version mismatch: expected '{expected_version}', got '{}'",
            package.version
        );
    }

    Ok(Some(ModuleUiPackagePreview {
        crate_name: package.name,
        manifest_path: manifest_path.display().to_string(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_root() -> PathBuf {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "rustok-module-ui-contract-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn digital_case_project_dependencies_reject_edge_and_version_drift() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../modules.digital-case.toml");
        let manifest = load_manifest_from(&path).unwrap();
        let mut packages = load_project_packages(&path, &manifest).unwrap();
        validate_project_dependencies(&manifest, &packages).unwrap();

        let mut missing_edge = manifest.clone();
        missing_edge
            .modules
            .get_mut("digiseller_connector")
            .unwrap()
            .depends_on = None;
        let error = validate_project_dependencies(&missing_edge, &packages).unwrap_err();
        assert!(error.to_string().contains("dependency mismatch"));

        let mut spurious_edge = manifest.clone();
        spurious_edge
            .modules
            .get_mut("digiseller_connector")
            .unwrap()
            .depends_on
            .as_mut()
            .unwrap()
            .push("accounting".into());
        let error = validate_project_dependencies(&spurious_edge, &packages).unwrap_err();
        assert!(error.to_string().contains("dependency mismatch"));

        let mut missing_provider = manifest.clone();
        missing_provider.modules.remove("digital_key");
        missing_provider.settings.as_mut().unwrap().default_enabled = None;
        let error = validate_project_dependencies(&missing_provider, &packages).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("requires missing dependency 'digital_key'")
        );

        packages
            .get_mut("digital_key")
            .unwrap()
            .manifest
            .module
            .version = "9.0.0".into();
        let error = validate_project_dependencies(&manifest, &packages).unwrap_err();
        assert!(error.to_string().contains("selected 9.0.0"));
    }

    #[test]
    fn local_project_uses_release_corequisites_even_without_defaults() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let path = root.join("modules.browser-smoke.toml");
        let mut selection = load_manifest_from(&path).unwrap();
        let stock = load_manifest_from(&root.join("modules.toml")).unwrap();
        for slug in ["product", "taxonomy"] {
            selection
                .modules
                .insert(slug.into(), stock.modules[slug].clone());
        }
        selection.settings = None;
        let error = validate_project_package_dependencies(&path, &selection).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("missing deployment co-requisite 'inventory'")
        );
        for slug in ["inventory", "pricing", "region"] {
            selection
                .modules
                .insert(slug.into(), stock.modules[slug].clone());
        }
        validate_project_package_dependencies(&path, &selection).unwrap();
        assert!(selection.settings.is_none());
    }

    #[test]
    fn mixed_source_project_retains_declared_version_checks_without_native_evidence() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../modules.digital-case.toml");
        let mut selection = load_manifest_from(&path).unwrap();
        let provider = selection.modules.get_mut("digital_key").unwrap();
        provider.source = "registry".into();
        provider.path = None;
        provider.version = Some("0.1.0".into());
        validate_project_package_dependencies(&path, &selection).unwrap();

        selection.modules.get_mut("digital_key").unwrap().version = Some("9.0.0".into());
        let error = validate_project_package_dependencies(&path, &selection).unwrap_err();
        assert!(error.to_string().contains("selected 9.0.0"));

        selection.modules.get_mut("digital_key").unwrap().source = "unknown".into();
        let error = validate_project_package_dependencies(&path, &selection).unwrap_err();
        assert!(error.to_string().contains("invalid source 'unknown'"));
    }

    #[test]
    fn future_ui_allows_an_unmounted_draft_package_with_canonical_identity() {
        let root = temp_root();
        std::fs::create_dir_all(root.join("admin")).unwrap();
        std::fs::write(
            root.join("rustok-module.toml"),
            "[module]\nui_classification = \"future_ui\"\n",
        )
        .unwrap();
        std::fs::write(
            root.join("admin/Cargo.toml"),
            "[package]\nname = \"rustok-example-admin\"\n",
        )
        .unwrap();

        validate_module_ui_surface_contract("example", &root, "admin", None).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn future_ui_rejects_a_draft_package_with_noncanonical_identity() {
        let root = temp_root();
        std::fs::create_dir_all(root.join("admin")).unwrap();
        std::fs::write(
            root.join("rustok-module.toml"),
            "[module]\nui_classification = \"future_ui\"\n",
        )
        .unwrap();
        std::fs::write(
            root.join("admin/Cargo.toml"),
            "[package]\nname = \"wrong-admin-package\"\n",
        )
        .unwrap();

        let error = validate_module_ui_surface_contract("example", &root, "admin", None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("rustok-example-admin"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn non_future_ui_cannot_hide_an_unregistered_ui_subcrate() {
        let root = temp_root();
        std::fs::create_dir_all(root.join("admin")).unwrap();
        std::fs::write(
            root.join("rustok-module.toml"),
            "[module]\nui_classification = \"no_ui\"\n",
        )
        .unwrap();
        std::fs::write(
            root.join("admin/Cargo.toml"),
            "[package]\nname = \"rustok-example-admin\"\n",
        )
        .unwrap();

        let error = validate_module_ui_surface_contract("example", &root, "admin", None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("missing [provides.admin_ui]"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
