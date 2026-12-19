use std::collections::HashSet;
use std::sync::{OnceLock, RwLock};

use leptos::prelude::AnyView;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StorefrontSlot {
    HeaderNavigation,
    HeaderActions,
    HomeAfterHero,
    HomeAfterCatalog,
    HomeBeforeFooter,
    FooterNavigation,
    CheckoutPaymentHandoff,
    CheckoutResultHandoff,
    CheckoutShippingHandoff,
}

#[derive(Clone)]
pub struct StorefrontComponentRegistration {
    pub id: &'static str,
    pub module_slug: Option<&'static str>,
    pub slot: StorefrontSlot,
    pub order: usize,
    pub render: fn() -> AnyView,
}

#[derive(Clone)]
pub struct StorefrontPageRegistration {
    pub module_slug: &'static str,
    pub route_segment: &'static str,
    pub title: &'static str,
    pub full_width: bool,
    pub render: fn() -> AnyView,
}

static REGISTRY: OnceLock<RwLock<Vec<StorefrontComponentRegistration>>> = OnceLock::new();
static PAGE_REGISTRY: OnceLock<RwLock<Vec<StorefrontPageRegistration>>> = OnceLock::new();

fn registry() -> &'static RwLock<Vec<StorefrontComponentRegistration>> {
    REGISTRY.get_or_init(|| RwLock::new(Vec::new()))
}

fn page_registry() -> &'static RwLock<Vec<StorefrontPageRegistration>> {
    PAGE_REGISTRY.get_or_init(|| RwLock::new(Vec::new()))
}

pub fn register_component(component: StorefrontComponentRegistration) {
    let mut entries = registry()
        .write()
        .expect("Storefront component registry poisoned");
    if entries.iter().any(|entry| entry.id == component.id) {
        drop(entries);
        panic!("duplicate storefront component id '{}'", component.id);
    }
    entries.push(component);
}

pub fn register_page(page: StorefrontPageRegistration) {
    let mut entries = page_registry()
        .write()
        .expect("Storefront page registry poisoned");
    if entries
        .iter()
        .any(|entry| entry.route_segment == page.route_segment)
    {
        drop(entries);
        panic!(
            "duplicate storefront route segment '{}'",
            page.route_segment
        );
    }
    entries.push(page);
}

pub fn components_for_slot(
    slot: StorefrontSlot,
    enabled_modules: Option<&HashSet<String>>,
) -> Vec<StorefrontComponentRegistration> {
    super::init_modules();
    let components = registry()
        .read()
        .expect("Storefront component registry poisoned")
        .iter()
        .filter(|component| component.slot == slot)
        .filter(|component| match (component.module_slug, enabled_modules) {
            (Some(module_slug), Some(enabled)) => enabled.contains(module_slug),
            (Some(_), None) => false,
            (None, _) => true,
        })
        .cloned()
        .collect::<Vec<_>>();

    let mut sorted = components;
    sorted.sort_by(|left, right| {
        left.order
            .cmp(&right.order)
            .then_with(|| left.id.cmp(right.id))
    });
    sorted
}

pub enum StorefrontPageLookup {
    Found(StorefrontPageRegistration),
    Disabled,
    Missing,
}

pub fn page_for_route_segment(
    route_segment: &str,
    enabled_modules: Option<&HashSet<String>>,
) -> StorefrontPageLookup {
    super::init_modules();
    let page = page_registry()
        .read()
        .expect("Storefront page registry poisoned")
        .iter()
        .find(|page| page.route_segment == route_segment)
        .cloned();

    let Some(page) = page else {
        return StorefrontPageLookup::Missing;
    };

    let is_enabled = match enabled_modules {
        Some(enabled) => enabled.contains(page.module_slug),
        None => false,
    };

    if is_enabled {
        StorefrontPageLookup::Found(page)
    } else {
        StorefrontPageLookup::Disabled
    }
}

#[cfg(test)]
mod tests {
    use super::{
        StorefrontComponentRegistration, StorefrontPageLookup, StorefrontPageRegistration,
        StorefrontSlot, components_for_slot, page_for_route_segment, register_component,
        register_page,
    };
    use leptos::prelude::*;
    use std::collections::HashSet;

    fn render_stub() -> leptos::prelude::AnyView {
        leptos::view! { <div>"stub"</div> }.into_any()
    }

