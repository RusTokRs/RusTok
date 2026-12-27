use super::{
    ManifestError, ManifestManager, ModulesManifest, StorefrontBuildConfig, builtin_module_catalog,
};
use crate::modules::build_registry;
use rustok_build::{BuildRuntimeMode, DeploymentProfile, FrontendArtifactKind, FrontendBuildTool};
use serial_test::serial;
use std::collections::HashMap;
use tempfile::tempdir;

fn manifest_with_modules(slugs: &[&str]) -> ModulesManifest {
    let catalog = builtin_module_catalog();
    let modules = slugs
        .iter()
        .map(|slug| ((*slug).to_string(), catalog.get(slug).unwrap().clone()))
        .collect::<HashMap<_, _>>();

    ModulesManifest {
        schema: 2,
        app: "rustok-server".to_string(),
        modules,
        ..Default::default()
    }
}

#[test]
fn settings_baseline_preserves_owner_paths_in_manifest_errors() {
    let cases: Vec<serde_json::Value> = serde_json::from_str(include_str!(
        "../../../../../crates/libs/rustok-settings/tests/fixtures/settings.json"
    ))
    .unwrap();
    for case in cases {
        let raw = toml::to_string(&serde_json::json!({
            "module": {"slug": "fixture", "version": "0.1.0"},
            "settings": case["schema"],
        }))
        .unwrap();
        let parsed = toml::from_str::<super::ModulePackageManifest>(&raw);
        if case["error"] == "parse" {
            assert!(parsed.is_err());
            continue;
        }
        let package = parsed.unwrap();
        let admission = super::validate_module_package_metadata("fixture", &package);
        let result = admission.and_then(|()| {
            rustok_settings::normalize_module_settings(
                "fixture",
                &package.settings,
                case["input"].clone(),
            )
            .map_err(super::map_module_settings_validation_error)
        });
        let (kind, key) = match result {
            Ok(value) => {
                assert_eq!(value, case["normalized"]);
                continue;
            }
            Err(ManifestError::InvalidModuleSettingKey { key, .. }) => ("key", key),
            Err(ManifestError::InvalidModuleSettingSchema { key, .. }) => ("schema", key),
            Err(ManifestError::InvalidModuleSettingValue { key, .. }) => ("value", key),
            Err(error) => panic!("unexpected manifest error: {error}"),
        };
        assert_eq!(case["error"], kind);
        assert_eq!(case["key"], key);
    }
}

#[test]
fn settings_baseline_preserves_manifest_wire_omissions() {
    let schema = serde_json::json!({
        "type": "array",
        "items": {"type": "object", "properties": {"flag": {"type": "boolean"}}}
    });
    let wire: super::ModuleSettingSpec = serde_json::from_value(schema.clone()).unwrap();
    let encoded = serde_json::to_value(&wire).unwrap();
    assert!(encoded.get("properties").is_none());
    let leaf = &encoded["items"]["properties"]["flag"];
    assert!(leaf.get("properties").is_none());
    assert!(leaf.get("items").is_none());
    let package: super::ModulePackageManifest =
        serde_json::from_value(serde_json::json!({"settings": {"rules": schema.clone()}})).unwrap();
    assert_eq!(
        serde_json::to_value(package).unwrap()["settings"]["rules"],
        encoded
    );
    let canonical: rustok_settings::ModuleSettingSpec = serde_json::from_value(schema).unwrap();
    let projected: rustok_settings::ModuleSettingSpec = wire.into();
    assert_eq!(
        serde_json::to_value(canonical).unwrap(),
        serde_json::to_value(projected).unwrap()
    );
}

#[test]
fn settings_baseline_rejects_nonfinite_toml_defaults_and_options() {
    for (value_type, entry) in [
        ("json", "default = { entries = [nan] }"),
        ("number", "options = [+inf]"),
    ] {
        let raw = format!("[settings.limit]\ntype = \"{value_type}\"\n{entry}\n");
        let error = toml::from_str::<super::ModulePackageManifest>(&raw).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("defaults and options require finite numbers")
        );
    }
}

#[test]
fn settings_baseline_compares_real_packages_with_compiled_schemas() {
    let compiled = rustok_distribution::compiled_module_settings_schemas();
    for (slug, raw) in [
        (
            "blog",
            include_str!("../../../../../crates/modules/rustok-blog/rustok-module.toml"),
        ),
        (
            "forum",
            include_str!("../../../../../crates/modules/rustok-forum/rustok-module.toml"),
        ),
        (
            "seo",
            include_str!("../../../../../crates/modules/rustok-seo/rustok-module.toml"),
        ),
    ] {
        let package: super::ModulePackageManifest = toml::from_str(raw).unwrap();
        super::validate_module_package_metadata(slug, &package).unwrap();
        let schema = package.settings;
        let source = rustok_manifest::parse_module_package_manifest(raw).unwrap();
        let owner: HashMap<String, rustok_settings::ModuleSettingSpec> =
            toml::Value::Table(source.settings.unwrap().into_iter().collect())
                .try_into()
                .unwrap();
        assert_eq!(
            serde_json::to_value(&schema).unwrap(),
            serde_json::to_value(&owner).unwrap()
        );
        if let Some(embedded) = compiled.get(slug) {
            assert_eq!(
                serde_json::to_value(&schema).unwrap(),
                serde_json::to_value(embedded.as_ref().unwrap()).unwrap()
            );
        }
    }
}

fn write_module_manifest(crate_dir: &std::path::Path, contents: &str) {
    std::fs::create_dir_all(crate_dir).unwrap();
    std::fs::write(crate_dir.join("rustok-module.toml"), contents).unwrap();
}

fn write_surface_manifest(crate_dir: &std::path::Path, surface: &str, crate_name: &str) {
    let surface_dir = crate_dir.join(surface);
    std::fs::create_dir_all(&surface_dir).unwrap();
    std::fs::write(
        surface_dir.join("Cargo.toml"),
        format!("[package]\nname = \"{crate_name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n"),
    )
    .unwrap();
}

fn write_locale_bundle(dir: &std::path::Path, locale: &str, value: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        dir.join(format!("{locale}.json")),
        format!("{{\"title\":\"{value}\"}}"),
    )
    .unwrap();
}

#[test]
fn module_slug_accepts_canonical_underscore_format() {
    assert!(rustok_modules::is_valid_static_module_slug("page_builder"));
    assert!(rustok_modules::is_valid_static_module_slug("ai-alloy"));
    assert!(!rustok_modules::is_valid_static_module_slug("PageBuilder"));
    assert!(!rustok_modules::is_valid_static_module_slug("page.builder"));
}

#[test]
#[serial]
fn iggy_connector_is_required_and_registered_as_core() {
    let mut manifest = manifest_with_modules(&["iggy_connector"]);
    let registry =
        rustok_core::ModuleRegistry::new().register(rustok_iggy_connector::IggyConnectorModule);
    ManifestManager::validate_with_registry(&manifest, &registry).unwrap();
    assert!(build_registry().is_core("iggy_connector"));

    manifest.modules.get_mut("iggy_connector").unwrap().required = false;
    assert!(matches!(
        ManifestManager::validate_with_registry(&manifest, &registry),
        Err(ManifestError::RequiredMismatch(details)) if details.contains("iggy_connector")
    ));
}

#[test]
fn builtin_catalog_covers_shipped_inventory_and_all_preset_roots() {
    // The shipped inventory is independent of the active deployment.
    // Built-in projections must still agree with shipped package identity.
    let catalog = builtin_module_catalog();
    for source in [
        include_str!("../../../../../modules.toml"),
        include_str!("../../../../../modules.browser-smoke.toml"),
        include_str!("../../../../../modules.content.toml"),
        include_str!("../../../../../modules.digital-case.toml"),
        include_str!("../../../../../modules.marketplace.toml"),
        include_str!("../../../../../modules.runtime-local.toml"),
    ] {
        let shipped: ModulesManifest = toml::from_str(source).unwrap();
        for (slug, spec) in &shipped.modules {
            let builtin = catalog
                .get(slug.as_str())
                .unwrap_or_else(|| panic!("missing first-party catalog entry: {slug}"));
            assert_eq!(builtin.crate_name, spec.crate_name, "{slug}");
            assert_eq!(builtin.path, spec.path, "{slug}");
            assert_eq!(builtin.source, spec.source, "{slug}");
            assert_eq!(builtin.required, spec.required, "{slug}");
            assert_eq!(
                builtin.runtime.as_deref().unwrap_or("module"),
                spec.runtime.as_deref().unwrap_or("module"),
                "{slug}"
            );
        }
    }
    assert_eq!(catalog["digiseller_connector"].trust_level, "private");
    assert!(
        !catalog.contains_key("security"),
        "Security is not admitted"
    );
    let required = catalog.values().filter(|spec| spec.required).count();
    assert_eq!(required, 14);
    rustok_modules::module_preset_catalog()
        .validate_against(catalog.iter().map(|(slug, spec)| (*slug, spec.required)))
        .unwrap();
}

#[test]
#[serial]
fn reduced_composition_keeps_optional_modules_discoverable() {
    let mut manifest = ManifestManager::load().unwrap();
    manifest.modules.retain(|_, spec| spec.required);
    manifest.settings.default_enabled.clear();
    let installed_before = serde_json::to_value(&manifest).unwrap();
    let catalog = ManifestManager::catalog_modules(&manifest).unwrap();
    rustok_modules::module_preset_catalog()
        .validate_against(
            catalog
                .iter()
                .map(|module| (module.slug.as_str(), module.required)),
        )
        .unwrap();
    for slug in [
        "ai",
        "alloy",
        "pages",
        "page_builder",
        "navigation",
        "party",
        "deal",
        "marketplace",
        "digital_key",
        "digiseller_connector",
        "automation",
        "workflow",
        "finance",
    ] {
        let entry = catalog.iter().find(|module| module.slug == slug).unwrap();
        assert!(!entry.required, "{slug}");
        assert!(!manifest.modules.contains_key(slug), "{slug}");
        assert!(
            entry.version.is_some(),
            "missing package version for {slug}"
        );
    }
    let profile = catalog
        .iter()
        .find(|module| module.slug == "profiles")
        .unwrap();
    assert!(profile.depends_on.iter().any(|slug| slug == "social_graph"));
    assert_eq!(serde_json::to_value(&manifest).unwrap(), installed_before);
}

