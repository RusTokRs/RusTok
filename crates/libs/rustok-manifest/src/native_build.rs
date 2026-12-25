//! Shared feature selection for queued and release builds of native candidates.
//! Membership candidates require reviewed backend and applicable Leptos edges.

use std::collections::{BTreeMap, BTreeSet};

/// Package-local Cargo feature declarations, not a workspace dependency
/// resolver. Dependency-package feature unification still needs build evidence.
#[derive(Debug, serde::Deserialize)]
pub struct ServerFeatureGraph {
    features: BTreeMap<String, Vec<String>>,
}

impl ServerFeatureGraph {
    pub fn from_cargo_toml(content: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(content)
    }

    pub fn select(&self, installed: impl Fn(&str) -> bool) -> Result<Vec<String>, String> {
        let defaults = self
            .features
            .get("default")
            .ok_or_else(|| "server Cargo.toml must declare default features".to_owned())?;
        let mut selected = server_features(defaults, &installed)?;
        // Non-default native packages are selected only by reviewed membership.
        const OPT_INS: &str = "native-composition-opt-ins";
        if let Some(opt_ins) = self.features.get(OPT_INS) {
            for feature in opt_ins {
                let slug = feature
                    .strip_prefix("mod-")
                    .filter(|slug| !slug.is_empty())
                    .ok_or_else(|| format!("invalid module feature '{feature}' in {OPT_INS}"))?;
                if !self.features.contains_key(feature) {
                    return Err(format!("unknown module feature '{feature}' in {OPT_INS}"));
                }
                if installed(slug) && !selected.contains(feature) {
                    selected.push(feature.clone());
                }
            }
        }
        Ok(selected)
    }

    /// Select the explicit server roots for the requested deployment surfaces.
    /// Cargo defaults describe the shipped distribution, not a role's embedding.
    pub fn composition_roots(
        &self,
        installed: impl Fn(&str) -> bool,
        embed_admin: bool,
        embed_storefront: bool,
    ) -> Result<Vec<String>, String> {
        let mut roots = self.select(&installed)?;
        roots.retain(|feature| !matches!(feature.as_str(), "embed-admin" | "embed-storefront"));
        if embed_admin {
            roots.push("embed-admin".to_owned());
        }
        if embed_storefront {
            roots.push("embed-storefront".to_owned());
        }
        Ok(roots)
    }

    /// A reviewed native build must not silently omit a selected module
    /// that has an explicit package-local feature. Preview callers can
    /// still describe candidate roots before their release admission.
    pub fn omitted_module_features(
        &self,
        effective: &BTreeSet<String>,
        installed: impl Fn(&str) -> bool,
    ) -> Vec<String> {
        self.features
            .keys()
            .filter_map(|feature| feature.strip_prefix("mod-"))
            .filter(|slug| installed(slug) && !effective.contains(*slug))
            .map(str::to_owned)
            .collect()
    }

    /// Follow declared package-local aliases, including cycles. External
    /// dependency features and implicit optional dependencies are not
    /// package-local module declarations.
    pub fn effective_module_slugs(&self, roots: &[String]) -> Result<BTreeSet<String>, String> {
        let mut pending = roots.iter().map(String::as_str).collect::<Vec<_>>();
        let mut visited = BTreeSet::new();
        let mut modules = BTreeSet::new();
        while let Some(feature) = pending.pop() {
            if !visited.insert(feature) {
                continue;
            }
            let edges = self
                .features
                .get(feature)
                .ok_or_else(|| format!("unknown explicit server feature '{feature}'"))?;
            if let Some(slug) = feature.strip_prefix("mod-") {
                modules.insert(slug.to_owned());
            }
            pending.extend(
                edges
                    .iter()
                    .filter(|edge| self.features.contains_key(edge.as_str()))
                    .map(String::as_str),
            );
        }
        Ok(modules)
    }
}

/// Compare expanded local module features against reviewed membership.
pub fn unexpected_module_features(
    effective: &BTreeSet<String>,
    installed: impl Fn(&str) -> bool,
) -> Vec<String> {
    effective
        .iter()
        .filter(|slug| !installed(slug))
        .cloned()
        .collect()
}

