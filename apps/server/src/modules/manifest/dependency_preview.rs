//! Shared dependency selection and read-only impact for native platform composition changes.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use rustok_api::manifest_hash::hash_manifest;
use rustok_modules::{
    ModulePresetReason, ModulePresetSelection, ModulePresetSelectionError, module_preset_catalog,
};
use thiserror::Error;

use super::corequisites::load_package_corequisites;
use super::{
    ManifestError, ManifestManager, ManifestModuleSpec, ModulesManifest,
    apply_required_module_package_manifest, builtin_module_catalog, resolve_module_specs,
};

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ModuleDependencyImpact {
    pub missing_dependencies: Vec<String>,
    pub blocking_dependents: Vec<String>,
    pub retained_dependencies: Vec<String>,
    pub added_connectors: Vec<String>,
    pub removed_connectors: Vec<String>,
}

/// First-party initial or additive composition preview. This contains local package
/// facts, not an admitted release or permission to apply the selection.
#[derive(Debug)]
pub struct NativePresetPreview {
    pub modules: BTreeMap<String, ManifestModuleSpec>,
    pub reasons: BTreeMap<String, BTreeSet<ModulePresetReason>>,
    pub versions: BTreeMap<String, semver::Version>,
    pub retained_modules: BTreeSet<String>,
    pub added_modules: BTreeSet<String>,
    /// Canonical digest of the reviewed local facts and explicit intent.
    /// Not a signed approval, catalog generation, or release receipt.
    pub review_hash: String,
    /// A successful feature preflight is not proof of a compiled or admitted
    /// distribution. Keep installation unavailable until the owner flow binds it.
    pub build_blocker: Option<ManifestError>,
}

#[derive(Debug, Error)]
pub enum NativePresetPreviewError {
    #[error(transparent)]
    Selection(#[from] ModulePresetSelectionError),
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    #[error("module '{0}' has no available package version")]
    MissingPackageVersion(String),
    #[error("module '{slug}' has invalid available package version '{version}'")]
    InvalidPackageVersion { slug: String, version: String },
    #[error("module '{0}' changed while resolving the preview; recalculate selection")]
    PackageChanged(String),
    #[error(
        "installed module '{slug}' is pinned to '{installed}', but the local package is '{available}'; use the explicit upgrade flow"
    )]
    RetainedVersionMismatch {
        slug: String,
        installed: String,
        available: String,
    },
    #[error("required module '{0}' is missing or not protected in the active composition")]
    InvalidRequiredBase(String),
    #[error("could not hash the preset review: {0}")]
    ReviewHash(#[from] serde_json::Error),
    #[error(
        "preset review no longer matches current selection and package facts; recalculate preview"
    )]
    StaleReview,
}

impl ManifestManager {
    /// Preview a new first-party composition using the supplied build topology.
    /// No active manifest, installed state, tenant defaults or filesystem
    /// contents are changed. This is not a post-install removal operation.
    pub fn preview_initial_presets(
        template: &ModulesManifest,
        selection: &ModulePresetSelection,
    ) -> Result<NativePresetPreview, NativePresetPreviewError> {
        Self::preview_presets(template, selection, false)
    }

    /// Read-only extension of a serving composition; never an upgrade,
    /// uninstall or tenant activation.
    pub fn preview_additive_presets(
        active: &ModulesManifest,
        selection: &ModulePresetSelection,
    ) -> Result<NativePresetPreview, NativePresetPreviewError> {
        Self::preview_presets(active, selection, true)
    }

