//! # RusToK Manifest
//!
//! Canonical manifest models, schema validation, and topological dependency graph
//! resolution for RusToK platform composition (`modules.toml`) and module packages
//! (`rustok-module.toml`).
//!
//! `rustok-manifest` is a zero-runtime, pure data and validation library. It is consumed
//! by the server compilation pipeline, `xtask` scaffolding, and platform verification gates.
//!
//! ## Core Architecture & Modules
//!
//! - **Data Models**: [`types`] defines typed representations of root composition manifests
//!   ([`ModulesManifest`]), module specs ([`ModuleSpec`]), and package contracts ([`ModulePackageManifest`]).
//! - **Schema Validation**: [`validation`] provides cycle-free Kahn topological sorting
//!   ([`validate_modules_manifest`]), package invariant verification ([`validate_module_package_manifest`]),
//!   and canonical slug rules ([`is_valid_module_slug`]).
//! - **Parsing & Loading**: [`parse_modules_manifest`], [`load_modules_manifest`],
//!   [`parse_module_package_manifest`], and [`load_module_package_manifest`].
//! - **Snapshot Integrity**: [`compute_modules_manifest_hash`] computes deterministic SHA-256
//!   hashes of resolved module configurations under the `snapshot-hash` feature.

pub mod deployment;
pub mod error;
pub mod native_build;
pub mod snapshot;
pub mod types;
pub mod validation;

#[cfg(test)]
mod contract_tests;

pub use error::{ManifestError, Result};
pub use snapshot::compute_modules_manifest_hash;
pub use types::{
    AdminBuildConfig, BuildConfig, Manifest, ModuleGraphqlProvides, ModuleHttpProvides,
    ModulePackageAdminSupportProvides, ModulePackageAdminUiChildPage, ModulePackageAdminUiProvides,
    ModulePackageCliProvides, ModulePackageCrateContract, ModulePackageDependency,
    ModulePackageGraphqlProvides, ModulePackageHttpProvides, ModulePackageI18nProvides,
    ModulePackageManifest, ModulePackageMarketplaceMetadata, ModulePackageMetadata,
    ModulePackageProvides, ModulePackageStorefrontSupportProvides,
    ModulePackageStorefrontUiComponent, ModulePackageStorefrontUiProvides, ModuleSpec,
    ModuleUiComponentProvides, ModuleUiI18nProvides, ModuleUiProvides, ModuleUiSupportProvides,
    ModulesManifest, ServerBuildConfig, Settings, StorefrontBuildConfig,
};
pub use validation::{
    is_valid_module_slug, is_valid_ownership, is_valid_trust_level, is_valid_ui_classification,
    validate_module_package_manifest, validate_modules_manifest,
};

use std::path::Path;

/// Reject retired internal connector declarations at the composition boundary.
#[doc(hidden)]
pub fn deserialize_composition_modules<'de, D, T, M>(
    deserializer: D,
) -> std::result::Result<M, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
    M: FromIterator<(String, T)>,
{
    use serde::{Deserialize, de::Error as _};
    use std::collections::BTreeMap;

    #[derive(Deserialize)]
    struct Entry<T> {
        #[serde(flatten)]
        spec: T,
        #[serde(default, deserialize_with = "reject_connector_flag")]
        automatic_connector: (),
    }

    fn reject_connector_flag<'de, D: serde::Deserializer<'de>>(
        _: D,
    ) -> std::result::Result<(), D::Error> {
        Err(D::Error::custom(
            "automatic_connector is retired; bind selected modules through public owner ports",
        ))
    }

    BTreeMap::<String, Entry<T>>::deserialize(deserializer)?
        .into_iter()
        .map(|(slug, entry)| {
            validate_composition_module_slug(&slug).map_err(D::Error::custom)?;
            let Entry {
                spec,
                automatic_connector: (),
            } = entry;
            Ok((slug, spec))
        })
        .collect()
}

/// Retired AI pair identities may appear only in historical migration input, not composition.
pub fn validate_composition_module_slug(slug: &str) -> Result<()> {
    if matches!(
        slug,
        "ai_order_connector" | "ai_blog_connector" | "ai_product_connector" | "ai_media_connector"
    ) {
        return Err(ManifestError::Validation(format!(
            "Module '{slug}' is retired; review the AI integration setting before switching compositions",
        )));
    }
    Ok(())
}

/// Parse `modules.toml` from a string slice without validation.
pub fn parse_modules_manifest(content: &str) -> Result<ModulesManifest> {
    toml::from_str(content).map_err(|e| ManifestError::TomlParse("inline string".to_string(), e))
}

/// Load and parse `modules.toml` from a file path without validation.
pub fn load_modules_manifest(path: impl AsRef<Path>) -> Result<ModulesManifest> {
    let path_ref = path.as_ref();
    let content = std::fs::read_to_string(path_ref)
        .map_err(|e| ManifestError::Io(path_ref.display().to_string(), e))?;
    toml::from_str(&content)
        .map_err(|e| ManifestError::TomlParse(path_ref.display().to_string(), e))
}

/// Parse `rustok-module.toml` from a string slice without validation.
pub fn parse_module_package_manifest(content: &str) -> Result<ModulePackageManifest> {
    toml::from_str(content).map_err(|e| ManifestError::TomlParse("inline string".to_string(), e))
}

