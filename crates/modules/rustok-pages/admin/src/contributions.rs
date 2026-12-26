use fly_ui::{
    ContributionAssemblyPolicy, ContributionAssemblyResult,
    ContributionDescriptor as GeneratedPagesDescriptor,
    ModuleContributionManifest as GeneratedPagesManifest,
    build_admin_contribution_registry_from_manifests,
};
use rustok_page_builder_admin::{
    AdminCanvasController, AdminCanvasError, ConsumerPropertyEditorSchema,
};
use std::collections::BTreeSet;
use std::sync::LazyLock;

include!(concat!(env!("OUT_DIR"), "/pages_contribution_manifest.rs"));

static GENERATED_PAGES_CONTRIBUTION_MANIFEST: LazyLock<GeneratedPagesManifest> =
    LazyLock::new(|| {
        // INVARIANT: GENERATED_PAGES_CONTRIBUTION_MANIFEST_JSON is generated and verified at build time by build.rs.
        serde_json::from_str(GENERATED_PAGES_CONTRIBUTION_MANIFEST_JSON)
            .expect("build-generated Pages contribution manifest must deserialize")
    });

/// Build-generated module contribution metadata sourced only from `../rustok-module.toml`.
///
/// The build script injects owner/provider versions from canonical module metadata. Pages runtime
/// never parses TOML and this module does not retain a handwritten contribution descriptor tree.
pub fn pages_contribution_manifest() -> GeneratedPagesManifest {
    GENERATED_PAGES_CONTRIBUTION_MANIFEST.clone()
}

pub fn pages_landing_blocks_contribution() -> GeneratedPagesDescriptor {
    generated_admin_contribution(PAGES_LANDING_BLOCKS_CONTRIBUTION_ID)
}

pub fn pages_metadata_contribution() -> GeneratedPagesDescriptor {
    generated_admin_contribution(PAGES_METADATA_CONTRIBUTION_ID)
}

pub fn pages_metadata_property_schema() -> ConsumerPropertyEditorSchema {
    let contribution = pages_metadata_contribution();
    // INVARIANT: Generated Pages metadata contribution is produced at compile time by build.rs.
    let editor = contribution
        .property_editors
        .iter()
        .find(|editor| editor.id == PAGES_METADATA_PROPERTY_EDITOR_ID)
        .expect("generated Pages metadata contribution is missing property editor");
    // INVARIANT: Property schema was generated and validated at compile time by build.rs from canonical module metadata.
    let schema =
        serde_json::from_value::<ConsumerPropertyEditorSchema>(editor.property_schema.clone())
            .expect("generated Pages metadata property schema must deserialize");
    // INVARIANT: Property schema satisfies Page Builder contract as validated at compile time by build.rs.
    schema
        .validate()
        .expect("generated Pages metadata property schema must satisfy Page Builder contract");
    schema
}

pub fn pages_admin_contribution_policy() -> ContributionAssemblyPolicy {
    ContributionAssemblyPolicy {
        enabled_modules: BTreeSet::from([PAGES_MODULE_ID.to_string()]),
        enabled_providers: BTreeSet::from([
            PAGES_OWNER_PROVIDER.to_string(),
            FLY_BUILTIN_PROVIDER.to_string(),
        ]),
        capabilities: capability_set(PAGES_BUILDER_CAPABILITIES),
        ..ContributionAssemblyPolicy::default()
    }
}

/// Effective module admission for authoring public section blocks. This does
/// not authorize edits: the canvas and browser dispatcher separately enforce
/// the caller's Pages capability and draft ownership.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PagesSectionBlockAdmission {
    pub shop_catalog: bool,
    pub blog_editorial: bool,
    pub forum_workspace: bool,
}

