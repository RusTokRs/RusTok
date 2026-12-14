use std::collections::HashSet;

use rustok_api::{Permission, has_any_effective_permission};

use crate::app::modules::{
    GeneratedModuleNavigationEntry, ModuleShellLink, ShellLinkSection, module_navigation_label,
    module_shell_links,
};
pub(super) use rustok_ui_core::navigation::{
    UiChildPageEntry, UiNavChild as NavChild, UiNavGroup as ModuleNavGroup, UiNavigationEntry,
    build_ui_nav_groups, ui_href_is_active, ui_module_group_icon,
};

pub(super) fn build_module_nav_groups(
    entries: &[GeneratedModuleNavigationEntry],
    enabled_modules: &HashSet<String>,
    audience: &ModuleNavAudience,
    locale: &str,
    overview_label: &str,
    settings_label: &str,
) -> Vec<ModuleNavGroup> {
    let ffa_entries: Vec<UiNavigationEntry> = entries
        .iter()
        .filter(|entry| audience.can_see(entry.nav_permissions_any))
        .map(|entry| UiNavigationEntry {
            module_slug: entry.module_slug.to_string(),
            route_segment: entry.route_segment.to_string(),
            nav_label: {
                let label = module_navigation_label(entry.module_slug, "", locale, entry.nav_label);
                if label == entry.nav_label {
                    let key = format!("app.nav.module.{}", entry.module_slug.replace('_', "-"));
                    crate::i18n::t(Some(locale), &key, entry.nav_label)
                } else {
                    label
                }
            },
            nav_group: entry.nav_group,
            nav_order: entry.nav_order,
            has_settings: entry.has_settings,
            child_pages: entry
                .child_pages
                .iter()
                .map(|child| UiChildPageEntry {
                    subpath: child.subpath,
                    nav_label: module_navigation_label(
                        entry.module_slug,
                        child.subpath,
                        locale,
                        child.nav_label,
                    ),
                })
                .collect(),
        })
        .collect();

    build_ui_nav_groups(
        &ffa_entries,
        enabled_modules,
        overview_label,
        settings_label,
    )
}

/// Sidebar visibility is a UX hint. The route/owner still enforces authority.
pub(super) struct ModuleNavAudience {
    admin: bool,
    permissions: Vec<Permission>,
}

impl ModuleNavAudience {
    pub(super) fn new(role: &str, permission_keys: &[String]) -> Self {
        Self {
            admin: role.eq_ignore_ascii_case("admin") || role.eq_ignore_ascii_case("super_admin"),
            permissions: permission_keys
                .iter()
                .filter_map(|key| key.parse().ok())
                .collect(),
        }
    }

    pub(super) fn is_admin(&self) -> bool {
        self.admin
    }

    fn can_see(&self, required_keys: Option<&[&str]>) -> bool {
        let Some(required_keys) = required_keys else {
            return self.admin;
        };
        let Ok(required) = required_keys
            .iter()
            .map(|key| key.parse::<Permission>())
            .collect::<Result<Vec<_>, _>>()
        else {
            return false;
        };
        has_any_effective_permission(&self.permissions, &required)
    }
}

pub(super) fn visible_shell_links<'a>(
    enabled: &'a HashSet<String>,
    audience: &'a ModuleNavAudience,
    authenticated: bool,
) -> impl Iterator<Item = &'static ModuleShellLink> + 'a {
    module_shell_links().iter().filter(move |link| {
        enabled.contains(link.module_slug)
            && authenticated
            && match link.nav_permissions_any {
                Some(keys) => audience.can_see(Some(keys)),
                None => link.section == ShellLinkSection::Account || audience.is_admin(),
            }
    })
}

pub(super) fn href_is_active(path: &str, module_query: Option<&str>, href: &str) -> bool {
    ui_href_is_active(path, module_query, href)
}

#[cfg(test)]
pub(super) fn module_group_order(group: &str) -> usize {
    rustok_ui_core::navigation::ui_module_group_order(group)
}

