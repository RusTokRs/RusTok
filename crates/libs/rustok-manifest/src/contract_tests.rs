#[test]
fn crate_api_defines_public_contract_sections() {
    let api = include_str!("../CRATE_API.md");
    for marker in [
        "## Public modules",
        "## Primary public types and functions",
        "## Contract invariants",
        "## Errors",
    ] {
        assert!(
            api.contains(marker),
            "CRATE_API.md must contain section: {marker}"
        );
    }
}

#[test]
fn optional_shell_links_round_trip_without_changing_empty_manifests() {
    use crate::types::{AdminShellLinkSection, ModuleUiProvides};

    let empty = toml::to_string(&ModuleUiProvides::default()).expect("serialize UI contract");
    assert!(!empty.contains("shell_links"));

    let config: ModuleUiProvides = toml::from_str(
        r#"
        [[shell_links]]
        section = "management"
        href = "/users"
        icon = "users"
        label = "Users"
        label_key = "users.title"
        detail_label_key = "users.detail.title"
        nav_permissions_any = ["users:list", "users:create"]
    "#,
    )
    .expect("parse owner shell link");
    assert_eq!(
        config.shell_links[0].section,
        AdminShellLinkSection::Management
    );
    assert_eq!(
        config.shell_links[0].nav_permissions_any,
        Some(vec!["users:list".into(), "users:create".into()])
    );
    let serialized = toml::to_string(&config).expect("serialize owner shell link");
    let round_trip: ModuleUiProvides = toml::from_str(&serialized).expect("read owner shell link");
    assert_eq!(config, round_trip);
}

#[test]
fn protected_document_declaration_is_an_explicit_optional_owner_surface() {
    use crate::types::ModuleUiProvides;
    let empty = toml::to_string(&ModuleUiProvides::default()).unwrap();
    assert!(!empty.contains("protected_document_subpath"));
    let declared: ModuleUiProvides = toml::from_str(
        r#"
protected_document_subpath = "records"
[[child_pages]]
subpath = "records"
title = "Records"
nav_label = "Records"
"#,
    )
    .unwrap();
    assert_eq!(
        declared.protected_document_subpath.as_deref(),
        Some("records")
    );
    assert_eq!(
        toml::from_str::<ModuleUiProvides>(&toml::to_string(&declared).unwrap()).unwrap(),
        declared
    );
}

#[test]
fn rejects_retired_connectors_instead_of_interpreting_them_as_modules() {
    for slug in [
        "ai_order_connector",
        "ai_blog_connector",
        "ai_product_connector",
        "ai_media_connector",
    ] {
        let raw = format!(
            r#"schema = 2
[modules]
{slug} = {{ crate = "test-pair", path = "test" }}
"#
        );
        let error = crate::parse_modules_manifest(&raw).unwrap_err().to_string();
        assert!(error.contains("is retired"), "{error}");
    }
    for value in ["true", "false"] {
        let raw = format!(
            r#"schema = 2
[modules]
bridge = {{ crate = "test-pair", path = "test", automatic_connector = {value} }}
"#
        );
        let error = crate::parse_modules_manifest(&raw).unwrap_err().to_string();
        assert!(error.contains("automatic_connector is retired"), "{error}");
    }
    let normal = r#"schema = 2
[modules]
iggy_connector = { crate = "rustok-iggy-connector", path = "crates/modules/rustok-iggy-connector", required = true }
"#;
    let manifest = crate::parse_modules_manifest(normal).unwrap();
    assert!(manifest.modules["iggy_connector"].required);
}