#[test]
fn required_kernel_cannot_be_removed_from_manifest() {
    let manifest: ModulesManifest =
        toml::from_str(include_str!("../../../../../modules.toml")).unwrap();
    for slug in [
        "modules",
        "auth",
        "cache",
        "channel",
        "email",
        "index",
        "search",
        "outbox",
        "events",
        "tenant",
        "rbac",
        "translation",
        "backup",
    ] {
        let mut candidate = manifest.clone();
        assert!(matches!(
            ManifestManager::uninstall_module(&mut candidate, slug),
            Err(ManifestError::RequiredModule(ref rejected)) if rejected == slug
        ));
        assert!(candidate.modules.contains_key(slug));
    }
    assert!(!manifest.modules["ai"].required);
}

#[test]
fn deployment_build_omits_ai_and_bridge_without_ai_membership() {
    let mut manifest: ModulesManifest =
        toml::from_str(include_str!("../../../../../modules.toml")).unwrap();
    let selected = ManifestManager::build_execution_plan(&manifest);
    assert!(selected.cargo_features.iter().any(|f| f == "mod-ai"));
    assert!(
        selected
            .cargo_features
            .iter()
            .any(|f| f == "ai-translation")
    );
    assert!(
        selected
            .admin_build
            .as_ref()
            .unwrap()
            .cargo_features
            .iter()
            .any(|f| f == "ui-ai")
    );
    manifest.modules.remove("ai");
    let without_ai = ManifestManager::build_execution_plan(&manifest);
    assert!(
        !without_ai
            .cargo_features
            .iter()
            .any(|f| f == "mod-ai" || f == "ai-translation")
    );
    assert!(
        without_ai
            .cargo_features
            .iter()
            .any(|f| f == "mod-translation")
    );
    let admin = without_ai.admin_build.unwrap();
    assert!(!admin.cargo_features.iter().any(|f| f == "ui-ai"));
    assert!(admin.cargo_features.iter().any(|f| f == "ui-blog"));
}

#[cfg(feature = "mod-ai")]
#[test]
#[serial]
fn selected_optional_ai_extension_keeps_runtime_toggle_protection() {
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut manifest: ModulesManifest =
        toml::from_str(include_str!("../../../../../modules.toml")).unwrap();
    let mut ai = manifest.modules.remove("ai").unwrap();
    assert!(!ai.required);
    ai.path = Some(
        workspace
            .join(ai.path.unwrap())
            .to_string_lossy()
            .into_owned(),
    );
    manifest.modules = HashMap::from([("ai".to_owned(), ai)]);
    let registry = rustok_core::ModuleRegistry::new().register(rustok_ai::AiModule);
    assert!(registry.is_core("ai"));
    ManifestManager::validate_with_registry(&manifest, &registry).unwrap();
}

#[test]
fn settings_schema_distinguishes_unknown_module_from_known_empty_schema() {
    let package_dir = tempdir().unwrap();
    write_module_manifest(
        package_dir.path(),
        "[module]\nslug = \"known-empty\"\nname = \"Known\"\nversion = \"0.1.0\"\nownership = \"first_party\"\ntrust_level = \"verified\"\n",
    );
    let mut manifest = ModulesManifest::default();
    manifest.modules.insert(
        "known-empty".to_string(),
        super::ManifestModuleSpec {
            source: "path".to_string(),
            crate_name: "known-empty".to_string(),
            path: Some(package_dir.path().to_string_lossy().into_owned()),
            ..Default::default()
        },
    );
    manifest
        .modules
        .get_mut("known-empty")
        .unwrap()
        .settings_schema
        .insert(
            "unverified".into(),
            super::ModuleSettingSpec {
                value_type: "string".into(),
                ..Default::default()
            },
        );

    assert!(
        ManifestManager::module_settings_schema_from_manifest(&manifest, "known-empty")
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        ManifestManager::module_settings_schema_from_manifest(&manifest, "unknown-fixture"),
        Err(ManifestError::UnknownModule(slug)) if slug == "unknown-fixture"
    ));
    std::fs::remove_file(package_dir.path().join("rustok-module.toml")).unwrap();
    assert!(matches!(
        ManifestManager::module_settings_schema_from_manifest(&manifest, "known-empty"),
        Err(ManifestError::MissingModulePackageManifest { slug, .. }) if slug == "known-empty"
    ));
    manifest.modules.get_mut("known-empty").unwrap().source = "git".into();
    assert!(matches!(
        ManifestManager::module_settings_schema_from_manifest(&manifest, "known-empty"),
        Err(ManifestError::MissingModulePackageManifest { slug, .. }) if slug == "known-empty"
    ));
}

#[test]
#[serial]
fn derives_deployment_surface_contract_from_build_server_flags() {
    let mut manifest = ModulesManifest::default();

    let headless = ManifestManager::deployment_surface_contract(&manifest);
    assert_eq!(headless.profile, DeploymentProfile::HeadlessApi);
    assert!(!headless.embed_admin);
    assert!(!headless.embed_storefront);

    manifest.build.server.embed_admin = true;
    let server_with_admin = ManifestManager::deployment_surface_contract(&manifest);
    assert_eq!(
        server_with_admin.profile,
        DeploymentProfile::ServerWithAdmin
    );
    assert!(server_with_admin.embed_admin);
    assert!(!server_with_admin.embed_storefront);

    manifest.build.server.embed_storefront = true;
    let monolith = ManifestManager::deployment_surface_contract(&manifest);
    assert_eq!(monolith.profile, DeploymentProfile::Monolith);
    assert!(monolith.embed_admin);
    assert!(monolith.embed_storefront);

    manifest.build.server.embed_admin = false;
    let server_with_storefront = ManifestManager::deployment_surface_contract(&manifest);
    assert_eq!(
        server_with_storefront.profile,
        DeploymentProfile::ServerWithStorefront
    );
    assert!(!server_with_storefront.embed_admin);
    assert!(server_with_storefront.embed_storefront);
}

#[test]
#[serial]
fn derives_build_execution_plan_from_manifest() {
    let mut manifest = ModulesManifest {
        app: "rustok-server".to_string(),
        ..ModulesManifest::default()
    };
    manifest.build.profile = "release".to_string();
    manifest.build.target = "x86_64-unknown-linux-gnu".to_string();
    manifest.build.server.embed_admin = true;
    manifest.build.server.embed_storefront = true;

    let plan = ManifestManager::build_execution_plan(&manifest);

    assert_eq!(plan.cargo_package, "rustok-server");
    assert_eq!(plan.cargo_profile, "release");
    assert_eq!(
        plan.cargo_target.as_deref(),
        Some("x86_64-unknown-linux-gnu")
    );
    assert!(plan.cargo_no_default_features);
    assert!(
        plan.cargo_features
            .iter()
            .any(|feature| feature == "embed-admin")
    );
    assert!(
        plan.cargo_features
            .iter()
            .any(|feature| feature == "embed-storefront")
    );
    assert!(
        !plan
            .cargo_features
            .iter()
            .any(|feature| feature == "mod-blog")
    );
    assert!(plan.cargo_command.starts_with(
        "cargo build -p rustok-server --release --target x86_64-unknown-linux-gnu --no-default-features --features "
    ));
    let admin_build = plan.admin_build.expect("expected admin build plan");
    assert_eq!(admin_build.surface, "admin");
    assert_eq!(admin_build.tool, FrontendBuildTool::Trunk);
    assert_eq!(admin_build.workspace_path, "apps/admin");
    assert_eq!(admin_build.artifact_path, "apps/admin/dist");
    assert_eq!(admin_build.artifact_kind, FrontendArtifactKind::Directory);
    assert_eq!(
        admin_build.command,
        "trunk build --release --no-default-features --features csr"
    );

    let storefront_build = plan
        .storefront_build
        .expect("expected storefront build plan");
    assert_eq!(storefront_build.surface, "storefront");
    assert_eq!(storefront_build.tool, FrontendBuildTool::Cargo);
    assert_eq!(storefront_build.package, "rustok-storefront");
    assert_eq!(storefront_build.workspace_path, ".");
    assert_eq!(
        storefront_build.target.as_deref(),
        Some("x86_64-unknown-linux-gnu")
    );
    assert_eq!(
        storefront_build.command,
        "cargo build -p rustok-storefront --release --target x86_64-unknown-linux-gnu --no-default-features --features ssr"
    );
}

#[test]
fn blog_install_selection_controls_native_and_leptos_build_features() {
    let mut manifest = manifest_with_modules(&[]);
    manifest.build.server.embed_admin = true;
    manifest.build.server.embed_storefront = true;
    let before = ManifestManager::build_execution_plan(&manifest);
    let blog = builtin_module_catalog().remove("blog").unwrap();
    let resolved =
        super::validation::apply_required_module_package_manifest("blog", &blog).unwrap();
    assert_eq!(
        resolved.depends_on,
        ["channel", "content", "events", "taxonomy"]
    );
    assert!(
        !resolved
            .depends_on
            .iter()
            .any(|dependency| dependency == "comments")
    );
    manifest.modules.insert("blog".into(), blog);
    let after = ManifestManager::build_execution_plan(&manifest);
    assert!(
        after
            .cargo_features
            .iter()
            .any(|feature| feature == "mod-blog")
    );
    let mut without_blog = after.cargo_features;
    without_blog.retain(|feature| feature != "mod-blog");
    assert_eq!(before.cargo_features, without_blog);
    assert_eq!(
        after.admin_build.unwrap().cargo_features,
        ["csr", "ui-blog"]
    );
    assert_eq!(
        after.storefront_build.unwrap().cargo_features,
        ["ssr", "ui-blog"]
    );
}

