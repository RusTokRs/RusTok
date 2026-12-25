mod corequisites;
mod dependency_preview;
pub(crate) use dependency_preview::ModuleDependencyImpact;
pub use dependency_preview::{NativePresetPreview, NativePresetPreviewError};
pub mod plans;
pub mod types;
pub mod validation;

#[cfg(test)]
pub mod tests;

pub use plans::*;
pub use types::*;
pub use validation::*;

use crate::error::{Error as ServerError, Result as ServerResult};
use corequisites::validate_default_corequisite_selection;
use rustok_api::module_registry_contract::{
    ManifestModuleContract, ModuleRegistryContractError, RegistryModuleContract,
};
use rustok_build::{
    BuildExecutionPlan, BuildRuntimeMode, DeploymentProfile, ModuleSpec as BuildModuleSpec,
    RoleBuildPlan,
};
use rustok_core::ModuleRegistry;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use validation::apply_required_module_package_manifest;

pub struct ManifestManager;

impl ManifestManager {
    pub fn manifest_path() -> PathBuf {
        default_manifest_path()
    }

    pub fn manifest_ref() -> String {
        Self::manifest_path().display().to_string()
    }

    pub fn read_module_package_manifest(
        path: impl AsRef<Path>,
    ) -> Result<ModulePackageManifest, ManifestError> {
        let path = path.as_ref();
        let raw = std::fs::read_to_string(path).map_err(|error| ManifestError::Read {
            path: path.display().to_string(),
            error: error.to_string(),
        })?;

        toml::from_str(&raw).map_err(|error| ManifestError::ModulePackageParse {
            path: path.display().to_string(),
            error: error.to_string(),
        })
    }

    pub fn load() -> Result<ModulesManifest, ManifestError> {
        Self::load_from_path(Self::manifest_path())
    }

    pub async fn load_async() -> Result<ModulesManifest, ManifestError> {
        Self::load_from_path_async(Self::manifest_path()).await
    }

    pub fn load_from_path(path: impl AsRef<Path>) -> Result<ModulesManifest, ManifestError> {
        let path = path.as_ref();
        let raw = std::fs::read_to_string(path).map_err(|error| ManifestError::Read {
            path: path.display().to_string(),
            error: error.to_string(),
        })?;

        toml::from_str(&raw).map_err(|error| ManifestError::Parse {
            path: path.display().to_string(),
            error: error.to_string(),
        })
    }

    pub async fn load_from_path_async(
        path: impl AsRef<Path>,
    ) -> Result<ModulesManifest, ManifestError> {
        let path = path.as_ref();
        let raw = tokio::fs::read_to_string(path)
            .await
            .map_err(|error| ManifestError::Read {
                path: path.display().to_string(),
                error: error.to_string(),
            })?;

        toml::from_str(&raw).map_err(|error| ManifestError::Parse {
            path: path.display().to_string(),
            error: error.to_string(),
        })
    }

    pub fn save(manifest: &ModulesManifest) -> Result<(), ManifestError> {
        Self::save_to_path(Self::manifest_path(), manifest)
    }

    pub async fn save_async(manifest: &ModulesManifest) -> Result<(), ManifestError> {
        Self::save_to_path_async(Self::manifest_path(), manifest).await
    }

    pub fn save_to_path(
        path: impl AsRef<Path>,
        manifest: &ModulesManifest,
    ) -> Result<(), ManifestError> {
        let path = path.as_ref();
        let serialized =
            toml::to_string_pretty(manifest).map_err(|error| ManifestError::Write {
                path: path.display().to_string(),
                error: error.to_string(),
            })?;

        std::fs::write(path, serialized).map_err(|error| ManifestError::Write {
            path: path.display().to_string(),
            error: error.to_string(),
        })
    }

    pub async fn save_to_path_async(
        path: impl AsRef<Path>,
        manifest: &ModulesManifest,
    ) -> Result<(), ManifestError> {
        let path = path.as_ref();
        let serialized =
            toml::to_string_pretty(manifest).map_err(|error| ManifestError::Write {
                path: path.display().to_string(),
                error: error.to_string(),
            })?;

        tokio::fs::write(path, serialized)
            .await
            .map_err(|error| ManifestError::Write {
                path: path.display().to_string(),
                error: error.to_string(),
            })
    }

