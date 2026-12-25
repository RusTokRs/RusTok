//! Prints the Cargo feature selection used by the native release build scripts.

use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    ffi::{OsStr, OsString},
    io::{self, Write},
    path::{Component, Path, PathBuf},
};

use rustok_manifest::{
    ModulesManifest,
    deployment::{DeploymentPackage, validate_deployment_selection},
    load_modules_manifest, native_build, validate_modules_manifest,
};

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if let [mode, manifest, server_cargo] = args.as_slice()
        && mode == OsStr::new("installer")
    {
        let manifest = load_modules_manifest(Path::new(manifest))?;
        validate_release_selection(&manifest)?;
        let plan = installer_plan(&manifest, &std::fs::read_to_string(server_cargo)?)?;
        serde_json::to_writer(io::stdout().lock(), &plan)?;
        return Ok(());
    }
    let features = features(&args)?;
    writeln!(io::stdout().lock(), "{}", features.join(","))?;
    Ok(())
}

fn features(args: &[OsString]) -> Result<Vec<String>, Box<dyn Error>> {
    let (manifest, server_cargo, hydrate) = match args {
        [surface, manifest] if surface == OsStr::new("admin") => (manifest, None, false),
        [surface, manifest] if surface == OsStr::new("admin-hydrate") => (manifest, None, true),
        [surface, manifest, cargo] if surface == OsStr::new("server") => (manifest, Some(cargo), false),
        [surface, manifest, cargo] if surface == OsStr::new("server-hydrate") => (manifest, Some(cargo), true),
        _ => return Err(
            "usage: rustok-release-composition admin|admin-hydrate <modules.toml> | server|server-hydrate|installer <modules.toml> <server Cargo.toml>"
                .into(),
        ),
    };
    let manifest = load_modules_manifest(Path::new(manifest))?;
    validate_release_selection(&manifest)?;
    let installed = |slug: &str| manifest.modules.contains_key(slug);
    let build = manifest.build.as_ref();
    let server = build.and_then(|build| build.server.as_ref());
    let embed_admin = server
        .and_then(|server| server.embed_admin)
        .unwrap_or(false);
    let embed_storefront = server
        .and_then(|server| server.embed_storefront)
        .unwrap_or(false);
    if hydrate
        && (!embed_admin
            || build
                .and_then(|build| build.admin.as_ref())
                .and_then(|admin| admin.stack.as_deref())
                != Some("leptos"))
    {
        return Err(
            "Hydration release requires an explicit embedded Leptos Admin composition".into(),
        );
    }
    if let Some(server_cargo) = server_cargo {
        return reviewed_server_profile_features(
            &std::fs::read_to_string(server_cargo)?,
            installed,
            embed_admin,
            embed_storefront,
            hydrate,
        );
    }

    Ok(native_build::leptos_features(
        native_build::LeptosSurface::Admin,
        if hydrate { "hydrate" } else { "csr" },
        installed,
    ))
}