    fn preview_presets(
        template: &ModulesManifest,
        selection: &ModulePresetSelection,
        retain_installed: bool,
    ) -> Result<NativePresetPreview, NativePresetPreviewError> {
        let catalog = builtin_module_catalog();
        let policy = module_preset_catalog();
        let mut reasons = policy.select_roots(
            selection,
            catalog.iter().map(|(&slug, spec)| (slug, spec.required)),
        )?;
        let mut candidate = template.clone();
        let retained_modules = if retain_installed {
            // Do not repair or weaken Core through a preset operation.
            let required: BTreeSet<_> = catalog
                .iter()
                .filter(|(_, spec)| spec.required)
                .map(|(&slug, _)| slug)
                .collect();
            for slug in required {
                if !template
                    .modules
                    .get(slug)
                    .is_some_and(|entry| entry.required)
                {
                    return Err(NativePresetPreviewError::InvalidRequiredBase(
                        slug.to_owned(),
                    ));
                }
            }
            Self::validate(template)?;
            Self::validate_deployment_selection(template)?;
            template.modules.keys().cloned().collect::<BTreeSet<_>>()
        } else {
            candidate.modules.clear();
            candidate.settings.default_enabled.clear();
            BTreeSet::new()
        };

        policy.validate_additive_selection(selection, &retained_modules, std::iter::empty())?;
        for slug in reasons.keys() {
            if catalog
                .get(slug.as_str())
                .is_some_and(|spec| spec.automatic_connector == Some(true))
            {
                return Err(ManifestError::AutomaticConnectorManaged(slug.clone()).into());
            }
        }
        let additions =
            builtin_selection_specs(&candidate, &catalog, reasons.keys().cloned().collect())?;
        for (slug, spec) in &additions {
            if spec.automatic_connector == Some(true) {
                reasons.entry(slug.clone()).or_default().insert(
                    ModulePresetReason::AutomaticConnector(spec.depends_on.clone()),
                );
            }
        }
        policy.validate_additive_selection(
            selection,
            &retained_modules,
            additions.keys().map(String::as_str),
        )?;
        let added_modules: BTreeSet<String> = additions.keys().cloned().collect();
        candidate.modules.extend(additions);
        let modules: BTreeMap<_, _> = candidate
            .modules
            .iter()
            .map(|(slug, spec)| (slug.clone(), spec.clone()))
            .collect();
        for slug in &retained_modules {
            reasons
                .entry(slug.clone())
                .or_default()
                .insert(ModulePresetReason::Retained);
        }

        let mut versions = BTreeMap::new();
        let mut package_facts = BTreeMap::new();
        let mut corequisites = BTreeMap::new();
        for (slug, spec) in &modules {
            let resolved = apply_required_module_package_manifest(slug, spec)?;
            let retained = retained_modules.contains(slug);
            if !retained
                && (resolved.version != spec.version || resolved.depends_on != spec.depends_on)
            {
                return Err(NativePresetPreviewError::PackageChanged(slug.clone()));
            }
            let raw = resolved
                .version
                .as_deref()
                .ok_or_else(|| NativePresetPreviewError::MissingPackageVersion(slug.clone()))?;
            if retained
                && let Some(installed) = spec
                    .version
                    .as_deref()
                    .filter(|installed| *installed != raw)
            {
                return Err(NativePresetPreviewError::RetainedVersionMismatch {
                    slug: slug.clone(),
                    installed: installed.to_owned(),
                    available: raw.to_owned(),
                });
            }
            let version = semver::Version::parse(raw).map_err(|_| {
                NativePresetPreviewError::InvalidPackageVersion {
                    slug: slug.clone(),
                    version: raw.to_owned(),
                }
            })?;
            versions.insert(slug.clone(), version);
            for dependency in &resolved.depends_on {
                if !modules.contains_key(dependency) {
                    return Err(NativePresetPreviewError::PackageChanged(slug.clone()));
                }
                reasons
                    .entry(dependency.clone())
                    .or_default()
                    .insert(ModulePresetReason::Dependency(slug.clone()));
            }
            let requirements = load_package_corequisites(spec)?;
            for co_requisite in requirements.keys() {
                if !modules.contains_key(co_requisite) {
                    return Err(NativePresetPreviewError::PackageChanged(slug.clone()));
                }
                reasons
                    .entry(co_requisite.clone())
                    .or_default()
                    .insert(ModulePresetReason::CoRequisite(slug.clone()));
            }
            corequisites.insert(slug.clone(), requirements);
            package_facts.insert(slug.clone(), resolved);
        }
        policy.validate_version_pins(selection, &versions)?;
        // Check full deployment membership without changing real defaults.
        Self::validate(&candidate)?;
        Self::validate_deployment_selection(&candidate)?;
        let mut deployment_check = candidate.clone();
        deployment_check.settings.default_enabled = modules
            .iter()
            .filter(|(_, spec)| !spec.required)
            .map(|(slug, _)| slug.clone())
            .collect();
        Self::validate_deployment_selection(&deployment_check)?;
        let build_blocker = if retain_installed {
            // Only the shared native membership candidate policy can admit
            // an additive change. Every new member must be covered, not just
            // the preset root; a supported root cannot smuggle an unsupported
            // dependency into the serving deployment.
            let unsupported = added_modules
                .iter()
                .filter(|slug| {
                    !rustok_manifest::native_build::supports_native_membership_candidate(slug)
                        && modules
                            .get(*slug)
                            .is_none_or(|spec| spec.automatic_connector != Some(true))
                })
                .cloned()
                .collect::<Vec<_>>();
            if unsupported.is_empty() {
                Self::validate_candidate_build_selection(&candidate).err()
            } else {
                Some(ManifestError::InvalidBuildSurface(format!(
                    "Native membership candidate support is missing for: {}",
                    unsupported.join(", ")
                )))
            }
        } else {
            Self::validate_candidate_build_selection(&candidate).err()
        };
        // Reuse the platform's recursively canonicalized JSON hashing.
        // Include policy/inventory, actual selected package metadata and
        // co-requisite ranges (not merely their slugs), exact intent, topology,
        // derived features and the current preflight outcome.
        let review_hash = hash_manifest(&(
            policy,
            &catalog,
            selection,
            retain_installed,
            &retained_modules,
            &candidate,
            &package_facts,
            &corequisites,
            &reasons,
            Self::build_execution_plan(&candidate),
            build_blocker.as_ref().map(ToString::to_string),
        ))?;

        Ok(NativePresetPreview {
            modules,
            reasons,
            versions,
            retained_modules,
            added_modules,
            review_hash,
            build_blocker,
        })
    }

    /// Recompute rather than accepting a client-supplied graph. The matching
    /// review is still read-only and can still contain a build blocker.
    /// Execution must repeat validation under the existing owner admission
    /// fences and bind the actual immutable distribution and installer intent.
    pub fn recheck_initial_preset_review(
        template: &ModulesManifest,
        selection: &ModulePresetSelection,
        expected_review_hash: &str,
    ) -> Result<NativePresetPreview, NativePresetPreviewError> {
        let current = Self::preview_initial_presets(template, selection)?;
        if current.review_hash != expected_review_hash {
            return Err(NativePresetPreviewError::StaleReview);
        }
        Ok(current)
    }