    #[test]
    fn page_lookup_distinguishes_found_disabled_and_missing() {
        register_page(StorefrontPageRegistration {
            module_slug: "registry-page-test",
            route_segment: "registry-page-test",
            title: "Blog",
            full_width: false,
            render: render_stub,
        });

        let enabled = HashSet::from(["registry-page-test".to_string()]);
        assert!(matches!(
            page_for_route_segment("registry-page-test", Some(&enabled)),
            StorefrontPageLookup::Found(_)
        ));

        let disabled = HashSet::from(["forum".to_string()]);
        assert!(matches!(
            page_for_route_segment("registry-page-test", Some(&disabled)),
            StorefrontPageLookup::Disabled
        ));

        // When enabled_modules is None (fail closed), existing page is Disabled
        assert!(matches!(
            page_for_route_segment("registry-page-test", None),
            StorefrontPageLookup::Disabled
        ));

        assert!(matches!(
            page_for_route_segment("missing", Some(&enabled)),
            StorefrontPageLookup::Missing
        ));
    }

    #[test]
    fn components_for_slot_fails_closed_when_enabled_modules_is_none() {
        register_component(StorefrontComponentRegistration {
            id: "blog_banner",
            module_slug: Some("registry-slot-test"),
            slot: StorefrontSlot::HomeAfterHero,
            order: 10,
            render: render_stub,
        });
        register_component(StorefrontComponentRegistration {
            id: "core_banner",
            module_slug: None,
            slot: StorefrontSlot::HomeAfterHero,
            order: 5,
            render: render_stub,
        });

        let enabled = HashSet::from(["registry-slot-test".to_string()]);
        let active = components_for_slot(StorefrontSlot::HomeAfterHero, Some(&enabled));
        assert!(active.iter().any(|entry| entry.id == "blog_banner"));
        assert!(active.iter().any(|entry| entry.id == "core_banner"));

        // When None is passed, only core component without module_slug is returned
        let without_policy = components_for_slot(StorefrontSlot::HomeAfterHero, None);
        assert!(
            without_policy
                .iter()
                .all(|entry| entry.module_slug.is_none())
        );
        assert!(without_policy.iter().any(|entry| entry.id == "core_banner"));
    }

    #[test]
    fn duplicate_page_registration_is_rejected_without_replacing_owner() {
        use super::{StorefrontPageRegistration, register_page};
        let page = StorefrontPageRegistration {
            module_slug: "registry-duplicate-test",
            route_segment: "registry-duplicate-test",
            title: "Original",
            full_width: false,
            render: || ().into_any(),
        };
        register_page(page.clone());
        let mut duplicate = page;
        duplicate.module_slug = "different-owner";
        assert!(std::panic::catch_unwind(|| register_page(duplicate)).is_err());
        let enabled = std::collections::HashSet::from(["registry-duplicate-test".to_string()]);
        let result = super::page_for_route_segment("registry-duplicate-test", Some(&enabled));
        assert!(matches!(
            result, super::StorefrontPageLookup::Found(page) if page.module_slug == "registry-duplicate-test"
        ));
    }

    #[test]
    fn duplicate_component_registration_preserves_original_owner() {
        use super::{
            StorefrontComponentRegistration, StorefrontSlot, components_for_slot,
            register_component,
        };
        let component = StorefrontComponentRegistration {
            id: "registry-duplicate-component-test",
            module_slug: Some("registry-original-owner"),
            slot: StorefrontSlot::HeaderActions,
            order: 10,
            render: || ().into_any(),
        };
        register_component(component.clone());
        let mut duplicate = component;
        duplicate.module_slug = Some("registry-other-owner");
        assert!(std::panic::catch_unwind(|| register_component(duplicate)).is_err());
        let enabled = std::collections::HashSet::from([
            "registry-original-owner".to_string(),
            "registry-other-owner".to_string(),
        ]);
        let registered = components_for_slot(StorefrontSlot::HeaderActions, Some(&enabled));
        let matching = registered
            .iter()
            .filter(|entry| entry.id == "registry-duplicate-component-test")
            .collect::<Vec<_>>();
        assert_eq!(matching.len(), 1);
        assert_eq!(matching[0].module_slug, Some("registry-original-owner"));
    }
}