fn release_source_root() -> PathBuf {
    // Package paths belong to the checked-out source used to compile this
    // selector, not to the directory holding a reviewed temporary snapshot.
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn validate_release_selection(manifest: &ModulesManifest) -> Result<(), Box<dyn Error>> {
    validate_modules_manifest(manifest)?;
    let packages = load_release_packages(manifest, &release_source_root())?;
    validate_deployment_selection(manifest, &packages)?;
    Ok(())
}

fn load_release_packages(
    manifest: &ModulesManifest,
    source_root: &Path,
) -> Result<BTreeMap<String, DeploymentPackage>, Box<dyn Error>> {
    let root = source_root.canonicalize()?;
    let mut packages = BTreeMap::new();
    for (slug, spec) in &manifest.modules {
        let relative = spec
            .path
            .as_ref()
            .filter(|_| spec.source == "path")
            .ok_or_else(|| {
                format!("Module '{slug}' package evidence must be materialized in source")
            })?;
        let relative = Path::new(relative);
        if relative.as_os_str().is_empty()
            || relative.is_absolute()
            || !relative
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
        {
            return Err(format!("Module '{slug}' package path is unsafe").into());
        }
        let path = root.join(relative);
        if path.canonicalize()? != path {
            return Err(format!("Module '{slug}' package path is redirected").into());
        }
        let package_path = path.join("rustok-module.toml");
        let cargo_path = path.join("Cargo.toml");
        if package_path.canonicalize()? != package_path || cargo_path.canonicalize()? != cargo_path
        {
            return Err(format!("Module '{slug}' package metadata is redirected").into());
        }
        let cargo: toml::Value = toml::from_str(&std::fs::read_to_string(cargo_path)?)?;
        let crate_name = cargo
            .get("package")
            .and_then(|package| package.get("name"))
            .and_then(toml::Value::as_str);
        if crate_name != Some(spec.crate_name.as_str()) {
            return Err(format!("Module '{slug}' release crate identity mismatch").into());
        }
        let raw = std::fs::read_to_string(package_path)?;
        packages.insert(slug.clone(), DeploymentPackage::parse(&raw)?);
    }
    Ok(packages)
}

/// The stock installer CLI supports four exact module sets. Never substitute
/// the full CLI (or silently add modules) for a partial custom selection.
fn installer_cli_features(
    manifest: &rustok_manifest::ModulesManifest,
) -> Result<Vec<&'static str>, Box<dyn Error>> {
    let parse = rustok_manifest::parse_modules_manifest;
    let core = parse(include_str!("../../../../../modules.browser-smoke.toml"))?;
    let content = parse(include_str!("../../../../../modules.content.toml"))?;
    let digital = parse(include_str!("../../../../../modules.digital-case.toml"))?;
    let mut combined = content.modules.clone();
    combined.extend(digital.modules.clone());
    let selected: BTreeSet<_> = manifest.modules.keys().collect();
    let choices = [
        (&core.modules, vec![]),
        (&content.modules, vec!["content"]),
        (&digital.modules, vec!["digital-case"]),
        (&combined, vec!["content", "digital-case"]),
    ];
    for (expected, features) in choices {
        if selected != expected.keys().collect() {
            continue;
        }
        // Bind the stock provider's compilation to its reviewed owner paths;
        // alternate sources cannot be linked by this bootstrap builder.
        for (slug, spec) in &manifest.modules {
            let owner = &expected[slug];
            let dependencies = spec
                .depends_on
                .as_deref()
                .unwrap_or_default()
                .iter()
                .collect::<BTreeSet<_>>();
            let expected_dependencies = owner
                .depends_on
                .as_deref()
                .unwrap_or_default()
                .iter()
                .collect::<BTreeSet<_>>();
            if dependencies != expected_dependencies {
                return Err(format!("Installer build dependency mismatch for {slug}").into());
            }
            if spec.crate_name != owner.crate_name
                || spec.source != owner.source
                || spec.path != owner.path
                || spec.required != owner.required
                || spec.runtime != owner.runtime
                || spec.git.is_some()
                || spec.rev.is_some()
                || spec
                    .features
                    .as_ref()
                    .is_some_and(|features| !features.is_empty())
            {
                return Err(format!("Installer build owner mismatch for {slug}").into());
            }
        }
        return Ok(features);
    }
    Err(
        "No exact stock installer CLI for this composition; use the reviewed custom provider flow"
            .into(),
    )
}