#[test]
#[serial]
fn blog_owner_round_trip_preserves_ai_integration_default() {
    let mut manifest = ManifestManager::load().unwrap();
    let defaults = manifest.settings.clone();
    let removal = ManifestManager::preview_uninstall_dependencies(&manifest, "blog").unwrap();
    assert!(removal.blocking_dependents.is_empty());
    ManifestManager::uninstall_module(&mut manifest, "blog").unwrap();
    ManifestManager::validate_candidate_build_selection(&manifest).unwrap();
    assert!(manifest.modules.contains_key("ai") && !manifest.modules.contains_key("blog"));
    let addition = ManifestManager::preview_install_dependencies(&manifest, "blog").unwrap();
    assert!(addition.missing_dependencies.is_empty());
    ManifestManager::install_builtin_module(&mut manifest, "blog", None).unwrap();
    ManifestManager::validate_candidate_build_selection(&manifest).unwrap();
    assert!(!manifest.modules.contains_key("ai_blog_connector"));
    assert_eq!(
        manifest.settings.integration_defaults,
        defaults.integration_defaults
    );
    assert_eq!(manifest.settings.default_enabled, defaults.default_enabled);
}

#[test]
#[serial]
fn forum_install_selection_preserves_shared_taxonomy_and_blog() {
    let manifest = ManifestManager::load().unwrap();
    let mut without = manifest.clone();
    ManifestManager::uninstall_module(&mut without, "forum").unwrap();
    let impact = ManifestManager::preview_install_dependencies(&without, "forum").unwrap();
    assert!(impact.missing_dependencies.is_empty());
    ManifestManager::validate_candidate_build_selection(&without).unwrap();
    let removed = ManifestManager::build_execution_plan(&without);
    ManifestManager::install_builtin_module(&mut without, "forum", Some("0.1.0".into())).unwrap();
    ManifestManager::validate_candidate_build_selection(&without).unwrap();
    let restored = ManifestManager::build_execution_plan(&without);
    for plan in [&removed, &restored] {
        assert!(plan.cargo_features.iter().any(|f| f == "mod-taxonomy"));
        assert!(plan.cargo_features.iter().any(|f| f == "mod-blog"));
        assert!(plan.cargo_no_default_features);
    }
    assert!(!removed.cargo_features.iter().any(|f| f == "mod-forum"));
    assert!(restored.cargo_features.iter().any(|f| f == "mod-forum"));
    let mut expected_admin = vec![
        "csr",
        "ui-blog",
        "ui-forms",
        "ui-ai",
        "ui-order",
        "ui-commerce",
        "ui-seo",
    ];
    if manifest.modules.contains_key("automation") {
        expected_admin.push("ui-automation");
    }
    if manifest.modules.contains_key("digital_key") {
        expected_admin.push("ui-digital-key");
    }
    assert_eq!(removed.admin_build.unwrap().cargo_features, expected_admin);
    expected_admin.insert(2, "ui-forum");
    assert_eq!(restored.admin_build.unwrap().cargo_features, expected_admin);
    assert_eq!(
        removed.storefront_build.unwrap().cargo_features,
        [
            "ssr",
            "ui-blog",
            "forms-intake",
            "ui-profiles",
            "ui-commerce"
        ]
    );
    assert_eq!(
        restored.storefront_build.unwrap().cargo_features,
        [
            "ssr",
            "ui-blog",
            "ui-forum",
            "forms-intake",
            "ui-profiles",
            "ui-commerce"
        ]
    );
}

#[test]
#[serial]
fn forms_install_restores_intake_and_admin_without_removing_email() {
    let manifest = ManifestManager::load().unwrap();
    let mut without = manifest.clone();
    ManifestManager::uninstall_module(&mut without, "forms").unwrap();
    assert!(!without.modules.contains_key("forms"));
    assert!(without.modules.contains_key("email"));
    ManifestManager::validate_candidate_build_selection(&without).unwrap();
    let removed = ManifestManager::build_execution_plan(&without);
    assert!(!removed.cargo_features.iter().any(|f| f == "mod-forms"));
    assert!(
        !removed
            .admin_build
            .unwrap()
            .cargo_features
            .iter()
            .any(|f| f == "ui-forms")
    );
    assert!(
        !removed
            .storefront_build
            .unwrap()
            .cargo_features
            .iter()
            .any(|f| f == "forms-intake")
    );

    ManifestManager::install_builtin_module(&mut without, "forms", Some("0.1.0".into())).unwrap();
    assert_eq!(
        serde_json::to_value(manifest.modules.get("email")).unwrap(),
        serde_json::to_value(without.modules.get("email")).unwrap(),
    );
    ManifestManager::validate_candidate_build_selection(&without).unwrap();
    let restored = ManifestManager::build_execution_plan(&without);
    assert!(restored.cargo_features.iter().any(|f| f == "mod-forms"));
    assert!(
        restored
            .admin_build
            .unwrap()
            .cargo_features
            .iter()
            .any(|f| f == "ui-forms")
    );
    assert!(
        restored
            .storefront_build
            .unwrap()
            .cargo_features
            .iter()
            .any(|f| f == "forms-intake")
    );
    assert!(
        without
            .settings
            .default_enabled
            .iter()
            .any(|slug| slug == "forms")
    );
}

#[test]
#[serial]
fn native_candidate_requires_product_corequisites_even_without_tenant_defaults() {
    let stock = ManifestManager::load().unwrap();
    let mut selection = stock.clone();
    selection
        .modules
        .retain(|slug, spec| spec.required || matches!(slug.as_str(), "product" | "taxonomy"));
    selection.settings.default_enabled.clear();
    selection.build.server.embed_admin = false;
    selection.build.server.embed_storefront = false;
    let error = ManifestManager::validate_candidate_build_selection(&selection).unwrap_err();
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
    ManifestManager::validate_candidate_build_selection(&selection).unwrap();
    assert!(selection.settings.default_enabled.is_empty());

    selection.modules.get_mut("pricing").unwrap().crate_name = "wrong-crate".into();
    let error = ManifestManager::validate_candidate_build_selection(&selection).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("release crate identity mismatch")
    );
}

#[test]
#[serial]
fn native_candidate_detects_tax_pulled_by_cart_even_when_explicit_tax_feature_is_filtered() {
    let mut manifest = ManifestManager::load().unwrap();
    // Deliberately invalid membership: exercise feature preflight independently.
    manifest.modules.remove("tax").unwrap();
    let plan = ManifestManager::build_execution_plan(&manifest);
    assert!(
        !plan
            .cargo_features
            .iter()
            .any(|feature| feature == "mod-tax")
    );
    assert!(
        plan.cargo_features
            .iter()
            .any(|feature| feature == "mod-cart")
    );
    assert!(matches!(
        ManifestManager::validate_candidate_build_selection(&manifest),
        Err(ManifestError::InvalidBuildSurface(reason))
            if reason.contains("retained without membership: [tax]")
    ));
}

#[test]
#[serial]
fn native_candidate_rejects_unmanaged_retained_features_and_missing_runtime_features() {
    let mut manifest = ManifestManager::load().unwrap();
    ManifestManager::uninstall_module(&mut manifest, "forum").unwrap();
    ManifestManager::validate_candidate_build_selection(&manifest).unwrap();

    // The pilot intentionally retains unmanaged Cargo defaults. An absent
    // unrelated module must not be silently compiled into this candidate.
    manifest.modules.remove("media").unwrap();
    let error = ManifestManager::validate_candidate_build_selection(&manifest).unwrap_err();
    assert!(matches!(error, ManifestError::InvalidBuildSurface(reason)
            if reason.contains("retained without membership: [media]")));

    let mut manifest = ManifestManager::load().unwrap();
    let mut missing = manifest.modules["forum"].clone();
    missing.path = Some("crates/modules/rustok-candidate-test-absent".to_owned());
    missing.entry_type = Some("CandidateTestModule".to_owned());
    manifest
        .modules
        .insert("candidate_test".to_owned(), missing);
    let error = ManifestManager::validate_candidate_build_selection(&manifest).unwrap_err();
    assert!(matches!(error, ManifestError::InvalidBuildSurface(reason)
            if reason.contains("missing runtime features: [candidate_test]")));

    let mut manifest = ManifestManager::load().unwrap();
    manifest.app = "different-build-package".to_owned();
    assert!(matches!(
        ManifestManager::validate_candidate_build_selection(&manifest),
        Err(ManifestError::InvalidBuildSurface(_))
    ));
}

// Use an intentionally invalid build surface to force late validation
// failure after each proposed change. The caller must retain its exact
// prior composition, including the default-enabled list and version pins.
#[test]
#[serial]
fn rejected_forum_membership_and_version_changes_preserve_manifest() {
    let manifest = ManifestManager::load().unwrap();
    let mut without = manifest.clone();
    ManifestManager::uninstall_module(&mut without, "forum").unwrap();

    without.build.admin.stack = "unsupported-test-stack".to_string();
    assert!(matches!(
        ManifestManager::validate(&without),
        Err(ManifestError::InvalidBuildSurface(_))
    ));
    let before = serde_json::to_value(&without).unwrap();
    assert!(matches!(
        ManifestManager::install_builtin_module(&mut without, "forum", Some("0.1.0".into())),
        Err(ManifestError::InvalidBuildSurface(_))
    ));
    assert_eq!(serde_json::to_value(&without).unwrap(), before);
    assert!(!without.modules.contains_key("forum"));

    let mut with = manifest;
    with.build.admin.stack = "unsupported-test-stack".to_string();
    let before = serde_json::to_value(&with).unwrap();
    assert!(matches!(
        ManifestManager::uninstall_module(&mut with, "forum"),
        Err(ManifestError::InvalidBuildSurface(_))
    ));
    assert_eq!(serde_json::to_value(&with).unwrap(), before);

    // An invalid version or invalid build surface must not change the pin.
    assert!(ManifestManager::upgrade_module(&mut with, "forum", "0.1.1".into()).is_err());
    assert_eq!(serde_json::to_value(&with).unwrap(), before);
}