    pub(crate) fn preview_install_dependencies(
        manifest: &ModulesManifest,
        slug: &str,
    ) -> Result<ModuleDependencyImpact, ManifestError> {
        let mut impact = ModuleDependencyImpact::default();
        for (name, spec) in builtin_install_specs(manifest, slug)? {
            if name == slug {
                continue;
            }
            if spec.automatic_connector == Some(true) {
                impact.added_connectors.push(name);
            } else {
                impact.missing_dependencies.push(name);
            }
        }
        Ok(impact)
    }

    pub(crate) fn preview_uninstall_dependencies(
        manifest: &ModulesManifest,
        slug: &str,
    ) -> Result<ModuleDependencyImpact, ManifestError> {
        let spec = manifest
            .modules
            .get(slug)
            .ok_or_else(|| ManifestError::ModuleNotInstalled(slug.to_owned()))?;
        if spec.required {
            return Err(ManifestError::RequiredModule(slug.to_owned()));
        }
        let installed = resolve_module_specs(manifest)?;
        let root = installed
            .get(slug)
            .ok_or_else(|| ManifestError::ModuleNotInstalled(slug.to_owned()))?;
        let (removed_connectors, blocking_dependents) =
            uninstall_connector_impact(&installed, slug)?;
        Ok(ModuleDependencyImpact {
            blocking_dependents,
            removed_connectors,
            retained_dependencies: dependency_closure(slug, root, |dependency| {
                Ok(installed
                    .get(dependency)
                    .map(|spec| spec.depends_on.clone())
                    .unwrap_or_default())
            })?
            .into_iter()
            .filter(|dependency| manifest.modules.contains_key(dependency))
            .collect(),
            ..Default::default()
        })
    }
}

/// Select the requested native package, its absent ordinary dependencies and
/// deployment co-requisites from the same package contracts used by admission.
/// Co-requisites expand membership, not dependency or migration ordering.
/// Existing selections are read for their edges but are never replaced.
pub(super) fn builtin_install_specs(
    manifest: &ModulesManifest,
    slug: &str,
) -> Result<BTreeMap<String, ManifestModuleSpec>, ManifestError> {
    if manifest.modules.contains_key(slug) {
        return Err(ManifestError::ModuleAlreadyInstalled(slug.to_owned()));
    }
    let catalog = builtin_module_catalog();
    if catalog
        .get(slug)
        .is_some_and(|spec| spec.automatic_connector == Some(true))
    {
        return Err(ManifestError::AutomaticConnectorManaged(slug.to_owned()));
    }
    builtin_selection_specs(manifest, &catalog, BTreeSet::from([slug.to_owned()]))
}

fn builtin_selection_specs(
    manifest: &ModulesManifest,
    catalog: &HashMap<&str, ManifestModuleSpec>,
    roots: BTreeSet<String>,
) -> Result<BTreeMap<String, ManifestModuleSpec>, ManifestError> {
    let select = |name: &str| {
        let spec = catalog
            .get(name)
            .ok_or_else(|| ManifestError::UnknownModule(name.to_owned()))?;
        let resolved = apply_required_module_package_manifest(name, spec)?;
        let mut selected = spec.clone();
        selected.version = resolved.version;
        selected.depends_on = resolved.depends_on;
        Ok::<_, ManifestError>(selected)
    };
    let installed = resolve_module_specs(manifest)?;
    let mut additions = BTreeMap::<String, ManifestModuleSpec>::new();
    let mut pending = roots;
    let mut checked_corequisites = BTreeSet::new();

    // Walk the ordinary graph for each new root using the existing cycle
    // check. Expand co-requisites separately: a co-requisite may legitimately
    // depend on its consumer (Product and Inventory, for example).
    while let Some(root_slug) = pending.pop_first() {
        if checked_corequisites.contains(&root_slug) {
            continue;
        }
        let root = match installed
            .get(&root_slug)
            .or_else(|| additions.get(&root_slug))
        {
            Some(spec) => spec.clone(),
            None => {
                let spec = select(&root_slug)?;
                additions.insert(root_slug.clone(), spec.clone());
                spec
            }
        };
        let closure = dependency_closure(&root_slug, &root, |dependency| {
            if let Some(spec) = installed
                .get(dependency)
                .or_else(|| additions.get(dependency))
            {
                return Ok(spec.depends_on.clone());
            }
            let spec = select(dependency)?;
            let dependencies = spec.depends_on.clone();
            additions.insert(dependency.to_owned(), spec);
            Ok(dependencies)
        })?;
        for name in std::iter::once(root_slug).chain(closure) {
            if checked_corequisites.insert(name.clone()) {
                let spec = installed
                    .get(&name)
                    .or_else(|| additions.get(&name))
                    .ok_or_else(|| ManifestError::UnknownModule(name.clone()))?;
                pending.extend(load_package_corequisites(spec)?.into_keys());
            }
        }
    }

    let selected = installed.keys().chain(additions.keys()).cloned().collect();
    let rules = connector_rules(catalog.iter().map(|(slug, spec)| (*slug, spec)))?;
    let delta = connector_delta(&rules, &selected)?;
    for slug in delta.add {
        let spec = select(&slug)?;
        let declared = &rules[&slug];
        // Package metadata cannot turn a derived connector into a new root
        // or expand its owner's already reviewed selection.
        if spec.depends_on.iter().collect::<BTreeSet<_>>()
            != declared.iter().collect::<BTreeSet<_>>()
            || !load_package_corequisites(&spec)?.is_empty()
        {
            return Err(ManifestError::InvalidAutomaticConnector(slug));
        }
        additions.insert(slug, spec);
    }
    Ok(additions)
}

