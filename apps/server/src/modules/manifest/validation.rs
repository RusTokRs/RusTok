use super::types::*;
use semver::Version;
use std::collections::BTreeSet;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub fn default_manifest_path() -> PathBuf {
    if let Ok(path) = std::env::var("RUSTOK_MODULES_MANIFEST") {
        let p = PathBuf::from(path);
        if p.is_absolute() {
            return p;
        }
        if let Ok(cwd) = std::env::current_dir() {
            return cwd.join(p);
        }
        return p;
    }

    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../modules.toml")
}

pub fn module_package_manifest_path(spec: &ManifestModuleSpec) -> Option<PathBuf> {
    if spec.source != "path" {
        return None;
    }

    let module_path = spec.path.as_ref()?;
    Some(
        workspace_root_path()
            .join(module_path)
            .join("rustok-module.toml"),
    )
}

pub fn module_root_path(spec: &ManifestModuleSpec) -> Option<PathBuf> {
    if spec.source != "path" {
        return None;
    }

    let module_path = spec.path.as_ref()?;
    Some(workspace_root_path().join(module_path))
}

pub fn workspace_root_path() -> PathBuf {
    let manifest = default_manifest_path();
    let parent = manifest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    parent.to_path_buf()
}

pub fn resolve_module_contract_path(
    module_root: &Path,
    raw_path: &str,
) -> std::result::Result<PathBuf, String> {
    let raw_path = raw_path.trim();
    if raw_path.is_empty() {
        return Err("path must not be empty".to_string());
    }

    let candidate = PathBuf::from(raw_path);
    let resolved = if candidate.is_absolute() {
        candidate
    } else {
        module_root.join(candidate)
    };

    let canonical = std::fs::canonicalize(&resolved)
        .map_err(|_| format!("{} is missing", resolved.display()))?;
    let workspace_root = std::fs::canonicalize(workspace_root_path())
        .map_err(|error| format!("failed to resolve workspace root: {error}"))?;

    if !canonical.starts_with(&workspace_root) {
        return Err(format!(
            "{} resolves outside workspace root {}",
            resolved.display(),
            workspace_root.display()
        ));
    }

    Ok(canonical)
}

pub fn validate_ui_i18n_bundle_dir(
    slug: &str,
    surface: &str,
    field: &str,
    dir: &Path,
    supported_locales: &[String],
) -> Result<(), ManifestError> {
    if !dir.is_dir() {
        return Err(ManifestError::InvalidModuleUiWiring {
            slug: slug.to_string(),
            surface: surface.to_string(),
            reason: format!("{field} must point to a directory, got {}", dir.display()),
        });
    }

    for locale in supported_locales {
        let json_file = dir.join(format!("{locale}.json"));
        let ftl_file = dir.join(format!("{locale}.ftl"));
        if !json_file.is_file() && !ftl_file.is_file() {
            return Err(ManifestError::InvalidModuleUiWiring {
                slug: slug.to_string(),
                surface: surface.to_string(),
                reason: format!("{field} is missing locale bundle {}", json_file.display()),
            });
        }
    }

    Ok(())
}

pub fn validate_module_ui_i18n_contract(
    slug: &str,
    surface: &str,
    module_root: &Path,
    ui: &ModulePackageUiProvides,
) -> Result<(), ManifestError> {
    validate_module_ui_i18n_contract_parts(
        slug,
        surface,
        module_root,
        ui.leptos_crate
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty()),
        ui.next_package
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty()),
        ui.i18n.as_ref(),
    )
}

fn validate_module_ui_i18n_contract_parts(
    slug: &str,
    surface: &str,
    module_root: &Path,
    has_leptos_crate: bool,
    has_next_package: bool,
    i18n: Option<&ModulePackageUiI18nContract>,
) -> Result<(), ManifestError> {
    let Some(i18n) = i18n else {
        return Ok(());
    };
    let i18n = rustok_modules::validate_static_module_ui_i18n_contract(
        &rustok_modules::StaticModuleUiI18nContract {
            default_locale: i18n.default_locale.clone(),
            supported_locales: i18n.supported_locales.clone(),
            leptos_locales_path: i18n.leptos_locales_path.clone(),
            next_messages_path: i18n.next_messages_path.clone(),
            has_leptos_crate,
            has_next_package,
        },
    )
    .map_err(|error| map_static_module_ui_i18n_validation_error(slug, surface, error))?;

    if let Some(path) = i18n.leptos_locales_path.as_deref() {
        let resolved = resolve_module_contract_path(module_root, path).map_err(|reason| {
            ManifestError::InvalidModuleUiWiring {
                slug: slug.to_string(),
                surface: surface.to_string(),
                reason: format!("i18n.leptos_locales_path {reason}"),
            }
        })?;
        validate_ui_i18n_bundle_dir(
            slug,
            surface,
            "i18n.leptos_locales_path",
            &resolved,
            &i18n.supported_locales,
        )?;
    }

    if let Some(path) = i18n.next_messages_path.as_deref() {
        let resolved = resolve_module_contract_path(module_root, path).map_err(|reason| {
            ManifestError::InvalidModuleUiWiring {
                slug: slug.to_string(),
                surface: surface.to_string(),
                reason: format!("i18n.next_messages_path {reason}"),
            }
        })?;
        validate_ui_i18n_bundle_dir(
            slug,
            surface,
            "i18n.next_messages_path",
            &resolved,
            &i18n.supported_locales,
        )?;
    }

    Ok(())
}

