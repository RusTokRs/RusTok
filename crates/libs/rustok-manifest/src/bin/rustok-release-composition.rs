//! Prints the Cargo feature selection used by the native release build scripts.

use std::{
    error::Error,
    ffi::{OsStr, OsString},
    io::{self, Write},
    path::Path,
};

use rustok_manifest::{load_modules_manifest, native_build, validate_modules_manifest};

fn main() -> Result<(), Box<dyn Error>> {
    let features = features(&std::env::args_os().skip(1).collect::<Vec<_>>())?;
    writeln!(io::stdout().lock(), "{}", features.join(","))?;
    Ok(())
}

fn features(args: &[OsString]) -> Result<Vec<String>, Box<dyn Error>> {
    let (manifest, server_cargo) = match args {
        [surface, manifest] if surface == OsStr::new("admin") => (manifest, None),
        [surface, manifest, cargo] if surface == OsStr::new("server") => (manifest, Some(cargo)),
        _ => return Err(
            "usage: rustok-release-composition admin <modules.toml> | server <modules.toml> <server Cargo.toml>"
                .into(),
        ),
    };
    let manifest = load_modules_manifest(Path::new(manifest))?;
    validate_modules_manifest(&manifest)?;
    let installed = |slug: &str| manifest.modules.contains_key(slug);
    if let Some(server_cargo) = server_cargo {
        return server_features_with_connectors(
            &std::fs::read_to_string(server_cargo)?,
            installed,
            manifest.modules.iter().filter_map(|(slug, spec)| {
                (spec.automatic_connector == Some(true)).then_some(slug.as_str())
            }),
        );
    }

    Ok(native_build::leptos_features(
        native_build::LeptosSurface::Admin,
        "hydrate",
        installed,
    ))
}

#[cfg(test)]
fn server_features(
    content: &str,
    installed: impl Fn(&str) -> bool,
) -> Result<Vec<String>, Box<dyn Error>> {
    server_features_with_connectors(content, installed, std::iter::empty())
}

