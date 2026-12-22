//! Module-aware permission availability.
//!
//! Modules own slices of the permission vocabulary; roles are tenant records
//! that mix grants across modules. When a module is disabled for a tenant,
//! its grants do not disappear from role records — they become *dormant*:
//! excluded from effective authorization, preserved for re-enablement, and
//! surfaced to operators so the state is visible instead of surprising.
//!
//! A resource with no known module owner is platform-core. An undeclared
//! action of a module-owned resource must not escape that resource's policy,
//! and a manage wildcard must not cover an action owned by a disabled module.

use std::collections::{BTreeMap, BTreeSet};

use rustok_api::{Permission, Resource};

/// Availability of a single permission for a tenant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModulePermissionStatus {
    /// No owning module is registered: platform-core permission, always on.
    Core,
    /// Owned by a module that is enabled for the tenant.
    Enabled(String),
    /// Owned by a module that is disabled (or absent) for the tenant.
    Disabled(String),
}

impl ModulePermissionStatus {
    pub fn is_active(&self) -> bool {
        !matches!(self, ModulePermissionStatus::Disabled(_))
    }

    /// Stable wire label used by the GraphQL control plane.
    pub fn as_str(&self) -> &'static str {
        match self {
            ModulePermissionStatus::Core => "core",
            ModulePermissionStatus::Enabled(_) => "enabled",
            ModulePermissionStatus::Disabled(_) => "disabled",
        }
    }

    pub fn module_slug(&self) -> Option<&str> {
        match self {
            ModulePermissionStatus::Core => None,
            ModulePermissionStatus::Enabled(slug) | ModulePermissionStatus::Disabled(slug) => {
                Some(slug)
            }
        }
    }
}

/// Snapshot of permission ownership and tenant module enablement.
///
/// `ownership` maps a canonical permission string (`"resource:action"`) to
/// the slug of the module that declares it. When several modules declare the
/// same permission, the host's canonical first registration wins. A concrete
/// declared action uses that owner. For an undeclared action or a manage
/// wildcard, a disabled owner of any declared action on the same resource
/// blocks the grant. This deliberately retains a conservative set of grants:
/// a wildcard is never partially active in a plain permission snapshot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PermissionAvailability {
    ownership: BTreeMap<String, String>,
    enabled_modules: BTreeSet<String>,
    fail_closed: bool,
}

impl PermissionAvailability {
    pub fn new(ownership: BTreeMap<String, String>, enabled_modules: BTreeSet<String>) -> Self {
        Self {
            ownership,
            enabled_modules,
            fail_closed: false,
        }
    }

    /// Complete the composed registry's ownership with the legacy typed
    /// vocabulary. Persisted built-in roles cover the full vocabulary even
    /// when an optional owner is not linked into this binary. An absent
    /// declaration is therefore not evidence of platform-core authority.
    ///
    /// Registered resource declarations take precedence, except for the
    /// Blog/Forum domain resources that Content consumes for orchestration.
    /// Content cannot turn an absent domain into an active one.
    pub fn complete_composed_ownership(
        mut ownership: BTreeMap<String, String>,
    ) -> BTreeMap<String, String> {
        // Content also declares concrete moderation actions outside the
        // named static constants, so bind those existing keys too.
        for (key, registered) in &mut ownership {
            if registered == "content"
                && let Ok(permission) = key.parse::<Permission>()
                && matches!(
                    permission.resource,
                    Resource::BlogPosts | Resource::ForumTopics
                )
                && let Some(owner) = legacy_resource_owner(permission.resource)
            {
                *registered = owner.to_owned();
            }
        }
        let declared_resources: std::collections::HashSet<_> = ownership
            .keys()
            .filter_map(|key| key.parse::<Permission>().ok())
            .map(|permission| permission.resource)
            .collect();
        for permission in Permission::CATALOG {
            let resource = permission.resource;
            let Some(owner) = legacy_resource_owner(resource) else {
                continue;
            };
            let domain_resource = matches!(resource, Resource::BlogPosts | Resource::ForumTopics);
            if domain_resource {
                // These two domains are consumed by Content; the concrete
                // domain owner is necessary even if Content is active.
                let key = permission.to_string();
                if ownership
                    .get(&key)
                    .is_none_or(|registered| registered == "content")
                {
                    ownership.insert(key, owner.to_owned());
                }
            } else if !declared_resources.contains(&resource) {
                ownership
                    .entry(permission.to_string())
                    .or_insert_with(|| owner.to_owned());
            }
        }
        ownership
    }