fn map_static_module_ui_i18n_validation_error(
    slug: &str,
    surface: &str,
    error: rustok_modules::StaticModuleUiI18nValidationError,
) -> ManifestError {
    let reason = match error {
        rustok_modules::StaticModuleUiI18nValidationError::InvalidSupportedLocale { value } => {
            format!("i18n.supported_locales contains invalid locale '{value}'")
        }
        rustok_modules::StaticModuleUiI18nValidationError::MissingSupportedLocales => {
            "i18n.supported_locales must list at least one locale".to_string()
        }
        rustok_modules::StaticModuleUiI18nValidationError::InvalidDefaultLocale { value } => {
            format!("i18n.default_locale '{value}' is invalid")
        }
        rustok_modules::StaticModuleUiI18nValidationError::DefaultLocaleNotSupported { value } => {
            format!("i18n.default_locale '{value}' must be present in i18n.supported_locales")
        }
        rustok_modules::StaticModuleUiI18nValidationError::MissingBundlePath => {
            "i18n contract must declare leptos_locales_path and/or next_messages_path".to_string()
        }
        rustok_modules::StaticModuleUiI18nValidationError::LeptosPathWithoutCrate => {
            "i18n.leptos_locales_path requires [provides.*_ui].leptos_crate".to_string()
        }
        rustok_modules::StaticModuleUiI18nValidationError::NextPathWithoutPackage => {
            "i18n.next_messages_path requires [provides.*_ui].next_package".to_string()
        }
    };
    ManifestError::InvalidModuleUiWiring {
        slug: slug.to_string(),
        surface: surface.to_string(),
        reason,
    }
}

pub fn merge_module_package_manifest(
    mut spec: ManifestModuleSpec,
    package_manifest: ModulePackageManifest,
) -> Result<ManifestModuleSpec, ManifestError> {
    let crate_name = spec.crate_name.clone();
    let metadata = package_manifest.module;
    let module_slug = metadata.slug.clone().unwrap_or_else(|| crate_name.clone());

    if let Some(version) = metadata
        .version
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        spec.version = Some(version.to_string());
    }
    if let Some(name) = metadata
        .name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        spec.name = Some(name.to_string());
    }
    if let Some(description) = metadata
        .description
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        spec.description = Some(description.to_string());
    }
    if let Some(category) = package_manifest
        .marketplace
        .category
        .as_deref()
        .or(metadata.category.as_deref())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        spec.category = Some(category.to_string());
    }
    if !package_manifest.marketplace.tags.is_empty() {
        spec.tags = package_manifest
            .marketplace
            .tags
            .into_iter()
            .map(|tag| tag.trim().to_string())
            .filter(|tag| !tag.is_empty())
            .collect::<Vec<_>>();
        spec.tags.sort();
        spec.tags.dedup();
    }
    if let Some(icon_url) = package_manifest
        .marketplace
        .icon
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        spec.icon_url = Some(icon_url.to_string());
    }
    if let Some(banner_url) = package_manifest
        .marketplace
        .banner
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        spec.banner_url = Some(banner_url.to_string());
    }
    if !package_manifest.marketplace.screenshots.is_empty() {
        spec.screenshots = package_manifest
            .marketplace
            .screenshots
            .into_iter()
            .map(|item| item.trim().to_string())
            .filter(|item| !item.is_empty())
            .collect::<Vec<_>>();
        spec.screenshots.dedup();
    }

    if !metadata.ownership.trim().is_empty() {
        spec.ownership = metadata.ownership;
    }
    if !metadata.trust_level.trim().is_empty() {
        spec.trust_level = metadata.trust_level;
    }
    if metadata.runtime.is_some() {
        spec.runtime = metadata.runtime;
    }
    if metadata.rustok_min_version.is_some() {
        spec.rustok_min_version = metadata.rustok_min_version;
    }
    if metadata.rustok_max_version.is_some() {
        spec.rustok_max_version = metadata.rustok_max_version;
    }
    if let Some(ui_classification) = metadata
        .ui_classification
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        spec.ui_classification = Some(ui_classification.to_string());
    }
    let graphql = package_manifest.provides.graphql.as_ref();
    let http = package_manifest.provides.http.as_ref();
    let entrypoints = rustok_modules::resolve_static_module_entrypoints(
        rustok_modules::StaticModuleEntrypointContract {
            crate_name: crate_name.clone(),
            entry_type: package_manifest.crate_contract.entry_type.clone(),
            graphql_query_type: graphql.and_then(|value| value.query.clone()),
            graphql_mutation_type: graphql.and_then(|value| value.mutation.clone()),
            http_routes_fn: http.and_then(|value| value.routes.clone()),
            http_axum_router_fn: http.and_then(|value| value.axum_router.clone()),
            http_webhook_routes_fn: http.and_then(|value| value.webhook_routes.clone()),
            http_axum_webhook_router_fn: http
                .and_then(|value| value.axum_webhook_router.clone()),
        },
    )
    .map_err(|error| {
        let reason = match error {
            rustok_modules::StaticModuleEntrypointValidationError::Http(error) => match error {
                rustok_modules::StaticModuleHttpProvidesValidationError::RoutesAndAxumRouter => {
                    "[provides.http] cannot declare both routes and axum_router"
                }
                rustok_modules::StaticModuleHttpProvidesValidationError::WebhookRoutesAndAxumWebhookRouter => {
                    "[provides.http] cannot declare both webhook_routes and axum_webhook_router"
                }
            },
        };
        ManifestError::InvalidModuleHttpWiring {
            slug: module_slug.clone(),
            reason: reason.to_string(),
        }
    })?;
    if entrypoints.entry_type.is_some() {
        spec.entry_type = entrypoints.entry_type;
    }
    if entrypoints.graphql_query_type.is_some() {
        spec.graphql_query_type = entrypoints.graphql_query_type;
    }
    if entrypoints.graphql_mutation_type.is_some() {
        spec.graphql_mutation_type = entrypoints.graphql_mutation_type;
    }
    if entrypoints.http_routes_fn.is_some() {
        spec.http_routes_fn = entrypoints.http_routes_fn;
    }
    if entrypoints.http_axum_router_fn.is_some() {
        spec.http_axum_router_fn = entrypoints.http_axum_router_fn;
    }
    if entrypoints.http_webhook_routes_fn.is_some() {
        spec.http_webhook_routes_fn = entrypoints.http_webhook_routes_fn;
    }
    if entrypoints.http_axum_webhook_router_fn.is_some() {
        spec.http_axum_webhook_router_fn = entrypoints.http_axum_webhook_router_fn;
    }
    if !metadata.recommended_admin_surfaces.is_empty() {
        spec.recommended_admin_surfaces = metadata.recommended_admin_surfaces;
    }
    if !metadata.showcase_admin_surfaces.is_empty() {
        spec.showcase_admin_surfaces = metadata.showcase_admin_surfaces;
    }
    if !package_manifest.settings.is_empty() {
        spec.settings_schema = package_manifest.settings;
    }

    for (dependency, dependency_spec) in package_manifest.dependencies {
        let dependency = dependency.trim().to_string();
        if !spec.depends_on.iter().any(|item| item == &dependency) {
            spec.depends_on.push(dependency.clone());
        }

        let version_req = dependency_spec.version_req.trim();
        if !version_req.is_empty() {
            spec.dependency_version_reqs
                .insert(dependency, version_req.to_string());
        }
    }

    spec.depends_on.sort();
    spec.depends_on.dedup();

    for conflict in package_manifest.conflicts.modules {
        let conflict = conflict.trim().to_string();
        if !conflict.is_empty() && !spec.conflicts_with.iter().any(|item| item == &conflict) {
            spec.conflicts_with.push(conflict);
        }
    }

    spec.conflicts_with.sort();
    spec.conflicts_with.dedup();

    Ok(spec)
}