fn connector_rules<'a>(
    specs: impl IntoIterator<Item = (&'a str, &'a ManifestModuleSpec)>,
) -> Result<BTreeMap<String, Vec<String>>, ManifestError> {
    let mut rules = BTreeMap::new();
    for (slug, spec) in specs {
        if spec.automatic_connector != Some(true) {
            continue;
        }
        if spec.required
            || spec.source != "path"
            || spec
                .runtime
                .as_deref()
                .is_some_and(|runtime| runtime != "module")
        {
            return Err(ManifestError::InvalidAutomaticConnector(slug.to_owned()));
        }
        rules.insert(slug.to_owned(), spec.depends_on.clone());
    }
    Ok(rules)
}

fn connector_delta(
    rules: &BTreeMap<String, Vec<String>>,
    selected: &BTreeSet<String>,
) -> Result<rustok_manifest::connectors::ConnectorDelta, ManifestError> {
    rustok_manifest::connectors::reconcile(rules, selected)
        .map_err(|error| ManifestError::InvalidBuildSurface(error.to_string()))
}

pub(super) fn uninstall_connector_impact(
    installed: &HashMap<String, ManifestModuleSpec>,
    slug: &str,
) -> Result<(Vec<String>, Vec<String>), ManifestError> {
    let rules = connector_rules(installed.iter().map(|(name, spec)| (name.as_str(), spec)))?;
    if rules.contains_key(slug) {
        return Err(ManifestError::AutomaticConnectorManaged(slug.to_owned()));
    }
    let mut remaining = installed.keys().cloned().collect::<BTreeSet<_>>();
    remaining.remove(slug);
    let connectors = connector_delta(&rules, &remaining)?.remove;
    // A regular dependent of either the owner or a derived connector
    // remains a blocker; do not silently cascade ordinary modules.
    let blockers = std::iter::once(slug)
        .chain(connectors.iter().map(String::as_str))
        .flat_map(|removed| installed_dependents(installed, removed))
        .filter(|dependent| !connectors.contains(dependent) && dependent != slug)
        .collect::<BTreeSet<_>>();
    Ok((
        connectors.into_iter().collect(),
        blockers.into_iter().collect(),
    ))
}

/// Keep the preview and the mutation's mandatory dependency guard identical.
pub(super) fn installed_dependents(
    installed: &HashMap<String, ManifestModuleSpec>,
    slug: &str,
) -> Vec<String> {
    let mut dependents = installed
        .iter()
        .filter(|(candidate, spec)| {
            candidate.as_str() != slug && spec.depends_on.iter().any(|dep| dep == slug)
        })
        .map(|(candidate, _)| candidate.clone())
        .collect::<Vec<_>>();
    dependents.sort();
    dependents
}