fn server_features_with_connectors<'a>(
    content: &str,
    installed: impl Fn(&str) -> bool,
    connectors: impl IntoIterator<Item = &'a str>,
) -> Result<Vec<String>, Box<dyn Error>> {
    let graph = native_build::ServerFeatureGraph::from_cargo_toml(content)?;
    let mut roots = graph.select(&installed)?;
    native_build::append_connector_features(&mut roots, connectors);
    let effective = graph.effective_module_slugs(&roots)?;
    let unexpected = native_build::unexpected_module_features(&effective, installed);
    if !unexpected.is_empty() {
        return Err(format!(
            "Native release features include modules absent from composition: {}",
            unexpected.join(", ")
        )
        .into());
    }
    Ok(roots)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_blog_connector_follows_owner_membership_without_selecting_blog() {
        let manifest =
            rustok_manifest::parse_modules_manifest(include_str!("../../../../../modules.toml"))
                .unwrap();
        let server = include_str!("../../../../../apps/server/Cargo.toml");
        let connectors = manifest
            .modules
            .iter()
            .filter(|(_, module)| module.automatic_connector == Some(true))
            .map(|(slug, module)| {
                (
                    slug.clone(),
                    module
                        .depends_on
                        .clone()
                        .expect("automatic connector owners"),
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        let mut installed = manifest
            .modules
            .keys()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>();
        let slug = "ai_blog_connector";
        assert!(installed.remove(slug));
        let delta = rustok_manifest::connectors::reconcile(&connectors, &installed).unwrap();
        assert_eq!(delta.add, [slug.to_owned()].into());
        installed.extend(delta.add);
        assert!(
            server_features_with_connectors(server, |name| installed.contains(name), [slug])
                .unwrap()
                .iter()
                .any(|name| name == "mod-ai_blog_connector")
        );

        for owner in ["ai", "blog"] {
            let mut selected = installed.clone();
            assert!(selected.remove(owner));
            let delta = rustok_manifest::connectors::reconcile(&connectors, &selected).unwrap();
            assert!(delta.remove.contains(slug));
            assert!(delta.add.is_empty());
            if owner == "blog" {
                assert_eq!(delta.remove, [slug.to_owned()].into());
                selected.retain(|name| !delta.remove.contains(name));
                let roots = server_features_with_connectors(
                    server,
                    |name| selected.contains(name),
                    connectors
                        .keys()
                        .filter(|name| selected.contains(*name))
                        .map(String::as_str),
                )
                .unwrap();
                let graph = native_build::ServerFeatureGraph::from_cargo_toml(server).unwrap();
                let modules = graph.effective_module_slugs(&roots).unwrap();
                assert!(modules.contains("ai"));
                assert!(!modules.contains("blog"));
                assert!(!modules.contains(slug));
            }
        }
    }

    #[test]
    fn release_can_omit_media_and_profiles_without_admitting_live_removal() {
        let shipped =
            rustok_manifest::parse_modules_manifest(include_str!("../../../../../modules.toml"))
                .unwrap();
        let cargo = include_str!("../../../../../apps/server/Cargo.toml");
        let graph = native_build::ServerFeatureGraph::from_cargo_toml(cargo).unwrap();
        let plan = |manifest: &rustok_manifest::ModulesManifest| {
            let roots = server_features_with_connectors(
                cargo,
                |slug| manifest.modules.contains_key(slug),
                manifest.modules.iter().filter_map(|(slug, spec)| {
                    (spec.automatic_connector == Some(true)).then_some(slug.as_str())
                }),
            )
            .unwrap();
            graph.effective_module_slugs(&roots).unwrap()
        };

        let full = plan(&shipped);
        for slug in ["media", "profiles", "forum", "ai_media_connector"] {
            assert!(full.contains(slug));
        }
        assert!(!native_build::supports_native_membership_candidate("media"));
        assert!(!native_build::supports_native_membership_candidate(
            "profiles"
        ));

        let mut without_media = shipped.clone();
        without_media.modules.remove("media");
        assert!(validate_modules_manifest(&without_media).is_err());
        // Declared hard dependents must be removed by explicit review.
        for slug in ["profiles", "forum"] {
            without_media.modules.remove(slug).unwrap();
        }
        let connectors = shipped
            .modules
            .iter()
            .filter(|(_, spec)| spec.automatic_connector == Some(true))
            .map(|(slug, spec)| (slug.clone(), spec.depends_on.clone().unwrap()))
            .collect();
        let installed = without_media.modules.keys().cloned().collect();
        let delta = rustok_manifest::connectors::reconcile(&connectors, &installed).unwrap();
        assert_eq!(delta.remove, ["ai_media_connector".to_owned()].into());
        assert!(delta.add.is_empty());
        without_media
            .modules
            .retain(|slug, _| !delta.remove.contains(slug));
        if let Some(defaults) = without_media
            .settings
            .as_mut()
            .and_then(|settings| settings.default_enabled.as_mut())
        {
            defaults.retain(|slug| without_media.modules.contains_key(slug));
        }
        validate_modules_manifest(&without_media).unwrap();
        let reduced = plan(&without_media);
        assert_eq!(
            full.difference(&reduced)
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["ai_media_connector", "forum", "media", "profiles"]
        );
        assert!(reduced.contains("ai"));

        // The choice of Profiles is independent when its Media owner stays.
        let mut without_profiles = shipped;
        without_profiles.modules.remove("profiles").unwrap();
        validate_modules_manifest(&without_profiles).unwrap();
        let reduced = plan(&without_profiles);
        assert!(reduced.contains("media"));
        assert!(reduced.contains("ai_media_connector"));
        assert!(!reduced.contains("profiles"));
    }

    #[test]
    fn release_preserves_explicit_digital_key_membership_without_making_it_default() {
        let manifest =
            rustok_manifest::parse_modules_manifest(include_str!("../../../../../modules.toml"))
                .unwrap();
        let server = include_str!("../../../../../apps/server/Cargo.toml");
        let connectors = manifest.modules.iter().filter_map(|(slug, module)| {
            (module.automatic_connector == Some(true)).then_some(slug.as_str())
        });
        let slug = "digital_key";
        assert!(manifest.modules.contains_key(slug));
        let with_keys = server_features_with_connectors(
            server,
            |name| manifest.modules.contains_key(name),
            connectors.clone(),
        )
        .unwrap();
        assert!(with_keys.iter().any(|name| name == "mod-digital_key"));

        let without_keys = server_features_with_connectors(
            server,
            |name| name != slug && manifest.modules.contains_key(name),
            connectors,
        )
        .unwrap();
        assert!(!without_keys.iter().any(|name| name == "mod-digital_key"));
        assert!(!native_build::supports_native_membership_candidate(slug));
    }

    #[test]
    fn release_selects_only_reviewed_connector_features() {
        let cargo = r#"
[features]
default = ["mod-blog", "mod-forum", "mod-forms", "mod-tax"]
mod-blog = []
mod-forum = []
mod-forms = []
mod-tax = []
mod-ai_media_connector = ["mod-media"]
mod-media = []
"#;
        let installed = |slug: &str| matches!(slug, "ai_media_connector" | "media");
        assert_eq!(
            server_features_with_connectors(cargo, installed, ["ai_media_connector"]).unwrap(),
            ["mod-ai_media_connector"]
        );
        assert!(server_features_with_connectors(cargo, |_| false, ["ai_media_connector"]).is_err());
    }

    #[test]
    fn release_filters_only_uninstalled_managed_modules() {
        let defaults = r#"
[features]
default = ["embed-admin", "mod-blog", "mod-forum", "mod-forms", "mod-taxonomy", "embed-storefront", "mod-tax"]
embed-admin = []
embed-storefront = []
mod-blog = ["mod-taxonomy"]
mod-forum = ["mod-taxonomy"]
mod-forms = []
mod-taxonomy = []
mod-tax = []
"#;
        assert_eq!(
            server_features(defaults, |slug| matches!(slug, "forum" | "taxonomy")).unwrap(),
            [
                "embed-admin",
                "mod-forum",
                "mod-taxonomy",
                "embed-storefront"
            ]
        );
        assert_eq!(
            server_features(defaults, |slug| matches!(slug, "blog" | "taxonomy")).unwrap(),
            [
                "embed-admin",
                "mod-blog",
                "mod-taxonomy",
                "embed-storefront"
            ]
        );
        assert_eq!(
            server_features(defaults, |_| true).unwrap(),
            [
                "embed-admin",
                "mod-blog",
                "mod-forum",
                "mod-forms",
                "mod-taxonomy",
                "embed-storefront",
                "mod-tax"
            ]
        );
        assert!(
            server_features(defaults, |slug| slug == "blog")
                .unwrap_err()
                .to_string()
                .contains("taxonomy")
        );

        let cart = r#"
[features]
default = ["mod-blog", "mod-forum", "mod-forms", "mod-tax", "mod-cart"]
mod-blog = []
mod-forum = []
mod-forms = []
mod-cart = ["mod-tax"]
mod-tax = []
"#;
        assert!(
            server_features(cart, |slug| slug == "cart")
                .unwrap_err()
                .to_string()
                .contains("tax")
        );
        assert_eq!(
            server_features(cart, |slug| matches!(slug, "cart" | "tax")).unwrap(),
            ["mod-tax", "mod-cart"]
        );
        assert!(
            server_features(
                r#"[features]
default = ["mod-blog"]"#,
                |_| true
            )
            .unwrap_err()
            .to_string()
            .contains("mod-forum")
        );
    }
}