pub fn to_module_settings_schema(
    schema: &HashMap<String, ModuleSettingSpec>,
) -> HashMap<String, rustok_modules::ModuleSettingSpec> {
    schema
        .iter()
        .map(|(key, spec)| (key.clone(), to_owner_setting_spec(spec)))
        .collect()
}

pub fn map_module_settings_validation_error(
    error: rustok_modules::ModuleSettingsValidationError,
) -> ManifestError {
    match error {
        rustok_modules::ModuleSettingsValidationError::InvalidKey { module_slug, key } => {
            ManifestError::InvalidModuleSettingKey {
                slug: module_slug,
                key,
            }
        }
        rustok_modules::ModuleSettingsValidationError::InvalidSchema {
            module_slug,
            key,
            reason,
        } => ManifestError::InvalidModuleSettingSchema {
            slug: module_slug,
            key,
            reason,
        },
        rustok_modules::ModuleSettingsValidationError::InvalidValue {
            module_slug,
            key,
            reason,
        } => ManifestError::InvalidModuleSettingValue {
            slug: module_slug,
            key,
            reason,
        },
    }
}

fn to_owner_setting_spec(spec: &ModuleSettingSpec) -> rustok_modules::ModuleSettingSpec {
    rustok_modules::ModuleSettingSpec {
        value_type: spec.value_type.clone(),
        required: spec.required,
        default: spec.default.clone(),
        description: spec.description.clone(),
        min: spec.min,
        max: spec.max,
        options: spec.options.clone(),
        object_keys: spec.object_keys.clone(),
        item_type: spec.item_type.clone(),
        properties: to_module_settings_schema(&spec.properties),
        items: spec
            .items
            .as_deref()
            .map(to_owner_setting_spec)
            .map(Box::new),
    }
}

fn to_static_module_package_contract(
    package_manifest: &ModulePackageManifest,
) -> rustok_modules::StaticModulePackageContract {
    let metadata = &package_manifest.module;
    rustok_modules::StaticModulePackageContract {
        declared_slug: metadata.slug.clone(),
        version: metadata.version.clone(),
        ownership: metadata.ownership.clone(),
        trust_level: metadata.trust_level.clone(),
        recommended_admin_surfaces: metadata.recommended_admin_surfaces.clone(),
        showcase_admin_surfaces: metadata.showcase_admin_surfaces.clone(),
        dependencies: package_manifest
            .dependencies
            .iter()
            .map(|(slug, dependency)| {
                let version_requirement = dependency.version_req.trim();
                (
                    slug.clone(),
                    if version_requirement.is_empty() {
                        "*".to_string()
                    } else {
                        version_requirement.to_string()
                    },
                )
            })
            .collect(),
        conflicts: package_manifest.conflicts.modules.clone(),
        settings_schema: to_module_settings_schema(&package_manifest.settings),
    }
}