fn dependency_closure(
    slug: &str,
    root: &ManifestModuleSpec,
    mut lookup: impl FnMut(&str) -> Result<Vec<String>, ManifestError>,
) -> Result<BTreeSet<String>, ManifestError> {
    let mut visiting = BTreeSet::from([slug.to_owned()]);
    let mut visited = BTreeSet::new();
    // Enter/exit frames avoid recursion and distinguish shared dependencies
    // from a back edge to a package currently on the dependency path.
    let mut pending = root
        .depends_on
        .iter()
        .rev()
        .map(|dependency| (slug.to_owned(), dependency.clone(), false))
        .collect::<Vec<_>>();
    while let Some((parent, dependency, exiting)) = pending.pop() {
        if exiting {
            visiting.remove(&dependency);
            visited.insert(dependency);
            continue;
        }
        if visited.contains(&dependency) {
            continue;
        }
        if !visiting.insert(dependency.clone()) {
            return Err(ManifestError::InvalidModuleDependency {
                slug: parent,
                dependency,
            });
        }
        let children = lookup(&dependency)?;
        pending.push((parent, dependency.clone(), true));
        pending.extend(
            children
                .into_iter()
                .rev()
                .map(|child| (dependency.clone(), child, false)),
        );
    }
    Ok(visited)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[serial_test::serial]
    fn ai_media_fixture_follows_owner_selection_without_reverse_dependencies() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(
            directory.path().join("rustok-module.toml"),
            r#"
[module]
slug = "ai_media_connector"
version = "0.1.0"
ownership = "first_party"
trust_level = "private"
ui_classification = "no_ui"

[crate]
entry_type = "AiMediaConnectorModule"

[dependencies]
ai = { version_req = "*" }
media = { version_req = "*" }
"#,
        )
        .unwrap();
        let mut catalog = builtin_module_catalog();
        catalog.insert(
            "ai_media_connector",
            ManifestModuleSpec {
                crate_name: "rustok-ai-media-connector".into(),
                source: "path".into(),
                path: Some(directory.path().to_string_lossy().into_owned()),
                automatic_connector: Some(true),
                depends_on: vec!["ai".into(), "media".into()],
                ..Default::default()
            },
        );
        let mut target = ModulesManifest::default();
        for owner in ["media", "ai"] {
            let additions =
                builtin_selection_specs(&target, &catalog, BTreeSet::from([owner.into()])).unwrap();
            assert_eq!(additions.contains_key("ai_media_connector"), owner == "ai");
            target.modules.extend(additions);
        }
        let installed = resolve_module_specs(&target).unwrap();
        assert_eq!(
            uninstall_connector_impact(&installed, "ai").unwrap(),
            (
                vec![String::from("ai_media_connector")],
                Vec::<String>::new()
            )
        );
        assert_eq!(
            uninstall_connector_impact(&installed, "media").unwrap(),
            (
                vec![String::from("ai_media_connector")],
                Vec::<String>::new()
            )
        );
        let mut installed = installed;
        installed.insert(
            "ordinary".into(),
            ManifestModuleSpec {
                depends_on: vec!["ai_media_connector".into()],
                ..Default::default()
            },
        );
        assert_eq!(
            uninstall_connector_impact(&installed, "ai").unwrap(),
            (
                vec![String::from("ai_media_connector")],
                vec![String::from("ordinary")]
            )
        );
        assert!(matches!(
            uninstall_connector_impact(&installed, "ai_media_connector"),
            Err(ManifestError::AutomaticConnectorManaged(_))
        ));
    }

    #[test]
    #[serial_test::serial]
    fn initial_preset_preview_resolves_combined_roots_and_dependencies() {
        use rustok_modules::ModulePresetId;

        let template = ManifestManager::load().unwrap();
        let before = serde_json::to_value(&template).unwrap();
        let mut selection = module_preset_catalog().initial_selection();
        selection.presets.clear();
        let ai_only = ManifestManager::preview_initial_presets(&template, &selection).unwrap();
        assert_eq!(ai_only.modules.len(), 13);
        assert!(ai_only.modules.contains_key("ai"));
        selection.include.clear();
        selection.exclude.insert("ai".to_owned());
        let core = ManifestManager::preview_initial_presets(&template, &selection).unwrap();
        assert_eq!(core.modules.len(), 12);
        assert!(core.modules.values().all(|spec| spec.required));

        selection
            .presets
            .extend([ModulePresetId::Commerce, ModulePresetId::Marketplace]);
        let preview = ManifestManager::preview_initial_presets(&template, &selection).unwrap();
        assert_eq!(preview.modules.len(), 36);
        for preset in [ModulePresetId::Commerce, ModulePresetId::Marketplace] {
            assert!(preview.reasons["media"].contains(&ModulePresetReason::Preset(preset)));
        }
        assert!(
            preview.reasons["inventory"]
                .contains(&ModulePresetReason::CoRequisite("product".into()))
        );
        assert!(
            preview.reasons["pricing"].contains(&ModulePresetReason::CoRequisite("product".into()))
        );
        assert!(preview.modules.keys().eq(preview.reasons.keys()));
        assert!(!preview.modules.contains_key("alloy"));
        assert!(!preview.modules.contains_key("iggy_connector"));
        assert!(preview.build_blocker.is_some());
        assert_eq!(serde_json::to_value(&template).unwrap(), before);

        selection.exclude.insert("inventory".to_owned());
        assert!(matches!(
            ManifestManager::preview_initial_presets(&template, &selection),
            Err(NativePresetPreviewError::Selection(
                ModulePresetSelectionError::ExcludedDependency(slug)
            )) if slug == "inventory"
        ));
        assert_eq!(serde_json::to_value(&template).unwrap(), before);
    }

    #[test]
    #[serial_test::serial]
    fn initial_preset_review_binds_intent_versions_and_build_topology() {
        let template = ManifestManager::load().unwrap();
        let mut selection = module_preset_catalog().initial_selection();
        selection.presets.clear();
        let preview = ManifestManager::preview_initial_presets(&template, &selection).unwrap();
        let hash = &preview.review_hash;
        assert_eq!(hash.len(), 64);
        assert!(hash.bytes().all(|byte| byte.is_ascii_hexdigit()));
        let repeated =
            ManifestManager::recheck_initial_preset_review(&template, &selection, hash).unwrap();
        assert_eq!(&repeated.review_hash, hash);
        assert_eq!(
            repeated.build_blocker.is_some(),
            preview.build_blocker.is_some()
        );
        assert!(matches!(
            ManifestManager::recheck_initial_preset_review(&template, &selection, ""),
            Err(NativePresetPreviewError::StaleReview)
        ));

        let mut changed_topology = template.clone();
        changed_topology.build.profile = if template.build.profile == "release" {
            "dev".to_owned()
        } else {
            "release".to_owned()
        };
        assert!(matches!(
            ManifestManager::recheck_initial_preset_review(&changed_topology, &selection, hash),
            Err(NativePresetPreviewError::StaleReview)
        ));

        let version = preview.modules["ai"].version.clone().unwrap();
        selection.version_pins.insert("ai".to_owned(), version);
        let pinned = ManifestManager::preview_initial_presets(&template, &selection).unwrap();
        assert!(pinned.modules.keys().eq(preview.modules.keys()));
        assert_ne!(&pinned.review_hash, hash);
        assert!(matches!(
            ManifestManager::recheck_initial_preset_review(&template, &selection, hash),
            Err(NativePresetPreviewError::StaleReview)
        ));
        selection
            .version_pins
            .insert("ai".to_owned(), "9999.0.0".to_owned());
        assert!(matches!(
            ManifestManager::preview_initial_presets(&template, &selection),
            Err(NativePresetPreviewError::Selection(
                ModulePresetSelectionError::VersionPinMismatch { .. }
            ))
        ));
    }

    #[test]
    #[serial_test::serial]
    fn additive_preview_retains_exact_entries_and_rejects_removal_or_upgrade() {
        use rustok_modules::ModulePresetId;

        let mut active = ManifestManager::load().unwrap();
        active
            .modules
            .retain(|slug, spec| spec.required || matches!(slug.as_str(), "media" | "alloy"));
        active.settings.default_enabled = vec!["media".to_owned()];
        active.modules.get_mut("media").unwrap().version = Some("0.1.0".to_owned());
        let before = serde_json::to_value(&active).unwrap();
        let mut selection = module_preset_catalog().initial_selection();
        selection.presets = BTreeSet::from([ModulePresetId::Blog]);
        selection.include.clear();
        let preview = ManifestManager::preview_additive_presets(&active, &selection).unwrap();
        assert_eq!(preview.retained_modules.len(), active.modules.len());
        assert!(preview.added_modules.contains("blog"));
        assert!(preview.added_modules.contains("comments"));
        assert!(!preview.added_modules.contains("media"));
        assert!(preview.reasons["media"].contains(&ModulePresetReason::Retained));
        assert!(
            preview.reasons["media"].contains(&ModulePresetReason::Preset(ModulePresetId::Blog))
        );
        assert!(preview.modules.contains_key("alloy"));
        assert!(!preview.modules.contains_key("ai"));
        for (slug, spec) in &active.modules {
            assert_eq!(
                serde_json::to_value(&preview.modules[slug]).unwrap(),
                serde_json::to_value(spec).unwrap()
            );
        }
        assert_eq!(serde_json::to_value(&active).unwrap(), before);

        let mut changed_defaults = active.clone();
        changed_defaults.settings.default_enabled.clear();
        let changed =
            ManifestManager::preview_additive_presets(&changed_defaults, &selection).unwrap();
        assert_ne!(changed.review_hash, preview.review_hash);
        selection.exclude.insert("media".to_owned());
        assert!(matches!(
            ManifestManager::preview_additive_presets(&active, &selection),
            Err(NativePresetPreviewError::Selection(ModulePresetSelectionError::RetainedExcluded(slug)))
                if slug == "media"
        ));
        selection.exclude.clear();
        selection
            .version_pins
            .insert("media".to_owned(), "9999.0.0".to_owned());
        assert!(matches!(
            ManifestManager::preview_additive_presets(&active, &selection),
            Err(NativePresetPreviewError::Selection(
                ModulePresetSelectionError::VersionPinMismatch { .. }
            ))
        ));
        selection.version_pins.clear();
        let mut incompatible = active.clone();
        incompatible.modules.get_mut("media").unwrap().version = Some("9999.0.0".to_owned());
        assert!(matches!(
            ManifestManager::preview_additive_presets(&incompatible, &selection),
            Err(NativePresetPreviewError::RetainedVersionMismatch { slug, .. }) if slug == "media"
        ));
        let mut weakened = active.clone();
        weakened.modules.get_mut("auth").unwrap().required = false;
        assert!(matches!(
            ManifestManager::preview_additive_presets(&weakened, &selection),
            Err(NativePresetPreviewError::InvalidRequiredBase(slug)) if slug == "auth"
        ));
        selection.presets.clear();
        let noop = ManifestManager::preview_additive_presets(&active, &selection).unwrap();
        assert!(noop.added_modules.is_empty());
        assert_eq!(noop.modules.len(), active.modules.len());
    }

    #[test]
    #[serial_test::serial]
    fn additive_product_selection_completes_existing_product_corequisites() {
        let mut active = ManifestManager::load().unwrap();
        active
            .modules
            .retain(|slug, spec| spec.required || matches!(slug.as_str(), "product" | "taxonomy"));
        active.settings.default_enabled.clear();
        let mut selection = module_preset_catalog().initial_selection();
        selection.presets.clear();
        selection.include = BTreeSet::from(["product".to_owned()]);
        let preview = ManifestManager::preview_additive_presets(&active, &selection).unwrap();
        for slug in ["inventory", "pricing", "region"] {
            assert!(preview.added_modules.contains(slug), "{slug}");
        }
        assert!(preview.retained_modules.contains("product"));
        assert!(!preview.added_modules.contains("product"));
        let blocker = preview.build_blocker.unwrap().to_string();
        assert!(blocker.contains("Native membership candidate support is missing"));
        for slug in ["inventory", "pricing", "region"] {
            assert!(blocker.contains(slug), "{slug}: {blocker}");
        }
    }

    #[test]
    #[serial_test::serial]
    fn cart_selects_tax_region_and_fulfillment_and_protects_them_from_removal() {
        let mut candidate = ManifestManager::load().unwrap();
        candidate.modules.retain(|_, spec| spec.required);
        candidate.settings.default_enabled.clear();
        let preview = ManifestManager::preview_install_dependencies(&candidate, "cart").unwrap();
        assert_eq!(
            preview.missing_dependencies,
            ["fulfillment", "region", "tax"]
        );
        ManifestManager::install_builtin_module(&mut candidate, "cart", None).unwrap();
        for slug in ["tax", "region", "fulfillment"] {
            assert!(candidate.modules.contains_key(slug));
            assert!(
                candidate
                    .settings
                    .default_enabled
                    .iter()
                    .any(|selected| selected == slug)
            );
            let before = serde_json::to_value(&candidate).unwrap();
            assert!(matches!(
                ManifestManager::uninstall_module(&mut candidate, slug),
                Err(ManifestError::HasDependents { dependents, .. }) if dependents == "cart"
            ));
            assert_eq!(serde_json::to_value(&candidate).unwrap(), before);
        }
        assert!(!candidate.modules["tax"].required);
    }

    #[test]
    #[serial_test::serial]
    fn product_selection_expands_corequisites_without_dependency_cycles() {
        let mut core = ManifestManager::load().unwrap();
        core.modules.retain(|_, spec| spec.required);
        core.settings.default_enabled.clear();
        let before = serde_json::to_value(&core).unwrap();

        for (root, expected) in [
            (
                "product",
                vec!["inventory", "pricing", "region", "taxonomy"],
            ),
            (
                "product_relations",
                vec!["inventory", "pricing", "product", "region", "taxonomy"],
            ),
        ] {
            let preview = ManifestManager::preview_install_dependencies(&core, root).unwrap();
            assert_eq!(preview.missing_dependencies, expected);
            assert_eq!(serde_json::to_value(&core).unwrap(), before);

            let mut candidate = core.clone();
            ManifestManager::install_builtin_module(&mut candidate, root, None).unwrap();
            ManifestManager::validate_deployment_selection(&candidate).unwrap();
            for slug in expected {
                assert!(candidate.modules.contains_key(slug), "{slug}");
            }
            for slug in ["product", "inventory", "pricing"] {
                assert!(
                    candidate
                        .settings
                        .default_enabled
                        .iter()
                        .any(|item| item == slug)
                );
            }
            assert_eq!(candidate.modules["product"].depends_on, ["taxonomy"]);
            assert!(
                candidate.modules["inventory"]
                    .depends_on
                    .contains(&"product".to_owned())
            );
            assert!(
                candidate.modules["pricing"]
                    .depends_on
                    .contains(&"product".to_owned())
            );
            assert!(!candidate.modules.contains_key("ai"));
            assert!(!candidate.modules.contains_key("alloy"));
            assert!(!candidate.modules.contains_key("iggy_connector"));
        }
    }

    #[test]
    #[serial_test::serial]
    fn commerce_and_marketplace_presets_cover_declared_package_closure() {
        use rustok_modules::ModulePresetId;

        let mut core = ManifestManager::load().unwrap();
        core.modules.retain(|_, spec| spec.required);
        core.settings.default_enabled.clear();
        let catalog = rustok_modules::module_preset_catalog();
        let build_candidate = |id| {
            let preset = catalog
                .presets
                .iter()
                .find(|preset| preset.id == id)
                .unwrap();
            let mut candidate = core.clone();
            for &root in preset.roots {
                if !candidate.modules.contains_key(root) {
                    let additions = builtin_install_specs(&candidate, root).unwrap();
                    candidate.modules.extend(additions);
                }
            }
            // Exercise the existing owner package/version and deployment
            // co-requisite admission paths, without publishing any selection.
            candidate.settings.default_enabled = candidate
                .modules
                .iter()
                .filter(|(_, spec)| !spec.required)
                .map(|(slug, _)| slug.clone())
                .collect();
            ManifestManager::validate(&candidate).unwrap();
            ManifestManager::validate_deployment_selection(&candidate).unwrap();
            candidate
        };
        let store = build_candidate(ModulePresetId::Commerce);
        let market = build_candidate(ModulePresetId::Marketplace);
        for slug in [
            "commerce",
            "cart",
            "tax",
            "customer",
            "product",
            "region",
            "pricing",
            "inventory",
            "order",
            "payment",
            "fulfillment",
            "taxonomy",
            "media",
            "brand",
            "product_relations",
            "product_bundles",
        ] {
            assert!(store.modules.contains_key(slug), "{slug}");
            assert!(market.modules.contains_key(slug), "{slug}");
        }
        for slug in [
            "marketplace",
            "marketplace_seller",
            "marketplace_listing",
            "marketplace_allocation",
            "marketplace_commission",
            "marketplace_balance",
            "marketplace_payout",
            "accounting",
        ] {
            assert!(!store.modules.contains_key(slug), "{slug}");
            assert!(market.modules.contains_key(slug), "{slug}");
        }
        assert!(
            store
                .modules
                .keys()
                .all(|slug| market.modules.contains_key(slug))
        );
        for slug in ["ai", "alloy", "iggy_connector"] {
            assert!(!store.modules.contains_key(slug), "{slug}");
            assert!(!market.modules.contains_key(slug), "{slug}");
        }
        assert_eq!(core.modules.len(), 12);
    }

    #[test]
    #[serial_test::serial]
    fn forum_install_selects_all_missing_packages_and_preserves_existing_selection() {
        let mut manifest = ManifestManager::load().unwrap();
        manifest.modules.retain(|slug, _| slug == "events");
        manifest.settings.default_enabled.clear();
        ManifestManager::validate(&manifest).unwrap();
        let events = serde_json::to_value(&manifest.modules["events"]).unwrap();

        let preview = ManifestManager::preview_install_dependencies(&manifest, "forum").unwrap();
        assert_eq!(
            preview.missing_dependencies,
            ["content", "media", "taxonomy"]
        );
        let diff = ManifestManager::install_builtin_module(
            &mut manifest,
            "forum",
            Some("0.1.0".to_owned()),
        )
        .unwrap();
        let added = diff
            .changes
            .iter()
            .map(|change| change.trim_start_matches('+').split('@').next().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(added, ["content", "forum", "media", "taxonomy"]);
        assert_eq!(
            serde_json::to_value(&manifest.modules["events"]).unwrap(),
            events
        );
        assert_eq!(
            manifest.modules["forum"].depends_on,
            ["content", "events", "media", "taxonomy"]
        );
        assert!(
            !manifest
                .settings
                .default_enabled
                .iter()
                .any(|slug| slug == "forum")
        );
        let plan = ManifestManager::build_execution_plan(&manifest);
        for feature in ["mod-content", "mod-forum", "mod-media", "mod-taxonomy"] {
            assert!(
                plan.cargo_features
                    .iter()
                    .any(|selected| selected == feature)
            );
        }
        assert!(
            plan.admin_build
                .unwrap()
                .cargo_features
                .iter()
                .any(|feature| feature == "ui-forum")
        );
        assert!(
            plan.storefront_build
                .unwrap()
                .cargo_features
                .iter()
                .any(|feature| feature == "ui-forum")
        );
    }

    #[test]
    #[serial_test::serial]
    fn unresolved_or_cyclic_install_dependencies_never_publish_partial_selection() {
        for dependency in ["missing-test-provider", "forum"] {
            let mut manifest = ManifestManager::load().unwrap();
            manifest
                .modules
                .retain(|slug, _| slug == "events" || slug == "content");
            manifest.settings.default_enabled.clear();
            manifest.modules.get_mut("content").unwrap().depends_on = vec![dependency.to_owned()];
            let before = serde_json::to_value(&manifest).unwrap();
            let preview = ManifestManager::preview_install_dependencies(&manifest, "forum");
            let install = ManifestManager::install_builtin_module(&mut manifest, "forum", None);
            if dependency == "forum" {
                assert!(matches!(
                    preview,
                    Err(ManifestError::InvalidModuleDependency { .. })
                ));
                assert!(matches!(
                    install,
                    Err(ManifestError::InvalidModuleDependency { .. })
                ));
            } else {
                assert!(
                    matches!(preview, Err(ManifestError::UnknownModule(slug)) if slug == dependency)
                );
                assert!(
                    matches!(install, Err(ManifestError::UnknownModule(slug)) if slug == dependency)
                );
            }
            assert_eq!(serde_json::to_value(&manifest).unwrap(), before);
        }
    }

    #[test]
    #[serial_test::serial]
    fn install_reports_transitive_missing_dependencies_without_duplicates() {
        let mut manifest = ManifestManager::load().unwrap();
        for slug in ["product", "product_relations", "taxonomy"] {
            manifest.modules.remove(slug);
        }
        let preview =
            ManifestManager::preview_install_dependencies(&manifest, "product_relations").unwrap();
        assert_eq!(preview.missing_dependencies, ["product", "taxonomy"]);
        assert!(preview.blocking_dependents.is_empty());
    }

    #[test]
    #[serial_test::serial]
    fn docs_reports_missing_flex_and_uninstall_does_not_remove_flex() {
        let manifest = ManifestManager::load().unwrap();
        let docs = ManifestManager::preview_uninstall_dependencies(&manifest, "docs").unwrap();
        assert_eq!(docs.retained_dependencies, ["flex"]);
        let flex = ManifestManager::preview_uninstall_dependencies(&manifest, "flex").unwrap();
        assert_eq!(flex.blocking_dependents, ["docs"]);
        let mut without = manifest.clone();
        without.modules.remove("docs");
        without.modules.remove("flex");
        let preview = ManifestManager::preview_install_dependencies(&without, "docs").unwrap();
        assert_eq!(preview.missing_dependencies, ["flex"]);
    }

    #[test]
    #[serial_test::serial]
    fn removing_blog_retains_taxonomy_and_removing_taxonomy_reports_consumers() {
        let manifest = ManifestManager::load().unwrap();
        let blog = ManifestManager::preview_uninstall_dependencies(&manifest, "blog").unwrap();
        assert!(blog.blocking_dependents.is_empty());
        assert_eq!(
            blog.retained_dependencies,
            ["channel", "content", "events", "taxonomy"]
        );
        let taxonomy =
            ManifestManager::preview_uninstall_dependencies(&manifest, "taxonomy").unwrap();
        assert_eq!(
            taxonomy.blocking_dependents,
            ["blog", "forum", "product", "profiles"]
        );
        let mut same_manifest = manifest.clone();
        let error = ManifestManager::uninstall_module(&mut same_manifest, "taxonomy").unwrap_err();
        assert!(
            matches!(error, ManifestError::HasDependents { dependents, .. } if dependents == taxonomy.blocking_dependents.join(", "))
        );
        assert!(same_manifest.modules.contains_key("taxonomy"));
    }
}