#[test]
#[serial]
fn native_version_commands_cannot_relabel_the_selected_package() {
    let manifest = ManifestManager::load().unwrap();
    let mut absent = manifest.clone();
    ManifestManager::uninstall_module(&mut absent, "forum").unwrap();
    let prior = serde_json::to_value(&absent).unwrap();
    assert!(matches!(
        ManifestManager::install_builtin_module(&mut absent, "forum", Some("9.9.9".into())),
        Err(ManifestError::RequestedModuleVersionUnavailable { slug, requested, available })
            if slug == "forum" && requested == "9.9.9" && available == "0.1.0"
    ));
    assert_eq!(serde_json::to_value(&absent).unwrap(), prior);
    ManifestManager::install_builtin_module(&mut absent, "forum", Some("0.1.0".into())).unwrap();
    assert_eq!(absent.modules["forum"].version.as_deref(), Some("0.1.0"));

    // Even an incorrect historical pin is not package version evidence.
    let mut installed = manifest;
    installed.modules.get_mut("forum").unwrap().version = Some("9.8.7".into());
    let prior = serde_json::to_value(&installed).unwrap();
    for requested in [">=0.1.0", "9.9.9"] {
        assert!(matches!(
            ManifestManager::upgrade_module(&mut installed, "forum", requested.into()),
            Err(ManifestError::InvalidModuleVersion { .. }
                | ManifestError::RequestedModuleVersionUnavailable { .. })
        ));
        assert_eq!(serde_json::to_value(&installed).unwrap(), prior);
    }
    ManifestManager::upgrade_module(&mut installed, "forum", "0.1.0".into()).unwrap();
    assert_eq!(installed.modules["forum"].version.as_deref(), Some("0.1.0"));
}

#[test]
fn derives_single_role_build_plans_without_cross_role_surfaces() {
    let mut manifest = ModulesManifest {
        app: "rustok-server".to_string(),
        ..ModulesManifest::default()
    };
    manifest.build.server.embed_admin = true;
    manifest.build.server.embed_storefront = true;

    let worker = ManifestManager::role_build_plan(&manifest, BuildRuntimeMode::Worker);
    assert_eq!(worker.profile, DeploymentProfile::Worker);
    assert_eq!(worker.execution_plan.runtime_mode, BuildRuntimeMode::Worker);
    assert!(worker.execution_plan.cargo_no_default_features);
    assert!(
        !worker
            .execution_plan
            .cargo_features
            .iter()
            .any(|feature| feature.starts_with("embed-"))
    );
    assert!(worker.execution_plan.admin_build.is_none());
    assert!(worker.execution_plan.storefront_build.is_none());

    let admin = ManifestManager::role_build_plan(&manifest, BuildRuntimeMode::AdminSsr);
    assert_eq!(admin.profile, DeploymentProfile::ServerWithAdmin);
    assert_eq!(
        admin.execution_plan.runtime_mode,
        BuildRuntimeMode::AdminSsr
    );
    assert!(
        admin
            .execution_plan
            .cargo_features
            .iter()
            .any(|feature| feature == "embed-admin")
    );
    assert!(
        !admin
            .execution_plan
            .cargo_features
            .iter()
            .any(|feature| feature == "embed-storefront")
    );
    assert!(admin.execution_plan.storefront_build.is_none());
}

#[test]
#[serial]
fn rejects_standalone_admin_without_redirect_uris() {
    let mut manifest = ModulesManifest::default();
    manifest.build.server.embed_admin = false;
    manifest.build.admin.stack = "next".to_string();
    manifest.build.admin.public_url = "http://localhost:3001".to_string();

    let result = ManifestManager::validate(&manifest);

    assert!(matches!(
        result,
        Err(ManifestError::InvalidBuildSurface(message))
        if message.contains("build.admin.redirect_uris")
    ));
}

#[test]
#[serial]
fn allows_standalone_surfaces_with_public_oauth_config() {
    let mut manifest = ModulesManifest::default();
    manifest.build.server.embed_admin = false;
    manifest.build.server.embed_storefront = false;
    manifest.build.admin.stack = "next".to_string();
    manifest.build.admin.public_url = "http://localhost:3001".to_string();
    manifest.build.admin.redirect_uris = vec!["http://localhost:3001/auth/callback".to_string()];
    manifest.build.storefront = vec![StorefrontBuildConfig {
        id: "default".to_string(),
        stack: "next".to_string(),
        public_url: "http://localhost:3000".to_string(),
        redirect_uris: vec!["http://localhost:3000/auth/callback".to_string()],
    }];

    let result = ManifestManager::validate(&manifest);

    assert!(result.is_ok(), "expected valid standalone surface config");
}

#[test]
#[serial]
fn allows_registry_superset_when_optional_module_is_removed_from_manifest() {
    let registry = build_registry();
    let manifest = manifest_with_modules(&[
        "index",
        "outbox",
        "content",
        "taxonomy",
        "tax",
        "cart",
        "customer",
        "product",
        "region",
        "pricing",
        "inventory",
        "order",
        "payment",
        "fulfillment",
        "commerce",
        "pages",
        "tenant",
        "rbac",
    ]);

    let result = ManifestManager::validate_with_registry(&manifest, &registry);
    assert!(
        result.is_ok(),
        "optional registry modules may be absent from manifest"
    );
}

#[test]
#[serial]
fn uninstall_removes_default_enabled_entry() {
    let mut manifest = manifest_with_modules(&[
        "index",
        "outbox",
        "content",
        "taxonomy",
        "tax",
        "cart",
        "customer",
        "product",
        "region",
        "pricing",
        "inventory",
        "order",
        "payment",
        "fulfillment",
        "commerce",
        "pages",
        "tenant",
        "rbac",
    ]);
    manifest.settings.default_enabled = vec![
        "content".to_string(),
        "tax".to_string(),
        "cart".to_string(),
        "customer".to_string(),
        "product".to_string(),
        "region".to_string(),
        "pricing".to_string(),
        "inventory".to_string(),
        "order".to_string(),
        "payment".to_string(),
        "fulfillment".to_string(),
        "commerce".to_string(),
        "pages".to_string(),
    ];

    ManifestManager::uninstall_module(&mut manifest, "pages").unwrap();

    assert!(
        !manifest
            .settings
            .default_enabled
            .iter()
            .any(|slug| slug == "pages")
    );
}

#[test]
#[serial]
fn install_builtin_module_restores_catalog_defaults() {
    let mut manifest = manifest_with_modules(&["index", "outbox", "content", "tenant", "rbac"]);

    ManifestManager::install_builtin_module(&mut manifest, "pages", None).unwrap();

    assert!(manifest.modules.contains_key("pages"));
    assert!(
        manifest
            .settings
            .default_enabled
            .iter()
            .any(|slug| slug == "pages")
    );
}

#[test]
#[serial]
fn catalog_modules_overlay_metadata_from_rustok_module_manifest() {
    let temp = tempdir().unwrap();
    let manifest_path = temp.path().join("modules.toml");
    let crate_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-blog");
    std::fs::create_dir_all(&crate_dir).unwrap();
    std::fs::write(
        crate_dir.join("rustok-module.toml"),
        r#"[module]
ownership = "third_party"
trust_level = "private"
recommended_admin_surfaces = ["custom-admin"]
showcase_admin_surfaces = ["next-admin", "storybook"]

[marketplace]
category = "editorial"
tags = ["editorial", "stories", "news"]
icon = "https://cdn.example.test/modules/blog/icon.svg"
banner = "https://cdn.example.test/modules/blog/banner.png"
screenshots = [
  "https://cdn.example.test/modules/blog/screenshot-1.png",
  "https://cdn.example.test/modules/blog/screenshot-2.png",
]
"#,
    )
    .unwrap();

    let mut manifest = manifest_with_modules(&[
        "index", "outbox", "blog", "content", "comments", "tenant", "rbac",
    ]);
    manifest.modules.get_mut("blog").unwrap().path = Some("crates/modules/rustok-blog".to_string());
    ManifestManager::save_to_path(&manifest_path, &manifest).unwrap();

    let previous = std::env::var("RUSTOK_MODULES_MANIFEST").ok();
    unsafe {
        std::env::set_var("RUSTOK_MODULES_MANIFEST", &manifest_path);
    }

    let result = ManifestManager::catalog_modules(&manifest).unwrap();

    match previous {
        Some(value) => unsafe {
            std::env::set_var("RUSTOK_MODULES_MANIFEST", value);
        },
        None => unsafe {
            std::env::remove_var("RUSTOK_MODULES_MANIFEST");
        },
    }

    let blog = result
        .into_iter()
        .find(|module| module.slug == "blog")
        .unwrap();
    assert_eq!(blog.ownership, "third_party");
    assert_eq!(blog.trust_level, "private");
    assert_eq!(blog.category.as_deref(), Some("editorial"));
    assert_eq!(blog.tags, vec!["editorial", "news", "stories"]);
    assert_eq!(
        blog.icon_url.as_deref(),
        Some("https://cdn.example.test/modules/blog/icon.svg")
    );
    assert_eq!(
        blog.banner_url.as_deref(),
        Some("https://cdn.example.test/modules/blog/banner.png")
    );
    assert_eq!(
        blog.screenshots,
        vec![
            "https://cdn.example.test/modules/blog/screenshot-1.png",
            "https://cdn.example.test/modules/blog/screenshot-2.png",
        ]
    );
    assert_eq!(blog.recommended_admin_surfaces, vec!["custom-admin"]);
    assert_eq!(
        blog.showcase_admin_surfaces,
        vec!["next-admin", "storybook"]
    );
}