    /// Snapshot used when permission ownership itself cannot be trusted.
    /// Unlike an empty ownership map (which means all permissions are core),
    /// this denies every permission until the registry can be resolved again.
    pub fn all_disabled() -> Self {
        Self {
            ownership: BTreeMap::new(),
            enabled_modules: BTreeSet::new(),
            fail_closed: true,
        }
    }

    /// Unlike static permission fallbacks, an undeclared module is not enabled.
    pub fn is_module_enabled(&self, slug: &str) -> bool {
        !self.fail_closed && self.enabled_modules.contains(slug)
    }

    pub fn module_slug_for(&self, permission: &str) -> Option<&str> {
        let exact = self.ownership.get(permission).map(String::as_str);
        let Some((resource, action)) = permission.rsplit_once(':') else {
            return exact;
        };
        // Exact concrete actions keep their canonical owner. A wildcard
        // covers every action, including actions omitted from the catalog.
        if action != "manage" && exact.is_some() {
            return exact;
        }

        // Restrict the scan to this exact resource, not its descendants.
        // For example, ai:providers is independent of ai:providers:tokens.
        let prefix = format!("{resource}:");
        let mut fallback = exact;
        for (key, owner) in self.ownership.range(prefix.clone()..) {
            let Some(suffix) = key.strip_prefix(&prefix) else {
                break;
            };
            if suffix.contains(':') {
                continue;
            }
            if !self.enabled_modules.contains(owner) {
                return Some(owner.as_str());
            }
            if fallback.is_none() {
                fallback = Some(owner.as_str());
            }
        }
        fallback
    }

    pub fn status(&self, permission: &str) -> ModulePermissionStatus {
        if self.fail_closed {
            return ModulePermissionStatus::Disabled("unavailable".to_string());
        }
        match self.module_slug_for(permission) {
            None => ModulePermissionStatus::Core,
            Some(slug) if self.enabled_modules.contains(slug) => {
                ModulePermissionStatus::Enabled(slug.to_owned())
            }
            Some(slug) => ModulePermissionStatus::Disabled(slug.to_owned()),
        }
    }

    pub fn is_active(&self, permission: &Permission) -> bool {
        self.status(&permission.to_string()).is_active()
    }

    /// Split grants into (active, dormant) preserving input order.
    pub fn partition_active(&self, grants: &[Permission]) -> (Vec<Permission>, Vec<Permission>) {
        let mut active = Vec::new();
        let mut dormant = Vec::new();
        for grant in grants {
            if self.is_active(grant) {
                active.push(*grant);
            } else {
                dormant.push(*grant);
            }
        }
        (active, dormant)
    }

    /// Keep only grants that are effective right now.
    pub fn active_permissions(&self, grants: &[Permission]) -> Vec<Permission> {
        self.partition_active(grants).0
    }

    /// The subset of `grants` owned by disabled modules.
    pub fn dormant_permissions(&self, grants: &[Permission]) -> Vec<Permission> {
        self.partition_active(grants).1
    }
}

