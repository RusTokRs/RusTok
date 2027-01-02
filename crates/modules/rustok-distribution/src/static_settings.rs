//! Compile-time package authority for static settings.
//! No runtime paths or browser-supplied schemas are read.
use rustok_core::ModuleRegistry;
use rustok_settings::ModuleSettingSpec;
use std::collections::{BTreeMap, HashMap};

pub type StaticModuleSettingsSchemas =
    BTreeMap<String, Result<HashMap<String, ModuleSettingSpec>, String>>;

/// Resolve schemas from exact package bytes embedded in the executable.
/// The validated schema participates in the composition hash; parsing or
/// validation failure is distinct from a package declaring no settings.
pub fn compiled_module_settings_schemas() -> StaticModuleSettingsSchemas {
    let registry = crate::build_registry();
    registry
        .list()
        .into_iter()
        .map(|module| {
            let slug = module.slug();
            let schema = registered_schema(&registry, slug, module.version());
            (slug.to_owned(), schema)
        })
        .collect()
}

/// Resolve the schema of one module in the supplied serving registry.
/// A known package with no declared settings yields an empty schema.
pub fn registered_module_settings_schema(
    registry: &ModuleRegistry,
    slug: &str,
) -> Result<HashMap<String, ModuleSettingSpec>, String> {
    let module = registry
        .get(slug)
        .ok_or_else(|| format!("module {slug} is absent from the compiled registry"))?;
    registered_schema(registry, slug, module.version())
}

fn registered_schema(
    registry: &ModuleRegistry,
    slug: &str,
    version: &str,
) -> Result<HashMap<String, ModuleSettingSpec>, String> {
    let raw = registry
        .package_manifest(slug)
        .ok_or_else(|| format!("compiled package metadata is unavailable for {slug}"))?;
    settings_schema(slug, version, raw)
}

fn settings_schema(
    slug: &str,
    version: &str,
    raw: &str,
) -> Result<HashMap<String, ModuleSettingSpec>, String> {
    let package = rustok_manifest::parse_module_package_manifest(raw)
        .map_err(|error| format!("compiled package metadata is invalid for {slug}: {error}"))?;
    if package.module.slug != slug || package.module.version != version {
        return Err(format!(
            "compiled package identity does not match registered module {slug}"
        ));
    }
    let table = package.settings.unwrap_or_default().into_iter().collect();
    let schema = toml::Value::Table(table)
        .try_into()
        .map_err(|error| format!("compiled settings schema is invalid for {slug}: {error}"))?;
    rustok_settings::validate_module_settings_schema(slug, &schema)
        .map_err(|error| error.to_string())?;
    Ok(schema)
}