    pub fn installed_modules(manifest: &ModulesManifest) -> Vec<InstalledManifestModule> {
        let mut modules = manifest
            .modules
            .iter()
            .map(|(slug, spec)| InstalledManifestModule {
                slug: slug.clone(),
                source: spec.source.clone(),
                crate_name: spec.crate_name.clone(),
                version: spec.version.clone(),
                git: spec.git.clone(),
                rev: spec.rev.clone(),
                path: spec.path.clone(),
                required: spec.required,
                depends_on: spec.depends_on.clone(),
            })
            .collect::<Vec<_>>();

        modules.sort_by(|left, right| left.slug.cmp(&right.slug));
        modules
    }

    pub fn catalog_modules(
        manifest: &ModulesManifest,
    ) -> Result<Vec<CatalogManifestModule>, ManifestError> {
        let mut catalog = builtin_module_catalog()
            .into_iter()
            .map(|(slug, spec)| (slug.to_string(), spec))
            .collect::<HashMap<_, _>>();

        for (slug, spec) in &manifest.modules {
            catalog.insert(slug.clone(), spec.clone());
        }

        let mut modules = catalog
            .into_iter()
            .map(|(slug, spec)| {
                let path = module_package_manifest_path(&spec);
                let module_root_exists = match module_root_path(&spec).as_ref() {
                    Some(path) => path.exists(),
                    None => false,
                };
                let manifest_exists = match path.as_ref() {
                    Some(path) => path.exists(),
                    None => false,
                };
                if spec.source == "path" && module_root_exists && !manifest_exists {
                    return Err(ManifestError::MissingModulePackageManifest {
                        slug: slug.clone(),
                        path: path
                            .as_ref()
                            .map(|path| path.display().to_string())
                            .unwrap_or_else(|| "<unknown>".to_string()),
                    });
                }

                let ui_surface_flags = module_package_ui_surface_flags(&spec)?;
                let spec = apply_module_package_manifest(&slug, &spec)?;
                validate_catalog_metadata(&slug, &spec)?;
                let ui_classification = resolved_catalog_module_ui_classification(
                    &slug,
                    spec.ui_classification.as_deref(),
                    ui_surface_flags.has_admin_ui,
                    ui_surface_flags.has_storefront_ui,
                )?;

                Ok(CatalogManifestModule {
                    slug: slug.to_string(),
                    source: spec.source,
                    crate_name: spec.crate_name,
                    name: spec.name,
                    category: spec.category,
                    tags: spec.tags,
                    icon_url: spec.icon_url,
                    banner_url: spec.banner_url,
                    screenshots: spec.screenshots,
                    version: spec.version,
                    description: spec.description,
                    git: spec.git,
                    rev: spec.rev,
                    path: spec.path,
                    required: spec.required,
                    depends_on: spec.depends_on,
                    ownership: spec.ownership,
                    trust_level: spec.trust_level,
                    rustok_min_version: spec.rustok_min_version,
                    rustok_max_version: spec.rustok_max_version,
                    publisher: None,
                    checksum_sha256: None,
                    signature: None,
                    versions: Vec::new(),
                    has_admin_ui: ui_surface_flags.has_admin_ui,
                    has_storefront_ui: ui_surface_flags.has_storefront_ui,
                    ui_classification,
                    recommended_admin_surfaces: spec.recommended_admin_surfaces,
                    showcase_admin_surfaces: spec.showcase_admin_surfaces,
                    settings_schema: spec.settings_schema,
                })
            })
            .collect::<Result<Vec<_>, ManifestError>>()?;

        modules.sort_by(|left, right| left.slug.cmp(&right.slug));
        Ok(modules)
    }