struct ManagedModule {
    slug: &'static str,
    server_feature: &'static str,
    admin_feature: Option<&'static str>,
    storefront_feature: Option<&'static str>,
}

const MANAGED_MODULES: &[ManagedModule] = &[
    ManagedModule {
        slug: "blog",
        server_feature: "mod-blog",
        admin_feature: Some("ui-blog"),
        storefront_feature: Some("ui-blog"),
    },
    ManagedModule {
        slug: "forum",
        server_feature: "mod-forum",
        admin_feature: Some("ui-forum"),
        storefront_feature: Some("ui-forum"),
    },
    ManagedModule {
        slug: "forms",
        server_feature: "mod-forms",
        admin_feature: Some("ui-forms"),
        storefront_feature: Some("forms-intake"),
    },
    // Tax is a backend owner with no independent UI or schema.
    ManagedModule {
        slug: "tax",
        server_feature: "mod-tax",
        admin_feature: None,
        storefront_feature: None,
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeptosSurface {
    Admin,
    Storefront,
}

pub fn supports_native_membership_candidate(slug: &str) -> bool {
    MANAGED_MODULES.iter().any(|module| module.slug == slug)
}

/// Return every added or removed native member lacking reviewed membership
/// transition support. Retained modules are not newly admitted by a candidate.
/// Compute the exact delta, not the requested root or its Cargo feature list.
pub fn unsupported_native_membership_changes<'a>(
    base: impl IntoIterator<Item = &'a str>,
    target: impl IntoIterator<Item = &'a str>,
) -> Vec<String> {
    let base: BTreeSet<_> = base.into_iter().collect();
    let target: BTreeSet<_> = target.into_iter().collect();
    base.symmetric_difference(&target)
        .filter(|slug| !supports_native_membership_candidate(slug))
        .map(|slug| (*slug).to_owned())
        .collect()
}

pub fn leptos_features(
    surface: LeptosSurface,
    mode: &str,
    installed: impl Fn(&str) -> bool,
) -> Vec<String> {
    std::iter::once(mode.to_owned())
        .chain(
            MANAGED_MODULES
                .iter()
                .filter(|module| installed(module.slug))
                .filter_map(|module| match surface {
                    LeptosSurface::Admin => module.admin_feature,
                    LeptosSurface::Storefront => module.storefront_feature,
                })
                .map(str::to_owned),
        )
        // AI's admin UI can be selected independently of the still-blocked
        // native membership/lifecycle transition. Do not admit AI candidates
        // merely because the frontend edge is now optional.
        .chain((surface == LeptosSurface::Admin && installed("ai")).then(|| "ui-ai".to_owned()))
        // Optional Admin packages follow reviewed membership without
        // admitting native Order, Commerce, SEO or Automation install/uninstall.
        .chain(
            [
                ("order", "ui-order"),
                ("commerce", "ui-commerce"),
                ("seo", "ui-seo"),
                ("automation", "ui-automation"),
            ]
            .into_iter()
            .filter(|(slug, _)| surface == LeptosSurface::Admin && installed(slug))
            .map(|(_, feature)| feature.to_owned()),
        )
        // Profiles has selectable Storefront UI, not live native membership
        // support. Its backend and other consumers still require Media.
        .chain(
            (surface == LeptosSurface::Storefront && installed("profiles"))
                .then(|| "ui-profiles".to_owned()),
        )
        // The native buyer surfaces use Commerce checkout, not the mere
        // presence of the Cart, Payment, Order or Fulfillment backend owners.
        .chain(
            (surface == LeptosSurface::Storefront && installed("commerce"))
                .then(|| "ui-commerce".to_owned()),
        )
        .chain(
            (surface == LeptosSurface::Admin && installed("digital_key"))
                .then(|| "ui-digital-key".to_owned()),
        )
        .collect()
}

/// Keep technical roots; ordinary module features follow reviewed membership.
/// This is not live membership admission.
pub fn server_features(
    defaults: &[String],
    installed: impl Fn(&str) -> bool,
) -> Result<Vec<String>, String> {
    for module in MANAGED_MODULES {
        if !defaults
            .iter()
            .any(|feature| feature == module.server_feature)
        {
            return Err(format!(
                "server default feature list must explicitly contain {}",
                module.server_feature
            ));
        }
    }

    Ok(defaults
        .iter()
        .filter(|feature| {
            // AI is a deployment extension, not a required baseline. Its
            // translation bridge must not silently re-enable it.
            if matches!(feature.as_str(), "mod-ai" | "ai-translation") && !installed("ai") {
                return false;
            }
            // Keep the historical schema in ordinary Cargo defaults, but do
            // not inherit it into an explicit reviewed manifest without MCP.
            match feature.as_str() {
                "marketplace-balance-schema" => return installed("marketplace_balance"),
                "marketplace-payout-schema" => return installed("marketplace_payout"),
                "mcp-schema" => return installed("mcp"),
                _ => {}
            }
            feature.strip_prefix("mod-").is_none_or(&installed)
        })
        .cloned()
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_scaffold_owner_requires_a_reviewed_feature_root() {
        let source = r#"
[features]
default = ["mod-blog", "mod-forum", "mod-forms", "mod-tax"]
mod-blog = []
mod-forum = []
mod-forms = []
mod-tax = []
mod-example = []
"#;
        let omitted = ServerFeatureGraph::from_cargo_toml(source).unwrap();
        let roots = omitted
            .composition_roots(|slug| slug == "example", false, false)
            .unwrap();
        assert_eq!(
            omitted.omitted_module_features(
                &omitted.effective_module_slugs(&roots).unwrap(),
                |slug| slug == "example"
            ),
            ["example"]
        );
        let registered = ServerFeatureGraph::from_cargo_toml(&format!(
            "{source}native-composition-opt-ins = [\"mod-example\"]\n"
        ))
        .unwrap();
        assert_eq!(
            registered
                .composition_roots(|slug| slug == "example", false, false)
                .unwrap(),
            ["mod-example"]
        );
        assert!(
            registered
                .composition_roots(|_| false, false, false)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn embedded_admin_richtext_assets_do_not_select_content_runtime() {
        let graph =
            ServerFeatureGraph::from_cargo_toml(include_str!("../../../../apps/server/Cargo.toml"))
                .unwrap();
        let manifest =
            crate::parse_modules_manifest(include_str!("../../../../modules.toml")).unwrap();
        let core = manifest
            .modules
            .iter()
            .filter(|(_, spec)| spec.required)
            .map(|(slug, _)| slug.clone())
            .collect::<BTreeSet<_>>();
        for (name, additions) in [
            ("core", &[][..]),
            (
                "crm",
                &["party", "customer", "deal", "tasks", "calendar", "media"][..],
            ),
            ("blog", &["blog", "content", "taxonomy"][..]),
        ] {
            let mut installed = core.clone();
            installed.extend(additions.iter().map(|slug| (*slug).to_owned()));
            for (admin, storefront) in [(false, false), (true, false), (false, true), (true, true)]
            {
                let roots = graph
                    .composition_roots(|slug| installed.contains(slug), admin, storefront)
                    .unwrap();
                let effective = graph.effective_module_slugs(&roots).unwrap();
                assert!(
                    unexpected_module_features(&effective, |slug| installed.contains(slug))
                        .is_empty(),
                    "unexpected module in {name} profile (admin={admin}, storefront={storefront}): {effective:?}",
                );
                assert!(
                    graph
                        .omitted_module_features(&effective, |slug| installed.contains(slug))
                        .is_empty(),
                    "selected module missing from {name} profile"
                );
                assert_eq!(effective.contains("content"), name == "blog");
            }
        }
        assert!(graph.features["embed-admin"].contains(&"richtext-assets".to_owned()));
        assert_eq!(
            graph.features["richtext-assets"],
            ["rustok-web/richtext-assets"]
        );
    }

    #[test]
    fn native_membership_admission_checks_the_complete_symmetric_delta() {
        // An existing unsupported owner may be retained, but a supported
        // Blog root cannot pull unreviewed owners into a live candidate.
        let base = ["modules", "events", "ai"];
        assert_eq!(
            unsupported_native_membership_changes(
                base,
                [
                    "modules", "events", "ai", "blog", "media", "taxonomy", "content"
                ],
            ),
            ["content", "media", "taxonomy"]
        );
        assert!(
            unsupported_native_membership_changes(
                ["ai", "forum", "content"],
                ["content", "ai", "blog"],
            )
            .is_empty()
        );
        assert_eq!(
            unsupported_native_membership_changes(
                ["modules", "ai", "forum", "media"],
                ["modules", "blog"],
            ),
            ["ai", "media"]
        );
        assert!(unsupported_native_membership_changes(base, base).is_empty());
    }

    #[test]
    fn marketplace_server_features_follow_reviewed_membership() {
        let graph =
            ServerFeatureGraph::from_cargo_toml(include_str!("../../../../apps/server/Cargo.toml"))
                .unwrap();
        let family = [
            "marketplace_seller",
            "marketplace_listing",
            "marketplace_allocation",
            "marketplace_commission",
            "marketplace_balance",
            "marketplace_payout",
            "marketplace",
        ];
        let base = crate::parse_modules_manifest(include_str!("../../../../modules.toml")).unwrap();
        let explicit =
            crate::parse_modules_manifest(include_str!("../../../../modules.marketplace.toml"))
                .unwrap();
        crate::validate_modules_manifest(&base).unwrap();
        crate::validate_modules_manifest(&explicit).unwrap();
        assert_eq!(
            explicit
                .modules
                .keys()
                .filter(|slug| !base.modules.contains_key(*slug))
                .map(String::as_str)
                .collect::<BTreeSet<_>>(),
            BTreeSet::from(family)
        );
        // Marketplace does not select the optional Automation authoring owner.
        assert_eq!(
            base.modules
                .keys()
                .filter(|slug| !explicit.modules.contains_key(*slug))
                .map(String::as_str)
                .collect::<BTreeSet<_>>(),
            BTreeSet::from(["automation"])
        );
        for (slug, spec) in &base.modules {
            if slug != "automation" {
                assert_eq!(explicit.modules.get(slug), Some(spec), "{slug}");
            }
        }
        assert_eq!(
            base.settings
                .as_ref()
                .and_then(|settings| settings.default_enabled.as_ref()),
            explicit
                .settings
                .as_ref()
                .and_then(|settings| settings.default_enabled.as_ref())
        );
        let market_modules = |roots: &[String]| {
            graph
                .effective_module_slugs(roots)
                .unwrap()
                .into_iter()
                .filter(|slug| family.contains(&slug.as_str()))
                .collect::<BTreeSet<_>>()
        };
        assert!(market_modules(&graph.features["default"]).is_empty());

        let commerce = graph.select(|slug| slug == "commerce").unwrap();
        assert!(market_modules(&commerce).is_empty());

        let listing = graph
            .select(|slug| {
                matches!(
                    slug,
                    "product" | "marketplace_seller" | "marketplace_listing"
                )
            })
            .unwrap();
        assert_eq!(
            market_modules(&listing),
            BTreeSet::from(["marketplace_seller".into(), "marketplace_listing".into()])
        );

        let selected_family = graph
            .select(|slug| explicit.modules.contains_key(slug))
            .unwrap();
        for slug in family {
            assert!(selected_family.contains(&format!("mod-{slug}")));
        }
        let marketplace_modules = graph.effective_module_slugs(&selected_family).unwrap();
        assert!(marketplace_modules.contains("workflow"));
        assert!(!marketplace_modules.contains("automation"));
        let workflow_only = graph.select(|slug| slug == "workflow").unwrap();
        assert!(
            !graph
                .effective_module_slugs(&workflow_only)
                .unwrap()
                .contains("automation")
        );
        let automation = graph.select(|slug| slug == "automation").unwrap();
        let automation_modules = graph.effective_module_slugs(&automation).unwrap();
        assert!(automation_modules.contains("automation"));
        assert!(automation_modules.contains("workflow"));
        assert_eq!(
            market_modules(&["mod-marketplace".into()]),
            family.into_iter().map(str::to_owned).collect()
        );
    }

    #[test]
    fn tax_is_backend_only_and_cannot_be_hidden_by_a_feature_alias() {
        let graph = ServerFeatureGraph::from_cargo_toml(
            r#"
[features]
default = ["mod-blog", "mod-forum", "mod-forms", "mod-tax", "mod-cart"]
mod-blog = []
mod-forum = []
mod-forms = []
mod-tax = []
mod-cart = ["checkout"]
checkout = ["mod-tax", "loop", "dep:tax", "other/mod-secret"]
loop = ["checkout"]
"#,
        )
        .unwrap();
        let roots = graph.select(|slug| slug == "cart").unwrap();
        assert_eq!(roots, ["mod-cart"]);
        let effective = graph.effective_module_slugs(&roots).unwrap();
        assert_eq!(
            effective,
            BTreeSet::from(["cart".to_owned(), "tax".to_owned()])
        );
        assert_eq!(
            unexpected_module_features(&effective, |slug| slug == "cart"),
            ["tax"]
        );
        assert!(
            unexpected_module_features(&effective, |slug| matches!(slug, "cart" | "tax"))
                .is_empty()
        );
        assert!(supports_native_membership_candidate("tax"));
        for surface in [LeptosSurface::Admin, LeptosSurface::Storefront] {
            assert_eq!(
                leptos_features(surface, "ssr", |slug| slug == "tax"),
                ["ssr"]
            );
        }
        assert!(
            graph
                .effective_module_slugs(&["missing".to_owned()])
                .is_err()
        );
    }

    #[test]
    fn ai_admin_selection_is_independent_of_blog_and_native_membership_admission() {
        for mode in ["ssr", "hydrate", "csr"] {
            assert_eq!(
                leptos_features(LeptosSurface::Admin, mode, |slug| slug == "ai"),
                [mode, "ui-ai"]
            );
            assert_eq!(
                leptos_features(LeptosSurface::Admin, mode, |slug| slug == "blog"),
                [mode, "ui-blog"]
            );
            assert_eq!(
                leptos_features(LeptosSurface::Admin, mode, |slug| matches!(
                    slug,
                    "ai" | "blog"
                )),
                [mode, "ui-blog", "ui-ai"]
            );
            assert_eq!(
                leptos_features(LeptosSurface::Admin, mode, |_| false),
                [mode]
            );
        }
        assert_eq!(
            leptos_features(LeptosSurface::Storefront, "ssr", |slug| slug == "ai"),
            ["ssr"]
        );
        assert!(!supports_native_membership_candidate("ai"));
    }

    #[test]
    fn ai_admin_cargo_edges_do_not_enable_ai_from_render_modes_or_blog() {
        let admin: toml::Value =
            toml::from_str(include_str!("../../../../apps/admin/Cargo.toml")).unwrap();
        let server =
            ServerFeatureGraph::from_cargo_toml(include_str!("../../../../apps/server/Cargo.toml"))
                .unwrap();
        assert_eq!(
            admin["dependencies"]["rustok-ai-admin"]["optional"].as_bool(),
            Some(true)
        );
        let feature = |name: &str| {
            admin["features"][name]
                .as_array()
                .unwrap()
                .iter()
                .map(|edge| edge.as_str().unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(feature("ui-ai"), ["dep:rustok-ai-admin"]);
        assert!(feature("default").contains(&"ui-ai"));
        assert!(feature("ssr").contains(&"rustok-ai-admin?/ssr"));
        assert!(feature("hydrate").contains(&"rustok-ai-admin?/hydrate"));
        assert!(feature("ui-blog").contains(&"rustok-ai-admin?/blog-drafts"));
        for mode in ["ssr", "hydrate", "csr", "ui-blog"] {
            assert!(!feature(mode).iter().any(|edge| {
                *edge == "ui-ai"
                    || *edge == "dep:rustok-ai-admin"
                    || edge.starts_with("rustok-ai-admin/")
            }));
        }
        assert!(
            server.features["mod-ai"]
                .iter()
                .any(|edge| edge == "rustok-admin?/ui-ai")
        );
        assert!(
            !server.features["embed-admin"]
                .iter()
                .any(|edge| edge.contains("ui-ai"))
        );
    }

    #[test]
    fn optional_admin_packages_follow_owners_without_admitting_live_membership() {
        for mode in ["ssr", "hydrate", "csr"] {
            assert_eq!(
                leptos_features(LeptosSurface::Admin, mode, |slug| slug == "order"),
                [mode, "ui-order"]
            );
            assert_eq!(
                leptos_features(LeptosSurface::Admin, mode, |slug| matches!(
                    slug,
                    "order" | "commerce"
                )),
                [mode, "ui-order", "ui-commerce"]
            );
            assert_eq!(
                leptos_features(LeptosSurface::Admin, mode, |slug| matches!(
                    slug,
                    "ai" | "payment"
                )),
                [mode, "ui-ai"]
            );
            assert_eq!(
                leptos_features(LeptosSurface::Storefront, mode, |slug| slug == "order"),
                [mode]
            );
            assert_eq!(
                leptos_features(LeptosSurface::Admin, mode, |slug| slug == "seo"),
                [mode, "ui-seo"]
            );
            assert_eq!(
                leptos_features(LeptosSurface::Admin, mode, |slug| slug == "content"),
                [mode]
            );
            assert_eq!(
                leptos_features(LeptosSurface::Storefront, mode, |slug| slug == "seo"),
                [mode]
            );
        }
        for slug in ["order", "commerce", "seo"] {
            assert!(!supports_native_membership_candidate(slug));
        }
    }

    #[test]
    fn automation_admin_follows_all_shipped_profiles() {
        let server =
            ServerFeatureGraph::from_cargo_toml(include_str!("../../../../apps/server/Cargo.toml"))
                .unwrap();
        let admin: toml::Value =
            toml::from_str(include_str!("../../../../apps/admin/Cargo.toml")).unwrap();
        let feature = |name: &str| {
            admin["features"][name]
                .as_array()
                .unwrap()
                .iter()
                .map(|edge| edge.as_str().unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(feature("ui-automation"), ["dep:rustok-automation-admin"]);
        assert_eq!(
            admin["dependencies"]["rustok-automation-admin"]["optional"].as_bool(),
            Some(true)
        );
        let embedded_edge = "rustok-admin?/ui-automation".to_owned();
        assert!(server.features["mod-automation"].contains(&embedded_edge));
        assert!(!server.features["embed-admin"].contains(&embedded_edge));

        let profiles = [
            ("stock", include_str!("../../../../modules.toml")),
            ("example", include_str!("../../../../modules.toml.example")),
            (
                "browser",
                include_str!("../../../../modules.browser-smoke.toml"),
            ),
            ("content", include_str!("../../../../modules.content.toml")),
            (
                "digital",
                include_str!("../../../../modules.digital-case.toml"),
            ),
            (
                "marketplace",
                include_str!("../../../../modules.marketplace.toml"),
            ),
            (
                "local",
                include_str!("../../../../modules.runtime-local.toml"),
            ),
        ];
        for (profile, raw) in profiles {
            let manifest = crate::parse_modules_manifest(raw).unwrap();
            crate::validate_modules_manifest(&manifest).unwrap();
            let installed = |slug: &str| manifest.modules.contains_key(slug);
            let roots = server.composition_roots(installed, true, false).unwrap();
            let effective = server.effective_module_slugs(&roots).unwrap();
            assert!(
                server
                    .omitted_module_features(&effective, installed)
                    .is_empty(),
                "{profile}: omitted native owner"
            );
            assert!(
                unexpected_module_features(&effective, installed).is_empty(),
                "{profile}: extra native owner"
            );
            assert_eq!(
                effective.contains("automation"),
                installed("automation"),
                "{profile}"
            );
            for mode in ["ssr", "hydrate", "csr"] {
                let standalone = leptos_features(LeptosSurface::Admin, mode, installed);
                assert_eq!(
                    standalone.iter().any(|value| value == "ui-automation"),
                    effective.contains("automation"),
                    "{profile}/{mode}: Automation Admin parity"
                );
                let weak_edge = format!("rustok-automation-admin?/{mode}");
                assert!(feature(mode).contains(&weak_edge.as_str()));
                assert!(!feature(mode).contains(&"ui-automation"));
            }
        }
        let workflow_only = |slug: &str| slug == "workflow";
        assert_eq!(
            leptos_features(LeptosSurface::Admin, "hydrate", workflow_only),
            ["hydrate"]
        );
        assert_eq!(
            leptos_features(LeptosSurface::Storefront, "hydrate", |slug| {
                slug == "automation"
            }),
            ["hydrate"]
        );
        assert!(!supports_native_membership_candidate("automation"));
    }

    #[test]
    fn optional_admin_packages_preserve_defaults_without_implicit_activation() {
        let admin: toml::Value =
            toml::from_str(include_str!("../../../../apps/admin/Cargo.toml")).unwrap();
        let trunk: toml::Value =
            toml::from_str(include_str!("../../../../apps/admin/Trunk.toml")).unwrap();
        let server =
            ServerFeatureGraph::from_cargo_toml(include_str!("../../../../apps/server/Cargo.toml"))
                .unwrap();
        let contains = |list: &toml::Value, item: &str| {
            list.as_array()
                .unwrap()
                .iter()
                .any(|edge| edge.as_str() == Some(item))
        };
        for slug in ["order", "commerce", "seo"] {
            let dep = format!("rustok-{slug}-admin");
            let ui = format!("ui-{slug}");
            let dep_edge = format!("dep:{dep}");
            let embed = format!("rustok-admin?/{ui}");

            assert_eq!(
                admin["dependencies"][&dep]["optional"].as_bool(),
                Some(true)
            );
            assert!(contains(&admin["features"][&ui], &dep_edge));
            for mode in ["ssr", "hydrate", "csr"] {
                assert!(!contains(&admin["features"][mode], &ui));
                assert!(!contains(&admin["features"][mode], &dep_edge));
                assert!(!contains(
                    &admin["features"][mode],
                    &format!("{dep}/{mode}")
                ));
            }
            for mode in ["ssr", "hydrate"] {
                assert!(contains(
                    &admin["features"][mode],
                    &format!("{dep}?/{mode}")
                ));
            }
            for list in [
                &admin["features"]["default"],
                &admin["package"]["metadata"]["leptos"]["bin-features"],
                &admin["package"]["metadata"]["leptos"]["lib-features"],
                &trunk["build"]["features"],
            ] {
                assert!(contains(list, &ui));
            }
            assert!(server.features[&format!("mod-{slug}")].contains(&embed));
            assert!(!server.features["embed-admin"].contains(&embed));
        }
        assert!(admin["dependencies"].get("rustok-seo").is_none());
        assert!(server.features["embed-admin"].contains(&"seo-schema".to_owned()));
    }

    #[test]
    fn forms_compiles_only_its_surface_specific_support() {
        let forms_only = |slug: &str| slug == "forms";
        assert!(supports_native_membership_candidate("forms"));
        assert_eq!(
            leptos_features(LeptosSurface::Admin, "hydrate", forms_only),
            ["hydrate", "ui-forms"],
        );
        assert_eq!(
            leptos_features(LeptosSurface::Storefront, "ssr", forms_only),
            ["ssr", "forms-intake"],
        );
        assert_eq!(
            leptos_features(LeptosSurface::Storefront, "ssr", |_| false),
            ["ssr"],
        );
    }

    #[test]
    fn checkout_storefront_requires_commerce_without_admitting_live_membership() {
        let retained_owners = |slug: &str| {
            matches!(
                slug,
                "cart" | "order" | "fulfillment" | "payment" | "product"
            )
        };
        let complete_checkout = |slug: &str| slug == "commerce" || retained_owners(slug);
        assert_eq!(
            leptos_features(LeptosSurface::Storefront, "ssr", retained_owners),
            ["ssr"]
        );
        assert_eq!(
            leptos_features(LeptosSurface::Storefront, "ssr", complete_checkout),
            ["ssr", "ui-commerce"]
        );
        assert!(!supports_native_membership_candidate("commerce"));
        assert!(!supports_native_membership_candidate("order"));
    }

    #[test]
    fn storefront_render_mode_and_product_catalog_do_not_activate_checkout() {
        let storefront: toml::Value =
            toml::from_str(include_str!("../../../../apps/storefront/Cargo.toml")).unwrap();
        let product: toml::Value = toml::from_str(include_str!(
            "../../../../crates/modules/rustok-product/storefront/Cargo.toml"
        ))
        .unwrap();
        let server =
            ServerFeatureGraph::from_cargo_toml(include_str!("../../../../apps/server/Cargo.toml"))
                .unwrap();
        let feature = |cargo: &toml::Value, name: &str, edge: &str| {
            cargo["features"][name]
                .as_array()
                .unwrap()
                .iter()
                .any(|value| value.as_str() == Some(edge))
        };
        for slug in ["cart", "commerce", "fulfillment", "order", "payment"] {
            let dep = format!("rustok-{slug}-storefront");
            let ui = format!("ui-{slug}");
            assert_eq!(
                storefront["dependencies"][&dep]["optional"].as_bool(),
                Some(true)
            );
            assert!(feature(&storefront, &ui, &format!("dep:{dep}")));
            if slug != "commerce" {
                assert!(feature(&storefront, "ui-commerce", &ui));
            }
            assert!(feature(&storefront, "ssr", &format!("{dep}?/ssr")));
            assert!(!feature(&storefront, "ssr", &format!("{dep}/ssr")));
            assert!(!feature(&storefront, "ssr", &format!("dep:{dep}")));
            assert!(!feature(&storefront, "ssr", &ui));
        }
        assert!(feature(&storefront, "default", "ui-commerce"));
        assert!(feature(&storefront, "product-buyer-assets", "ui-commerce"));
        assert!(!feature(&storefront, "product-buyer-island", "ui-commerce"));
        assert!(!feature(&product, "ssr", "rustok-cart-storefront/ssr"));
        assert!(
            server.features["mod-commerce"].contains(&"rustok-storefront?/ui-commerce".to_owned())
        );
        assert!(
            !server.features["embed-storefront"]
                .contains(&"rustok-storefront?/ui-commerce".to_owned())
        );
    }

    #[test]
    fn profiles_storefront_is_selected_by_membership_not_ssr() {
        let storefront: toml::Value =
            toml::from_str(include_str!("../../../../apps/storefront/Cargo.toml")).unwrap();
        let server =
            ServerFeatureGraph::from_cargo_toml(include_str!("../../../../apps/server/Cargo.toml"))
                .unwrap();
        let feature = |name: &str| {
            storefront["features"][name]
                .as_array()
                .unwrap()
                .iter()
                .map(|edge| edge.as_str().unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            storefront["dependencies"]["rustok-profiles-storefront"]["optional"].as_bool(),
            Some(true)
        );
        assert_eq!(feature("ui-profiles"), ["dep:rustok-profiles-storefront"]);
        assert!(feature("default").contains(&"ui-profiles"));
        assert!(feature("ssr").contains(&"rustok-profiles-storefront?/ssr"));
        assert!(!feature("ssr").iter().any(|edge| {
            *edge == "ui-profiles"
                || *edge == "dep:rustok-profiles-storefront"
                || edge.starts_with("rustok-profiles-storefront/")
        }));
        assert!(
            server.features["mod-profiles"]
                .iter()
                .any(|edge| edge == "rustok-storefront?/ui-profiles")
        );
        assert!(
            !server.features["embed-storefront"]
                .iter()
                .any(|edge| edge.contains("ui-profiles"))
        );
        let profiles_only = |slug: &str| slug == "profiles";
        assert_eq!(
            leptos_features(LeptosSurface::Storefront, "ssr", profiles_only),
            ["ssr", "ui-profiles"]
        );
        assert_eq!(
            leptos_features(LeptosSurface::Storefront, "ssr", |_| false),
            ["ssr"]
        );
        assert_eq!(
            leptos_features(LeptosSurface::Admin, "hydrate", profiles_only),
            ["hydrate"]
        );
        assert!(!supports_native_membership_candidate("profiles"));
    }

    #[test]
    fn digital_keys_workspace_follows_admin_module_selection() {
        let installed = |slug: &str| slug == "digital_key";
        assert_eq!(
            leptos_features(LeptosSurface::Admin, "hydrate", installed),
            ["hydrate", "ui-digital-key"],
        );
        assert_eq!(
            leptos_features(LeptosSurface::Storefront, "hydrate", installed),
            ["hydrate"],
        );
    }
}