fn catalog_modules_error_for_blog_manifest(contents: &str) -> ManifestError {
    let temp = tempdir().unwrap();
    let manifest_path = temp.path().join("modules.toml");
    let crate_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-blog");
    write_module_manifest(&crate_dir, contents);

    let mut manifest = manifest_with_modules(&[
        "index", "outbox", "blog", "content", "comments", "tenant", "rbac",
    ]);
    manifest.modules.get_mut("blog").unwrap().path = Some("crates/modules/rustok-blog".to_string());
    ManifestManager::save_to_path(&manifest_path, &manifest).unwrap();

    let previous = std::env::var("RUSTOK_MODULES_MANIFEST").ok();
    unsafe {
        std::env::set_var("RUSTOK_MODULES_MANIFEST", &manifest_path);
    }

    let result = ManifestManager::catalog_modules(&manifest);

    match previous {
        Some(value) => unsafe {
            std::env::set_var("RUSTOK_MODULES_MANIFEST", value);
        },
        None => unsafe {
            std::env::remove_var("RUSTOK_MODULES_MANIFEST");
        },
    }

    result.expect_err("catalog metadata should fail validation")
}

#[test]
#[serial]
fn catalog_modules_reject_short_marketplace_description() {
    let error = catalog_modules_error_for_blog_manifest(
        r#"[module]
description = "Too short"
ownership = "third_party"
trust_level = "private"
"#,
    );

    assert!(matches!(
        error,
        ManifestError::InvalidModuleMarketplaceMetadata {
            slug,
            field,
            reason,
        } if slug == "blog"
            && field == "description"
            && reason.contains("at least 20 characters")
    ));
}

#[test]
#[serial]
fn catalog_modules_reject_non_svg_marketplace_icon() {
    let error = catalog_modules_error_for_blog_manifest(
        r#"[module]
description = "Blog metadata description is long enough."
ownership = "third_party"
trust_level = "private"

[marketplace]
icon = "https://cdn.example.test/modules/blog/icon.png"
"#,
    );

    assert!(matches!(
        error,
        ManifestError::InvalidModuleMarketplaceMetadata {
            slug,
            field,
            reason,
        } if slug == "blog"
            && field == "icon"
            && reason.contains(".svg")
    ));
}

#[test]
#[serial]
fn catalog_modules_reject_invalid_marketplace_screenshot_url() {
    let error = catalog_modules_error_for_blog_manifest(
        r#"[module]
description = "Blog metadata description is long enough."
ownership = "third_party"
trust_level = "private"

[marketplace]
screenshots = ["not-a-url"]
"#,
    );

    assert!(matches!(
        error,
        ManifestError::InvalidModuleMarketplaceMetadata {
            slug,
            field,
            reason,
        } if slug == "blog"
            && field == "screenshots[0]"
            && reason.contains("valid absolute URL")
    ));
}

#[test]
#[serial]
fn validate_overlays_server_entrypoints_from_rustok_module_manifest() {
    let temp = tempdir().unwrap();
    let blog_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-blog");
    let content_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-content");
    let manifest_path = temp.path().join("modules.toml");
    write_module_manifest(
        &blog_dir,
        r#"[module]
slug = "blog"
name = "Blog"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"

[crate]
entry_type = "BlogModule"

[provides.graphql]
query = "graphql::BlogQuery"
mutation = "graphql::BlogMutation"

[provides.http]
routes = "controllers::routes"
webhook_routes = "controllers::webhook_routes"
"#,
    );
    write_module_manifest(
        &content_dir,
        r#"[module]
slug = "content"
name = "Content"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"
"#,
    );

    let mut manifest = manifest_with_modules(&[
        "index", "outbox", "blog", "content", "comments", "tenant", "rbac",
    ]);
    manifest.modules.get_mut("blog").unwrap().path = Some("crates/modules/rustok-blog".to_string());
    manifest.modules.get_mut("content").unwrap().path =
        Some("crates/modules/rustok-content".to_string());
    ManifestManager::save_to_path(&manifest_path, &manifest).unwrap();

    let previous = std::env::var("RUSTOK_MODULES_MANIFEST").ok();
    unsafe {
        std::env::set_var("RUSTOK_MODULES_MANIFEST", &manifest_path);
    }

    let result = ManifestManager::load()
        .and_then(|loaded| {
            ManifestManager::validate(&loaded)?;
            super::resolve_module_specs(&loaded)
        })
        .map(|specs| specs.get("blog").cloned());

    match previous {
        Some(value) => unsafe {
            std::env::set_var("RUSTOK_MODULES_MANIFEST", value);
        },
        None => unsafe {
            std::env::remove_var("RUSTOK_MODULES_MANIFEST");
        },
    }

    let blog = result
        .expect("manifest should validate with explicit server entry points")
        .expect("blog spec");
    assert_eq!(blog.entry_type.as_deref(), Some("rustok_blog::BlogModule"));
    assert_eq!(
        blog.graphql_query_type.as_deref(),
        Some("rustok_blog::graphql::BlogQuery")
    );
    assert_eq!(
        blog.graphql_mutation_type.as_deref(),
        Some("rustok_blog::graphql::BlogMutation")
    );
    assert_eq!(
        blog.http_routes_fn.as_deref(),
        Some("rustok_blog::controllers::routes")
    );
    assert_eq!(
        blog.http_webhook_routes_fn.as_deref(),
        Some("rustok_blog::controllers::webhook_routes")
    );
}

#[test]
#[serial]
fn catalog_modules_require_rustok_module_manifest_for_path_modules() {
    let temp = tempdir().unwrap();
    let manifest_path = temp.path().join("modules.toml");
    let crate_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-blog");
    std::fs::create_dir_all(&crate_dir).unwrap();

    let mut manifest = manifest_with_modules(&[
        "index", "outbox", "blog", "content", "comments", "tenant", "rbac",
    ]);
    manifest.modules.get_mut("blog").unwrap().path = Some("crates/modules/rustok-blog".to_string());
    ManifestManager::save_to_path(&manifest_path, &manifest).unwrap();

    let previous = std::env::var("RUSTOK_MODULES_MANIFEST").ok();
    unsafe {
        std::env::set_var("RUSTOK_MODULES_MANIFEST", &manifest_path);
    }

    let result = ManifestManager::catalog_modules(&manifest);

    match previous {
        Some(value) => unsafe {
            std::env::set_var("RUSTOK_MODULES_MANIFEST", value);
        },
        None => unsafe {
            std::env::remove_var("RUSTOK_MODULES_MANIFEST");
        },
    }

    assert!(matches!(
        result,
        Err(ManifestError::MissingModulePackageManifest { slug, .. }) if slug == "blog"
    ));
}

#[test]
#[serial]
fn catalog_modules_reject_conflicting_admin_surface_metadata() {
    let temp = tempdir().unwrap();
    let manifest_path = temp.path().join("modules.toml");
    let crate_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-blog");
    std::fs::create_dir_all(&crate_dir).unwrap();
    std::fs::write(
        crate_dir.join("rustok-module.toml"),
        r#"[module]
ownership = "first_party"
trust_level = "verified"
recommended_admin_surfaces = ["leptos-admin", "next-admin"]
showcase_admin_surfaces = ["next-admin"]
"#,
    )
    .unwrap();

    let mut manifest = manifest_with_modules(&[
        "index", "outbox", "blog", "content", "comments", "tenant", "rbac",
    ]);
    manifest.modules.get_mut("blog").unwrap().path = Some("crates/modules/rustok-blog".to_string());
    ManifestManager::save_to_path(&manifest_path, &manifest).unwrap();

    let previous = std::env::var("RUSTOK_MODULES_MANIFEST").ok();
    unsafe {
        std::env::set_var("RUSTOK_MODULES_MANIFEST", &manifest_path);
    }

    let result = ManifestManager::catalog_modules(&manifest);

    match previous {
        Some(value) => unsafe {
            std::env::set_var("RUSTOK_MODULES_MANIFEST", value);
        },
        None => unsafe {
            std::env::remove_var("RUSTOK_MODULES_MANIFEST");
        },
    }

    assert!(matches!(
        result,
        Err(ManifestError::ConflictingModuleAdminSurface { slug, surface })
            if slug == "blog" && surface == "next-admin"
    ));
}

#[test]
#[serial]
fn validate_module_settings_applies_defaults_from_module_manifest() {
    let temp = tempdir().unwrap();
    let blog_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-blog");
    let manifest_path = temp.path().join("modules.toml");
    write_module_manifest(
        &blog_dir,
        r#"[module]
slug = "blog"
name = "Blog"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"

[settings]
posts_per_page = { type = "integer", default = 20, min = 1, max = 100 }
show_author = { type = "boolean", default = true }
"#,
    );

    let mut manifest = manifest_with_modules(&[
        "index", "outbox", "blog", "content", "comments", "tenant", "rbac",
    ]);
    manifest.modules.get_mut("blog").unwrap().path = Some("crates/modules/rustok-blog".to_string());
    ManifestManager::save_to_path(&manifest_path, &manifest).unwrap();

    let previous = std::env::var("RUSTOK_MODULES_MANIFEST").ok();
    unsafe {
        std::env::set_var("RUSTOK_MODULES_MANIFEST", &manifest_path);
    }

    let result = ManifestManager::validate_module_settings("blog", serde_json::json!({}));

    match previous {
        Some(value) => unsafe {
            std::env::set_var("RUSTOK_MODULES_MANIFEST", value);
        },
        None => unsafe {
            std::env::remove_var("RUSTOK_MODULES_MANIFEST");
        },
    }

    let settings = result.expect("settings should be normalized from defaults");
    assert_eq!(settings["posts_per_page"], serde_json::json!(20));
    assert_eq!(settings["show_author"], serde_json::json!(true));
}

