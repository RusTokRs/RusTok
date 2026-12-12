//! Functional selection policy. This is not a dependency resolver, an
//! installation receipt, or authority to enable a module.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

const SEPARATE_INSTALL_MODULES: &[&str] = &["iggy_connector"];

/// Stable, language-neutral identifiers. Clients localize these identifiers;
/// they never own a copy of the root membership.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModulePresetId {
    Website,
    Blog,
    Commerce,
    Marketplace,
    Community,
    Crm,
    Communications,
    Finance,
    Automation,
    Documents,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ModulePreset {
    pub id: ModulePresetId,
    /// English fallback display name; not an identity or localized catalog.
    pub label: &'static str,
    /// Only requested roots, never a hand-maintained dependency closure.
    pub roots: &'static [&'static str],
    pub default_selected: bool,
}

/// An independently selectable optional module. Advanced placement is
/// presentation metadata, not a third module kind or lifecycle scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ModulePresetOption {
    pub slug: &'static str,
    pub default_selected: bool,
    pub advanced: bool,
}

/// Read-only first-run selection policy. Required module membership is supplied
/// by the canonical module catalog, not by this policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ModulePresetCatalog {
    pub presets: &'static [ModulePreset],
    pub options: &'static [ModulePresetOption],
}

/// The single first-party functional preset catalog. Media is a selected root
/// for each functional set, not a mandatory kernel member or an assertion that
/// every domain implements asset ports. Defaults apply only to a new selection,
/// never to existing installations or explicit exclusions.
pub const fn module_preset_catalog() -> ModulePresetCatalog {
    ModulePresetCatalog {
        presets: &[
            ModulePreset {
                id: ModulePresetId::Website,
                label: "Website and CMS",
                roots: &[
                    "pages",
                    "page_builder",
                    "media",
                    "navigation",
                    "seo",
                    "forms",
                    "taxonomy",
                ],
                default_selected: true,
            },
            ModulePreset {
                id: ModulePresetId::Blog,
                label: "Blog",
                roots: &["blog", "comments", "media"],
                default_selected: false,
            },
            ModulePreset {
                id: ModulePresetId::Commerce,
                label: "Online store",
                roots: &[
                    "commerce",
                    "brand",
                    "product_relations",
                    "product_bundles",
                    "media",
                ],
                default_selected: false,
            },
            ModulePreset {
                id: ModulePresetId::Marketplace,
                label: "Marketplace",
                roots: &[
                    "commerce",
                    "brand",
                    "product_relations",
                    "product_bundles",
                    "media",
                    "marketplace",
                ],
                default_selected: false,
            },
            ModulePreset {
                id: ModulePresetId::Community,
                label: "Forum and community",
                roots: &[
                    "forum",
                    "profiles",
                    "groups",
                    "reactions",
                    "notifications",
                    "comments",
                    "moderation",
                    "media",
                ],
                default_selected: false,
            },
            ModulePreset {
                id: ModulePresetId::Crm,
                label: "CRM",
                roots: &["party", "customer", "deal", "tasks", "calendar", "media"],
                default_selected: false,
            },
            ModulePreset {
                id: ModulePresetId::Communications,
                label: "Communications",
                roots: &["messenger", "calls", "newsletter", "notifications", "media"],
                default_selected: false,
            },
            ModulePreset {
                id: ModulePresetId::Finance,
                label: "Finance",
                roots: &["billing", "accounting", "finance", "media"],
                default_selected: false,
            },
            ModulePreset {
                id: ModulePresetId::Automation,
                label: "Automation and low-code",
                roots: &["workflow", "flex", "media"],
                default_selected: false,
            },
            ModulePreset {
                id: ModulePresetId::Documents,
                label: "Documents and knowledge base",
                roots: &["docs", "media"],
                default_selected: false,
            },
        ],
        options: &[
            ModulePresetOption {
                slug: "ai",
                default_selected: true,
                advanced: false,
            },
            ModulePresetOption {
                slug: "alloy",
                default_selected: false,
                advanced: true,
            },
        ],
    }
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum ModulePresetCatalogError {
    #[error("module catalog contains duplicate slug '{0}'")]
    DuplicateModule(String),
    #[error("preset '{0:?}' is declared more than once")]
    DuplicatePreset(ModulePresetId),
    #[error("preset '{0:?}' has no roots")]
    EmptyPreset(ModulePresetId),
    #[error("preset '{preset:?}' repeats root '{slug}'")]
    DuplicateRoot {
        preset: ModulePresetId,
        slug: String,
    },
    #[error("optional choice '{0}' is declared more than once")]
    DuplicateOption(String),
    #[error("preset '{preset:?}' must not select independent option '{slug}'")]
    IndependentOptionInPreset {
        preset: ModulePresetId,
        slug: String,
    },
    #[error("preset catalog references unknown module '{0}'")]
    UnknownModule(String),
    #[error("preset catalog must not select mandatory module '{0}'")]
    RequiredModule(String),
}

/// Reviewed checkbox intent, not installed state. Use the catalog's initial
/// selection for first-run defaults; resolving an explicit selection never
/// reapplies defaults. Exclusions override preset roots, but not Core or
/// dependencies required by the final graph.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ModulePresetSelection {
    pub presets: BTreeSet<ModulePresetId>,
    pub include: BTreeSet<String>,
    pub exclude: BTreeSet<String>,
    /// Exact version constraints for selected modules, including dependencies.
    /// A pin never adds a root or changes the actual available package version.
    #[serde(default)]
    pub version_pins: BTreeMap<String, String>,
}

