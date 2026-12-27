mod core;
mod generated_ui_codegen {
    include!(concat!(env!("OUT_DIR"), "/module_registry_codegen.rs"));
}
mod registry;
mod search_composition;

use std::sync::OnceLock;

pub use generated_ui_codegen::core_module_slugs;
pub use generated_ui_codegen::module_navigation_entries;
pub use generated_ui_codegen::module_navigation_label;
pub use generated_ui_codegen::module_shell_links;
pub use registry::{
    AdminChildPageRegistration, AdminComponentRegistration, AdminDocumentRegistration,
    AdminPageLookup, AdminPageRegistration, AdminSlot, components_for_slot,
    lookup_page_for_route_segment, page_for_route_segment, register_component, register_page,
};
pub use search_composition::SearchAdminComposition;

#[derive(Clone, Copy)]
pub struct GeneratedModuleNavigationEntry {
    pub module_slug: &'static str,
    pub route_segment: &'static str,
    pub nav_label: &'static str,
    pub nav_group: &'static str,
    pub nav_order: usize,
    pub nav_permissions_any: Option<&'static [&'static str]>,
    pub has_settings: bool,
    pub child_pages: &'static [AdminChildPageRegistration],
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ShellLinkSection {
    Management,
    Account,
}

pub struct ModuleShellLink {
    pub module_slug: &'static str,
    pub section: ShellLinkSection,
    pub href: &'static str,
    pub icon: &'static str,
    pub label: &'static str,
    pub label_key: &'static str,
    pub detail_label_key: Option<&'static str>,
    pub nav_permissions_any: Option<&'static [&'static str]>,
    pub translate: fn(Option<&str>, &str, &str) -> String,
}

static INIT: OnceLock<()> = OnceLock::new();

pub fn init_modules() {
    INIT.get_or_init(|| {
        core::register_components();
        generated_ui_codegen::register_generated_components();
    });
}

#[cfg(test)]
mod backup_registry_tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn backup_is_mounted_in_core_and_uses_owner_localization() {
        assert!(core_module_slugs().contains(&"backup"));
        let enabled = HashSet::from(["backup".to_owned()]);
        assert!(
            matches!(lookup_page_for_route_segment("backup", Some(&enabled)), AdminPageLookup::Found(page) if page.module_slug == "backup")
        );
        assert!(
            module_navigation_entries()
                .iter()
                .any(|entry| entry.module_slug == "backup" && entry.route_segment == "backup")
        );
        assert_eq!(
            module_navigation_label("backup", "", "ru", "Backup"),
            "Резервные копии"
        );
    }
}