fn map_static_module_package_validation_error(
    slug: &str,
    error: rustok_modules::StaticModulePackageValidationError,
) -> ManifestError {
    match error {
        rustok_modules::StaticModulePackageValidationError::SlugMismatch { found, .. } => {
            ManifestError::ModulePackageSlugMismatch {
                slug: slug.to_string(),
                found,
            }
        }
        rustok_modules::StaticModulePackageValidationError::InvalidVersion { value } => {
            ManifestError::InvalidModuleVersion {
                slug: slug.to_string(),
                value,
            }
        }
        rustok_modules::StaticModulePackageValidationError::InvalidOwnership { value } => {
            ManifestError::InvalidModuleOwnership {
                slug: slug.to_string(),
                value,
            }
        }
        rustok_modules::StaticModulePackageValidationError::InvalidTrustLevel { value } => {
            ManifestError::InvalidModuleTrustLevel {
                slug: slug.to_string(),
                value,
            }
        }
        rustok_modules::StaticModulePackageValidationError::InvalidAdminSurface {
            field,
            value,
        } => ManifestError::InvalidModuleAdminSurface {
            slug: slug.to_string(),
            field,
            value,
        },
        rustok_modules::StaticModulePackageValidationError::ConflictingAdminSurface { surface } => {
            ManifestError::ConflictingModuleAdminSurface {
                slug: slug.to_string(),
                surface,
            }
        }
        rustok_modules::StaticModulePackageValidationError::InvalidDependency { dependency } => {
            ManifestError::InvalidModuleDependency {
                slug: slug.to_string(),
                dependency,
            }
        }
        rustok_modules::StaticModulePackageValidationError::InvalidDependencyVersionReq {
            dependency,
            value,
        } => ManifestError::InvalidDependencyVersionReq {
            slug: slug.to_string(),
            dependency,
            value,
        },
        rustok_modules::StaticModulePackageValidationError::InvalidConflict { conflict } => {
            ManifestError::InvalidModuleConflict {
                slug: slug.to_string(),
                conflict,
            }
        }
        rustok_modules::StaticModulePackageValidationError::Settings(error) => {
            map_module_settings_validation_error(error)
        }
    }
}

fn to_static_module_catalog_contract(
    spec: &ManifestModuleSpec,
) -> rustok_modules::StaticModuleCatalogContract {
    rustok_modules::StaticModuleCatalogContract {
        ownership: spec.ownership.clone(),
        trust_level: spec.trust_level.clone(),
        recommended_admin_surfaces: spec.recommended_admin_surfaces.clone(),
        showcase_admin_surfaces: spec.showcase_admin_surfaces.clone(),
        description: spec.description.clone(),
        icon_url: spec.icon_url.clone(),
        banner_url: spec.banner_url.clone(),
        screenshots: spec.screenshots.clone(),
    }
}

fn map_static_module_catalog_validation_error(
    slug: &str,
    error: rustok_modules::StaticModuleCatalogValidationError,
) -> ManifestError {
    match error {
        rustok_modules::StaticModuleCatalogValidationError::InvalidOwnership { value } => {
            ManifestError::InvalidModuleOwnership {
                slug: slug.to_string(),
                value,
            }
        }
        rustok_modules::StaticModuleCatalogValidationError::InvalidTrustLevel { value } => {
            ManifestError::InvalidModuleTrustLevel {
                slug: slug.to_string(),
                value,
            }
        }
        rustok_modules::StaticModuleCatalogValidationError::InvalidAdminSurface {
            field,
            value,
        } => ManifestError::InvalidModuleAdminSurface {
            slug: slug.to_string(),
            field,
            value,
        },
        rustok_modules::StaticModuleCatalogValidationError::ConflictingAdminSurface { surface } => {
            ManifestError::ConflictingModuleAdminSurface {
                slug: slug.to_string(),
                surface,
            }
        }
        rustok_modules::StaticModuleCatalogValidationError::InvalidMarketplaceMetadata {
            field,
            reason,
        } => ManifestError::InvalidModuleMarketplaceMetadata {
            slug: slug.to_string(),
            field,
            reason,
        },
    }
}

pub fn to_static_module_topology_contract(
    specs: &HashMap<String, ManifestModuleSpec>,
    default_enabled: &[String],
    platform_version: Option<Version>,
) -> rustok_modules::StaticModuleTopologyContract {
    rustok_modules::StaticModuleTopologyContract {
        modules: specs
            .iter()
            .map(|(slug, spec)| {
                (
                    slug.clone(),
                    rustok_modules::StaticModuleTopologyModule {
                        version: spec.version.clone(),
                        dependencies: spec.depends_on.clone(),
                        dependency_version_requirements: spec.dependency_version_reqs.clone(),
                        conflicts: spec.conflicts_with.clone(),
                        rustok_min_version: spec.rustok_min_version.clone(),
                        rustok_max_version: spec.rustok_max_version.clone(),
                    },
                )
            })
            .collect(),
        default_enabled: default_enabled.to_vec(),
        platform_version,
    }
}

pub fn map_static_module_topology_validation_error(
    error: rustok_modules::StaticModuleTopologyValidationError,
) -> ManifestError {
    match error {
        rustok_modules::StaticModuleTopologyValidationError::UnknownDefaultEnabled { slugs } => {
            ManifestError::UnknownDefaultEnabled(slugs.join(", "))
        }
        rustok_modules::StaticModuleTopologyValidationError::MissingDependencies {
            slug,
            dependencies,
        } => ManifestError::MissingDependencies {
            slug,
            missing: dependencies.join(", "),
        },
        rustok_modules::StaticModuleTopologyValidationError::Conflict { slug, conflict } => {
            ManifestError::ConflictingModule {
                slug,
                conflicts_with: conflict,
            }
        }
        rustok_modules::StaticModuleTopologyValidationError::MissingDependencyVersion {
            slug,
            dependency,
        } => ManifestError::MissingDependencyVersion { slug, dependency },
        rustok_modules::StaticModuleTopologyValidationError::InvalidModuleVersion {
            slug,
            value,
        } => ManifestError::InvalidModuleVersion { slug, value },
        rustok_modules::StaticModuleTopologyValidationError::InvalidDependencyVersionRequirement {
            slug,
            dependency,
            value,
        } => ManifestError::InvalidDependencyVersionReq {
            slug,
            dependency,
            value,
        },
        rustok_modules::StaticModuleTopologyValidationError::IncompatibleDependencyVersion {
            slug,
            dependency,
            required,
            installed,
        } => ManifestError::IncompatibleDependencyVersion {
            slug,
            dependency,
            required,
            installed,
        },
        rustok_modules::StaticModuleTopologyValidationError::IncompatiblePlatformVersion {
            slug,
            current_version,
            minimum,
            maximum,
        } => ManifestError::IncompatibleRustokVersion {
            slug,
            current_version,
            minimum,
            maximum,
        },
    }
}