/// Direct reasons for inclusion. Dependency and co-requisite reasons are
/// supplied by the existing graph resolver, not inferred from preset labels.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModulePresetReason {
    Required,
    Retained,
    Preset(ModulePresetId),
    Explicit,
    Dependency(String),
    CoRequisite(String),
    AutomaticConnector(Vec<String>),
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum ModulePresetSelectionError {
    #[error(transparent)]
    Catalog(#[from] ModulePresetCatalogError),
    #[error("unknown selected preset '{0:?}'")]
    UnknownPreset(ModulePresetId),
    #[error("unknown selected module '{0}'")]
    UnknownModule(String),
    #[error("required module '{0}' cannot be excluded")]
    RequiredExcluded(String),
    #[error("module '{0}' is both explicitly included and excluded")]
    ContradictorySelection(String),
    #[error("excluded module '{0}' is required by the selected composition")]
    ExcludedDependency(String),
    #[error("installed module '{0}' cannot be excluded by an additive preset selection")]
    RetainedExcluded(String),
    #[error("advanced infrastructure module '{0}' requires explicit opt-in")]
    AdvancedOptInRequired(String),
    #[error("module '{0}' must be installed separately after Core setup")]
    SeparateInstallationRequired(String),
    #[error("version pin references unselected module '{0}'")]
    UnselectedVersionPin(String),
    #[error("invalid exact version pin '{version}' for module '{slug}'")]
    InvalidVersionPin { slug: String, version: String },
    #[error(
        "module '{slug}' is pinned to '{requested}', but the available version is '{available}'"
    )]
    VersionPinMismatch {
        slug: String,
        requested: String,
        available: String,
    },
}

impl ModulePresetCatalog {
    /// Editable first-run defaults. Removing a checkbox here is intentional;
    /// root resolution does not silently select it again.
    pub fn initial_selection(&self) -> ModulePresetSelection {
        ModulePresetSelection {
            presets: self
                .presets
                .iter()
                .filter(|preset| preset.default_selected)
                .map(|preset| preset.id)
                .collect(),
            include: self
                .options
                .iter()
                .filter(|option| option.default_selected)
                .map(|option| option.slug.to_owned())
                .collect(),
            exclude: BTreeSet::new(),
            version_pins: BTreeMap::new(),
        }
    }