impl PagesSectionBlockAdmission {
    pub fn from_enabled_modules<'a>(modules: impl IntoIterator<Item = &'a str>) -> Self {
        let (mut commerce, mut product, mut blog, mut forum) = (false, false, false, false);
        for slug in modules {
            commerce |= slug == "commerce";
            product |= slug == "product";
            blog |= slug == "blog";
            forum |= slug == "forum";
        }
        Self {
            shop_catalog: commerce && product,
            blog_editorial: blog,
            forum_workspace: forum,
        }
    }
}

pub fn build_pages_admin_contribution_registry(
    policy: &ContributionAssemblyPolicy,
) -> ContributionAssemblyResult {
    build_pages_admin_contribution_registry_with_sections(
        policy,
        PagesSectionBlockAdmission::default(),
    )
}

pub(crate) fn build_pages_admin_contribution_registry_with_sections(
    policy: &ContributionAssemblyPolicy,
    admission: PagesSectionBlockAdmission,
) -> ContributionAssemblyResult {
    let mut manifest = pages_contribution_manifest();
    manifest.admin.retain(|row| match row.id.as_str() {
        PAGES_SHOP_CATALOG_CONTRIBUTION_ID => admission.shop_catalog,
        PAGES_BLOG_EDITORIAL_CONTRIBUTION_ID => admission.blog_editorial,
        PAGES_FORUM_WORKSPACE_CONTRIBUTION_ID => admission.forum_workspace,
        _ => true,
    });
    build_admin_contribution_registry_from_manifests([manifest], policy)
}

/// The marker can only mount on an admitted Shop.
pub fn pages_shop_catalog_modules_enabled<'a>(modules: impl IntoIterator<Item = &'a str>) -> bool {
    PagesSectionBlockAdmission::from_enabled_modules(modules).shop_catalog
}

pub(crate) fn install_pages_shop_catalog_blocks(
    controller: &mut AdminCanvasController,
    locale: Option<&str>,
) -> Result<(), AdminCanvasError> {
    use rustok_page_builder_ports::shop_catalog_slot::ShopCatalogSlot;

    controller.install_contribution_registries(|registries| {
        for (slot, id) in ShopCatalogSlot::PALETTE
            .into_iter()
            .zip(PAGES_SHOP_CATALOG_BLOCK_IDS)
        {
            let (message, fallback) = match slot {
                ShopCatalogSlot::Overview => (
                    "pages-builder-shop-catalog-block",
                    "Live catalog (Shop homepage)",
                ),
                ShopCatalogSlot::Categories => (
                    "pages-builder-shop-catalog-categories",
                    "Categories (Shop homepage)",
                ),
                ShopCatalogSlot::NewProducts
                | ShopCatalogSlot::NewProductsCompact
                | ShopCatalogSlot::NewProductsExtended => (
                    "pages-builder-shop-catalog-new-products",
                    "New arrivals (Shop homepage)",
                ),
            };
            let block = fly::BlockDefinition {
                id: (*id).to_string(),
                label: crate::i18n::t(locale, message, fallback),
                category: "commerce".to_string(),
                component: slot.component(None),
            };
            // Existing drafts may already have an equivalent production definition.
            // Never silently replace a different definition using the same ID.
            if let Some(existing) = registries.blocks.get(id) {
                if existing.component != block.component {
                    return Err(
                        "Pages Shop catalog block conflicts with the active registry".to_string(),
                    );
                }
            } else {
                registries
                    .blocks
                    .register(block)
                    .map_err(|error| error.to_string())?;
            }
        }
        Ok(())
    })
}