pub fn validate_module_package_metadata(
    slug: &str,
    package_manifest: &ModulePackageManifest,
) -> Result<(), ManifestError> {
    let contract = to_static_module_package_contract(package_manifest);
    rustok_modules::validate_static_module_package_contract(slug, &contract)
        .map_err(|error| map_static_module_package_validation_error(slug, error))
}
pub fn validate_module_ui_wiring(
    slug: &str,
    module_root: &Path,
    package_manifest: &ModulePackageManifest,
) -> Result<(), ManifestError> {
    for (surface, declared_crate) in [
        (
            "admin",
            package_manifest
                .provides
                .admin_ui
                .as_ref()
                .and_then(|ui| ui.leptos_crate.as_deref())
                .or_else(|| {
                    package_manifest
                        .provides
                        .admin_support
                        .as_ref()
                        .and_then(|ui| ui.leptos_crate.as_deref())
                }),
        ),
        (
            "storefront",
            package_manifest
                .provides
                .storefront_ui
                .as_ref()
                .and_then(|ui| ui.leptos_crate.as_deref())
                .or_else(|| {
                    package_manifest
                        .provides
                        .storefront_support
                        .as_ref()
                        .and_then(|ui| ui.leptos_crate.as_deref())
                }),
        ),
    ] {
        let manifest_path = module_root.join(surface).join("Cargo.toml");
        let has_subcrate = manifest_path.exists();
        let declared_crate = declared_crate
            .map(str::trim)
            .filter(|value| !value.is_empty());

        if has_subcrate && declared_crate.is_none() {
            return Err(ManifestError::InvalidModuleUiWiring {
                slug: slug.to_string(),
                surface: surface.to_string(),
                reason: format!(
                    "{} exists, but rustok-module.toml is missing [provides.{}_ui].leptos_crate or [provides.{}_support].leptos_crate",
                    manifest_path.display(),
                    surface,
                    surface
                ),
            });
        }

        if !has_subcrate && declared_crate.is_some() {
            return Err(ManifestError::InvalidModuleUiWiring {
                slug: slug.to_string(),
                surface: surface.to_string(),
                reason: format!(
                    "declares [provides.{}_ui].leptos_crate or [provides.{}_support].leptos_crate, but {} is missing",
                    surface,
                    surface,
                    manifest_path.display()
                ),
            });
        }
    }

    if let Some(admin_ui) = package_manifest.provides.admin_ui.as_ref() {
        validate_module_ui_i18n_contract(slug, "admin", module_root, admin_ui)?;
    }

    if let Some(storefront_ui) = package_manifest.provides.storefront_ui.as_ref() {
        validate_module_ui_i18n_contract(slug, "storefront", module_root, storefront_ui)?;
    }

    if let Some(admin_support) = package_manifest.provides.admin_support.as_ref() {
        validate_module_ui_i18n_contract_parts(
            slug,
            "admin",
            module_root,
            admin_support
                .leptos_crate
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty()),
            false,
            admin_support.i18n.as_ref(),
        )?;
    }

    if let Some(storefront_support) = package_manifest.provides.storefront_support.as_ref() {
        validate_module_ui_i18n_contract_parts(
            slug,
            "storefront",
            module_root,
            storefront_support
                .leptos_crate
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty()),
            false,
            storefront_support.i18n.as_ref(),
        )?;
    }

    Ok(())
}

pub fn module_package_ui_surface_flags(
    spec: &ManifestModuleSpec,
) -> Result<ModuleUiSurfaceFlags, ManifestError> {
    let Some(path) = module_package_manifest_path(spec) else {
        return Ok(ModuleUiSurfaceFlags::default());
    };

    if !path.exists() {
        return Ok(ModuleUiSurfaceFlags::default());
    }

    let raw = std::fs::read_to_string(&path).map_err(|error| ManifestError::ModulePackageRead {
        path: path.display().to_string(),
        error: error.to_string(),
    })?;
    let package_manifest: ModulePackageManifest =
        toml::from_str(&raw).map_err(|error| ManifestError::ModulePackageParse {
            path: path.display().to_string(),
            error: error.to_string(),
        })?;

    Ok(ModuleUiSurfaceFlags {
        has_admin_ui: package_manifest.provides.admin_ui.is_some(),
        has_storefront_ui: package_manifest.provides.storefront_ui.is_some(),
    })
}

pub fn resolved_catalog_module_ui_classification(
    slug: &str,
    explicit: Option<&str>,
    has_admin_ui: bool,
    has_storefront_ui: bool,
) -> Result<String, ManifestError> {
    rustok_modules::resolve_static_module_ui_classification(
        explicit,
        has_admin_ui,
        has_storefront_ui,
    )
    .map_err(|error| match error {
        rustok_modules::StaticModuleUiClassificationError::Invalid { value } => {
            ManifestError::InvalidModuleUiClassification {
                slug: slug.to_string(),
                value,
            }
        }
    })
}