    pub fn build_modules(manifest: &ModulesManifest) -> HashMap<String, BuildModuleSpec> {
        manifest
            .modules
            .iter()
            .map(|(slug, spec)| {
                (
                    slug.clone(),
                    BuildModuleSpec {
                        source: spec.source.clone(),
                        crate_name: spec.crate_name.clone(),
                        version: spec.version.clone(),
                        git: spec.git.clone(),
                        rev: spec.rev.clone(),
                        path: spec.path.clone(),
                    },
                )
            })
            .collect()
    }

    pub fn deployment_profile(manifest: &ModulesManifest) -> DeploymentProfile {
        match (
            manifest.build.server.embed_admin,
            manifest.build.server.embed_storefront,
        ) {
            (true, true) => DeploymentProfile::Monolith,
            (true, false) => DeploymentProfile::ServerWithAdmin,
            (false, true) => DeploymentProfile::ServerWithStorefront,
            (false, false) => DeploymentProfile::HeadlessApi,
        }
    }

    pub fn deployment_surface_contract(manifest: &ModulesManifest) -> DeploymentSurfaceContract {
        DeploymentSurfaceContract {
            profile: Self::deployment_profile(manifest),
            embed_admin: manifest.build.server.embed_admin,
            embed_storefront: manifest.build.server.embed_storefront,
        }
    }

    pub fn build_execution_plan(manifest: &ModulesManifest) -> BuildExecutionPlan {
        let cargo_package = if manifest.app.trim().is_empty() {
            "rustok-server".to_string()
        } else {
            manifest.app.trim().to_string()
        };

        let cargo_profile = if manifest.build.profile.trim().is_empty() {
            "release".to_string()
        } else {
            manifest.build.profile.trim().to_string()
        };

        let cargo_target = (!manifest.build.target.trim().is_empty())
            .then(|| manifest.build.target.trim().to_string());

        let cargo_no_default_features = cargo_package == "rustok-server";
        let cargo_features = if cargo_no_default_features {
            server_composition_features(manifest)
        } else {
            [
                (manifest.build.server.embed_admin, "embed-admin"),
                (manifest.build.server.embed_storefront, "embed-storefront"),
            ]
            .into_iter()
            .filter(|(selected, _)| *selected)
            .map(|(_, feature)| feature.to_owned())
            .collect()
        };

        let mut command_parts = vec![
            "cargo".to_string(),
            "build".to_string(),
            "-p".to_string(),
            cargo_package.clone(),
        ];
        if cargo_profile == "release" {
            command_parts.push("--release".to_string());
        } else {
            command_parts.push("--profile".to_string());
            command_parts.push(cargo_profile.clone());
        }
        if let Some(target) = &cargo_target {
            command_parts.push("--target".to_string());
            command_parts.push(target.clone());
        }
        rustok_build::execution::append_cargo_selection(
            &mut command_parts,
            cargo_no_default_features,
            &cargo_features,
        );

        let admin_build = admin_frontend_build_plan(manifest, &cargo_profile);
        let storefront_build =
            storefront_frontend_build_plan(manifest, &cargo_profile, cargo_target.as_deref());

        BuildExecutionPlan {
            runtime_mode: BuildRuntimeMode::Full,
            cargo_package,
            cargo_profile,
            cargo_target,
            cargo_no_default_features,
            cargo_features,
            cargo_command: command_parts.join(" "),
            admin_build,
            storefront_build,
        }
    }

    /// Derives the compiled surfaces and host lifecycle for one deployable role.
    pub fn role_build_plan(manifest: &ModulesManifest, mode: BuildRuntimeMode) -> RoleBuildPlan {
        let mut role_manifest = manifest.clone();
        match mode {
            BuildRuntimeMode::Full => {}
            BuildRuntimeMode::RegistryOnly | BuildRuntimeMode::Api | BuildRuntimeMode::Worker => {
                role_manifest.build.server.embed_admin = false;
                role_manifest.build.server.embed_storefront = false;
            }
            BuildRuntimeMode::AdminSsr => {
                role_manifest.build.server.embed_admin = true;
                role_manifest.build.server.embed_storefront = false;
            }
            BuildRuntimeMode::StorefrontSsr => {
                role_manifest.build.server.embed_admin = false;
                role_manifest.build.server.embed_storefront = true;
            }
        }
        let mut execution_plan = Self::build_execution_plan(&role_manifest);
        execution_plan.runtime_mode = mode;
        let profile = match mode {
            BuildRuntimeMode::Worker => DeploymentProfile::Worker,
            BuildRuntimeMode::RegistryOnly => DeploymentProfile::Registry,
            _ => Self::deployment_profile(&role_manifest),
        };

        RoleBuildPlan {
            profile,
            execution_plan,
        }
    }

