//! Compile-time package authority for static installer settings.
//! No runtime paths or browser-supplied schemas are read.
use rustok_modules::ModuleSettingSpec;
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
    let value = serde_json::to_value(package.settings.unwrap_or_default())
        .map_err(|error| format!("compiled settings schema is invalid for {slug}: {error}"))?;
    let schema = serde_json::from_value(value)
        .map_err(|error| format!("compiled settings schema is invalid for {slug}: {error}"))?;
    rustok_modules::validate_module_settings_schema(slug, &schema)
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
            rustok_modules::normalize_module_settings("blog", blog, serde_json::json!({})).unwrap();
        assert_eq!(normalized["comments_mode"], "open");
        assert_eq!(normalized["use_reactions"], false);
    }
}