    /// Resolve the union of mandatory, preset and explicit roots against
    /// trusted catalog membership. Only root intent is resolved here; actual
    /// dependency closure and version validation belong to the manifest owner.
    pub fn select_roots<'a>(
        &self,
        selection: &ModulePresetSelection,
        modules: impl IntoIterator<Item = (&'a str, bool)>,
    ) -> Result<BTreeMap<String, BTreeSet<ModulePresetReason>>, ModulePresetSelectionError> {
        let facts: Vec<_> = modules.into_iter().collect();
        self.validate_against(facts.iter().copied())?;
        let known: BTreeMap<_, _> = facts.into_iter().collect();

        for slug in selection
            .include
            .union(&selection.exclude)
            .chain(selection.version_pins.keys())
        {
            if !known.contains_key(slug.as_str()) {
                return Err(ModulePresetSelectionError::UnknownModule(slug.clone()));
            }
        }
        for slug in selection
            .include
            .iter()
            .chain(selection.version_pins.keys())
        {
            if SEPARATE_INSTALL_MODULES.contains(&slug.as_str()) {
                return Err(ModulePresetSelectionError::SeparateInstallationRequired(
                    slug.clone(),
                ));
            }
        }
        for slug in &selection.exclude {
            if known.get(slug.as_str()) == Some(&true) {
                return Err(ModulePresetSelectionError::RequiredExcluded(slug.clone()));
            }
            if selection.include.contains(slug) {
                return Err(ModulePresetSelectionError::ContradictorySelection(
                    slug.clone(),
                ));
            }
        }

        let mut roots = BTreeMap::<String, BTreeSet<ModulePresetReason>>::new();
        for (slug, required) in known {
            if required {
                roots
                    .entry(slug.to_owned())
                    .or_default()
                    .insert(ModulePresetReason::Required);
            }
        }
        for id in &selection.presets {
            let preset = self
                .presets
                .iter()
                .find(|preset| preset.id == *id)
                .ok_or(ModulePresetSelectionError::UnknownPreset(*id))?;
            for &slug in preset.roots {
                if !selection.exclude.contains(slug) {
                    roots
                        .entry(slug.to_owned())
                        .or_default()
                        .insert(ModulePresetReason::Preset(*id));
                }
            }
        }
        for slug in &selection.include {
            roots
                .entry(slug.clone())
                .or_default()
                .insert(ModulePresetReason::Explicit);
        }
        Ok(roots)
    }

