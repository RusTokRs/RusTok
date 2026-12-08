//! Functional selection policy. This is not a dependency resolver, an
//! installation receipt, or authority to enable a module.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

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
                    "pages", "page_builder", "media", "navigation", "seo", "forms", "taxonomy",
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
                roots: &["commerce", "brand", "product_relations", "product_bundles", "media"],
                default_selected: false,
            },
            ModulePreset {
                id: ModulePresetId::Marketplace,
                label: "Marketplace",
                roots: &[
                    "commerce", "brand", "product_relations", "product_bundles",
                    "media", "marketplace",
                ],
                default_selected: false,
            },
            ModulePreset {
                id: ModulePresetId::Community,
                label: "Forum and community",
                roots: &[
                    "forum", "profiles", "groups", "reactions", "notifications", "comments",
                    "moderation", "media",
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
                slug: "iggy_connector",
                default_selected: false,
                advanced: true,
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
    DuplicateRoot { preset: ModulePresetId, slug: String },
    #[error("optional choice '{0}' is declared more than once")]
    DuplicateOption(String),
    #[error("preset '{preset:?}' must not select independent option '{slug}'")]
    IndependentOptionInPreset { preset: ModulePresetId, slug: String },
    #[error("preset catalog references unknown module '{0}'")]
    UnknownModule(String),
    #[error("preset catalog must not select mandatory module '{0}'")]
    RequiredModule(String),
}

impl ModulePresetCatalog {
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
        manifest.remove("modules").unwrap().as_table().unwrap().clone()
    }

    fn required(spec: &Value) -> bool {
        spec.get("required").and_then(Value::as_bool).unwrap_or(false)
    }

    #[test]
    fn catalog_matches_workspace_manifest_and_package_slugs() {
        let modules = manifest_modules(include_str!("../../../../modules.toml"));
        let catalog = module_preset_catalog();
        catalog
            .validate_against(modules.iter().map(|(slug, spec)| (slug.as_str(), required(spec))))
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
            let package: Value = toml::from_str(&std::fs::read_to_string(package_path).unwrap())
                .unwrap();
            assert_eq!(package["module"]["slug"].as_str(), Some(slug));
        }
    }

    #[test]
    fn functional_presets_include_media_and_marketplace_includes_store_roots() {
        let catalog = module_preset_catalog();
        for preset in catalog.presets {
            assert!(preset.roots.contains(&"media"), "{:?}", preset.id);
        }
        let store = catalog.presets.iter()
            .find(|preset| preset.id == ModulePresetId::Commerce).unwrap();
        let marketplace = catalog.presets.iter()
            .find(|preset| preset.id == ModulePresetId::Marketplace).unwrap();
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
            ("runtime-local", include_str!("../../../../modules.runtime-local.toml")),
            ("browser-smoke", include_str!("../../../../modules.browser-smoke.toml")),
        ] {
            for (slug, spec) in manifest_modules(content) {
                let owner = canonical.get(&slug)
                    .unwrap_or_else(|| panic!("{profile}: unknown shipped module {slug}"));
                assert_eq!(
                    spec.get("depends_on"), owner.get("depends_on"),
                    "{profile}: {slug} dependency drift"
                );
                assert_eq!(required(&spec), required(owner), "{profile}: {slug} required drift");
            }
        }
    }

    #[test]
    fn shipped_manifests_preserve_exact_core_membership() {
        // Regression fixture for the accepted twelve-module kernel. Production
        // membership remains sourced from the authoritative manifest/catalog.
        let expected = BTreeSet::from([
            "modules", "auth", "rbac", "tenant", "cache", "channel", "email",
            "index", "search", "outbox", "events", "translation",
        ]);
        for content in [
            include_str!("../../../../modules.toml"),
            include_str!("../../../../modules.toml.example"),
            include_str!("../../../../modules.runtime-local.toml"),
            include_str!("../../../../modules.browser-smoke.toml"),
        ] {
            let modules = manifest_modules(content);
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
            catalog.presets.iter().filter(|preset| preset.default_selected)
                .map(|preset| preset.id).collect::<Vec<_>>(),
            vec![ModulePresetId::Website]
        );
        assert_eq!(
            catalog.options.iter().map(|option| (option.slug, option.default_selected, option.advanced))
                .collect::<Vec<_>>(),
            vec![("ai", true, false), ("iggy_connector", false, true), ("alloy", false, true)]
        );
        assert_eq!(serde_json::to_value(ModulePresetId::Crm).unwrap(), "crm");
        assert_eq!(serde_json::from_str::<ModulePresetId>(r#""crm""#).unwrap(), ModulePresetId::Crm);
        assert!(serde_json::from_str::<ModulePresetId>(r#""unknown""#).is_err());
        assert_eq!(
            catalog.presets.iter().find(|preset| preset.id == ModulePresetId::Automation)
                .unwrap().roots,
            &["workflow", "flex", "media"]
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
            Err(ModulePresetCatalogError::DuplicatePreset(ModulePresetId::Blog))
        );
    }

    #[test]
    fn overlap_between_distinct_presets_is_allowed() {
        const CATALOG: ModulePresetCatalog = ModulePresetCatalog {
            presets: &[
                fixture(&["blog"]),
                ModulePreset { id: ModulePresetId::Community, ..fixture(&["blog"]) },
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
        let catalog = ModulePresetCatalog { presets: &[], options: module_preset_catalog().options };
        assert_eq!(
            catalog.validate_against([("iggy_connector", false), ("alloy", false)]),
            Err(ModulePresetCatalogError::UnknownModule("ai".into()))
        );
        const AI: ModulePresetOption = ModulePresetOption {
            slug: "ai", default_selected: true, advanced: false,
        };
        let duplicate = ModulePresetCatalog { presets: &[], options: &[AI, AI] };
        assert_eq!(
            duplicate.validate_against([("ai", false)]),
            Err(ModulePresetCatalogError::DuplicateOption("ai".into()))
        );
    }
}