// Compatibility ownership of the built-in permission vocabulary, not a
// permission declaration for independently supplied modules. Only used to
// classify grants whose resource is absent from the composed registry.
fn legacy_resource_owner(resource: Resource) -> Option<&'static str> {
    use Resource::*;
    Some(match resource {
        Users => "auth",
        Tenants | Modules => "tenant",
        Settings | Logs => "rbac",
        FlexSchemas | FlexEntries => "flex",
        Products => "product",
        Orders => "order",
        Customers => "customer",
        Profiles => "profiles",
        Groups => "groups",
        Regions => "region",
        Payments => "payment",
        Fulfillments => "fulfillment",
        Inventory => "inventory",
        Accounting => "accounting",
        Discounts => "pricing",
        MarketplaceSellers => "marketplace_seller",
        MarketplaceListings => "marketplace_listing",
        Pages => "pages",
        Forms => "forms",
        Navigation => "navigation",
        Media => "media",
        Seo => "seo",
        Comments => "comments",
        BlogPosts | BlogCategories | Tags => "blog",
        ForumCategories | ForumTopics | ForumReplies => "forum",
        Taxonomy => "taxonomy",
        ModerationCases => "moderation",
        Scripts => "alloy",
        AiProviders | AiTaskProfiles | AiSessions | AiRuns | AiApprovals | AiRouter
        | AiTextTasks | AiImageTasks | AiCodeTasks | AiAlloyTasks | AiMultimodalTasks => "ai",
        Workflows | WorkflowExecutions => "workflow",
        Translations | TranslationMemory | TranslationGlossaries => "translation",
        Conversations | Messages => "messenger",
        Newsletter => "newsletter",
        DigitalKeys | DigitalKeySecrets => "digital_key",
        // Legacy host vocabulary and generic scaffold resources have no
        // fixed module owner. A selected module can declare their ownership.
        Categories | Posts | Nodes | Analytics | Webhooks | Mcp => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn availability() -> PermissionAvailability {
        PermissionAvailability::new(
            BTreeMap::from([
                ("posts:read".to_string(), "blog".to_string()),
                ("posts:manage".to_string(), "blog".to_string()),
                ("ai:providers:manage".to_string(), "ai".to_string()),
            ]),
            BTreeSet::from(["blog".to_string()]),
        )
    }

    #[test]
    fn unavailable_ownership_snapshot_disables_every_permission() {
        let snapshot = PermissionAvailability::all_disabled();
        assert!(!snapshot.is_active(&Permission::USERS_MANAGE));
        assert!(!snapshot.is_active(&Permission::AI_PROVIDERS_MANAGE));
        assert_eq!(
            snapshot.status("unregistered:permission"),
            ModulePermissionStatus::Disabled("unavailable".to_string())
        );
    }

    #[test]
    fn composed_registry_keeps_absent_domain_grants_dormant() {
        let ownership = PermissionAvailability::complete_composed_ownership(BTreeMap::from([
            ("blog_posts:read".into(), "content".into()),
            ("blog_posts:moderate".into(), "content".into()),
            ("forum_topics:moderate".into(), "content".into()),
            ("posts:read".into(), "generated-owner".into()),
            ("customers:read".into(), "customer".into()),
        ]));
        let active = PermissionAvailability::new(
            ownership.clone(),
            BTreeSet::from(["content".into(), "generated-owner".into(), "auth".into()]),
        );
        for permission in [
            Permission::BLOG_POSTS_MANAGE,
            Permission::BLOG_POSTS_READ,
            Permission::FORUM_TOPICS_MANAGE,
            Permission::FORUM_TOPICS_MODERATE,
            Permission::BLOG_CATEGORIES_MANAGE,
            Permission::CUSTOMERS_MANAGE,
            Permission::ACCOUNTING_MANAGE,
            Permission::AI_PROVIDERS_MANAGE,
        ] {
            assert!(!active.is_active(&permission), "{permission}");
        }
        assert!(!active.status("blog_posts:moderate").is_active());
        assert!(active.is_active(&Permission::POSTS_MANAGE));
        assert!(active.is_active(&Permission::USERS_READ));
        assert!(active.is_active(&Permission::ANALYTICS_READ));
        assert_eq!(active.module_slug_for("blog_posts:manage"), Some("blog"));
        assert_eq!(
            active.module_slug_for("forum_topics:moderate"),
            Some("forum")
        );

        let enabled = PermissionAvailability::new(
            ownership,
            BTreeSet::from(["content".into(), "blog".into(), "forum".into()]),
        );
        assert!(enabled.is_active(&Permission::BLOG_POSTS_MANAGE));
        assert!(enabled.is_active(&Permission::FORUM_TOPICS_MODERATE));
    }

    #[test]
    fn unknown_permissions_are_core_and_active() {
        let snapshot = availability();
        assert_eq!(
            snapshot.status("users:manage"),
            ModulePermissionStatus::Core
        );
        assert!(snapshot.is_active(&Permission::USERS_MANAGE));
    }

    #[test]
    fn disabled_module_permissions_are_dormant() {
        let snapshot = availability();
        assert_eq!(
            snapshot.status("ai:providers:manage"),
            ModulePermissionStatus::Disabled("ai".to_string())
        );
        assert!(!snapshot.is_active(&Permission::AI_PROVIDERS_MANAGE));
        assert_eq!(
            snapshot.status("posts:read"),
            ModulePermissionStatus::Enabled("blog".to_string())
        );
    }

    #[test]
    fn undeclared_manage_and_concrete_actions_inherit_resource_availability() {
        let ownership = BTreeMap::from([
            ("messages:read".to_owned(), "messenger".to_owned()),
            ("messages:create".to_owned(), "messenger".to_owned()),
        ]);
        let grants = [Permission::MESSAGES_MANAGE, Permission::USERS_READ];
        let disabled = PermissionAvailability::new(ownership.clone(), BTreeSet::new());
        assert_eq!(
            disabled.status("messages:manage"),
            ModulePermissionStatus::Disabled("messenger".to_owned())
        );
        assert!(!disabled.status("messages:update").is_active());
        let active = disabled.active_permissions(&grants);
        assert_eq!(active, vec![Permission::USERS_READ]);
        assert!(!rustok_api::has_effective_permission(
            &active,
            &Permission::MESSAGES_READ
        ));
        let enabled =
            PermissionAvailability::new(ownership, BTreeSet::from(["messenger".to_owned()]));
        assert_eq!(enabled.active_permissions(&grants), grants.to_vec());
        assert!(enabled.status("messages:update").is_active());
    }

    #[test]
    fn manage_cannot_cover_disabled_action_of_shared_resource() {
        let snapshot = PermissionAvailability::new(
            BTreeMap::from([
                ("posts:manage".to_owned(), "editor".to_owned()),
                ("posts:read".to_owned(), "editor".to_owned()),
                ("posts:publish".to_owned(), "publisher".to_owned()),
            ]),
            BTreeSet::from(["editor".to_owned()]),
        );
        assert_eq!(snapshot.module_slug_for("posts:manage"), Some("publisher"));
        assert!(!snapshot.is_active(&Permission::POSTS_MANAGE));
        assert!(snapshot.is_active(&Permission::POSTS_READ));
        let active =
            snapshot.active_permissions(&[Permission::POSTS_MANAGE, Permission::POSTS_READ]);
        assert_eq!(active, vec![Permission::POSTS_READ]);
        assert!(!rustok_api::has_effective_permission(
            &active,
            &Permission::new(rustok_api::Resource::Posts, rustok_api::Action::Publish),
        ));
        assert!(!snapshot.status("posts:export").is_active());
    }

    #[test]
    fn resource_fallback_does_not_match_nested_or_similarly_named_resources() {
        let snapshot = PermissionAvailability::new(
            BTreeMap::from([
                ("ai:providers:manage".to_owned(), "ai".to_owned()),
                ("posts_extra:read".to_owned(), "other".to_owned()),
                ("posts:subresource:read".to_owned(), "other".to_owned()),
            ]),
            BTreeSet::new(),
        );
        assert_eq!(
            snapshot.status("posts:manage"),
            ModulePermissionStatus::Core
        );
        assert_eq!(
            snapshot.status("ai:providers:read"),
            ModulePermissionStatus::Disabled("ai".to_owned())
        );
        assert_eq!(snapshot.status("ai:manage"), ModulePermissionStatus::Core);
    }

    #[test]
    fn partition_keeps_manage_wildcard_with_its_module() {
        let snapshot = availability();
        let (active, dormant) = snapshot.partition_active(&[
            Permission::POSTS_READ,
            Permission::AI_PROVIDERS_MANAGE,
            Permission::USERS_READ,
        ]);
        assert_eq!(active, vec![Permission::POSTS_READ, Permission::USERS_READ]);
        assert_eq!(dormant, vec![Permission::AI_PROVIDERS_MANAGE]);
    }
}