#[test]
#[serial]
fn validate_module_settings_rejects_unknown_keys() {
    let temp = tempdir().unwrap();
    let blog_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-blog");
    let manifest_path = temp.path().join("modules.toml");
    write_module_manifest(
        &blog_dir,
        r#"[module]
slug = "blog"
name = "Blog"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"

[settings]
posts_per_page = { type = "integer", default = 20, min = 1, max = 100 }
"#,
    );

    let mut manifest = manifest_with_modules(&[
        "index", "outbox", "blog", "content", "comments", "tenant", "rbac",
    ]);
    manifest.modules.get_mut("blog").unwrap().path = Some("crates/modules/rustok-blog".to_string());
    ManifestManager::save_to_path(&manifest_path, &manifest).unwrap();

    let previous = std::env::var("RUSTOK_MODULES_MANIFEST").ok();
    unsafe {
        std::env::set_var("RUSTOK_MODULES_MANIFEST", &manifest_path);
    }

    let result =
        ManifestManager::validate_module_settings("blog", serde_json::json!({ "unknown": true }));

    match previous {
        Some(value) => unsafe {
            std::env::set_var("RUSTOK_MODULES_MANIFEST", value);
        },
        None => unsafe {
            std::env::remove_var("RUSTOK_MODULES_MANIFEST");
        },
    }

    assert!(matches!(
        result,
        Err(ManifestError::InvalidModuleSettingValue { slug, key, .. })
            if slug == "blog" && key == "unknown"
    ));
}

#[test]
#[serial]
fn validate_module_settings_rejects_out_of_range_values() {
    let temp = tempdir().unwrap();
    let blog_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-blog");
    let manifest_path = temp.path().join("modules.toml");
    write_module_manifest(
        &blog_dir,
        r#"[module]
slug = "blog"
name = "Blog"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"

[settings]
posts_per_page = { type = "integer", default = 20, min = 1, max = 100 }
"#,
    );

    let mut manifest = manifest_with_modules(&[
        "index", "outbox", "blog", "content", "comments", "tenant", "rbac",
    ]);
    manifest.modules.get_mut("blog").unwrap().path = Some("crates/modules/rustok-blog".to_string());
    ManifestManager::save_to_path(&manifest_path, &manifest).unwrap();

    let previous = std::env::var("RUSTOK_MODULES_MANIFEST").ok();
    unsafe {
        std::env::set_var("RUSTOK_MODULES_MANIFEST", &manifest_path);
    }

    let result = ManifestManager::validate_module_settings(
        "blog",
        serde_json::json!({ "posts_per_page": 1000 }),
    );

    match previous {
        Some(value) => unsafe {
            std::env::set_var("RUSTOK_MODULES_MANIFEST", value);
        },
        None => unsafe {
            std::env::remove_var("RUSTOK_MODULES_MANIFEST");
        },
    }

    assert!(matches!(
        result,
        Err(ManifestError::InvalidModuleSettingValue { slug, key, .. })
            if slug == "blog" && key == "posts_per_page"
    ));
}

#[test]
#[serial]
fn validate_module_settings_rejects_values_outside_declared_options() {
    let temp = tempdir().unwrap();
    let blog_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-blog");
    let manifest_path = temp.path().join("modules.toml");
    write_module_manifest(
        &blog_dir,
        r#"[module]
slug = "blog"
name = "Blog"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"

[settings]
layout = { type = "string", default = "grid", options = ["grid", "list"] }
"#,
    );

    let mut manifest = manifest_with_modules(&[
        "index", "outbox", "blog", "content", "comments", "tenant", "rbac",
    ]);
    manifest.modules.get_mut("blog").unwrap().path = Some("crates/modules/rustok-blog".to_string());
    ManifestManager::save_to_path(&manifest_path, &manifest).unwrap();

    let previous = std::env::var("RUSTOK_MODULES_MANIFEST").ok();
    unsafe {
        std::env::set_var("RUSTOK_MODULES_MANIFEST", &manifest_path);
    }

    let result =
        ManifestManager::validate_module_settings("blog", serde_json::json!({ "layout": "hero" }));

    match previous {
        Some(value) => unsafe {
            std::env::set_var("RUSTOK_MODULES_MANIFEST", value);
        },
        None => unsafe {
            std::env::remove_var("RUSTOK_MODULES_MANIFEST");
        },
    }

    assert!(matches!(
        result,
        Err(ManifestError::InvalidModuleSettingValue { slug, key, reason })
            if slug == "blog"
                && key == "layout"
                && reason.contains("must be one of")
    ));
}

#[test]
#[serial]
fn validate_rejects_setting_schema_with_default_outside_declared_options() {
    let temp = tempdir().unwrap();
    let blog_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-blog");
    let manifest_path = temp.path().join("modules.toml");
    write_module_manifest(
        &blog_dir,
        r#"[module]
slug = "blog"
name = "Blog"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"

[settings]
layout = { type = "string", default = "hero", options = ["grid", "list"] }
"#,
    );

    let mut manifest = manifest_with_modules(&[
        "index", "outbox", "blog", "content", "comments", "tenant", "rbac",
    ]);
    manifest.modules.get_mut("blog").unwrap().path = Some("crates/modules/rustok-blog".to_string());
    ManifestManager::save_to_path(&manifest_path, &manifest).unwrap();

    let previous = std::env::var("RUSTOK_MODULES_MANIFEST").ok();
    unsafe {
        std::env::set_var("RUSTOK_MODULES_MANIFEST", &manifest_path);
    }

    let result = ManifestManager::validate_module_settings("blog", serde_json::json!({}));

    match previous {
        Some(value) => unsafe {
            std::env::set_var("RUSTOK_MODULES_MANIFEST", value);
        },
        None => unsafe {
            std::env::remove_var("RUSTOK_MODULES_MANIFEST");
        },
    }

    assert!(matches!(
        result,
        Err(ManifestError::InvalidModuleSettingSchema { slug, key, reason })
            if slug == "blog"
                && key == "layout"
                && reason.contains("default must be one of the declared options")
    ));
}

#[test]
#[serial]
fn validate_module_settings_rejects_unknown_object_keys_outside_declared_shape() {
    let temp = tempdir().unwrap();
    let blog_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-blog");
    let manifest_path = temp.path().join("modules.toml");
    write_module_manifest(
        &blog_dir,
        r#"[module]
slug = "blog"
name = "Blog"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"

[settings]
seo = { type = "object", object_keys = ["meta_title", "meta_description", "indexable"] }
"#,
    );

    let mut manifest = manifest_with_modules(&[
        "index", "outbox", "blog", "content", "comments", "tenant", "rbac",
    ]);
    manifest.modules.get_mut("blog").unwrap().path = Some("crates/modules/rustok-blog".to_string());
    ManifestManager::save_to_path(&manifest_path, &manifest).unwrap();

    let previous = std::env::var("RUSTOK_MODULES_MANIFEST").ok();
    unsafe {
        std::env::set_var("RUSTOK_MODULES_MANIFEST", &manifest_path);
    }

    let result = ManifestManager::validate_module_settings(
        "blog",
        serde_json::json!({
            "seo": {
                "meta_title": "Welcome",
                "unknown": true
            }
        }),
    );

    match previous {
        Some(value) => unsafe {
            std::env::set_var("RUSTOK_MODULES_MANIFEST", value);
        },
        None => unsafe {
            std::env::remove_var("RUSTOK_MODULES_MANIFEST");
        },
    }

    assert!(matches!(
        result,
        Err(ManifestError::InvalidModuleSettingValue { slug, key, reason })
            if slug == "blog"
                && key == "seo"
                && reason.contains("unknown object key 'unknown'")
    ));
}

#[test]
#[serial]
fn validate_module_settings_rejects_array_items_that_do_not_match_declared_item_type() {
    let temp = tempdir().unwrap();
    let blog_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-blog");
    let manifest_path = temp.path().join("modules.toml");
    write_module_manifest(
        &blog_dir,
        r#"[module]
slug = "blog"
name = "Blog"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"

[settings]
featured_post_ids = { type = "array", item_type = "string", default = [] }
"#,
    );

    let mut manifest = manifest_with_modules(&[
        "index", "outbox", "blog", "content", "comments", "tenant", "rbac",
    ]);
    manifest.modules.get_mut("blog").unwrap().path = Some("crates/modules/rustok-blog".to_string());
    ManifestManager::save_to_path(&manifest_path, &manifest).unwrap();

    let previous = std::env::var("RUSTOK_MODULES_MANIFEST").ok();
    unsafe {
        std::env::set_var("RUSTOK_MODULES_MANIFEST", &manifest_path);
    }

    let result = ManifestManager::validate_module_settings(
        "blog",
        serde_json::json!({ "featured_post_ids": ["post-1", 2] }),
    );

    match previous {
        Some(value) => unsafe {
            std::env::set_var("RUSTOK_MODULES_MANIFEST", value);
        },
        None => unsafe {
            std::env::remove_var("RUSTOK_MODULES_MANIFEST");
        },
    }

    assert!(matches!(
        result,
        Err(ManifestError::InvalidModuleSettingValue { slug, key, reason })
            if slug == "blog"
                && key == "featured_post_ids"
                && reason.contains("array item at index 1 must be string")
    ));
}

#[test]
#[serial]
fn validate_rejects_setting_schema_with_item_type_on_non_array_setting() {
    let temp = tempdir().unwrap();
    let blog_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-blog");
    let manifest_path = temp.path().join("modules.toml");
    write_module_manifest(
        &blog_dir,
        r#"[module]
slug = "blog"
name = "Blog"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"

[settings]
seo = { type = "object", item_type = "string" }
"#,
    );

    let mut manifest = manifest_with_modules(&[
        "index", "outbox", "blog", "content", "comments", "tenant", "rbac",
    ]);
    manifest.modules.get_mut("blog").unwrap().path = Some("crates/modules/rustok-blog".to_string());
    ManifestManager::save_to_path(&manifest_path, &manifest).unwrap();

    let previous = std::env::var("RUSTOK_MODULES_MANIFEST").ok();
    unsafe {
        std::env::set_var("RUSTOK_MODULES_MANIFEST", &manifest_path);
    }

    let result = ManifestManager::validate_module_settings("blog", serde_json::json!({}));

    match previous {
        Some(value) => unsafe {
            std::env::set_var("RUSTOK_MODULES_MANIFEST", value);
        },
        None => unsafe {
            std::env::remove_var("RUSTOK_MODULES_MANIFEST");
        },
    }

    assert!(matches!(
        result,
        Err(ManifestError::InvalidModuleSettingSchema { slug, key, reason })
            if slug == "blog"
                && key == "seo"
                && reason.contains("item_type is only supported for array settings")
    ));
}

