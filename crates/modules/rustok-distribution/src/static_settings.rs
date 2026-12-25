//! Compile-time package authority for static installer settings.
//! No runtime paths or browser-supplied schemas are read.
use rustok_settings::ModuleSettingSpec;
use std::collections::{BTreeMap, HashMap};

pub type StaticModuleSettingsSchemas =
    BTreeMap<String, Result<HashMap<String, ModuleSettingSpec>, String>>;

macro_rules! package {
    ($name:literal) => {
        Some(include_str!(concat!(
            "../../",
            $name,
            "/rustok-module.toml"
        )))
    };
}

/// Package manifests for peers actually compiled into this registry.
/// Promoted modules without embedded owner metadata fail closed.
pub(crate) fn package_manifest(slug: &str) -> Option<&'static str> {
    match slug {
        "modules" => package!("rustok-modules"),
        "auth" => package!("rustok-auth"),
        "cache" => package!("rustok-cache"),
        "channel" => package!("rustok-channel"),
        "email" => package!("rustok-email"),
        "index" => package!("rustok-index"),
        "search" => package!("rustok-search"),
        "outbox" => package!("rustok-outbox"),
        "events" => package!("rustok-events-module"),
        "iggy_connector" => package!("rustok-iggy-connector"),
        "tenant" => package!("rustok-tenant"),
        "rbac" => package!("rustok-rbac"),
        "translation" => package!("rustok-translation"),
        #[cfg(feature = "mod-social_graph")]
        "social_graph" => package!("rustok-social-graph"),
        #[cfg(feature = "mod-tax")]
        "tax" => package!("rustok-tax"),
        #[cfg(feature = "mod-customer")]
        "customer" => package!("rustok-customer"),
        #[cfg(feature = "mod-product")]
        "product" => package!("rustok-product"),
        #[cfg(feature = "mod-product_relations")]
        "product_relations" => package!("rustok-product-relations"),
        #[cfg(feature = "mod-brand")]
        "brand" => package!("rustok-brand"),
        #[cfg(feature = "mod-product_bundles")]
        "product_bundles" => package!("rustok-product-bundles"),
        #[cfg(feature = "mod-profiles")]
        "profiles" => package!("rustok-profiles"),
        #[cfg(feature = "mod-groups")]
        "groups" => package!("rustok-groups"),
        #[cfg(feature = "mod-region")]
        "region" => package!("rustok-region"),
        #[cfg(feature = "mod-pricing")]
        "pricing" => package!("rustok-pricing"),
        #[cfg(feature = "mod-inventory")]
        "inventory" => package!("rustok-inventory"),
        #[cfg(feature = "mod-order")]
        "order" => package!("rustok-order"),
        #[cfg(feature = "mod-payment")]
        "payment" => package!("rustok-payment"),
        #[cfg(feature = "mod-fulfillment")]
        "fulfillment" => package!("rustok-fulfillment"),
        #[cfg(feature = "mod-cart")]
        "cart" => package!("rustok-cart"),
        #[cfg(feature = "mod-commerce")]
        "commerce" => package!("rustok-commerce"),
        #[cfg(feature = "mod-marketplace_seller")]
        "marketplace_seller" => package!("rustok-marketplace-seller"),
        #[cfg(feature = "mod-marketplace_listing")]
        "marketplace_listing" => package!("rustok-marketplace-listing"),
        #[cfg(feature = "mod-marketplace_allocation")]
        "marketplace_allocation" => package!("rustok-marketplace-allocation"),
        #[cfg(feature = "mod-marketplace_commission")]
        "marketplace_commission" => package!("rustok-marketplace-commission"),
        #[cfg(feature = "mod-marketplace_balance")]
        "marketplace_balance" => package!("rustok-marketplace-balance"),
        #[cfg(feature = "mod-marketplace_payout")]
        "marketplace_payout" => package!("rustok-marketplace-payout"),
        #[cfg(feature = "mod-marketplace")]
        "marketplace" => package!("rustok-marketplace"),
        #[cfg(feature = "mod-accounting")]
        "accounting" => package!("rustok-accounting"),
        #[cfg(feature = "mod-moderation")]
        "moderation" => package!("rustok-moderation"),
        #[cfg(feature = "mod-content")]
        "content" => package!("rustok-content"),
        #[cfg(feature = "mod-blog")]
        "blog" => package!("rustok-blog"),
        #[cfg(feature = "mod-reactions")]
        "reactions" => package!("rustok-reactions"),
        #[cfg(feature = "mod-forum")]
        "forum" => package!("rustok-forum"),
        #[cfg(feature = "mod-notifications")]
        "notifications" => package!("rustok-notifications"),
        #[cfg(feature = "mod-newsletter")]
        "newsletter" => package!("rustok-newsletter"),
        #[cfg(feature = "mod-comments")]
        "comments" => package!("rustok-comments"),
        #[cfg(feature = "mod-pages")]
        "pages" => package!("rustok-pages"),
        #[cfg(feature = "mod-forms")]
        "forms" => package!("rustok-forms"),
        #[cfg(feature = "mod-navigation")]
        "navigation" => package!("rustok-navigation"),
        #[cfg(feature = "mod-page_builder")]
        "page_builder" => package!("rustok-page-builder"),
        #[cfg(feature = "mod-taxonomy")]
        "taxonomy" => package!("rustok-taxonomy"),
        #[cfg(feature = "mod-alloy")]
        "alloy" => package!("alloy"),
        #[cfg(feature = "mod-flex")]
        "flex" => package!("flex"),
        #[cfg(feature = "mod-media")]
        "media" => package!("rustok-media"),
        #[cfg(feature = "mod-seo")]
        "seo" => package!("rustok-seo"),
        #[cfg(feature = "mod-workflow")]
        "workflow" => package!("rustok-workflow"),
        #[cfg(feature = "mod-security")]
        "security" => package!("rustok-security"),
        #[cfg(feature = "mod-ai")]
        "ai" => package!("rustok-ai"),
        #[cfg(feature = "mod-docs")]
        "docs" => package!("rustok-docs"),
        #[cfg(feature = "mod-messenger")]
        "messenger" => package!("rustok-messenger"),
        #[cfg(feature = "mod-party")]
        "party" => package!("rustok-party"),
        #[cfg(feature = "mod-deal")]
        "deal" => package!("rustok-deal"),
        #[cfg(feature = "mod-billing")]
        "billing" => package!("rustok-billing"),
        #[cfg(feature = "mod-finance")]
        "finance" => package!("rustok-finance"),
        #[cfg(feature = "mod-calls")]
        "calls" => package!("rustok-calls"),
        #[cfg(feature = "mod-calendar")]
        "calendar" => package!("rustok-calendar"),
        #[cfg(feature = "mod-tasks")]
        "tasks" => package!("rustok-tasks"),
        #[cfg(feature = "mod-digital_key")]
        "digital_key" => package!("rustok-digital-key"),
        #[cfg(feature = "mod-digiseller_connector")]
        "digiseller_connector" => package!("rustok-digiseller-connector"),
        #[cfg(feature = "mod-automation")]
        "automation" => package!("rustok-automation"),
        _ => None,
    }
}