    /// Apply selection policy to the actual resolved membership. The graph
    /// resolver must still prove closure, version compatibility and build
    /// eligibility. This check is not an installation or activation authority.
    pub fn validate_resolved_selection<'a>(
        &self,
        selection: &ModulePresetSelection,
        resolved: impl IntoIterator<Item = &'a str>,
    ) -> Result<(), ModulePresetSelectionError> {
        for slug in resolved {
            if SEPARATE_INSTALL_MODULES.contains(&slug) {
                return Err(ModulePresetSelectionError::SeparateInstallationRequired(
                    slug.to_owned(),
                ));
            }
            if selection.exclude.contains(slug) {
                return Err(ModulePresetSelectionError::ExcludedDependency(
                    slug.to_owned(),
                ));
            }
            if self
                .options
                .iter()
                .any(|option| option.slug == slug && option.advanced)
                && !selection.include.contains(slug)
            {
                return Err(ModulePresetSelectionError::AdvancedOptInRequired(
                    slug.to_owned(),
                ));
            }
        }
        Ok(())
    }

    /// Retained advanced options require no new opt-in. Exclusions cannot
    /// request removal of installed membership.
    pub fn validate_additive_selection<'a>(
        &self,
        selection: &ModulePresetSelection,
        retained: &BTreeSet<String>,
        additions: impl IntoIterator<Item = &'a str>,
    ) -> Result<(), ModulePresetSelectionError> {
        if let Some(slug) = selection.exclude.intersection(retained).next() {
            return Err(ModulePresetSelectionError::RetainedExcluded(slug.clone()));
        }
        self.validate_resolved_selection(selection, additions)
    }

    /// Check exact pins against the actual selected versions, never by
    /// relabeling packages or treating a pin as a selection root.
    pub fn validate_version_pins(
        &self,
        selection: &ModulePresetSelection,
        versions: &BTreeMap<String, semver::Version>,
    ) -> Result<(), ModulePresetSelectionError> {
        for (slug, raw) in &selection.version_pins {
            let requested = semver::Version::parse(raw).map_err(|_| {
                ModulePresetSelectionError::InvalidVersionPin {
                    slug: slug.clone(),
                    version: raw.clone(),
                }
            })?;
            let available = versions
                .get(slug)
                .ok_or_else(|| ModulePresetSelectionError::UnselectedVersionPin(slug.clone()))?;
            if &requested != available {
                return Err(ModulePresetSelectionError::VersionPinMismatch {
                    slug: slug.clone(),
                    requested: requested.to_string(),
                    available: available.to_string(),
                });
            }
        }
        Ok(())
    }

    /// Check preset roots and independent choices against the complete,
    /// trusted selectable module catalog. The bool is the canonical
    /// deployment membership requirement, not the current runtime kind.
    ///
    /// An installed-only composition is not a complete selectable catalog.
    /// This check does not authorize or resolve dependencies, validate native
    /// feature availability, or change any installed/active module state.
    pub fn validate_against<'a>(
        &self,
        modules: impl IntoIterator<Item = (&'a str, bool)>,
    ) -> Result<(), ModulePresetCatalogError> {
        let mut known = BTreeMap::new();
        for (slug, required) in modules {
            if known.insert(slug, required).is_some() {
                return Err(ModulePresetCatalogError::DuplicateModule(slug.to_owned()));
            }
        }
        let require_optional = |slug: &str| match known.get(slug) {
            None => Err(ModulePresetCatalogError::UnknownModule(slug.to_owned())),
            Some(true) => Err(ModulePresetCatalogError::RequiredModule(slug.to_owned())),
            Some(false) => Ok(()),
        };

        let mut options = BTreeSet::new();
        for option in self.options {
            if !options.insert(option.slug) {
                return Err(ModulePresetCatalogError::DuplicateOption(
                    option.slug.to_owned(),
                ));
            }
            require_optional(option.slug)?;
        }

        let mut ids = BTreeSet::new();
        for preset in self.presets {
            if !ids.insert(preset.id) {
                return Err(ModulePresetCatalogError::DuplicatePreset(preset.id));
            }
            if preset.roots.is_empty() {
                return Err(ModulePresetCatalogError::EmptyPreset(preset.id));
            }
            let mut roots = BTreeSet::new();
            for &slug in preset.roots {
                if !roots.insert(slug) {
                    return Err(ModulePresetCatalogError::DuplicateRoot {
                        preset: preset.id,
                        slug: slug.to_owned(),
                    });
                }
                if options.contains(slug) {
                    return Err(ModulePresetCatalogError::IndependentOptionInPreset {
                        preset: preset.id,
                        slug: slug.to_owned(),
                    });
                }
                require_optional(slug)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use toml::Value;

    fn manifest_modules(content: &str) -> toml::Table {
        let mut manifest: toml::Table = toml::from_str(content).unwrap();
        manifest
            .remove("modules")
            .unwrap()
            .as_table()
            .unwrap()
            .clone()
    }

    fn required(spec: &Value) -> bool {
        spec.get("required")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    #[test]
    fn catalog_matches_workspace_manifest_and_package_slugs() {
        let modules = manifest_modules(include_str!("../../../../modules.toml"));
        let catalog = module_preset_catalog();
        catalog
            .validate_against(
                modules
                    .iter()
                    .map(|(slug, spec)| (slug.as_str(), required(spec))),
            )
            .unwrap();

        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let roots: BTreeSet<_> = catalog
            .presets
            .iter()
            .flat_map(|preset| preset.roots.iter().copied())
            .chain(catalog.options.iter().map(|option| option.slug))
            .collect();
        for slug in roots {
            let path = modules[slug].get("path").unwrap().as_str().unwrap();
            let package_path = workspace.join(path).join("rustok-module.toml");
            let package: Value =
                toml::from_str(&std::fs::read_to_string(package_path).unwrap()).unwrap();
            assert_eq!(package["module"]["slug"].as_str(), Some(slug));
        }
    }

    #[test]
    fn functional_presets_include_media_and_marketplace_includes_store_roots() {
        let catalog = module_preset_catalog();
        for preset in catalog.presets {
            assert!(preset.roots.contains(&"media"), "{:?}", preset.id);
        }
        let store = catalog
            .presets
            .iter()
            .find(|preset| preset.id == ModulePresetId::Commerce)
            .unwrap();
        let marketplace = catalog
            .presets
            .iter()
            .find(|preset| preset.id == ModulePresetId::Marketplace)
            .unwrap();
        for &root in store.roots {
            assert!(marketplace.roots.contains(&root), "{root}");
        }
        assert!(marketplace.roots.contains(&"marketplace"));
    }

    #[test]
    fn shipped_profiles_keep_canonical_dependency_edges() {
        let canonical = manifest_modules(include_str!("../../../../modules.toml"));
        for (profile, content) in [
            ("example", include_str!("../../../../modules.toml.example")),
            (
                "runtime-local",
                include_str!("../../../../modules.runtime-local.toml"),
            ),
            (
                "browser-smoke",
                include_str!("../../../../modules.browser-smoke.toml"),
            ),
        ] {
            for (slug, spec) in manifest_modules(content) {
                let owner = canonical
                    .get(&slug)
                    .unwrap_or_else(|| panic!("{profile}: unknown shipped module {slug}"));
                assert_eq!(
                    spec.get("depends_on"),
                    owner.get("depends_on"),
                    "{profile}: {slug} dependency drift"
                );
                assert_eq!(
                    required(&spec),
                    required(owner),
                    "{profile}: {slug} required drift"
                );
            }
        }
    }

    #[test]
    fn shipped_manifests_preserve_exact_core_membership() {
        // Regression fixture for the accepted twelve-module kernel. Production
        // membership remains sourced from the authoritative manifest/catalog.
        let expected = BTreeSet::from([
            "modules",
            "auth",
            "rbac",
            "tenant",
            "cache",
            "channel",
            "email",
            "index",
            "search",
            "outbox",
            "events",
            "translation",
        ]);
        for content in [
            include_str!("../../../../modules.toml"),
            include_str!("../../../../modules.toml.example"),
            include_str!("../../../../modules.runtime-local.toml"),
            include_str!("../../../../modules.browser-smoke.toml"),
            include_str!("../../../../modules.digital-keys.toml"),
            include_str!("../../../../modules.digital-keys-digiseller.toml"),
        ] {
            let modules = manifest_modules(content);
            assert!(!modules.contains_key("iggy_connector"));
            let actual: BTreeSet<_> = modules
                .iter()
                .filter(|(_, spec)| required(spec))
                .map(|(slug, _)| slug.as_str())
                .collect();
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn defaults_and_independent_choices_are_explicit() {
        let catalog = module_preset_catalog();
        assert_eq!(catalog.presets.len(), 10);
        assert_eq!(
            catalog
                .presets
                .iter()
                .filter(|preset| preset.default_selected)
                .map(|preset| preset.id)
                .collect::<Vec<_>>(),
            vec![ModulePresetId::Website]
        );
        assert_eq!(
            catalog
                .options
                .iter()
                .map(|option| (option.slug, option.default_selected, option.advanced))
                .collect::<Vec<_>>(),
            vec![("ai", true, false), ("alloy", false, true)]
        );
        assert_eq!(serde_json::to_value(ModulePresetId::Crm).unwrap(), "crm");
        assert_eq!(
            serde_json::from_str::<ModulePresetId>(r#""crm""#).unwrap(),
            ModulePresetId::Crm
        );
        assert!(serde_json::from_str::<ModulePresetId>(r#""unknown""#).is_err());
        assert_eq!(
            catalog
                .presets
                .iter()
                .find(|preset| preset.id == ModulePresetId::Automation)
                .unwrap()
                .roots,
            &["workflow", "flex", "media"]
        );
    }

    #[test]
    fn explicit_selection_preserves_all_root_reasons_and_core() {
        let modules = manifest_modules(include_str!("../../../../modules.toml"));
        let facts = || {
            modules
                .iter()
                .map(|(slug, spec)| (slug.as_str(), required(spec)))
        };
        let catalog = module_preset_catalog();
        let mut selection = catalog.initial_selection();
        assert_eq!(selection.presets, BTreeSet::from([ModulePresetId::Website]));
        assert_eq!(selection.include, BTreeSet::from(["ai".to_owned()]));
        selection
            .presets
            .extend([ModulePresetId::Blog, ModulePresetId::Community]);
        selection.include.insert("media".to_owned());
        selection.exclude.insert("seo".to_owned());

        let roots = catalog.select_roots(&selection, facts()).unwrap();
        assert_eq!(
            roots["media"],
            BTreeSet::from([
                ModulePresetReason::Preset(ModulePresetId::Website),
                ModulePresetReason::Preset(ModulePresetId::Blog),
                ModulePresetReason::Preset(ModulePresetId::Community),
                ModulePresetReason::Explicit,
            ])
        );
        assert_eq!(
            roots["auth"],
            BTreeSet::from([ModulePresetReason::Required])
        );
        assert!(!roots.contains_key("seo"));
        assert!(!roots.contains_key("alloy"));
        assert!(!roots.contains_key("iggy_connector"));

        selection.presets.clear();
        assert_eq!(catalog.select_roots(&selection, facts()).unwrap().len(), 14);
        selection.include.clear();
        selection.exclude.insert("ai".to_owned());
        assert_eq!(catalog.select_roots(&selection, facts()).unwrap().len(), 12);
    }

    #[test]
    fn selection_policy_rejects_exclusions_and_implicit_advanced_infrastructure() {
        let modules = manifest_modules(include_str!("../../../../modules.toml"));
        let facts = || {
            modules
                .iter()
                .map(|(slug, spec)| (slug.as_str(), required(spec)))
        };
        let catalog = module_preset_catalog();
        let mut selection = catalog.initial_selection();
        selection.exclude.insert("auth".to_owned());
        assert_eq!(
            catalog.select_roots(&selection, facts()),
            Err(ModulePresetSelectionError::RequiredExcluded("auth".into()))
        );
        selection.exclude.clear();
        selection.exclude.insert("unknown".to_owned());
        assert_eq!(
            catalog.select_roots(&selection, facts()),
            Err(ModulePresetSelectionError::UnknownModule("unknown".into()))
        );
        selection.exclude.clear();
        selection.exclude.insert("ai".to_owned());
        assert_eq!(
            catalog.select_roots(&selection, facts()),
            Err(ModulePresetSelectionError::ContradictorySelection(
                "ai".into()
            ))
        );
        selection.include.clear();
        assert_eq!(
            catalog.validate_resolved_selection(&selection, ["ai"]),
            Err(ModulePresetSelectionError::ExcludedDependency("ai".into()))
        );
        assert_eq!(
            catalog.validate_resolved_selection(&selection, ["alloy"]),
            Err(ModulePresetSelectionError::AdvancedOptInRequired(
                "alloy".into()
            ))
        );
        selection.include.insert("alloy".into());
        assert_eq!(
            catalog.validate_resolved_selection(&selection, ["alloy"]),
            Ok(())
        );
    }

    #[test]
    fn iggy_never_enters_a_preset_but_remains_when_already_installed() {
        let modules = manifest_modules(include_str!("../../../../modules.toml"));
        let facts = || {
            modules
                .iter()
                .map(|(slug, spec)| (slug.as_str(), required(spec)))
                .chain([("iggy_connector", false)])
        };
        let catalog = module_preset_catalog();
        let mut selection = catalog.initial_selection();
        let denied =
            ModulePresetSelectionError::SeparateInstallationRequired("iggy_connector".into());
        selection.include.insert("iggy_connector".into());
        assert_eq!(
            catalog.select_roots(&selection, facts()),
            Err(denied.clone())
        );
        selection.include.clear();
        selection
            .version_pins
            .insert("iggy_connector".into(), "0.1.0".into());
        assert_eq!(
            catalog.select_roots(&selection, facts()),
            Err(denied.clone())
        );
        selection.version_pins.clear();
        assert_eq!(
            catalog.validate_resolved_selection(&selection, ["iggy_connector"]),
            Err(denied)
        );
        let installed = BTreeSet::from(["iggy_connector".to_owned()]);
        assert_eq!(
            catalog.validate_additive_selection(&selection, &installed, ["blog"]),
            Ok(())
        );
    }

    #[test]
    fn additive_policy_distinguishes_retained_and_new_membership() {
        let catalog = module_preset_catalog();
        let mut selection = catalog.initial_selection();
        selection.include.clear();
        let retained = BTreeSet::from(["alloy".to_owned(), "media".to_owned()]);
        assert_eq!(
            catalog.validate_additive_selection(&selection, &retained, ["blog"]),
            Ok(())
        );
        assert_eq!(
            catalog.validate_additive_selection(&selection, &retained, ["iggy_connector"]),
            Err(ModulePresetSelectionError::SeparateInstallationRequired(
                "iggy_connector".into()
            ))
        );
        selection.exclude.insert("media".to_owned());
        assert_eq!(
            catalog.validate_additive_selection(&selection, &retained, ["blog"]),
            Err(ModulePresetSelectionError::RetainedExcluded("media".into()))
        );
    }

    #[test]
    fn exact_pins_do_not_select_or_relabel_modules() {
        let catalog = module_preset_catalog();
        let mut selection = catalog.initial_selection();
        let versions = BTreeMap::from([("ai".to_owned(), semver::Version::new(0, 1, 0))]);
        selection
            .version_pins
            .insert("ai".to_owned(), "0.1.0".to_owned());
        assert_eq!(catalog.validate_version_pins(&selection, &versions), Ok(()));
        selection
            .version_pins
            .insert("ai".to_owned(), "^0.1".to_owned());
        assert!(matches!(
            catalog.validate_version_pins(&selection, &versions),
            Err(ModulePresetSelectionError::InvalidVersionPin { .. })
        ));
        selection
            .version_pins
            .insert("ai".to_owned(), "0.2.0".to_owned());
        assert_eq!(
            catalog.validate_version_pins(&selection, &versions),
            Err(ModulePresetSelectionError::VersionPinMismatch {
                slug: "ai".into(),
                requested: "0.2.0".into(),
                available: "0.1.0".into(),
            })
        );
        selection.version_pins.clear();
        selection
            .version_pins
            .insert("alloy".to_owned(), "0.1.0".to_owned());
        assert_eq!(
            catalog.validate_version_pins(&selection, &versions),
            Err(ModulePresetSelectionError::UnselectedVersionPin(
                "alloy".into()
            ))
        );
    }

    const fn fixture(roots: &'static [&'static str]) -> ModulePreset {
        ModulePreset {
            id: ModulePresetId::Blog,
            label: "Test",
            roots,
            default_selected: false,
        }
    }

    #[test]
    fn invalid_roots_and_independent_options_are_rejected() {
        let known = [("blog", false), ("auth", true), ("ai", false)];
        const OPTIONS: &[ModulePresetOption] = &[ModulePresetOption {
            slug: "ai",
            default_selected: true,
            advanced: false,
        }];
        const UNKNOWN: ModulePresetCatalog = ModulePresetCatalog {
            presets: &[fixture(&["unknown"])],
            options: OPTIONS,
        };
        assert_eq!(
            UNKNOWN.validate_against(known),
            Err(ModulePresetCatalogError::UnknownModule("unknown".into()))
        );
        const DUPLICATE: ModulePresetCatalog = ModulePresetCatalog {
            presets: &[fixture(&["blog", "blog"])],
            options: OPTIONS,
        };
        assert_eq!(
            DUPLICATE.validate_against(known),
            Err(ModulePresetCatalogError::DuplicateRoot {
                preset: ModulePresetId::Blog,
                slug: "blog".into(),
            })
        );
        const REQUIRED: ModulePresetCatalog = ModulePresetCatalog {
            presets: &[fixture(&["auth"])],
            options: OPTIONS,
        };
        assert_eq!(
            REQUIRED.validate_against(known),
            Err(ModulePresetCatalogError::RequiredModule("auth".into()))
        );
        const INDEPENDENT: ModulePresetCatalog = ModulePresetCatalog {
            presets: &[fixture(&["ai"])],
            options: OPTIONS,
        };
        assert_eq!(
            INDEPENDENT.validate_against(known),
            Err(ModulePresetCatalogError::IndependentOptionInPreset {
                preset: ModulePresetId::Blog,
                slug: "ai".into(),
            })
        );
        const EMPTY: ModulePresetCatalog = ModulePresetCatalog {
            presets: &[fixture(&[])],
            options: OPTIONS,
        };
        assert_eq!(
            EMPTY.validate_against(known),
            Err(ModulePresetCatalogError::EmptyPreset(ModulePresetId::Blog))
        );
        const DUPLICATE_ID: ModulePresetCatalog = ModulePresetCatalog {
            presets: &[fixture(&["blog"]), fixture(&["blog"])],
            options: OPTIONS,
        };
        assert_eq!(
            DUPLICATE_ID.validate_against(known),
            Err(ModulePresetCatalogError::DuplicatePreset(
                ModulePresetId::Blog
            ))
        );
    }

    #[test]
    fn overlap_between_distinct_presets_is_allowed() {
        const CATALOG: ModulePresetCatalog = ModulePresetCatalog {
            presets: &[
                fixture(&["blog"]),
                ModulePreset {
                    id: ModulePresetId::Community,
                    ..fixture(&["blog"])
                },
            ],
            options: &[],
        };
        assert_eq!(CATALOG.validate_against([("blog", false)]), Ok(()));
        assert_eq!(
            CATALOG.validate_against([("blog", false), ("blog", true)]),
            Err(ModulePresetCatalogError::DuplicateModule("blog".into()))
        );
    }

    #[test]
    fn duplicate_or_missing_independent_option_is_rejected() {
        // Use the canonical options for missing-module validation.
        let catalog = ModulePresetCatalog {
            presets: &[],
            options: module_preset_catalog().options,
        };
        assert_eq!(
            catalog.validate_against([("iggy_connector", false), ("alloy", false)]),
            Err(ModulePresetCatalogError::UnknownModule("ai".into()))
        );
        const AI: ModulePresetOption = ModulePresetOption {
            slug: "ai",
            default_selected: true,
            advanced: false,
        };
        let duplicate = ModulePresetCatalog {
            presets: &[],
            options: &[AI, AI],
        };
        assert_eq!(
            duplicate.validate_against([("ai", false)]),
            Err(ModulePresetCatalogError::DuplicateOption("ai".into()))
        );
    }
}