pub fn apply_module_package_manifest(
    slug: &str,
    spec: &ManifestModuleSpec,
) -> Result<ManifestModuleSpec, ManifestError> {
    apply_module_package_manifest_inner(slug, spec, false)
}

/// Settings validation requires actual package evidence; a missing package or
/// a source that has not been materialized cannot imply an empty schema.
pub(super) fn apply_required_module_package_manifest(
    slug: &str,
    spec: &ManifestModuleSpec,
) -> Result<ManifestModuleSpec, ManifestError> {
    // The declaring package owns the schema, including the empty schema.
    // Manifest projections must not fill an empty package schema from stale
    // inline metadata.
    let mut package_spec = spec.clone();
    package_spec.settings_schema.clear();
    apply_module_package_manifest_inner(slug, &package_spec, true)
}

fn apply_module_package_manifest_inner(
    slug: &str,
    spec: &ManifestModuleSpec,
    required: bool,
) -> Result<ManifestModuleSpec, ManifestError> {
    let required = required || spec.automatic_connector == Some(true);
    let Some(path) = module_package_manifest_path(spec) else {
        return if required {
            Err(ManifestError::MissingModulePackageManifest {
                slug: slug.to_string(),
                path: "<package source unavailable>".to_string(),
            })
        } else {
            Ok(spec.clone())
        };
    };

    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return if required {
                Err(ManifestError::MissingModulePackageManifest {
                    slug: slug.to_string(),
                    path: path.display().to_string(),
                })
            } else {
                Ok(spec.clone())
            };
        }
        Err(error) => {
            return Err(ManifestError::ModulePackageRead {
                path: path.display().to_string(),
                error: error.to_string(),
            });
        }
    };
    let package_manifest: ModulePackageManifest =
        toml::from_str(&raw).map_err(|error| ManifestError::ModulePackageParse {
            path: path.display().to_string(),
            error: error.to_string(),
        })?;
    validate_module_package_metadata(slug, &package_manifest)?;
    if spec.automatic_connector == Some(true) {
        let metadata = &package_manifest.module;
        let owners = spec
            .depends_on
            .iter()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        let declared = package_manifest
            .dependencies
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        if spec.required
            || spec.depends_on.len() != 2
            || owners.len() != 2
            || owners.contains(slug)
            || owners != declared
            || metadata.ownership != "first_party"
            || metadata
                .runtime
                .as_deref()
                .is_some_and(|runtime| runtime != "module")
            || !matches!(
                metadata.ui_classification.as_deref(),
                Some("no_ui" | "capability_only")
            )
        {
            return Err(ManifestError::InvalidAutomaticConnector(slug.to_owned()));
        }
    }
    if let Some(module_root) = module_root_path(spec) {
        validate_module_ui_wiring(slug, &module_root, &package_manifest)?;
    }

    merge_module_package_manifest(spec.clone(), package_manifest)
}

pub fn first_party_module(
    crate_name: &str,
    path: &str,
    required: bool,
    depends_on: &[&str],
    recommended_admin_surfaces: &[&str],
    showcase_admin_surfaces: &[&str],
) -> ManifestModuleSpec {
    ManifestModuleSpec {
        source: "path".to_string(),
        crate_name: crate_name.to_string(),
        path: Some(path.to_string()),
        required,
        depends_on: depends_on
            .iter()
            .map(|value| (*value).to_string())
            .collect(),
        ownership: "first_party".to_string(),
        trust_level: if required {
            "core".to_string()
        } else {
            "verified".to_string()
        },
        rustok_min_version: None,
        rustok_max_version: None,
        recommended_admin_surfaces: recommended_admin_surfaces
            .iter()
            .map(|value| (*value).to_string())
            .collect(),
        showcase_admin_surfaces: showcase_admin_surfaces
            .iter()
            .map(|value| (*value).to_string())
            .collect(),
        ..Default::default()
    }
}