pub(super) fn module_group_icon(group: &str) -> &'static str {
    ui_module_group_icon(group)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use crate::app::modules::{AdminChildPageRegistration, GeneratedModuleNavigationEntry};

    use super::{build_module_nav_groups, href_is_active, module_group_icon};

    #[test]
    fn module_navigation_uses_declared_effective_permissions_not_role_names() {
        let access = Some(&["settings:read", "users:read"][..]);
        for key in [
            "users:read",
            "settings:read",
            "users:manage",
            "settings:manage",
        ] {
            let manager = super::ModuleNavAudience::new("manager", &[key.to_owned()]);
            assert!(manager.can_see(access));
            assert!(!manager.can_see(None));
        }

        let admin = super::ModuleNavAudience::new("ADMIN", &["posts:manage".into()]);
        assert!(admin.can_see(None));
        assert!(!admin.can_see(access));
        assert!(!admin.can_see(Some(&[])));
        assert!(!admin.can_see(Some(&["posts:manage", "invalid"])));
    }

    #[test]
    fn auth_shell_links_follow_enabled_and_visible_audience() {
        let enabled = HashSet::from(["auth".to_owned()]);
        let admin = super::ModuleNavAudience::new("admin", &[]);
        let custom = super::ModuleNavAudience::new("customer", &["users:create".into()]);
        let reader = super::ModuleNavAudience::new("custom", &["users:list".into()]);
        let manager = super::ModuleNavAudience::new("manager", &["users:manage".into()]);
        let paths = |modules: &HashSet<String>, audience, authenticated| {
            super::visible_shell_links(modules, audience, authenticated)
                .map(|link| link.href)
                .collect::<Vec<_>>()
        };

        assert!(paths(&HashSet::new(), &admin, true).is_empty());
        assert!(paths(&enabled, &custom, false).is_empty());
        assert_eq!(
            paths(&enabled, &admin, true),
            ["/apps", "/profile", "/security"]
        );
        for audience in [&custom, &reader, &manager] {
            assert_eq!(
                paths(&enabled, audience, true),
                ["/users", "/profile", "/security"]
            );
        }
        let users = super::visible_shell_links(&enabled, &custom, true)
            .find(|link| link.href == "/users")
            .expect("owner declared Users");
        assert_eq!(
            (users.translate)(Some("ru"), users.label_key, users.label),
            "Пользователи"
        );
        assert_eq!(users.detail_label_key, Some("users.detail.title"));
    }

    #[test]
    fn brand_navigation_and_direct_route_follow_the_same_owner_policy() {
        use crate::app::modules::{
            AdminPageLookup, lookup_page_for_route_segment, module_navigation_entries,
        };

        let audience = super::ModuleNavAudience::new("admin", &[]);
        let mut enabled = HashSet::from(["product".to_owned(), "brand".to_owned()]);
        for brand_enabled in [true, false, true] {
            if brand_enabled {
                enabled.insert("brand".to_owned());
            } else {
                enabled.remove("brand");
            }

            let groups = build_module_nav_groups(
                module_navigation_entries(),
                &enabled,
                &audience,
                "en",
                "Overview",
                "Settings",
            );
            let has_link = groups
                .iter()
                .flat_map(|group| &group.items)
                .flat_map(|item| &item.children)
                .any(|link| link.href == "/modules/brands");
            assert_eq!(has_link, brand_enabled);

            let page = lookup_page_for_route_segment("brands", Some(&enabled));
            match (brand_enabled, page) {
                (true, AdminPageLookup::Found(page)) | (false, AdminPageLookup::Disabled(page)) => {
                    assert_eq!(page.module_slug, "brand");
                }
                _ => panic!("unexpected Brand route decision for enabled={brand_enabled}"),
            }
        }
    }

    #[test]
    fn active_href_policy_handles_dashboard_modules_and_nested_routes() {
        assert!(href_is_active("/", None, "/dashboard"));
        assert!(href_is_active("/dashboard", None, "/dashboard"));
        assert!(href_is_active("/modules", None, "/modules"));
        assert!(!href_is_active("/modules", Some("blog"), "/modules"));
        assert!(href_is_active(
            "/modules",
            Some("blog"),
            "/modules?module_slug=blog",
        ));
        assert!(href_is_active("/modules/blog/posts", None, "/modules/blog",));
        assert!(!href_is_active("/modules/blogger", None, "/modules/blog"));
    }

    #[test]
    fn custom_module_navigation_tracks_policy_by_slug_not_route() {
        let entries = [GeneratedModuleNavigationEntry {
            module_slug: "sample_scaffold",
            route_segment: "sample-scaffold",
            nav_label: "Sample Scaffold",
            nav_group: "Other",
            nav_order: 10,
            nav_permissions_any: None,
            has_settings: false,
            child_pages: &[],
        }];
        let mut enabled = HashSet::from(["sample-scaffold".to_owned()]);
        let groups = |enabled: &HashSet<String>| {
            build_module_nav_groups(
                &entries,
                enabled,
                &super::ModuleNavAudience::new("admin", &[]),
                "en",
                "Overview",
                "Settings",
            )
        };

        assert!(groups(&enabled).is_empty());
        enabled.insert("sample_scaffold".to_owned());
        let visible = groups(&enabled);
        assert_eq!(
            visible[0].items[0].children[0].href,
            "/modules/sample-scaffold"
        );
        enabled.remove("sample_scaffold");
        assert!(groups(&enabled).is_empty());
    }

    #[test]
    fn real_owner_manifests_generate_the_right_navigation() {
        let entries = crate::app::modules::module_navigation_entries();
        let show = |enabled: &HashSet<String>, role, permissions: &[String]| {
            let groups = build_module_nav_groups(
                entries,
                enabled,
                &super::ModuleNavAudience::new(role, permissions),
                "en",
                "Overview",
                "Settings",
            );
            groups
                .into_iter()
                .flat_map(|group| group.items)
                .flat_map(|item| item.children)
                .map(|child| child.href)
                .collect::<Vec<_>>()
        };
        let enabled = HashSet::from(["email".into(), "events".into(), "rbac".into()]);
        let rbac_permission = ["users:read".into()];
        assert_eq!(
            show(&enabled, "manager", &rbac_permission),
            ["/modules/rbac"]
        );
        assert!(show(&HashSet::new(), "manager", &rbac_permission).is_empty());
        let admin = show(&enabled, "admin", &[]);
        assert!(admin.iter().any(|link| link == "/modules/email"));
        assert!(admin.iter().any(|link| link == "/modules/events/connector"));
        assert!(!admin.iter().any(|link| link == "/modules/iggy-connector"));
        assert!(!admin.iter().any(|link| link == "/modules/rbac"));
    }

    #[test]
    fn module_nav_groups_filter_sort_and_append_settings_link() {
        static BLOG_CHILDREN: &[AdminChildPageRegistration] = &[AdminChildPageRegistration {
            subpath: "posts",
            title: "Posts",
            nav_label: "Posts",
        }];
        static ENTRIES: &[GeneratedModuleNavigationEntry] = &[
            GeneratedModuleNavigationEntry {
                module_slug: "pricing",
                route_segment: "pricing",
                nav_label: "Pricing",
                nav_group: "Commerce",
                nav_order: 20,
                nav_permissions_any: None,
                has_settings: false,
                child_pages: &[],
            },
            GeneratedModuleNavigationEntry {
                module_slug: "blog",
                route_segment: "blog",
                nav_label: "Blog",
                nav_group: "Content",
                nav_order: 10,
                nav_permissions_any: None,
                has_settings: true,
                child_pages: BLOG_CHILDREN,
            },
            GeneratedModuleNavigationEntry {
                module_slug: "workflow",
                route_segment: "workflow",
                nav_label: "Workflow",
                nav_group: "Automation",
                nav_order: 30,
                nav_permissions_any: None,
                has_settings: false,
                child_pages: &[],
            },
        ];

        let enabled = HashSet::from(["pricing".to_string(), "blog".to_string()]);
        let groups = build_module_nav_groups(
            ENTRIES,
            &enabled,
            &super::ModuleNavAudience::new("admin", &[]),
            "en",
            "Overview",
            "Settings",
        );

        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].key, "Content");
        assert_eq!(groups[0].items[0].label, "Blog");
        assert_eq!(
            groups[0].items[0]
                .children
                .iter()
                .map(|child| child.href.as_str())
                .collect::<Vec<_>>(),
            vec![
                "/modules/blog",
                "/modules/blog/posts",
                "/modules?module_slug=blog",
            ],
        );
        assert_eq!(groups[1].key, "Commerce");
        assert_eq!(module_group_icon(groups[1].key), "commerce");
        assert_eq!(super::module_group_order(groups[0].key), 10);
        let first_item = &groups[0].items[0];
        assert_eq!(first_item.label, "Blog");
    }
}