    pub fn install_builtin_module(
        manifest: &mut ModulesManifest,
        slug: &str,
        version: Option<String>,
    ) -> Result<ManifestDiff, ManifestError> {
        let additions = dependency_preview::builtin_install_specs(manifest, slug)?;
        let version = version.as_deref().map(str::trim);
        if version.is_some_and(str::is_empty) {
            return Err(ManifestError::InvalidVersion);
        }

        // All packages are staged in one candidate and validated as a complete
        // graph before any change is published to the caller.
        let mut candidate = manifest.clone();
        let mut diff = ManifestDiff::default();
        let default_enabled = builtin_default_enabled();
        for (module_slug, mut spec) in additions {
            if let Some(version) = version.filter(|_| module_slug == slug) {
                Self::require_package_version(&module_slug, &spec, version)?;
                spec.version = Some(version.to_owned());
            }
            diff.changes
                .extend(ManifestDiff::added(&module_slug, spec.version.as_deref()).changes);
            if default_enabled.contains(module_slug.as_str())
                && !candidate.settings.default_enabled.contains(&module_slug)
            {
                candidate.settings.default_enabled.push(module_slug.clone());
            }
            candidate.modules.insert(module_slug, spec);
        }
        candidate.settings.default_enabled.sort();

        Self::validate(&candidate)?;
        *manifest = candidate;
        Ok(diff)
    }

    pub fn uninstall_module(
        manifest: &mut ModulesManifest,
        slug: &str,
    ) -> Result<ManifestDiff, ManifestError> {
        let spec = manifest
            .modules
            .get(slug)
            .cloned()
            .ok_or_else(|| ManifestError::ModuleNotInstalled(slug.to_string()))?;

        if spec.required {
            return Err(ManifestError::RequiredModule(slug.to_string()));
        }

        let dependents =
            dependency_preview::installed_dependents(&resolve_module_specs(manifest)?, slug);

        if !dependents.is_empty() {
            return Err(ManifestError::HasDependents {
                slug: slug.to_string(),
                dependents: dependents.join(", "),
            });
        }

        let mut candidate = manifest.clone();
        candidate.modules.remove(slug);
        candidate
            .settings
            .default_enabled
            .retain(|item| item != slug);
        Self::validate(&candidate)?;
        *manifest = candidate;
        Ok(ManifestDiff::removed(slug))
    }

    pub fn upgrade_module(
        manifest: &mut ModulesManifest,
        slug: &str,
        version: String,
    ) -> Result<ManifestDiff, ManifestError> {
        let version = version.trim();
        if version.is_empty() {
            return Err(ManifestError::InvalidVersion);
        }

        let mut candidate = manifest.clone();
        let spec = candidate
            .modules
            .get_mut(slug)
            .ok_or_else(|| ManifestError::ModuleNotInstalled(slug.to_string()))?;

        if spec.version.as_deref() == Some(version) {
            return Err(ManifestError::VersionUnchanged(
                slug.to_string(),
                version.to_string(),
            ));
        }

        Self::require_package_version(slug, spec, version)?;
        spec.version = Some(version.to_string());
        Self::validate(&candidate)?;
        *manifest = candidate;
        Ok(ManifestDiff::upgraded(slug, version))
    }