/// First-party selectable inventory, independent of the currently installed manifest.
/// Package manifests supply dependency, version and UI contracts; discovery does
/// not imply native build/activation support for every listed module.
pub fn builtin_module_catalog() -> HashMap<&'static str, ManifestModuleSpec> {
    static SHIPPED: std::sync::OnceLock<ModulesManifest> = std::sync::OnceLock::new();
    let shipped = SHIPPED.get_or_init(|| {
        toml::from_str(include_str!("../../../../../modules.toml"))
            .expect("the shipped module catalog must parse")
    });
    let mut catalog = HashMap::from([
        (
            "media",
            first_party_module(
                "rustok-media",
                "crates/modules/rustok-media",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "events",
            first_party_module(
                "rustok-events-module",
                "crates/modules/rustok-events-module",
                true,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "channel",
            first_party_module(
                "rustok-channel",
                "crates/modules/rustok-channel",
                true,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "product_relations",
            first_party_module(
                "rustok-product-relations",
                "crates/modules/rustok-product-relations",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "flex",
            first_party_module("flex", "crates/modules/flex", false, &[], &[], &[]),
        ),
        (
            "docs",
            first_party_module(
                "rustok-docs",
                "crates/modules/rustok-docs",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "page_builder",
            first_party_module(
                "rustok-page-builder",
                "crates/modules/rustok-page-builder",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "index",
            first_party_module(
                "rustok-index",
                "crates/modules/rustok-index",
                true,
                &[],
                &["leptos-admin"],
                &[],
            ),
        ),
        (
            "outbox",
            first_party_module(
                "rustok-outbox",
                "crates/modules/rustok-outbox",
                true,
                &[],
                &["leptos-admin"],
                &[],
            ),
        ),
        (
            "content",
            first_party_module(
                "rustok-content",
                "crates/modules/rustok-content",
                false,
                &[],
                &["leptos-admin"],
                &[],
            ),
        ),
        (
            "tax",
            first_party_module(
                "rustok-tax",
                "crates/modules/rustok-tax",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "cart",
            first_party_module(
                "rustok-cart",
                "crates/modules/rustok-cart",
                false,
                &["tax", "region", "fulfillment"],
                &["leptos-admin"],
                &[],
            ),
        ),
        (
            "customer",
            first_party_module(
                "rustok-customer",
                "crates/modules/rustok-customer",
                false,
                &[],
                &["leptos-admin"],
                &[],
            ),
        ),
        (
            "product",
            first_party_module(
                "rustok-product",
                "crates/modules/rustok-product",
                false,
                &[],
                &["leptos-admin"],
                &[],
            ),
        ),
        (
            "region",
            first_party_module(
                "rustok-region",
                "crates/modules/rustok-region",
                false,
                &[],
                &["leptos-admin"],
                &[],
            ),
        ),
        (
            "pricing",
            first_party_module(
                "rustok-pricing",
                "crates/modules/rustok-pricing",
                false,
                &["product"],
                &["leptos-admin"],
                &[],
            ),
        ),
        (
            "inventory",
            first_party_module(
                "rustok-inventory",
                "crates/modules/rustok-inventory",
                false,
                &["product"],
                &["leptos-admin"],
                &[],
            ),
        ),
        (
            "order",
            first_party_module(
                "rustok-order",
                "crates/modules/rustok-order",
                false,
                &[],
                &["leptos-admin"],
                &[],
            ),
        ),
        (
            "payment",
            first_party_module(
                "rustok-payment",
                "crates/modules/rustok-payment",
                false,
                &[],
                &["leptos-admin"],
                &[],
            ),
        ),
        (
            "fulfillment",
            first_party_module(
                "rustok-fulfillment",
                "crates/modules/rustok-fulfillment",
                false,
                &[],
                &["leptos-admin"],
                &[],
            ),
        ),
        (
            "commerce",
            first_party_module(
                "rustok-commerce",
                "crates/modules/rustok-commerce",
                false,
                &[
                    "cart",
                    "customer",
                    "product",
                    "region",
                    "pricing",
                    "inventory",
                    "order",
                    "payment",
                    "fulfillment",
                ],
                &["leptos-admin"],
                &[],
            ),
        ),
        (
            "comments",
            first_party_module(
                "rustok-comments",
                "crates/modules/rustok-comments",
                false,
                &[],
                &["leptos-admin"],
                &[],
            ),
        ),
        (
            "blog",
            first_party_module(
                "rustok-blog",
                "crates/modules/rustok-blog",
                false,
                // The package manifest owns required dependencies. Comments is optional.
                &[],
                &["leptos-admin"],
                &["next-admin"],
            ),
        ),
        (
            "taxonomy",
            first_party_module(
                "rustok-taxonomy",
                "crates/modules/rustok-taxonomy",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "forum",
            first_party_module(
                "rustok-forum",
                "crates/modules/rustok-forum",
                false,
                &[],
                &["leptos-admin"],
                &[],
            ),
        ),
        (
            "pages",
            first_party_module(
                "rustok-pages",
                "crates/modules/rustok-pages",
                false,
                &["content"],
                &["leptos-admin"],
                &[],
            ),
        ),
        (
            "tenant",
            first_party_module(
                "rustok-tenant",
                "crates/modules/rustok-tenant",
                true,
                &[],
                &["leptos-admin"],
                &[],
            ),
        ),
        (
            "rbac",
            first_party_module(
                "rustok-rbac",
                "crates/modules/rustok-rbac",
                true,
                &[],
                &["leptos-admin"],
                &[],
            ),
        ),
        (
            "modules",
            first_party_module(
                "rustok-modules",
                "crates/modules/rustok-modules",
                true,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "auth",
            first_party_module(
                "rustok-auth",
                "crates/modules/rustok-auth",
                true,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "cache",
            first_party_module(
                "rustok-cache",
                "crates/modules/rustok-cache",
                true,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "email",
            first_party_module(
                "rustok-email",
                "crates/modules/rustok-email",
                true,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "search",
            first_party_module(
                "rustok-search",
                "crates/modules/rustok-search",
                true,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "translation",
            first_party_module(
                "rustok-translation",
                "crates/modules/rustok-translation",
                true,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "brand",
            first_party_module(
                "rustok-brand",
                "crates/modules/rustok-brand",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "product_bundles",
            first_party_module(
                "rustok-product-bundles",
                "crates/modules/rustok-product-bundles",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "profiles",
            first_party_module(
                "rustok-profiles",
                "crates/modules/rustok-profiles",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "social_graph",
            first_party_module(
                "rustok-social-graph",
                "crates/modules/rustok-social-graph",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "reactions",
            first_party_module(
                "rustok-reactions",
                "crates/modules/rustok-reactions",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "groups",
            first_party_module(
                "rustok-groups",
                "crates/modules/rustok-groups",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "marketplace_seller",
            first_party_module(
                "rustok-marketplace-seller",
                "crates/modules/rustok-marketplace-seller",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "marketplace_listing",
            first_party_module(
                "rustok-marketplace-listing",
                "crates/modules/rustok-marketplace-listing",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "marketplace_allocation",
            first_party_module(
                "rustok-marketplace-allocation",
                "crates/modules/rustok-marketplace-allocation",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "marketplace_commission",
            first_party_module(
                "rustok-marketplace-commission",
                "crates/modules/rustok-marketplace-commission",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "marketplace_balance",
            first_party_module(
                "rustok-marketplace-balance",
                "crates/modules/rustok-marketplace-balance",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "marketplace_payout",
            first_party_module(
                "rustok-marketplace-payout",
                "crates/modules/rustok-marketplace-payout",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "marketplace",
            first_party_module(
                "rustok-marketplace",
                "crates/modules/rustok-marketplace",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "digital_key",
            first_party_module(
                "rustok-digital-key",
                "crates/modules/rustok-digital-key",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "accounting",
            first_party_module(
                "rustok-accounting",
                "crates/modules/rustok-accounting",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "moderation",
            first_party_module(
                "rustok-moderation",
                "crates/modules/rustok-moderation",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "notifications",
            first_party_module(
                "rustok-notifications",
                "crates/modules/rustok-notifications",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "newsletter",
            first_party_module(
                "rustok-newsletter",
                "crates/modules/rustok-newsletter",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "navigation",
            first_party_module(
                "rustok-navigation",
                "crates/modules/rustok-navigation",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "forms",
            first_party_module(
                "rustok-forms",
                "crates/modules/rustok-forms",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "seo",
            first_party_module(
                "rustok-seo",
                "crates/modules/rustok-seo",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "workflow",
            first_party_module(
                "rustok-workflow",
                "crates/modules/rustok-workflow",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "alloy",
            first_party_module("alloy", "crates/modules/alloy", false, &[], &[], &[]),
        ),
        (
            "messenger",
            first_party_module(
                "rustok-messenger",
                "crates/modules/rustok-messenger",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "party",
            first_party_module(
                "rustok-party",
                "crates/modules/rustok-party",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "deal",
            first_party_module(
                "rustok-deal",
                "crates/modules/rustok-deal",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "billing",
            first_party_module(
                "rustok-billing",
                "crates/modules/rustok-billing",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "finance",
            first_party_module(
                "rustok-finance",
                "crates/modules/rustok-finance",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "calls",
            first_party_module(
                "rustok-calls",
                "crates/modules/rustok-calls",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "calendar",
            first_party_module(
                "rustok-calendar",
                "crates/modules/rustok-calendar",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "tasks",
            first_party_module(
                "rustok-tasks",
                "crates/modules/rustok-tasks",
                false,
                &[],
                &[],
                &[],
            ),
        ),
        (
            "ai",
            ManifestModuleSpec {
                runtime: Some("extension".to_owned()),
                ..first_party_module(
                    "rustok-ai",
                    "crates/modules/rustok-ai",
                    false,
                    &[],
                    &[],
                    &[],
                )
            },
        ),
        (
            "iggy_connector",
            ManifestModuleSpec {
                runtime: Some("extension".to_owned()),
                ..first_party_module(
                    "rustok-iggy-connector",
                    "crates/modules/rustok-iggy-connector",
                    false,
                    &[],
                    &[],
                    &[],
                )
            },
        ),
    ]);
    for (slug, connector) in &shipped.modules {
        if connector.automatic_connector == Some(true) {
            catalog.insert(slug.as_str(), connector.clone());
        }
    }
    catalog
}

pub fn builtin_default_enabled() -> HashSet<&'static str> {
    HashSet::from([
        "content",
        "tax",
        "region",
        "cart",
        "customer",
        "product",
        "pricing",
        "inventory",
        "order",
        "payment",
        "fulfillment",
        "commerce",
        "pages",
    ])
}

pub fn current_platform_version() -> Option<Version> {
    Version::parse(env!("CARGO_PKG_VERSION")).ok()
}

pub fn validate_catalog_metadata(
    slug: &str,
    spec: &ManifestModuleSpec,
) -> Result<(), ManifestError> {
    let contract = to_static_module_catalog_contract(spec);
    rustok_modules::validate_static_module_catalog_contract(&contract)
        .map_err(|error| map_static_module_catalog_validation_error(slug, error))
}
pub fn resolve_module_specs(
    manifest: &ModulesManifest,
) -> Result<HashMap<String, ManifestModuleSpec>, ManifestError> {
    let mut resolved_specs = HashMap::new();
    for (slug, spec) in &manifest.modules {
        let resolved = apply_module_package_manifest(slug, spec)?;
        resolved_specs.insert(slug.clone(), resolved);
    }

    Ok(resolved_specs)
}

pub fn validate_build_surfaces(manifest: &ModulesManifest) -> Result<(), ManifestError> {
    let contract = rustok_modules::PlatformBuildSurfaceContract {
        embed_admin: manifest.build.server.embed_admin,
        embed_storefront: manifest.build.server.embed_storefront,
        admin: rustok_modules::PlatformAdminBuildSurfaceContract {
            stack: manifest.build.admin.stack.clone(),
            public_url: manifest.build.admin.public_url.clone(),
            redirect_uris: manifest.build.admin.redirect_uris.clone(),
        },
        storefronts: manifest
            .build
            .storefront
            .iter()
            .map(
                |storefront| rustok_modules::PlatformStorefrontBuildSurfaceContract {
                    id: storefront.id.clone(),
                    stack: storefront.stack.clone(),
                    public_url: storefront.public_url.clone(),
                    redirect_uris: storefront.redirect_uris.clone(),
                },
            )
            .collect(),
    };
    rustok_modules::validate_platform_build_surface_contract(&contract)
        .map_err(|error| ManifestError::InvalidBuildSurface(error.to_string()))
}