fn installer_plan(
    manifest: &rustok_manifest::ModulesManifest,
    server_cargo: &str,
) -> Result<serde_json::Value, Box<dyn Error>> {
    validate_modules_manifest(manifest)?;
    let cli = installer_cli_features(manifest)?;
    let build = manifest
        .build
        .as_ref()
        .ok_or("Installer build topology is missing")?;
    let target = build
        .target
        .as_deref()
        .ok_or("Installer target is missing")?;
    let profile = build
        .profile
        .as_deref()
        .ok_or("Installer build profile is missing")?;
    let server = build
        .server
        .as_ref()
        .ok_or("Installer server topology is missing")?;
    let embed_admin = server.embed_admin.unwrap_or(false);
    let embed_storefront = server.embed_storefront.unwrap_or(false);
    let features = reviewed_server_profile_features(
        server_cargo,
        |slug| manifest.modules.contains_key(slug),
        embed_admin,
        embed_storefront,
        false,
    )?;
    Ok(serde_json::json!({
        "schema_version": 1,
        "target": target,
        "profile": profile,
        "embed_admin": embed_admin,
        "embed_storefront": embed_storefront,
        "server_features": features,
        "installer_cli_features": cli,
        "modules": manifest.modules.keys().collect::<Vec<_>>(),
        "manifest_hash": rustok_manifest::compute_modules_manifest_hash(manifest)?,
    }))
}

#[cfg(test)]
fn server_features(
    content: &str,
    installed: impl Fn(&str) -> bool,
) -> Result<Vec<String>, Box<dyn Error>> {
    reviewed_server_features(content, installed, false, false)
}

#[cfg(test)]
fn reviewed_server_features(
    content: &str,
    installed: impl Fn(&str) -> bool,
    embed_admin: bool,
    embed_storefront: bool,
) -> Result<Vec<String>, Box<dyn Error>> {
    reviewed_server_profile_features(content, installed, embed_admin, embed_storefront, false)
}