#[test]
#[serial]
fn validate_module_settings_rejects_nested_object_property_type_mismatch() {
    let temp = tempdir().unwrap();
    let blog_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-blog");
    let manifest_path = temp.path().join("modules.toml");
    write_module_manifest(
        &blog_dir,
        r#"[module]
slug = "blog"
name = "Blog"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"

[settings]
seo = { type = "object", properties = { meta_title = { type = "string" }, indexable = { type = "boolean", default = true } } }
"#,
    );

    let mut manifest = manifest_with_modules(&[
        "index", "outbox", "blog", "content", "comments", "tenant", "rbac",
    ]);
    manifest.modules.get_mut("blog").unwrap().path = Some("crates/modules/rustok-blog".to_string());
    ManifestManager::save_to_path(&manifest_path, &manifest).unwrap();

    let previous = std::env::var("RUSTOK_MODULES_MANIFEST").ok();
    unsafe {
        std::env::set_var("RUSTOK_MODULES_MANIFEST", &manifest_path);
    }

    let result = ManifestManager::validate_module_settings(
        "blog",
        serde_json::json!({
            "seo": {
                "meta_title": 42
            }
        }),
    );

    match previous {
        Some(value) => unsafe {
            std::env::set_var("RUSTOK_MODULES_MANIFEST", value);
        },
        None => unsafe {
            std::env::remove_var("RUSTOK_MODULES_MANIFEST");
        },
    }

    assert!(matches!(
        result,
        Err(ManifestError::InvalidModuleSettingValue { slug, key, reason })
            if slug == "blog"
                && key == "seo.meta_title"
                && reason.contains("expected") && reason.contains("string")
    ));
}

#[test]
#[serial]
fn validate_module_settings_rejects_nested_array_item_schema_mismatch() {
    let temp = tempdir().unwrap();
    let blog_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-blog");
    let manifest_path = temp.path().join("modules.toml");
    write_module_manifest(
        &blog_dir,
        r#"[module]
slug = "blog"
name = "Blog"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"

[settings]
content_blocks = { type = "array", items = { type = "object", properties = { kind = { type = "string" }, enabled = { type = "boolean" } } } }
"#,
    );

    let mut manifest = manifest_with_modules(&[
        "index", "outbox", "blog", "content", "comments", "tenant", "rbac",
    ]);
    manifest.modules.get_mut("blog").unwrap().path = Some("crates/modules/rustok-blog".to_string());
    ManifestManager::save_to_path(&manifest_path, &manifest).unwrap();

    let previous = std::env::var("RUSTOK_MODULES_MANIFEST").ok();
    unsafe {
        std::env::set_var("RUSTOK_MODULES_MANIFEST", &manifest_path);
    }

    let result = ManifestManager::validate_module_settings(
        "blog",
        serde_json::json!({
            "content_blocks": [
                { "kind": "hero", "enabled": true },
                { "kind": "gallery", "enabled": "yes" }
            ]
        }),
    );

    match previous {
        Some(value) => unsafe {
            std::env::set_var("RUSTOK_MODULES_MANIFEST", value);
        },
        None => unsafe {
            std::env::remove_var("RUSTOK_MODULES_MANIFEST");
        },
    }

    assert!(matches!(
        result,
        Err(ManifestError::InvalidModuleSettingValue { slug, key, reason })
            if slug == "blog"
                && key == "content_blocks[1].enabled"
                && reason.contains("expected") && reason.contains("boolean")
    ));
}

#[test]
#[serial]
fn validate_rejects_non_snake_case_setting_keys_in_manifest() {
    let temp = tempdir().unwrap();
    let blog_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-blog");
    let manifest_path = temp.path().join("modules.toml");
    write_module_manifest(
        &blog_dir,
        r#"[module]
slug = "blog"
name = "Blog"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"

[settings]
postsPerPage = { type = "integer", default = 20, min = 1, max = 100 }
"#,
    );

    let mut manifest = manifest_with_modules(&[
        "index", "outbox", "blog", "content", "comments", "tenant", "rbac",
    ]);
    manifest.modules.get_mut("blog").unwrap().path = Some("crates/modules/rustok-blog".to_string());
    ManifestManager::save_to_path(&manifest_path, &manifest).unwrap();

    let previous = std::env::var("RUSTOK_MODULES_MANIFEST").ok();
    unsafe {
        std::env::set_var("RUSTOK_MODULES_MANIFEST", &manifest_path);
    }

    let result = ManifestManager::validate_module_settings("blog", serde_json::json!({}));

    match previous {
        Some(value) => unsafe {
            std::env::set_var("RUSTOK_MODULES_MANIFEST", value);
        },
        None => unsafe {
            std::env::remove_var("RUSTOK_MODULES_MANIFEST");
        },
    }

    assert!(matches!(
        result,
        Err(ManifestError::InvalidModuleSettingKey { slug, key })
            if slug == "blog" && key == "postsPerPage"
    ));
}

#[test]
#[serial]
fn validate_rejects_unknown_schema_keyword_in_manifest() {
    let temp = tempdir().unwrap();
    let blog_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-blog");
    write_module_manifest(
        &blog_dir,
        r#"[module]
slug = "blog"
name = "Blog"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"

[settings]
template_defaults = { type = "object", shape = { title = { type = "string" } } }
"#,
    );

    let manifest_file = blog_dir.join("rustok-module.toml");
    let result = ManifestManager::read_module_package_manifest(&manifest_file);
    assert!(
        result.is_err(),
        "unknown schema keyword 'shape' must be rejected by deny_unknown_fields"
    );
}

#[test]
#[serial]
fn validate_rejects_dependency_version_mismatch_from_module_package_manifest() {
    let temp = tempdir().unwrap();
    let blog_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-blog");
    let content_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-content");
    write_module_manifest(
        &blog_dir,
        r#"[module]
slug = "blog"
name = "Blog"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"

[dependencies]
content = { version_req = ">=0.2.0" }
"#,
    );
    write_module_manifest(
        &content_dir,
        r#"[module]
slug = "content"
name = "Content"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"
"#,
    );

    let mut manifest = manifest_with_modules(&[
        "index", "outbox", "blog", "content", "comments", "tenant", "rbac",
    ]);
    manifest.modules.get_mut("blog").unwrap().path = Some("crates/modules/rustok-blog".to_string());
    manifest.modules.get_mut("content").unwrap().path =
        Some("crates/modules/rustok-content".to_string());

    let previous = std::env::var("RUSTOK_MODULES_MANIFEST").ok();
    unsafe {
        std::env::set_var("RUSTOK_MODULES_MANIFEST", temp.path().join("modules.toml"));
    }

    let result = ManifestManager::validate(&manifest);

    match previous {
        Some(value) => unsafe {
            std::env::set_var("RUSTOK_MODULES_MANIFEST", value);
        },
        None => unsafe {
            std::env::remove_var("RUSTOK_MODULES_MANIFEST");
        },
    }

    assert!(matches!(
        result,
        Err(ManifestError::IncompatibleDependencyVersion {
            slug,
            dependency,
            ..
        }) if slug == "blog" && dependency == "content"
    ));
}

#[test]
#[serial]
fn validate_rejects_conflicting_module_from_module_package_manifest() {
    let temp = tempdir().unwrap();
    let blog_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-blog");
    let forum_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-forum");
    write_module_manifest(
        &blog_dir,
        r#"[module]
slug = "blog"
name = "Blog"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"

[conflicts]
modules = ["forum"]
"#,
    );
    write_module_manifest(
        &forum_dir,
        r#"[module]
slug = "forum"
name = "Forum"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"
"#,
    );

    let mut manifest = manifest_with_modules(&[
        "index", "outbox", "content", "comments", "blog", "forum", "tenant", "rbac",
    ]);
    manifest.modules.get_mut("blog").unwrap().path = Some("crates/modules/rustok-blog".to_string());
    manifest.modules.get_mut("forum").unwrap().path =
        Some("crates/modules/rustok-forum".to_string());

    let previous = std::env::var("RUSTOK_MODULES_MANIFEST").ok();
    unsafe {
        std::env::set_var("RUSTOK_MODULES_MANIFEST", temp.path().join("modules.toml"));
    }

    let result = ManifestManager::validate(&manifest);

    match previous {
        Some(value) => unsafe {
            std::env::set_var("RUSTOK_MODULES_MANIFEST", value);
        },
        None => unsafe {
            std::env::remove_var("RUSTOK_MODULES_MANIFEST");
        },
    }

    assert!(matches!(
        result,
        Err(ManifestError::ConflictingModule {
            slug,
            conflicts_with,
        }) if slug == "blog" && conflicts_with == "forum"
    ));
}

#[test]
#[serial]
fn validate_uses_module_package_version_for_dependency_checks() {
    let temp = tempdir().unwrap();
    let blog_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-blog");
    let content_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-content");
    write_module_manifest(
        &blog_dir,
        r#"[module]
slug = "blog"
name = "Blog"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"

[dependencies]
content = { version_req = ">=0.1.0" }
"#,
    );
    write_module_manifest(
        &content_dir,
        r#"[module]
slug = "content"
name = "Content"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"
"#,
    );

    let mut manifest = manifest_with_modules(&[
        "index", "outbox", "blog", "content", "comments", "tenant", "rbac",
    ]);
    manifest.modules.get_mut("blog").unwrap().path = Some("crates/modules/rustok-blog".to_string());
    manifest.modules.get_mut("content").unwrap().path =
        Some("crates/modules/rustok-content".to_string());

    let previous = std::env::var("RUSTOK_MODULES_MANIFEST").ok();
    unsafe {
        std::env::set_var("RUSTOK_MODULES_MANIFEST", temp.path().join("modules.toml"));
    }

    let result = ManifestManager::validate(&manifest);

    match previous {
        Some(value) => unsafe {
            std::env::set_var("RUSTOK_MODULES_MANIFEST", value);
        },
        None => unsafe {
            std::env::remove_var("RUSTOK_MODULES_MANIFEST");
        },
    }

    assert!(
        result.is_ok(),
        "expected dependency version to be resolved from rustok-module.toml"
    );
}