/// Load and parse `rustok-module.toml` from a file path without validation.
pub fn load_module_package_manifest(path: impl AsRef<Path>) -> Result<ModulePackageManifest> {
    let path_ref = path.as_ref();
    let content = std::fs::read_to_string(path_ref)
        .map_err(|e| ManifestError::Io(path_ref.display().to_string(), e))?;
    toml::from_str(&content)
        .map_err(|e| ManifestError::TomlParse(path_ref.display().to_string(), e))
}

/// Parse the package-owned deployment co-requisites, independently of the
/// optional UI and provider metadata. The Modules owner validates topology
/// and version requirements against the selected runtime registry.
pub fn parse_package_corequisites(
    raw: &str,
) -> std::result::Result<std::collections::BTreeMap<String, String>, toml::de::Error> {
    use serde::Deserialize;
    use std::collections::BTreeMap;

    #[derive(Deserialize)]
    struct Package {
        #[serde(default)]
        co_requisites: BTreeMap<String, Requirement>,
    }

    #[derive(Deserialize)]
    struct Requirement {
        #[serde(default)]
        version_req: String,
    }

    Ok(toml::from_str::<Package>(raw)?
        .co_requisites
        .into_iter()
        .map(|(slug, spec)| {
            let requirement = spec.version_req.trim();
            (
                slug,
                if requirement.is_empty() {
                    "*".into()
                } else {
                    requirement.into()
                },
            )
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_corequisites_share_normalized_version_requirements() {
        let parsed = parse_package_corequisites(
            "[co_requisites]\nproduct = { version_req = \" >=0.1.0 \" }\nmedia = {}",
        )
        .unwrap();
        assert_eq!(parsed["product"], ">=0.1.0");
        assert_eq!(parsed["media"], "*");
        assert!(parse_package_corequisites("[co_requisites]\nproduct = 7").is_err());
        assert!(
            parse_package_corequisites("[module]\nslug = \"blog\"")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn loads_and_validates_root_modules_toml() {
        let root_manifest = include_str!("../../../../modules.toml");
        let manifest = parse_modules_manifest(root_manifest).unwrap();
        validate_modules_manifest(&manifest).unwrap();
        assert_eq!(manifest.schema, 2);
        assert!(manifest.modules.contains_key("content"));
    }

    #[test]
    fn loads_and_validates_blog_module_toml() {
        let blog_manifest = include_str!("../../../modules/rustok-blog/rustok-module.toml");
        let manifest = parse_module_package_manifest(blog_manifest).unwrap();
        validate_module_package_manifest(&manifest).unwrap();
        assert_eq!(manifest.module.slug, "blog");
        assert_eq!(manifest.module.ui_classification, "dual_surface");
    }

    #[test]
    fn loads_and_validates_comments_storefront_support_toml() {
        let comments_manifest = include_str!("../../../modules/rustok-comments/rustok-module.toml");
        let manifest = parse_module_package_manifest(comments_manifest).unwrap();
        validate_module_package_manifest(&manifest).unwrap();
        assert_eq!(manifest.module.slug, "comments");
        // A support crate is not a UI surface: classification stays admin_only.
        assert_eq!(manifest.module.ui_classification, "admin_only");
        let support = manifest
            .provides
            .storefront_support
            .expect("comments declares a storefront support crate");
        assert_eq!(
            support.leptos_crate.as_deref(),
            Some("rustok-comments-storefront-support")
        );
        assert!(manifest.provides.storefront_ui.is_none());
    }

    #[test]
    fn loads_and_validates_reactions_storefront_support_toml() {
        let reactions_manifest =
            include_str!("../../../modules/rustok-reactions/rustok-module.toml");
        let manifest = parse_module_package_manifest(reactions_manifest).unwrap();
        validate_module_package_manifest(&manifest).unwrap();
        assert_eq!(manifest.module.slug, "reactions");
        assert_eq!(manifest.module.ui_classification, "future_ui");
        let support = manifest
            .provides
            .storefront_support
            .expect("reactions declares a storefront support crate");
        assert_eq!(
            support.leptos_crate.as_deref(),
            Some("rustok-reactions-storefront")
        );
        assert!(manifest.provides.storefront_ui.is_none());
    }

    #[test]
    fn rejects_surface_and_support_sections_for_the_same_host() {
        let blog_manifest = include_str!("../../../modules/rustok-blog/rustok-module.toml");
        let mut manifest = parse_module_package_manifest(blog_manifest).unwrap();
        manifest.provides.storefront_support = Some(ModuleUiSupportProvides {
            leptos_crate: Some("rustok-blog-storefront".to_string()),
            i18n: None,
        });
        let error = validate_module_package_manifest(&manifest).unwrap_err();
        assert!(
            error.to_string().contains("not both"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn rejects_support_section_without_leptos_crate() {
        let comments_manifest = include_str!("../../../modules/rustok-comments/rustok-module.toml");
        let mut manifest = parse_module_package_manifest(comments_manifest).unwrap();
        manifest
            .provides
            .storefront_support
            .as_mut()
            .expect("comments declares a storefront support crate")
            .leptos_crate = None;
        let error = validate_module_package_manifest(&manifest).unwrap_err();
        assert!(
            error.to_string().contains("non-empty leptos_crate"),
            "unexpected error: {error}"
        );
    }
}