fn reviewed_server_profile_features(
    content: &str,
    installed: impl Fn(&str) -> bool,
    embed_admin: bool,
    embed_storefront: bool,
    hydrate: bool,
) -> Result<Vec<String>, Box<dyn Error>> {
    let graph = native_build::ServerFeatureGraph::from_cargo_toml(content)?;
    let mut roots = graph.composition_roots(&installed, embed_admin, embed_storefront)?;
    if hydrate {
        let root = roots
            .iter_mut()
            .find(|root| *root == "embed-admin")
            .ok_or("Hydration release requires embedded Admin")?;
        *root = "embed-admin-hydrate".to_owned();
    }
    let effective = graph.effective_module_slugs(&roots)?;
    let omitted = graph.omitted_module_features(&effective, &installed);
    if !omitted.is_empty() {
        return Err(format!(
            "Reviewed native modules are missing from release features: {}",
            omitted.join(", ")
        )
        .into());
    }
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
    fn installer_build_plan_requires_exact_named_cli_profiles() {
        let parse = rustok_manifest::parse_modules_manifest;
        let core = parse(include_str!("../../../../../modules.browser-smoke.toml")).unwrap();
        let content = parse(include_str!("../../../../../modules.content.toml")).unwrap();
        let digital = parse(include_str!("../../../../../modules.digital-case.toml")).unwrap();
        assert!(installer_cli_features(&core).unwrap().is_empty());
        assert_eq!(installer_cli_features(&content).unwrap(), ["content"]);
        assert_eq!(installer_cli_features(&digital).unwrap(), ["digital-case"]);
        let mut combined = content.clone();
        combined.modules.extend(digital.modules.clone());
        assert_eq!(
            installer_cli_features(&combined).unwrap(),
            ["content", "digital-case"]
        );
        let server_cargo = include_str!("../../../../../apps/server/Cargo.toml");
        let plan = installer_plan(&combined, server_cargo).unwrap();
        assert_eq!(
            plan["installer_cli_features"],
            serde_json::json!(["content", "digital-case"])
        );
        assert_eq!(
            plan["modules"].as_array().unwrap().len(),
            combined.modules.len()
        );
        combined.modules.remove("forum");
        assert!(installer_cli_features(&combined).is_err());
        let mut foreign = content;
        foreign.modules.get_mut("blog").unwrap().path = Some("foreign/blog".to_owned());
        assert!(installer_cli_features(&foreign).is_err());
    }

    #[test]
    fn hydration_release_selection_is_explicit_and_keeps_reviewed_owners() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let server_cargo = root.join("apps/server/Cargo.toml").into_os_string();
        let selected = root.join("modules.toml").into_os_string();
        let browser = |mode: &str, manifest: &OsString| features(&[mode.into(), manifest.clone()]);
        let server =
            |mode: &str| features(&[mode.into(), selected.clone(), server_cargo.clone()]).unwrap();
        let csr = browser("admin", &selected).unwrap();
        let hydrate = browser("admin-hydrate", &selected).unwrap();
        assert_eq!(csr[0], "csr");
        assert_eq!(hydrate[0], "hydrate");
        assert_eq!(&csr[1..], &hydrate[1..]);
        assert!(
            browser(
                "admin-hydrate",
                &root.join("modules.browser-smoke.toml").into_os_string()
            )
            .is_err()
        );
        let mut standard = server("server");
        let hydrated = server("server-hydrate");
        assert!(standard.contains(&"embed-admin".to_string()));
        assert!(!standard.contains(&"embed-admin-hydrate".to_string()));
        *standard
            .iter_mut()
            .find(|root| *root == "embed-admin")
            .unwrap() = "embed-admin-hydrate".into();
        assert_eq!(standard, hydrated);
    }

    #[test]
    fn shipped_ai_pairs_select_only_their_owners() {
        let manifest =
            rustok_manifest::parse_modules_manifest(include_str!("../../../../../modules.toml"))
                .unwrap();
        let server = include_str!("../../../../../apps/server/Cargo.toml");
        let graph = native_build::ServerFeatureGraph::from_cargo_toml(server).unwrap();
        let roots = reviewed_server_features(
            server,
            |slug| manifest.modules.contains_key(slug),
            false,
            false,
        )
        .unwrap();
        let modules = graph.effective_module_slugs(&roots).unwrap();
        for owner in ["order", "blog", "product", "media"] {
            let pair = format!("ai_{owner}_connector");
            assert!(modules.contains(owner));
            assert!(!modules.contains(&pair) && !manifest.modules.contains_key(&pair));
        }
        assert!(modules.contains("ai"));
    }

    #[test]
    fn release_can_omit_media_and_profiles_without_admitting_live_removal() {
        let shipped =
            rustok_manifest::parse_modules_manifest(include_str!("../../../../../modules.toml"))
                .unwrap();
        let cargo = include_str!("../../../../../apps/server/Cargo.toml");
        let graph = native_build::ServerFeatureGraph::from_cargo_toml(cargo).unwrap();
        let plan = |manifest: &rustok_manifest::ModulesManifest| {
            let roots = server_features(cargo, |slug| manifest.modules.contains_key(slug)).unwrap();
            graph.effective_module_slugs(&roots).unwrap()
        };

        let full = plan(&shipped);
        for slug in ["media", "profiles", "forum"] {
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
            ["forum", "media", "profiles"]
        );
        assert!(reduced.contains("ai"));

        // The choice of Profiles is independent when its Media owner stays.
        let mut without_profiles = shipped;
        without_profiles.modules.remove("profiles").unwrap();
        validate_modules_manifest(&without_profiles).unwrap();
        let reduced = plan(&without_profiles);
        assert!(reduced.contains("media"));
        assert!(without_profiles.settings.unwrap().integration_defaults["ai.media_images"]);
        assert!(!reduced.contains("profiles"));
    }

    #[test]
    fn content_release_selects_only_reviewed_owners() {
        use std::collections::BTreeSet;

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let core = rustok_manifest::load_modules_manifest(root.join("modules.browser-smoke.toml"))
            .unwrap();
        let content =
            rustok_manifest::load_modules_manifest(root.join("modules.content.toml")).unwrap();
        let source = rustok_manifest::load_modules_manifest(root.join("modules.toml")).unwrap();
        validate_modules_manifest(&content).unwrap();
        let cargo = include_str!("../../../../../apps/server/Cargo.toml");
        let graph = native_build::ServerFeatureGraph::from_cargo_toml(cargo).unwrap();
        let select = |manifest: &rustok_manifest::ModulesManifest| {
            let roots = server_features(cargo, |slug| manifest.modules.contains_key(slug)).unwrap();
            graph.effective_module_slugs(&roots).unwrap()
        };

        let content_owners: BTreeSet<_> = [
            "blog",
            "comments",
            "content",
            "flex",
            "forms",
            "forum",
            "media",
            "moderation",
            "navigation",
            "notifications",
            "page_builder",
            "profiles",
            "pages",
            "reactions",
            "seo",
            "social_graph",
            "taxonomy",
        ]
        .into_iter()
        .collect();
        assert_eq!(
            content
                .modules
                .keys()
                .map(String::as_str)
                .collect::<BTreeSet<_>>(),
            core.modules
                .keys()
                .map(String::as_str)
                .chain(content_owners.iter().copied())
                .collect()
        );
        for slug in &content_owners {
            assert_eq!(
                content.modules[*slug].depends_on, source.modules[*slug].depends_on,
                "{slug}"
            );
        }
        for (slug, spec) in &core.modules {
            assert_eq!(content.modules[slug].required, spec.required, "{slug}");
        }
        let base = select(&core);
        let actual = select(&content);
        assert!(base.is_subset(&actual));
        assert_eq!(
            actual
                .difference(&base)
                .map(String::as_str)
                .collect::<BTreeSet<_>>(),
            content_owners
        );
        assert_eq!(
            content
                .settings
                .and_then(|settings| settings.default_enabled),
            Some(Vec::new())
        );
    }

    #[test]
    fn ai_defaults_round_trip_without_installing_a_pair() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        for (file, inherited_media) in [
            ("modules.toml", Some(true)),
            ("modules.toml.example", Some(false)),
            ("modules.runtime-local.toml", Some(true)),
            ("modules.marketplace.toml", Some(true)),
            ("modules.digital-case.toml", None),
            ("modules.content.toml", None),
            ("modules.browser-smoke.toml", None),
        ] {
            let manifest = rustok_manifest::load_modules_manifest(root.join(file)).unwrap();
            let settings = manifest.settings.unwrap_or_default();
            let encoded = toml::to_string(&settings).unwrap();
            let decoded: rustok_manifest::Settings = toml::from_str(&encoded).unwrap();
            assert_eq!(decoded, settings, "{file}");
            for (owner, field) in [
                ("order", "order_status"),
                ("blog", "blog_drafts"),
                ("product", "product_catalog"),
                ("media", "media_images"),
            ] {
                let pair = format!("ai_{owner}_connector");
                assert!(!manifest.modules.contains_key(&pair), "{file}");
                let expected = if owner == "media" {
                    inherited_media
                } else {
                    inherited_media.map(|_| true)
                };
                assert_eq!(
                    decoded
                        .integration_defaults
                        .get(&format!("ai.{field}"))
                        .copied(),
                    expected,
                    "{file}: {field}"
                );
            }
        }
    }

    #[test]
    fn release_omits_reviewed_order_dependents_without_changing_other_roots() {
        use std::collections::BTreeSet;

        let shipped = rustok_manifest::parse_modules_manifest(include_str!(
            "../../../../../modules.marketplace.toml"
        ))
        .unwrap();
        let cargo = include_str!("../../../../../apps/server/Cargo.toml");
        let graph = native_build::ServerFeatureGraph::from_cargo_toml(cargo).unwrap();
        let selected_modules = |manifest: &rustok_manifest::ModulesManifest| {
            let roots = server_features(cargo, |slug| manifest.modules.contains_key(slug)).unwrap();
            graph.effective_module_slugs(&roots).unwrap()
        };

        let full = selected_modules(&shipped);
        let mut reduced = shipped.clone();
        assert!(reduced.modules.remove("order").is_some());
        assert!(validate_modules_manifest(&reduced).is_err());

        // Removing Order affects only its ordinary dependents.
        let dependents = [
            "commerce",
            "marketplace",
            "marketplace_allocation",
            "marketplace_balance",
            "marketplace_commission",
            "marketplace_payout",
        ];
        for slug in dependents {
            assert!(reduced.modules.remove(slug).is_some());
        }
        assert!(reduced.settings.as_ref().unwrap().integration_defaults["ai.order_status"]);
        if let Some(defaults) = reduced
            .settings
            .as_mut()
            .and_then(|settings| settings.default_enabled.as_mut())
        {
            defaults.retain(|slug| reduced.modules.contains_key(slug));
        }
        validate_modules_manifest(&reduced).unwrap();

        let selected = selected_modules(&reduced);
        let expected: BTreeSet<_> = dependents.into_iter().chain(["order"]).collect();
        assert_eq!(
            full.difference(&selected)
                .map(String::as_str)
                .collect::<BTreeSet<_>>(),
            expected
        );
        assert!(selected.difference(&full).next().is_none());
        for slug in ["ai", "product", "marketplace_seller", "marketplace_listing"] {
            assert!(selected.contains(slug), "retained root {slug}");
        }
        for slug in expected {
            assert!(!native_build::supports_native_membership_candidate(slug));
        }
    }

    #[test]
    fn digital_case_enables_stock_accounting_fields_and_delivery() {
        use std::collections::BTreeSet;

        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let args = |filename: &str| {
            [
                OsString::from("server"),
                root.join(filename).into_os_string(),
                root.join("apps/server/Cargo.toml").into_os_string(),
            ]
        };
        let case_path = "modules.digital-case.toml";
        let case = load_modules_manifest(root.join(case_path)).unwrap();
        let core_path = "modules.browser-smoke.toml";
        let core = load_modules_manifest(root.join(core_path)).unwrap();
        let added = [
            "accounting",
            "digital_key",
            "digiseller_connector",
            "flex",
            "media",
        ];
        assert_eq!(core.modules.len(), 13);
        assert_eq!(case.modules.len(), 18);
        for (slug, spec) in &core.modules {
            assert_eq!(case.modules.get(slug), Some(spec), "{slug}");
        }
        assert_eq!(
            case.modules
                .keys()
                .filter(|slug| !core.modules.contains_key(*slug))
                .map(String::as_str)
                .collect::<BTreeSet<_>>(),
            BTreeSet::from(added)
        );
        let enabled = case.settings.unwrap().default_enabled.unwrap();
        assert_eq!(
            enabled.iter().map(String::as_str).collect::<BTreeSet<_>>(),
            BTreeSet::from(added)
        );
        assert_eq!(
            features(&args(core_path)).unwrap(),
            ["redis-cache", "mod-translation"]
        );
        assert_eq!(
            features(&args(case_path)).unwrap(),
            [
                "redis-cache",
                "mod-accounting",
                "mod-translation",
                "mod-flex",
                "mod-media",
                "mod-digital_key",
                "mod-digiseller_connector",
            ]
        );
        assert!(!native_build::supports_native_membership_candidate(
            "digital_key"
        ));
    }

    #[test]
    fn digital_case_subsets_require_custody_before_feature_selection() {
        let case = rustok_manifest::parse_modules_manifest(include_str!(
            "../../../../../modules.digital-case.toml"
        ))
        .unwrap();
        let cargo = include_str!("../../../../../apps/server/Cargo.toml");
        let optional = [
            "accounting",
            "digital_key",
            "digiseller_connector",
            "flex",
            "media",
        ];
        let mut accepted = 0;
        let mut refused = 0;
        for mask in 0..(1 << optional.len()) {
            let mut selection = case.clone();
            for (index, slug) in optional.iter().enumerate() {
                if mask & (1 << index) == 0 {
                    selection.modules.remove(*slug);
                }
            }
            selection.settings.as_mut().unwrap().default_enabled = None;
            let installed = |slug: &str| selection.modules.contains_key(slug);
            if installed("digiseller_connector") && !installed("digital_key") {
                let error = validate_modules_manifest(&selection).unwrap_err();
                assert!(matches!(
                    error,
                    rustok_manifest::ManifestError::MissingDependency(ref consumer, ref provider)
                        if consumer == "digiseller_connector" && provider == "digital_key"
                ));
                refused += 1;
            } else {
                validate_modules_manifest(&selection).unwrap();
                let features = reviewed_server_features(cargo, installed, false, false).unwrap();
                assert_eq!(
                    features
                        .iter()
                        .any(|feature| feature == "mod-digiseller_connector"),
                    installed("digiseller_connector")
                );
                assert_eq!(
                    features.iter().any(|feature| feature == "mod-digital_key"),
                    installed("digital_key")
                );
                accepted += 1;
            }
        }
        assert_eq!((accepted, refused), (24, 8));

        // Selecting both owners does not authorize an edited stock profile
        // that removes the canonical dependency.
        let mut edited = case;
        edited
            .modules
            .get_mut("digiseller_connector")
            .unwrap()
            .depends_on = None;
        assert!(
            installer_plan(&edited, cargo)
                .unwrap_err()
                .to_string()
                .contains("Installer build dependency mismatch for digiseller_connector")
        );
    }

    #[test]
    fn reviewed_release_requires_product_corequisites_and_versions() {
        let root = release_source_root();
        let mut selection = load_modules_manifest(root.join("modules.browser-smoke.toml")).unwrap();
        let stock = load_modules_manifest(root.join("modules.toml")).unwrap();
        for slug in ["product", "taxonomy"] {
            selection
                .modules
                .insert(slug.into(), stock.modules[slug].clone());
        }
        // Membership must be valid even when the tenant defaults are absent.
        selection.settings = None;
        validate_modules_manifest(&selection).unwrap();
        let error = validate_release_selection(&selection).unwrap_err();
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
        validate_release_selection(&selection).unwrap();

        let mut facts = load_release_packages(&selection, &root).unwrap();
        facts.get_mut("pricing").unwrap().manifest.module.version = "0.0.1".into();
        let error = validate_deployment_selection(&selection, &facts).unwrap_err();
        assert!(error.to_string().contains("selected 0.0.1"));

        let mut edited = selection.clone();
        edited.modules.get_mut("product").unwrap().depends_on = None;
        let error = validate_release_selection(&edited).unwrap_err();
        assert!(error.to_string().contains("package dependency mismatch"));

        let mut pinned = selection.clone();
        pinned.modules.get_mut("pricing").unwrap().version = Some("9.0.0".into());
        let error = validate_release_selection(&pinned).unwrap_err();
        assert!(error.to_string().contains("selects version 9.0.0"));
    }

    #[test]
    fn reviewed_release_rejects_unmaterialized_or_wrong_package_evidence() {
        let mut selection =
            load_modules_manifest(release_source_root().join("modules.browser-smoke.toml"))
                .unwrap();
        let spec = selection.modules.get_mut("auth").unwrap();
        spec.source = "registry".into();
        let error = validate_release_selection(&selection).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("package evidence must be materialized")
        );

        let spec = selection.modules.get_mut("auth").unwrap();
        spec.source = "path".into();
        spec.path = Some("../crates/modules/rustok-auth".into());
        let error = validate_release_selection(&selection).unwrap_err();
        assert!(error.to_string().contains("package path is unsafe"));

        let spec = selection.modules.get_mut("auth").unwrap();
        spec.path = Some("crates/modules/rustok-email".into());
        let error = validate_release_selection(&selection).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("release crate identity mismatch")
        );
    }

    #[test]
    fn release_filters_unselected_runtime_features() {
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
            ["mod-forum", "mod-taxonomy"]
        );
        assert_eq!(
            server_features(defaults, |slug| matches!(slug, "blog" | "taxonomy")).unwrap(),
            ["mod-blog", "mod-taxonomy"]
        );
        assert_eq!(
            server_features(defaults, |_| true).unwrap(),
            [
                "mod-blog",
                "mod-forum",
                "mod-forms",
                "mod-taxonomy",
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