#[test]
#[serial]
fn validate_rejects_admin_subcrate_without_manifest_wiring() {
    let temp = tempdir().unwrap();
    let blog_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-blog");
    write_module_manifest(
        &blog_dir,
        r#"[module]
slug = "blog"
name = "Blog"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"
"#,
    );
    write_surface_manifest(&blog_dir, "admin", "rustok-blog-admin");

    let mut manifest = manifest_with_modules(&[
        "index", "outbox", "blog", "content", "comments", "tenant", "rbac",
    ]);
    manifest.modules.get_mut("blog").unwrap().path = Some("crates/modules/rustok-blog".to_string());

    let previous = std::env::var("RUSTOK_MODULES_MANIFEST").ok();
    unsafe {
        std::env::set_var("RUSTOK_MODULES_MANIFEST", temp.path().join("modules.toml"));
    }

    let result = ManifestManager::validate(&manifest);

    match previous {
        Some(value) => unsafe {
            std::env::set_var("RUSTOK_MODULES_MANIFEST", value);
        },
        None => unsafe {
            std::env::remove_var("RUSTOK_MODULES_MANIFEST");
        },
    }

    assert!(matches!(
        result,
        Err(ManifestError::InvalidModuleUiWiring { slug, surface, reason })
            if slug == "blog"
                && surface == "admin"
                && reason.contains("[provides.admin_ui].leptos_crate")
    ));
}

#[test]
#[serial]
fn validate_rejects_storefront_wiring_without_subcrate() {
    let temp = tempdir().unwrap();
    let pages_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-pages");
    write_module_manifest(
        &pages_dir,
        r#"[module]
slug = "pages"
name = "Pages"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"

[provides.storefront_ui]
leptos_crate = "rustok-pages-storefront"
"#,
    );

    let mut manifest =
        manifest_with_modules(&["index", "outbox", "pages", "content", "tenant", "rbac"]);
    manifest.modules.get_mut("pages").unwrap().path =
        Some("crates/modules/rustok-pages".to_string());

    let previous = std::env::var("RUSTOK_MODULES_MANIFEST").ok();
    unsafe {
        std::env::set_var("RUSTOK_MODULES_MANIFEST", temp.path().join("modules.toml"));
    }

    let result = ManifestManager::validate(&manifest);

    match previous {
        Some(value) => unsafe {
            std::env::set_var("RUSTOK_MODULES_MANIFEST", value);
        },
        None => unsafe {
            std::env::remove_var("RUSTOK_MODULES_MANIFEST");
        },
    }

    assert!(matches!(
        result,
        Err(ManifestError::InvalidModuleUiWiring { slug, surface, reason })
            if slug == "pages"
                && surface == "storefront"
                && reason.contains("declares [provides.storefront_ui].leptos_crate")
    ));
}

#[test]
#[serial]
fn validate_accepts_manifest_declared_admin_i18n_bundles() {
    let temp = tempdir().unwrap();
    let blog_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-blog");
    let next_messages_dir = temp
        .path()
        .join("apps")
        .join("next-admin")
        .join("packages")
        .join("blog")
        .join("messages");

    write_module_manifest(
        &blog_dir,
        r#"[module]
slug = "blog"
name = "Blog"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"

[provides.admin_ui]
leptos_crate = "rustok-blog-admin"
next_package = "@rustok/blog-admin"

[provides.admin_ui.i18n]
default_locale = "en"
supported_locales = ["en", "ru"]
leptos_locales_path = "admin/locales"
next_messages_path = "../../apps/next-admin/packages/blog/messages"
"#,
    );
    write_surface_manifest(&blog_dir, "admin", "rustok-blog-admin");
    write_locale_bundle(&blog_dir.join("admin").join("locales"), "en", "Blog");
    write_locale_bundle(&blog_dir.join("admin").join("locales"), "ru", "Блог");
    write_locale_bundle(&next_messages_dir, "en", "Blog");
    write_locale_bundle(&next_messages_dir, "ru", "Блог");

    let mut manifest = manifest_with_modules(&[
        "index", "outbox", "blog", "content", "comments", "tenant", "rbac",
    ]);
    manifest.modules.get_mut("blog").unwrap().path = Some("crates/modules/rustok-blog".to_string());

    let previous = std::env::var("RUSTOK_MODULES_MANIFEST").ok();
    unsafe {
        std::env::set_var("RUSTOK_MODULES_MANIFEST", temp.path().join("modules.toml"));
    }

    let result = ManifestManager::validate(&manifest);

    match previous {
        Some(value) => unsafe {
            std::env::set_var("RUSTOK_MODULES_MANIFEST", value);
        },
        None => unsafe {
            std::env::remove_var("RUSTOK_MODULES_MANIFEST");
        },
    }

    assert!(result.is_ok(), "expected i18n UI wiring to validate");
}

#[test]
#[serial]
fn validate_rejects_ui_i18n_default_locale_outside_supported_locales() {
    let temp = tempdir().unwrap();
    let blog_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-blog");

    write_module_manifest(
        &blog_dir,
        r#"[module]
slug = "blog"
name = "Blog"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"

[provides.admin_ui]
leptos_crate = "rustok-blog-admin"

[provides.admin_ui.i18n]
default_locale = "ru"
supported_locales = ["en"]
leptos_locales_path = "admin/locales"
"#,
    );
    write_surface_manifest(&blog_dir, "admin", "rustok-blog-admin");
    write_locale_bundle(&blog_dir.join("admin").join("locales"), "en", "Blog");

    let mut manifest = manifest_with_modules(&[
        "index", "outbox", "blog", "content", "comments", "tenant", "rbac",
    ]);
    manifest.modules.get_mut("blog").unwrap().path = Some("crates/modules/rustok-blog".to_string());

    let previous = std::env::var("RUSTOK_MODULES_MANIFEST").ok();
    unsafe {
        std::env::set_var("RUSTOK_MODULES_MANIFEST", temp.path().join("modules.toml"));
    }

    let result = ManifestManager::validate(&manifest);

    match previous {
        Some(value) => unsafe {
            std::env::set_var("RUSTOK_MODULES_MANIFEST", value);
        },
        None => unsafe {
            std::env::remove_var("RUSTOK_MODULES_MANIFEST");
        },
    }

    assert!(matches!(
        result,
        Err(ManifestError::InvalidModuleUiWiring { slug, surface, reason })
            if slug == "blog"
                && surface == "admin"
                && reason.contains("default_locale 'ru'")
    ));
}

#[test]
#[serial]
fn validate_accepts_manifest_declared_i18n_with_script_and_numeric_region_locales() {
    let temp = tempdir().unwrap();
    let pages_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-pages");

    write_module_manifest(
        &pages_dir,
        r#"[module]
slug = "pages"
name = "Pages"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"

[provides.storefront_ui]
leptos_crate = "rustok-pages-storefront"

[provides.storefront_ui.i18n]
default_locale = "zh-hant"
supported_locales = ["zh_hant", "es-419"]
leptos_locales_path = "storefront/locales"
"#,
    );
    write_surface_manifest(&pages_dir, "storefront", "rustok-pages-storefront");
    write_locale_bundle(
        &pages_dir.join("storefront").join("locales"),
        "zh-Hant",
        "Pages",
    );
    write_locale_bundle(
        &pages_dir.join("storefront").join("locales"),
        "es-419",
        "Pages",
    );

    let mut manifest =
        manifest_with_modules(&["index", "outbox", "pages", "content", "tenant", "rbac"]);
    manifest.modules.get_mut("pages").unwrap().path =
        Some("crates/modules/rustok-pages".to_string());

    let previous = std::env::var("RUSTOK_MODULES_MANIFEST").ok();
    unsafe {
        std::env::set_var("RUSTOK_MODULES_MANIFEST", temp.path().join("modules.toml"));
    }

    let result = ManifestManager::validate(&manifest);

    match previous {
        Some(value) => unsafe {
            std::env::set_var("RUSTOK_MODULES_MANIFEST", value);
        },
        None => unsafe {
            std::env::remove_var("RUSTOK_MODULES_MANIFEST");
        },
    }

    assert!(
        result.is_ok(),
        "expected script/numeric locale UI wiring to validate"
    );
}

#[test]
#[serial]
fn validate_rejects_manifest_declared_i18n_bundle_missing_locale_file() {
    let temp = tempdir().unwrap();
    let forum_dir = temp
        .path()
        .join("crates")
        .join("modules")
        .join("rustok-forum");

    write_module_manifest(
        &forum_dir,
        r#"[module]
slug = "forum"
name = "Forum"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"

[provides.storefront_ui]
leptos_crate = "rustok-forum-storefront"

[provides.storefront_ui.i18n]
default_locale = "en"
supported_locales = ["en", "ru"]
leptos_locales_path = "storefront/locales"
"#,
    );
    write_surface_manifest(&forum_dir, "storefront", "rustok-forum-storefront");
    write_locale_bundle(&forum_dir.join("storefront").join("locales"), "en", "Forum");

    let mut manifest =
        manifest_with_modules(&["index", "outbox", "forum", "content", "tenant", "rbac"]);
    manifest.modules.get_mut("forum").unwrap().path =
        Some("crates/modules/rustok-forum".to_string());

    let previous = std::env::var("RUSTOK_MODULES_MANIFEST").ok();
    unsafe {
        std::env::set_var("RUSTOK_MODULES_MANIFEST", temp.path().join("modules.toml"));
    }

    let result = ManifestManager::validate(&manifest);

    match previous {
        Some(value) => unsafe {
            std::env::set_var("RUSTOK_MODULES_MANIFEST", value);
        },
        None => unsafe {
            std::env::remove_var("RUSTOK_MODULES_MANIFEST");
        },
    }

    assert!(matches!(
        result,
        Err(ManifestError::InvalidModuleUiWiring { slug, surface, reason })
            if slug == "forum"
                && surface == "storefront"
                && reason.contains("missing locale bundle")
                && reason.contains("ru.json")
    ));
}