pub(crate) fn install_pages_blog_editorial_blocks(
    controller: &mut AdminCanvasController,
    locale: Option<&str>,
) -> Result<(), AdminCanvasError> {
    use rustok_page_builder_ports::blog_editorial_slot::BlogEditorialSlot;

    controller.install_contribution_registries(|registries| {
        for (slot, id) in BlogEditorialSlot::ALL
            .into_iter()
            .zip(PAGES_BLOG_EDITORIAL_BLOCK_IDS)
        {
            let message = match slot {
                BlogEditorialSlot::Featured => "pages-builder-blog-editorial-featured",
                BlogEditorialSlot::Categories => "pages-builder-blog-editorial-categories",
                BlogEditorialSlot::Latest => "pages-builder-blog-editorial-latest",
                BlogEditorialSlot::Search => "pages-builder-blog-editorial-search",
                BlogEditorialSlot::Rss => "pages-builder-blog-editorial-rss",
                BlogEditorialSlot::Tags => "pages-builder-blog-editorial-tags",
                BlogEditorialSlot::Archive => "pages-builder-blog-editorial-archive",
            };
            let label = crate::i18n::t(locale, message, slot.default_title());
            let block = fly::BlockDefinition {
                id: (*id).to_string(),
                label: label.clone(),
                category: crate::i18n::t(
                    locale,
                    "pages-builder-blog-editorial-group",
                    "Editorial Blog",
                ),
                component: slot.section(None, &label),
            };
            if let Some(existing) = registries.blocks.get(id) {
                // A restored draft may have been written in another editor locale.
                // Compare the canonical structure while retaining the installed label.
                if existing.component != slot.section(None, &existing.label) {
                    return Err(
                        "Pages Editorial Blog block conflicts with the active registry".to_string(),
                    );
                }
            } else {
                registries
                    .blocks
                    .register(block)
                    .map_err(|error| error.to_string())?;
            }
        }
        Ok(())
    })
}

pub(crate) fn install_pages_forum_workspace_block(
    controller: &mut AdminCanvasController,
    locale: Option<&str>,
) -> Result<(), AdminCanvasError> {
    use rustok_page_builder_ports::forum_workspace_slot::{ForumSlotPlacement, ForumWorkspaceSlot};

    controller.install_contribution_registries(|registries| {
        for (slot, id) in ForumWorkspaceSlot::ALL
            .into_iter()
            .zip(PAGES_FORUM_WORKSPACE_BLOCK_IDS)
        {
            let message = match slot {
                ForumWorkspaceSlot::Workspace => "pages-builder-forum-workspace",
                ForumWorkspaceSlot::Categories => "pages-builder-forum-categories",
                ForumWorkspaceSlot::Topics => "pages-builder-forum-topics",
                ForumWorkspaceSlot::Opening => "pages-builder-forum-opening",
                ForumWorkspaceSlot::Replies => "pages-builder-forum-replies",
                ForumWorkspaceSlot::Outline => "pages-builder-forum-outline",
                ForumWorkspaceSlot::Tags => "pages-builder-forum-tags",
                ForumWorkspaceSlot::Composer => "pages-builder-forum-composer",
                ForumWorkspaceSlot::Breadcrumbs => "pages-builder-forum-breadcrumbs",
                ForumWorkspaceSlot::Actions => "pages-builder-forum-actions",
                ForumWorkspaceSlot::NewTopic => "pages-builder-forum-new-topic",
                ForumWorkspaceSlot::ListingHeader => "pages-builder-forum-listing-header",
                ForumWorkspaceSlot::FeedFilters => "pages-builder-forum-feed-filters",
                ForumWorkspaceSlot::RelatedTopics => "pages-builder-forum-related-topics",
            };
            let title = crate::i18n::t(locale, message, slot.default_title());
            let (placement_message, placement_fallback) = match slot.placement() {
                ForumSlotPlacement::AnyForumPage => {
                    ("pages-builder-forum-placement-all", "Any Forum page")
                }
                ForumSlotPlacement::Listing => (
                    "pages-builder-forum-placement-listing",
                    "Forum home / category",
                ),
                ForumSlotPlacement::Topic => ("pages-builder-forum-placement-topic", "Topic page"),
            };
            let placement = crate::i18n::t(locale, placement_message, placement_fallback);
            let label = format!("{title} · {placement}");
            let block = fly::BlockDefinition {
                id: (*id).to_owned(),
                label: label.clone(),
                category: "forum".to_owned(),
                component: slot.component_with_name(&label),
            };
            if let Some(existing) = registries.blocks.get(id) {
                if !slot.matches_registered_component(&existing.component, &existing.label) {
                    return Err(
                        "Pages Forum workspace conflicts with the active registry".to_owned()
                    );
                }
            } else {
                registries
                    .blocks
                    .register(block)
                    .map_err(|error| error.to_string())?;
            }
        }
        Ok(())
    })
}