    /// A version on a composition command is an exact assertion about the
    /// selected package, not a way to relabel it or resolve different source.
    fn require_package_version(
        slug: &str,
        spec: &ManifestModuleSpec,
        requested: &str,
    ) -> Result<(), ManifestError> {
        semver::Version::parse(requested).map_err(|_| ManifestError::InvalidModuleVersion {
            slug: slug.to_owned(),
            value: requested.to_owned(),
        })?;
        let path = module_package_manifest_path(spec)
            .ok_or_else(|| ManifestError::MissingModulePackageVersion(slug.to_owned()))?;
        let package = Self::read_module_package_manifest(path)?;
        validate_module_package_metadata(slug, &package)?;
        let available = package
            .module
            .version
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ManifestError::MissingModulePackageVersion(slug.to_owned()))?;
        if requested != available {
            return Err(ManifestError::RequestedModuleVersionUnavailable {
                slug: slug.to_owned(),
                requested: requested.to_owned(),
                available: available.to_owned(),
            });
        }
        Ok(())
    }

    pub fn validate_module_settings(
        module_slug: &str,
        settings: serde_json::Value,
    ) -> Result<serde_json::Value, ManifestError> {
        let schema = Self::module_settings_schema(module_slug)?;
        rustok_settings::normalize_module_settings(module_slug, &schema, settings)
            .map_err(map_module_settings_validation_error)
    }

    pub fn module_settings_schema(
        module_slug: &str,
    ) -> Result<HashMap<String, rustok_settings::ModuleSettingSpec>, ManifestError> {
        let manifest = Self::load()?;
        Self::module_settings_schema_from_manifest(&manifest, module_slug)
    }

    fn module_settings_schema_from_manifest(
        manifest: &ModulesManifest,
        module_slug: &str,
    ) -> Result<HashMap<String, rustok_settings::ModuleSettingSpec>, ManifestError> {
        let spec = manifest
            .modules
            .get(module_slug)
            .cloned()
            .or_else(|| builtin_module_catalog().remove(module_slug))
            .ok_or_else(|| ManifestError::UnknownModule(module_slug.to_string()))?;
        let schema = apply_required_module_package_manifest(module_slug, &spec)?.settings_schema;

        Ok(schema
            .into_iter()
            .map(|(key, spec)| (key, spec.into()))
            .collect())
    }

    pub fn validate(manifest: &ModulesManifest) -> Result<(), ManifestError> {
        for slug in manifest.modules.keys() {
            rustok_manifest::validate_composition_module_slug(slug)
                .map_err(|error| ManifestError::InvalidBuildSurface(error.to_string()))?;
        }

        let resolved_specs = resolve_module_specs(manifest)?;
        let topology = to_static_module_topology_contract(
            &resolved_specs,
            &manifest.settings.default_enabled,
            current_platform_version(),
        );
        rustok_modules::validate_static_module_topology_contract(&topology)
            .map_err(map_static_module_topology_validation_error)?;

        validate_build_surfaces(manifest)?;

        Ok(())
    }

    /// Validates deployment-only co-requisites after the ordinary package and
    /// registry topology is known. This is intentionally separate from
    /// `validate` so module installation order remains acyclic.
    pub fn validate_deployment_selection(manifest: &ModulesManifest) -> Result<(), ManifestError> {
        validate_default_corequisite_selection(manifest)
    }

    /// A native composition candidate may differ from the serving registry, but
    /// its own build plan must still select exactly the declared module features.
    /// This is a preflight check, not compiled-registry or deployment evidence.
    pub(crate) fn validate_candidate_build_selection(
        manifest: &ModulesManifest,
    ) -> Result<(), ManifestError> {
        let plan = Self::build_execution_plan(manifest);
        if plan.cargo_package != "rustok-server" || !plan.cargo_no_default_features {
            return Err(ManifestError::InvalidBuildSurface(
                "Native composition candidates require the rustok-server build package".to_owned(),
            ));
        }

        let selected = plans::server_feature_graph()
            .effective_module_slugs(&plan.cargo_features)
            .map_err(ManifestError::InvalidBuildSurface)?;
        let unexpected =
            rustok_manifest::native_build::unexpected_module_features(&selected, |slug| {
                manifest.modules.contains_key(slug)
            });
        let missing = resolve_module_specs(manifest)?
            .into_iter()
            .filter(|(slug, spec)| {
                spec.source == "path"
                    && !spec.required
                    && spec.runtime.as_deref().map(str::trim) != Some("extension")
                    && spec.entry_type.is_some()
                    && !selected.contains(slug.as_str())
            })
            .map(|(slug, _)| slug)
            .collect::<BTreeSet<_>>();

        if !unexpected.is_empty() || !missing.is_empty() {
            return Err(ManifestError::InvalidBuildSurface(format!(
                "Native candidate feature selection does not match the target manifest; retained without membership: [{}]; missing runtime features: [{}]",
                unexpected.join(", "),
                missing.into_iter().collect::<Vec<_>>().join(", ")
            )));
        }
        // Resolving package metadata above may replace an inline version
        // for topology validation. A build must not silently compile a
        // different package version from any explicit target pin, including
        // retained modules not named by this command.
        let pinned = manifest
            .modules
            .iter()
            .filter_map(|(slug, spec)| {
                spec.version
                    .as_deref()
                    .map(|version| (slug, (spec, version)))
            })
            .collect::<BTreeMap<_, _>>();
        for (slug, (spec, version)) in pinned {
            Self::require_package_version(slug, spec, version)?;
        }
        corequisites::validate_candidate_package_selection(manifest)
    }

    pub fn validate_with_registry(
        manifest: &ModulesManifest,
        registry: &ModuleRegistry,
    ) -> Result<(), ManifestError> {
        let resolved_specs = resolve_module_specs(manifest)?;
        let mut manifest_contracts = Vec::with_capacity(manifest.modules.len());
        for (slug, manifest_spec) in &manifest.modules {
            let resolved_spec = resolved_specs
                .get(slug)
                .ok_or_else(|| ManifestError::UnknownModule(slug.clone()))?;
            let is_extension = resolved_spec.runtime.as_deref().map(str::trim) == Some("extension");
            manifest_contracts.push(ManifestModuleContract {
                slug: slug.clone(),
                // A selected deployment extension is globally active if it
                // registers in this runtime, even when its build membership
                // is optional. Do not equate tenant toggle protection with
                // mandatory deployment membership for extensions.
                required: manifest_spec.required || is_extension,
                dependencies: resolved_spec.depends_on.iter().cloned().collect(),
                // Extension entrypoints may be composed directly by the host.
                has_runtime_entry: (manifest_spec.required || !is_extension)
                    && resolved_spec.entry_type.is_some(),
            });
        }
        let registry_contracts = registry
            .list()
            .into_iter()
            .map(|module| RegistryModuleContract {
                slug: module.slug().to_string(),
                core: registry.is_core(module.slug()),
                dependencies: module
                    .dependencies()
                    .iter()
                    .map(|dependency| dependency.to_string())
                    .collect::<BTreeSet<_>>(),
            });

        rustok_modules::validate_static_module_registry_contracts(
            manifest_contracts,
            registry_contracts,
        )
        .map_err(|error| match error {
            ModuleRegistryContractError::MissingInRegistry(details) => {
                ManifestError::MissingInRegistry(details)
            }
            ModuleRegistryContractError::UnexpectedInRegistry(details) => {
                ManifestError::UnexpectedInRegistry(details)
            }
            ModuleRegistryContractError::RequiredMismatch(details) => {
                ManifestError::RequiredMismatch(details)
            }
            ModuleRegistryContractError::DependencyMismatch(details) => {
                ManifestError::DependencyMismatch(details)
            }
        })
    }
}

pub fn validate_registry_vs_manifest(registry: &ModuleRegistry) -> ServerResult<()> {
    let manifest = ManifestManager::load().map_err(|error| {
        ServerError::BadRequest(format!("modules.toml validation failed: {error}"))
    })?;

    ManifestManager::validate(&manifest)
        .and_then(|_| ManifestManager::validate_deployment_selection(&manifest))
        .and_then(|_| ManifestManager::validate_with_registry(&manifest, registry))
        .map_err(|error| {
            ServerError::BadRequest(format!("modules.toml validation failed: {error}"))
        })
}