pub(crate) fn settings_schema_digests(
    registry: &ModuleRegistry,
    modules: &[crate::CompositionModule],
) -> BTreeMap<String, Option<String>> {
    modules
        .iter()
        .map(|module| {
            let digest = registered_schema(registry, &module.slug, &module.version)
                .ok()
                .map(|schema| {
                    rustok_api::manifest_hash::hash_manifest_snapshot(&serde_json::json!(schema))
                });
            (module.slug.clone(), digest)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiled_settings_reject_nonfinite_toml_bounds() {
        for bound in ["nan", "+inf", "-inf"] {
            let raw = format!(
                "[module]\nslug = \"fixture\"\nversion = \"0.1.0\"\n\
                 [settings.limit]\ntype = \"number\"\nmin = {bound}\n"
            );
            let error = settings_schema("fixture", "0.1.0", &raw).unwrap_err();
            assert!(error.contains("min/max must be finite"), "{error}");
        }
    }

    #[test]
    fn compiled_settings_reject_nonfinite_toml_defaults_and_options() {
        for (value_type, entry) in [
            ("json", "default = { entries = [nan] }"),
            ("number", "options = [+inf]"),
        ] {
            let raw = format!(
                "[module]\nslug = \"fixture\"\nversion = \"0.1.0\"\n\
                 [settings.limit]\ntype = \"{value_type}\"\n{entry}\n"
            );
            let error = settings_schema("fixture", "0.1.0", &raw).unwrap_err();
            assert!(
                error.contains("defaults and options require finite numbers"),
                "{error}"
            );
        }
    }

    #[test]
    fn compiled_settings_admission_matches_shared_fixtures() {
        use rustok_settings::normalize_module_settings;
        use serde_json::{Value, json};

        let cases: Vec<Value> = serde_json::from_str(include_str!(
            "../../../libs/rustok-settings/tests/fixtures/settings.json"
        ))
        .unwrap();
        for case in cases {
            let raw = toml::to_string(&json!({
                "module": {"slug": "fixture", "version": "0.1.0"},
                "settings": case["schema"]
            }))
            .unwrap();
            let schema = settings_schema("fixture", "0.1.0", &raw);
            match case["error"].as_str() {
                Some("parse") => assert!(schema.unwrap_err().contains("unknown field")),
                Some("key") => assert!(schema.unwrap_err().contains("invalid setting key")),
                Some("schema") => assert!(schema.unwrap_err().contains("invalid schema")),
                _ => {
                    let result = normalize_module_settings(
                        "fixture",
                        &schema.unwrap(),
                        case["input"].clone(),
                    );
                    if case["error"] == "value" {
                        assert!(matches!(
                            result,
                            Err(rustok_settings::ModuleSettingsValidationError::InvalidValue { key, .. })
                                if case["key"] == key
                        ));
                    } else {
                        assert_eq!(result.unwrap(), case["normalized"]);
                    }
                }
            }
        }
    }

    #[test]
    fn compiled_settings_baseline_matches_package_digests_and_defaults() {
        let schemas = compiled_module_settings_schemas();
        let modules = crate::composition_identity().modules;
        let digests = settings_schema_digests(&crate::build_registry(), &modules);
        for (slug, count, digest) in [
            (
                "blog",
                3,
                "74e745ef52ad3472830416fe2838560d22ec9a309177786b8d491a3f50936830",
            ),
            (
                "forum",
                22,
                "c28249d8bd0946b3884d610dd80df76f091226b07c46318c686bbd0b4ad2b5f5",
            ),
            (
                "seo",
                41,
                "ea954a0a0c30de316bc9363afbfd84fa4ea4fb0da6c01a4f1ab5d28f1b83b8a6",
            ),
        ] {
            let selected = match slug {
                "blog" => cfg!(feature = "mod-blog"),
                "forum" => cfg!(feature = "mod-forum"),
                "seo" => cfg!(feature = "mod-seo"),
                _ => unreachable!(),
            };
            if !selected {
                assert!(!schemas.contains_key(slug));
                assert!(!digests.contains_key(slug));
                continue;
            }
            let schema = schemas[slug].as_ref().unwrap();
            assert_eq!(schema.len(), count);
            assert_eq!(digests[slug].as_deref(), Some(digest), "{slug}");
            let normalize = |input| rustok_settings::normalize_module_settings(slug, schema, input);
            let defaults = normalize(serde_json::json!({})).unwrap();
            assert_eq!(normalize(defaults.clone()).unwrap(), defaults);
            match slug {
                "blog" => assert_eq!(
                    defaults,
                    serde_json::json!({
                        "comments_mode": "open", "use_reactions": false, "storefront_home_page_id": ""
                    })
                ),
                "forum" => {
                    assert_eq!(defaults["topics_per_page"], 20);
                    assert!(defaults.get("posting_policy_topic_create_limit").is_none());
                    assert!(
                        normalize(serde_json::json!({
                            "posting_policy_topic_create_limit": {"maximum_count": 1}
                        }))
                        .is_err()
                    );
                }
                "seo" => {
                    assert_eq!(defaults["template_defaults"], serde_json::json!({}));
                    assert!(defaults.get("crawl_delay").is_none());
                    assert!(
                        normalize(serde_json::json!({"template_defaults": {"extra": "x"}}))
                            .is_err()
                    );
                }
                _ => unreachable!(),
            }
        }
    }

    #[test]
    fn compiled_settings_distinguish_empty_unknown_and_mismatched_package() {
        let schemas = compiled_module_settings_schemas();
        let registry = crate::build_registry();
        // This is the shipped first-party fixture, without generated promotions.
        for module in registry.list() {
            assert!(
                schemas[module.slug()].is_ok(),
                "{}: {:?}",
                module.slug(),
                schemas[module.slug()]
            );
        }
        assert!(schemas.get("not-a-compiled-module").is_none());
        assert!(registered_module_settings_schema(&registry, "not-a-compiled-module").is_err());
        assert!(schemas["auth"].as_ref().unwrap().is_empty());
        assert!(
            registered_module_settings_schema(&registry, "auth")
                .unwrap()
                .is_empty()
        );
        let composition = crate::composition_identity();
        let digest = settings_schema_digests(&registry, &composition.modules);
        assert!(digest["auth"].is_some());
        let unpackaged = ModuleRegistry::new().register(rustok_auth::AuthModule);
        assert!(registered_module_settings_schema(&unpackaged, "auth").is_err());
        let unpackaged_digest = settings_schema_digests(&unpackaged, &composition.modules);
        assert_eq!(unpackaged_digest["auth"], None);
        let empty = "[module]\nslug = \"example\"\nversion = \"0.1.0\"\n";
        assert!(
            settings_schema("example", "0.1.0", empty)
                .unwrap()
                .is_empty()
        );
        assert!(settings_schema("other", "0.1.0", empty).is_err());
        assert!(settings_schema("example", "0.2.0", empty).is_err());
        let changed =
            format!("{empty}[settings]\nmode = {{ type = \"string\", default = \"standard\" }}\n");
        let before = settings_schema("example", "0.1.0", empty).unwrap();
        let after = settings_schema("example", "0.1.0", &changed).unwrap();
        assert_ne!(
            rustok_api::manifest_hash::hash_manifest_snapshot(&serde_json::json!(before)),
            rustok_api::manifest_hash::hash_manifest_snapshot(&serde_json::json!(after))
        );
        let v1 = serde_json::json!({
            "schema_version": 1,
            "revision": composition.revision,
            "modules": composition.modules,
        });
        assert_ne!(
            composition.hash,
            rustok_api::manifest_hash::hash_manifest_snapshot(&v1)
        );
    }

    #[cfg(feature = "mod-blog")]
    #[test]
    fn compiled_blog_settings_retain_owner_defaults() {
        let schemas = compiled_module_settings_schemas();
        let blog = schemas["blog"].as_ref().unwrap();
        assert!(!blog.is_empty());
        let normalized =
            rustok_settings::normalize_module_settings("blog", blog, serde_json::json!({}))
                .unwrap();
        assert_eq!(normalized["comments_mode"], "open");
        assert_eq!(normalized["use_reactions"], false);
    }
}