/// Resolve schemas from exact package bytes embedded in the executable.
/// The validated schema participates in the composition hash; parsing or
/// validation failure is distinct from a package declaring no settings.
pub fn compiled_module_settings_schemas() -> StaticModuleSettingsSchemas {
    crate::build_registry()
        .list()
        .into_iter()
        .map(|module| {
            let slug = module.slug();
            let schema = package_manifest(slug)
                .ok_or_else(|| format!("compiled package metadata is unavailable for {slug}"))
                .and_then(|raw| settings_schema(slug, module.version(), raw));
            (slug.to_owned(), schema)
        })
        .collect()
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
    modules: &[crate::CompositionModule],
) -> BTreeMap<String, Option<String>> {
    modules
        .iter()
        .map(|module| {
            let digest = package_manifest(&module.slug)
                .and_then(|raw| settings_schema(&module.slug, &module.version, raw).ok())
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
        let digests = settings_schema_digests(&modules);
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
        // This is the shipped first-party fixture, without generated promotions.
        for module in crate::build_registry().list() {
            assert!(
                schemas[module.slug()].is_ok(),
                "{}: {:?}",
                module.slug(),
                schemas[module.slug()]
            );
        }
        assert!(schemas.get("not-a-compiled-module").is_none());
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
        let composition = crate::composition_identity();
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