fn generated_admin_contribution(id: &str) -> GeneratedPagesDescriptor {
    // INVARIANT: Generated Pages admin contribution is produced at compile time by build.rs.
    GENERATED_PAGES_CONTRIBUTION_MANIFEST
        .admin
        .iter()
        .find(|contribution| contribution.id == id)
        .cloned()
        .expect("generated Pages admin contribution is missing")
}

fn capability_set(capabilities: &[&str]) -> BTreeSet<String> {
    capabilities
        .iter()
        .map(|capability| (*capability).to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fly::RegistrySet;

    #[test]
    fn manifest_targets_fly_blocks_and_keeps_metadata_under_pages_owner() {
        let manifest = pages_contribution_manifest();
        assert!(
            manifest.allows_target_provider(FLY_BUILTIN_PROVIDER, FLY_BUILTIN_PROVIDER_VERSION,)
        );
        assert!(
            manifest.allows_target_provider(PAGES_OWNER_PROVIDER, PAGES_OWNER_PROVIDER_VERSION,)
        );
        assert!(!manifest.allows_target_provider("other.provider", "1"));
        assert!(!manifest.allows_target_provider(FLY_BUILTIN_PROVIDER, "2"));
    }

    #[test]
    fn shop_catalog_block_uses_the_same_marker_as_the_starter() {
        assert!(!pages_shop_catalog_modules_enabled(["commerce", "pages"]));
        assert!(!pages_shop_catalog_modules_enabled(["product", "pages"]));
        assert!(pages_shop_catalog_modules_enabled([
            "commerce", "product", "pages"
        ]));
        let policy = pages_admin_contribution_policy();
        assert!(
            build_pages_admin_contribution_registry(&policy)
                .registry
                .get(PAGES_SHOP_CATALOG_CONTRIBUTION_ID)
                .is_none()
        );
        assert!(
            build_pages_admin_contribution_registry_with_sections(
                &policy,
                PagesSectionBlockAdmission {
                    shop_catalog: true,
                    ..Default::default()
                },
            )
            .registry
            .get(PAGES_SHOP_CATALOG_CONTRIBUTION_ID)
            .is_some()
        );

        let mut controller = AdminCanvasController::new(
            "home",
            "rev-1",
            serde_json::json!({
                "pages": [{ "id": "home", "component": { "id": "root", "type": "wrapper" } }],
            }),
        )
        .unwrap();
        use rustok_page_builder_ports::shop_catalog_slot::{
            SHOP_CATALOG_SLOT_ATTRIBUTE, ShopCatalogSlot,
        };
        install_pages_shop_catalog_blocks(&mut controller, Some("en")).unwrap();
        for (slot, id) in ShopCatalogSlot::PALETTE
            .into_iter()
            .zip(PAGES_SHOP_CATALOG_BLOCK_IDS)
        {
            let block = controller.palette_block(id).unwrap();
            assert_eq!(block.component, slot.component(None));
            let insert = controller.insert_palette_block_intent(id).unwrap();
            controller.dispatch(insert).unwrap();
        }
        let mut markers = std::collections::BTreeSet::new();
        controller
            .editor()
            .document()
            .project()
            .visit_components(|component, _, _| {
                if let Some(marker) = component
                    .attributes
                    .get(SHOP_CATALOG_SLOT_ATTRIBUTE)
                    .and_then(serde_json::Value::as_str)
                {
                    markers.insert(marker.to_owned());
                }
            });
        assert_eq!(
            markers,
            ShopCatalogSlot::PALETTE
                .into_iter()
                .map(|slot| slot.marker().to_owned())
                .collect::<std::collections::BTreeSet<_>>()
        );
    }

    #[test]
    fn editorial_palette_is_independent_of_shop_and_inserts_authored_sections() {
        use rustok_page_builder_ports::blog_editorial_slot::{
            BLOG_EDITORIAL_ATTRIBUTE, BlogEditorialSlot,
        };
        let policy = pages_admin_contribution_policy();
        let admission = PagesSectionBlockAdmission::from_enabled_modules(["pages", "blog"]);
        assert!(admission.blog_editorial);
        assert!(!admission.shop_catalog);
        let result = build_pages_admin_contribution_registry_with_sections(&policy, admission);
        assert!(result.is_valid());
        assert!(
            result
                .registry
                .get(PAGES_BLOG_EDITORIAL_CONTRIBUTION_ID)
                .is_some()
        );
        assert!(
            result
                .registry
                .get(PAGES_SHOP_CATALOG_CONTRIBUTION_ID)
                .is_none()
        );
        assert!(
            build_pages_admin_contribution_registry(&policy)
                .registry
                .get(PAGES_BLOG_EDITORIAL_CONTRIBUTION_ID)
                .is_none()
        );

        let mut controller = AdminCanvasController::new(
            "home",
            "rev-1",
            serde_json::json!({
                "pages": [{ "id": "home", "component": { "id": "root", "type": "wrapper" } }],
            }),
        )
        .unwrap();
        install_pages_blog_editorial_blocks(&mut controller, Some("en")).unwrap();
        install_pages_blog_editorial_blocks(&mut controller, Some("ru")).unwrap();
        for (slot, id) in BlogEditorialSlot::ALL
            .into_iter()
            .zip(PAGES_BLOG_EDITORIAL_BLOCK_IDS)
        {
            let block = controller.palette_block(id).unwrap();
            assert_eq!(block.component, slot.section(None, slot.default_title()));
            let insert = controller.insert_palette_block_intent(id).unwrap();
            controller.dispatch(insert).unwrap();
        }
        let mut markers = BTreeSet::new();
        controller
            .editor()
            .document()
            .project()
            .visit_components(|component, _, _| {
                if let Some(marker) = component
                    .attributes
                    .get(BLOG_EDITORIAL_ATTRIBUTE)
                    .and_then(serde_json::Value::as_str)
                {
                    markers.insert(marker.to_owned());
                }
            });
        assert_eq!(
            markers,
            BlogEditorialSlot::ALL
                .into_iter()
                .map(|slot| slot.marker().to_owned())
                .collect::<BTreeSet<_>>()
        );
    }

    #[test]
    fn forum_palette_names_slots_without_changing_their_markers() {
        use rustok_page_builder_ports::forum_workspace_slot::{
            FORUM_WORKSPACE_ATTRIBUTE, ForumSlotPlacement, ForumWorkspaceSlot,
        };

        let mut controller = AdminCanvasController::new(
            "home",
            "rev-1",
            serde_json::json!({
                "pages": [{ "id": "home", "component": { "id": "root", "type": "wrapper" } }],
            }),
        )
        .unwrap();
        install_pages_forum_workspace_block(&mut controller, Some("ru")).unwrap();
        install_pages_forum_workspace_block(&mut controller, Some("en")).unwrap();
        for (slot, id) in ForumWorkspaceSlot::ALL
            .into_iter()
            .zip(PAGES_FORUM_WORKSPACE_BLOCK_IDS)
        {
            let block = controller.palette_block(id).unwrap();
            let placement = match slot.placement() {
                ForumSlotPlacement::AnyForumPage => "Любая страница форума",
                ForumSlotPlacement::Listing => "Главная / категория форума",
                ForumSlotPlacement::Topic => "Страница темы",
            };
            assert!(block.label.ends_with(placement), "{}", block.label);
            assert_eq!(block.category, "forum");
            assert_eq!(block.component, slot.component_with_name(&block.label));
            let insert = controller.insert_palette_block_intent(id).unwrap();
            controller.dispatch(insert).unwrap();
        }
        let mut markers = BTreeSet::new();
        controller
            .editor()
            .document()
            .project()
            .visit_components(|component, _, _| {
                if let Some(marker) = component
                    .attributes
                    .get(FORUM_WORKSPACE_ATTRIBUTE)
                    .and_then(serde_json::Value::as_str)
                {
                    markers.insert(marker.to_owned());
                    assert!(
                        component
                            .extensions
                            .get("name")
                            .and_then(serde_json::Value::as_str)
                            .is_some_and(|name| !name.is_empty())
                    );
                }
            });
        assert_eq!(
            markers,
            ForumWorkspaceSlot::ALL
                .into_iter()
                .map(|slot| slot.marker().to_owned())
                .collect::<BTreeSet<_>>()
        );
    }

    #[test]
    fn contributed_block_ids_exist_in_the_fly_registry() {
        let registries = RegistrySet::with_builtins();
        for block_id in PAGES_LANDING_BLOCK_IDS {
            assert!(
                registries.blocks.contains(block_id),
                "missing Fly block `{block_id}`"
            );
        }
    }

    #[test]
    fn admin_registry_contains_blocks_and_executable_metadata_properties() {
        let result = build_pages_admin_contribution_registry(&pages_admin_contribution_policy());
        assert!(result.is_valid());
        assert_eq!(result.registered_contributions, 2);

        let blocks = result
            .registry
            .get(PAGES_LANDING_BLOCKS_CONTRIBUTION_ID)
            .expect("Pages blocks contribution");
        assert_eq!(blocks.blocks.len(), PAGES_LANDING_BLOCK_IDS.len());
        assert!(blocks.renderers.is_empty());
        assert!(blocks.property_editors.is_empty());

        let metadata = result
            .registry
            .get(PAGES_METADATA_CONTRIBUTION_ID)
            .expect("Pages metadata contribution");
        assert!(metadata.blocks.is_empty());
        assert!(metadata.renderers.is_empty());
        assert_eq!(metadata.property_editors.len(), 1);
        let registered_schema = serde_json::from_value::<ConsumerPropertyEditorSchema>(
            metadata.property_editors[0].property_schema.clone(),
        )
        .expect("registered metadata schema");
        registered_schema.validate().expect("valid metadata schema");
        assert_eq!(registered_schema, pages_metadata_property_schema());
    }

    #[test]
    fn contribution_policy_enables_owner_and_target_providers() {
        let policy = pages_admin_contribution_policy();
        assert!(policy.enabled_providers.contains(PAGES_OWNER_PROVIDER));
        assert!(policy.enabled_providers.contains(FLY_BUILTIN_PROVIDER));
    }

    #[test]
    fn generated_constants_match_canonical_module_metadata() {
        use rustok_page_builder_admin::PAGE_BUILDER_CONSUMER_PROPERTIES_FORMAT;
        let module_manifest = include_str!("../../rustok-module.toml");
        assert!(module_manifest.contains("[fba.builder_consumer.contribution_manifest]"));
        assert!(module_manifest.contains("role = \"landing_blocks\""));
        assert!(module_manifest.contains("role = \"metadata\""));
        for capability in PAGES_BUILDER_CAPABILITIES {
            assert!(module_manifest.contains(&format!("\"{capability}\"")));
        }
        for block_id in PAGES_LANDING_BLOCK_IDS {
            assert!(module_manifest.contains(&format!("\"{block_id}\"")));
        }
        assert_eq!(
            pages_metadata_property_schema().format,
            PAGE_BUILDER_CONSUMER_PROPERTIES_FORMAT
        );
    }

    #[test]
    fn storefront_surface_stays_empty_until_a_real_adapter_exists() {
        assert!(pages_contribution_manifest().storefront.is_empty());
    }
}
