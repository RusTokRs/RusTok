use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;
use thiserror::Error;

#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("unknown resource: {0}")]
pub struct ResourceParseError(pub String);

#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("unknown action: {0}")]
pub struct ActionParseError(pub String);

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum PermissionParseError {
    #[error("missing action separator ':' in permission string")]
    MissingAction,
    #[error("unknown resource: {0}")]
    UnknownResource(String),
    #[error("unknown action: {0}")]
    UnknownAction(String),
}

impl From<ResourceParseError> for PermissionParseError {
    fn from(err: ResourceParseError) -> Self {
        Self::UnknownResource(err.0)
    }
}

impl From<ActionParseError> for PermissionParseError {
    fn from(err: ActionParseError) -> Self {
        Self::UnknownAction(err.0)
    }
}

/// Platform resources.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Resource {
    Users,
    Tenants,
    Modules,
    Settings,
    FlexSchemas,
    FlexEntries,
    Products,
    Categories,
    Orders,
    Customers,
    Profiles,
    Groups,
    Regions,
    Payments,
    Fulfillments,
    Inventory,
    Accounting,
    Discounts,
    MarketplaceSellers,
    MarketplaceListings,
    Posts,
    Pages,
    Forms,
    Navigation,
    Nodes,
    Media,
    Seo,
    Comments,
    Tags,
    Taxonomy,
    Analytics,
    Logs,
    Webhooks,
    BlogPosts,
    BlogCategories,
    ForumCategories,
    ForumTopics,
    ForumReplies,
    ModerationCases,
    Scripts,
    Mcp,
    AiProviders,
    AiTaskProfiles,
    AiSessions,
    AiRuns,
    AiApprovals,
    AiRouter,
    AiTextTasks,
    AiImageTasks,
    AiCodeTasks,
    AiAlloyTasks,
    AiMultimodalTasks,
    Workflows,
    WorkflowExecutions,
    Translations,
    TranslationMemory,
    TranslationGlossaries,
    Conversations,
    Messages,
    Newsletter,
    DigitalKeys,
    DigitalKeySecrets,
}

impl fmt::Display for Resource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let value = match self {
            Self::Users => "users",
            Self::Tenants => "tenants",
            Self::Modules => "modules",
            Self::Settings => "settings",
            Self::FlexSchemas => "flex_schemas",
            Self::FlexEntries => "flex_entries",
            Self::Products => "products",
            Self::Categories => "categories",
            Self::Orders => "orders",
            Self::Customers => "customers",
            Self::Profiles => "profiles",
            Self::Groups => "groups",
            Self::Regions => "regions",
            Self::Payments => "payments",
            Self::Fulfillments => "fulfillments",
            Self::Inventory => "inventory",
            Self::Accounting => "accounting",
            Self::Discounts => "discounts",
            Self::MarketplaceSellers => "marketplace_sellers",
            Self::MarketplaceListings => "marketplace_listings",
            Self::Posts => "posts",
            Self::Pages => "pages",
            Self::Forms => "forms",
            Self::Navigation => "navigation",
            Self::Nodes => "nodes",
            Self::Media => "media",
            Self::Seo => "seo",
            Self::Comments => "comments",
            Self::Tags => "tags",
            Self::Taxonomy => "taxonomy",
            Self::Analytics => "analytics",
            Self::Logs => "logs",
            Self::Webhooks => "webhooks",
            Self::BlogPosts => "blog_posts",
            Self::BlogCategories => "blog_categories",
            Self::ForumCategories => "forum_categories",
            Self::ForumTopics => "forum_topics",
            Self::ForumReplies => "forum_replies",
            Self::ModerationCases => "moderation_cases",
            Self::Scripts => "scripts",
            Self::Mcp => "mcp",
            Self::AiProviders => "ai:providers",
            Self::AiTaskProfiles => "ai:task_profiles",
            Self::AiSessions => "ai:sessions",
            Self::AiRuns => "ai:runs",
            Self::AiApprovals => "ai:approvals",
            Self::AiRouter => "ai:router",
            Self::AiTextTasks => "ai:tasks:text",
            Self::AiImageTasks => "ai:tasks:image",
            Self::AiCodeTasks => "ai:tasks:code",
            Self::AiAlloyTasks => "ai:tasks:alloy",
            Self::AiMultimodalTasks => "ai:tasks:multimodal",
            Self::Workflows => "workflows",
            Self::WorkflowExecutions => "workflow_executions",
            Self::Translations => "translations",
            Self::TranslationMemory => "translation_memory",
            Self::TranslationGlossaries => "translation_glossaries",
            Self::Conversations => "conversations",
            Self::Messages => "messages",
            Self::Newsletter => "newsletter",
            Self::DigitalKeys => "digital_keys",
            Self::DigitalKeySecrets => "digital_key_secrets",
        };
        write!(f, "{value}")
    }
}

impl FromStr for Resource {
    type Err = ResourceParseError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim() {
            "users" => Ok(Self::Users),
            "tenants" => Ok(Self::Tenants),
            "modules" => Ok(Self::Modules),
            "settings" => Ok(Self::Settings),
            "flex_schemas" => Ok(Self::FlexSchemas),
            "flex_entries" => Ok(Self::FlexEntries),
            "products" => Ok(Self::Products),
            "categories" => Ok(Self::Categories),
            "orders" => Ok(Self::Orders),
            "customers" => Ok(Self::Customers),
            "profiles" => Ok(Self::Profiles),
            "groups" => Ok(Self::Groups),
            "regions" => Ok(Self::Regions),
            "payments" => Ok(Self::Payments),
            "fulfillments" => Ok(Self::Fulfillments),
            "inventory" => Ok(Self::Inventory),
            "accounting" => Ok(Self::Accounting),
            "discounts" => Ok(Self::Discounts),
            "marketplace_sellers" => Ok(Self::MarketplaceSellers),
            "marketplace_listings" => Ok(Self::MarketplaceListings),
            "posts" => Ok(Self::Posts),
            "pages" => Ok(Self::Pages),
            "forms" => Ok(Self::Forms),
            "navigation" => Ok(Self::Navigation),
            "nodes" => Ok(Self::Nodes),
            "media" => Ok(Self::Media),
            "seo" => Ok(Self::Seo),
            "comments" => Ok(Self::Comments),
            "tags" => Ok(Self::Tags),
            "taxonomy" => Ok(Self::Taxonomy),
            "analytics" => Ok(Self::Analytics),
            "logs" => Ok(Self::Logs),
            "webhooks" => Ok(Self::Webhooks),
            "blog_posts" => Ok(Self::BlogPosts),
            "blog_categories" => Ok(Self::BlogCategories),
            "forum_categories" => Ok(Self::ForumCategories),
            "forum_topics" => Ok(Self::ForumTopics),
            "forum_replies" => Ok(Self::ForumReplies),
            "moderation_cases" => Ok(Self::ModerationCases),
            "scripts" => Ok(Self::Scripts),
            "mcp" => Ok(Self::Mcp),
            "ai:providers" => Ok(Self::AiProviders),
            "ai:task_profiles" => Ok(Self::AiTaskProfiles),
            "ai:sessions" => Ok(Self::AiSessions),
            "ai:runs" => Ok(Self::AiRuns),
            "ai:approvals" => Ok(Self::AiApprovals),
            "ai:router" => Ok(Self::AiRouter),
            "ai:tasks:text" => Ok(Self::AiTextTasks),
            "ai:tasks:image" => Ok(Self::AiImageTasks),
            "ai:tasks:code" => Ok(Self::AiCodeTasks),
            "ai:tasks:alloy" => Ok(Self::AiAlloyTasks),
            "ai:tasks:multimodal" => Ok(Self::AiMultimodalTasks),
            "workflows" => Ok(Self::Workflows),
            "workflow_executions" => Ok(Self::WorkflowExecutions),
            "translations" => Ok(Self::Translations),
            "translation_memory" => Ok(Self::TranslationMemory),
            "translation_glossaries" => Ok(Self::TranslationGlossaries),
            "conversations" => Ok(Self::Conversations),
            "messages" => Ok(Self::Messages),
            "newsletter" => Ok(Self::Newsletter),
            "digital_keys" => Ok(Self::DigitalKeys),
            "digital_key_secrets" => Ok(Self::DigitalKeySecrets),
            _ => Err(ResourceParseError(value.to_string())),
        }
    }
}

/// Actions over platform resources.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Create,
    Read,
    Update,
    Delete,
    List,
    Export,
    Import,
    Manage,
    Publish,
    Moderate,
    Execute,
    Run,
    Cancel,
    Resolve,
    Override,
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let value = match self {
            Self::Create => "create",
            Self::Read => "read",
            Self::Update => "update",
            Self::Delete => "delete",
            Self::List => "list",
            Self::Export => "export",
            Self::Import => "import",
            Self::Manage => "manage",
            Self::Publish => "publish",
            Self::Moderate => "moderate",
            Self::Execute => "execute",
            Self::Run => "run",
            Self::Cancel => "cancel",
            Self::Resolve => "resolve",
            Self::Override => "override",
        };
        write!(f, "{value}")
    }
}

impl FromStr for Action {
    type Err = ActionParseError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim() {
            "create" => Ok(Self::Create),
            "read" => Ok(Self::Read),
            "update" => Ok(Self::Update),
            "delete" => Ok(Self::Delete),
            "list" => Ok(Self::List),
            "export" => Ok(Self::Export),
            "import" => Ok(Self::Import),
            "manage" | "*" => Ok(Self::Manage),
            "publish" => Ok(Self::Publish),
            "moderate" => Ok(Self::Moderate),
            "execute" => Ok(Self::Execute),
            "run" => Ok(Self::Run),
            "cancel" => Ok(Self::Cancel),
            "resolve" => Ok(Self::Resolve),
            "override" => Ok(Self::Override),
            _ => Err(ActionParseError(value.to_string())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Permission {
    pub resource: Resource,
    pub action: Action,
}

impl Permission {
    pub const fn new(resource: Resource, action: Action) -> Self {
        Self { resource, action }
    }
}

pub fn has_effective_permission(permissions: &[Permission], required: &Permission) -> bool {
    permissions.contains(required)
        || permissions.contains(&Permission::new(required.resource, Action::Manage))
}

pub fn has_any_effective_permission(permissions: &[Permission], required: &[Permission]) -> bool {
    required
        .iter()
        .any(|permission| has_effective_permission(permissions, permission))
}

impl FromStr for Permission {
    type Err = PermissionParseError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let trimmed = value.trim();
        let (resource, action) = trimmed
            .rsplit_once(':')
            .ok_or(PermissionParseError::MissingAction)?;
        Ok(Self {
            resource: Resource::from_str(resource.trim())?,
            action: Action::from_str(action.trim())?,
        })
    }
}

impl fmt::Display for Permission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.resource, self.action)
    }
}

macro_rules! permission_constants {
    ($( $name:ident => ($resource:ident, $action:ident) ),* $(,)?) => {
        $(pub const $name: Self = Self::new(Resource::$resource, Action::$action);)*

        /// Published static permission vocabulary, generated from the same
        /// declarations as the named constants. This is selection metadata,
        /// not a grant set or the full Resource × Action Cartesian product.
        pub const CATALOG: &'static [Self] = &[$(Self::$name),*];
    };
}

impl Permission {
    permission_constants! {
        USERS_CREATE => (Users, Create),
        USERS_READ => (Users, Read),
        USERS_UPDATE => (Users, Update),
        USERS_DELETE => (Users, Delete),
        USERS_LIST => (Users, List),
        USERS_MANAGE => (Users, Manage),
        TENANTS_CREATE => (Tenants, Create),
        TENANTS_READ => (Tenants, Read),
        TENANTS_UPDATE => (Tenants, Update),
        TENANTS_DELETE => (Tenants, Delete),
        TENANTS_LIST => (Tenants, List),
        TENANTS_MANAGE => (Tenants, Manage),
        MODULES_READ => (Modules, Read),
        MODULES_LIST => (Modules, List),
        MODULES_MANAGE => (Modules, Manage),
        SETTINGS_LIST => (Settings, List),
        SETTINGS_READ => (Settings, Read),
        SETTINGS_UPDATE => (Settings, Update),
        SETTINGS_MANAGE => (Settings, Manage),
        PRODUCTS_CREATE => (Products, Create),
        PRODUCTS_READ => (Products, Read),
        PRODUCTS_UPDATE => (Products, Update),
        PRODUCTS_DELETE => (Products, Delete),
        PRODUCTS_LIST => (Products, List),
        PRODUCTS_MANAGE => (Products, Manage),
        ORDERS_CREATE => (Orders, Create),
        ORDERS_READ => (Orders, Read),
        ORDERS_UPDATE => (Orders, Update),
        ORDERS_DELETE => (Orders, Delete),
        ORDERS_LIST => (Orders, List),
        ORDERS_MANAGE => (Orders, Manage),
        CUSTOMERS_CREATE => (Customers, Create),
        CUSTOMERS_READ => (Customers, Read),
        CUSTOMERS_UPDATE => (Customers, Update),
        CUSTOMERS_DELETE => (Customers, Delete),
        CUSTOMERS_LIST => (Customers, List),
        CUSTOMERS_MANAGE => (Customers, Manage),
        PROFILES_CREATE => (Profiles, Create),
        PROFILES_READ => (Profiles, Read),
        PROFILES_UPDATE => (Profiles, Update),
        PROFILES_DELETE => (Profiles, Delete),
        PROFILES_LIST => (Profiles, List),
        PROFILES_MANAGE => (Profiles, Manage),
        GROUPS_CREATE => (Groups, Create),
        GROUPS_READ => (Groups, Read),
        GROUPS_UPDATE => (Groups, Update),
        GROUPS_DELETE => (Groups, Delete),
        GROUPS_LIST => (Groups, List),
        GROUPS_MODERATE => (Groups, Moderate),
        GROUPS_MANAGE => (Groups, Manage),
        REGIONS_CREATE => (Regions, Create),
        REGIONS_READ => (Regions, Read),
        REGIONS_UPDATE => (Regions, Update),
        REGIONS_DELETE => (Regions, Delete),
        REGIONS_LIST => (Regions, List),
        REGIONS_MANAGE => (Regions, Manage),
        TAXONOMY_CREATE => (Taxonomy, Create),
        TAXONOMY_READ => (Taxonomy, Read),
        TAXONOMY_UPDATE => (Taxonomy, Update),
        TAXONOMY_DELETE => (Taxonomy, Delete),
        TAXONOMY_LIST => (Taxonomy, List),
        TAXONOMY_MANAGE => (Taxonomy, Manage),
        PAYMENTS_CREATE => (Payments, Create),
        PAYMENTS_READ => (Payments, Read),
        PAYMENTS_UPDATE => (Payments, Update),
        PAYMENTS_DELETE => (Payments, Delete),
        PAYMENTS_LIST => (Payments, List),
        PAYMENTS_MANAGE => (Payments, Manage),
        FULFILLMENTS_CREATE => (Fulfillments, Create),
        FULFILLMENTS_READ => (Fulfillments, Read),
        FULFILLMENTS_UPDATE => (Fulfillments, Update),
        FULFILLMENTS_DELETE => (Fulfillments, Delete),
        FULFILLMENTS_LIST => (Fulfillments, List),
        FULFILLMENTS_MANAGE => (Fulfillments, Manage),
        MARKETPLACE_SELLERS_CREATE => (MarketplaceSellers, Create),
        MARKETPLACE_SELLERS_READ => (MarketplaceSellers, Read),
        MARKETPLACE_SELLERS_UPDATE => (MarketplaceSellers, Update),
        MARKETPLACE_SELLERS_DELETE => (MarketplaceSellers, Delete),
        MARKETPLACE_SELLERS_LIST => (MarketplaceSellers, List),
        MARKETPLACE_SELLERS_MANAGE => (MarketplaceSellers, Manage),
        MARKETPLACE_LISTINGS_CREATE => (MarketplaceListings, Create),
        MARKETPLACE_LISTINGS_READ => (MarketplaceListings, Read),
        MARKETPLACE_LISTINGS_UPDATE => (MarketplaceListings, Update),
        MARKETPLACE_LISTINGS_DELETE => (MarketplaceListings, Delete),
        MARKETPLACE_LISTINGS_LIST => (MarketplaceListings, List),
        MARKETPLACE_LISTINGS_MANAGE => (MarketplaceListings, Manage),
        MARKETPLACE_LISTINGS_PUBLISH => (MarketplaceListings, Publish),
        MARKETPLACE_LISTINGS_MODERATE => (MarketplaceListings, Moderate),
        POSTS_CREATE => (Posts, Create),
        POSTS_READ => (Posts, Read),
        POSTS_UPDATE => (Posts, Update),
        POSTS_DELETE => (Posts, Delete),
        POSTS_LIST => (Posts, List),
        POSTS_MANAGE => (Posts, Manage),
        POSTS_PUBLISH => (Posts, Publish),
        NODES_CREATE => (Nodes, Create),
        NODES_READ => (Nodes, Read),
        NODES_UPDATE => (Nodes, Update),
        NODES_DELETE => (Nodes, Delete),
        NODES_LIST => (Nodes, List),
        NODES_MANAGE => (Nodes, Manage),
        PAGES_CREATE => (Pages, Create),
        PAGES_READ => (Pages, Read),
        PAGES_UPDATE => (Pages, Update),
        PAGES_DELETE => (Pages, Delete),
        PAGES_LIST => (Pages, List),
        PAGES_MANAGE => (Pages, Manage),
        FORMS_READ => (Forms, Read),
        FORMS_LIST => (Forms, List),
        FORMS_UPDATE => (Forms, Update),
        FORMS_MANAGE => (Forms, Manage),
        NAVIGATION_CREATE => (Navigation, Create),
        NAVIGATION_READ => (Navigation, Read),
        NAVIGATION_UPDATE => (Navigation, Update),
        NAVIGATION_DELETE => (Navigation, Delete),
        NAVIGATION_LIST => (Navigation, List),
        NAVIGATION_MANAGE => (Navigation, Manage),
        SEO_READ => (Seo, Read),
        SEO_UPDATE => (Seo, Update),
        SEO_PUBLISH => (Seo, Publish),
        SEO_GENERATE => (Seo, Execute),
        SEO_MANAGE => (Seo, Manage),
        FLEX_SCHEMAS_CREATE => (FlexSchemas, Create),
        FLEX_SCHEMAS_READ => (FlexSchemas, Read),
        FLEX_SCHEMAS_UPDATE => (FlexSchemas, Update),
        FLEX_SCHEMAS_DELETE => (FlexSchemas, Delete),
        FLEX_SCHEMAS_LIST => (FlexSchemas, List),
        FLEX_SCHEMAS_MANAGE => (FlexSchemas, Manage),
        FLEX_ENTRIES_CREATE => (FlexEntries, Create),
        FLEX_ENTRIES_READ => (FlexEntries, Read),
        FLEX_ENTRIES_UPDATE => (FlexEntries, Update),
        FLEX_ENTRIES_DELETE => (FlexEntries, Delete),
        FLEX_ENTRIES_LIST => (FlexEntries, List),
        FLEX_ENTRIES_MANAGE => (FlexEntries, Manage),
        ANALYTICS_READ => (Analytics, Read),
        ANALYTICS_EXPORT => (Analytics, Export),
        ANALYTICS_MANAGE => (Analytics, Manage),
        LOGS_READ => (Logs, Read),
        LOGS_LIST => (Logs, List),
        LOGS_MANAGE => (Logs, Manage),
        BLOG_POSTS_CREATE => (BlogPosts, Create),
        BLOG_POSTS_READ => (BlogPosts, Read),
        BLOG_POSTS_UPDATE => (BlogPosts, Update),
        BLOG_POSTS_DELETE => (BlogPosts, Delete),
        BLOG_POSTS_LIST => (BlogPosts, List),
        BLOG_POSTS_PUBLISH => (BlogPosts, Publish),
        BLOG_POSTS_MANAGE => (BlogPosts, Manage),
        BLOG_CATEGORIES_CREATE => (BlogCategories, Create),
        BLOG_CATEGORIES_READ => (BlogCategories, Read),
        BLOG_CATEGORIES_UPDATE => (BlogCategories, Update),
        BLOG_CATEGORIES_DELETE => (BlogCategories, Delete),
        BLOG_CATEGORIES_LIST => (BlogCategories, List),
        BLOG_CATEGORIES_MANAGE => (BlogCategories, Manage),
        TAGS_CREATE => (Tags, Create),
        TAGS_READ => (Tags, Read),
        TAGS_UPDATE => (Tags, Update),
        TAGS_DELETE => (Tags, Delete),
        TAGS_LIST => (Tags, List),
        TAGS_MANAGE => (Tags, Manage),
        FORUM_CATEGORIES_CREATE => (ForumCategories, Create),
        FORUM_CATEGORIES_READ => (ForumCategories, Read),
        FORUM_CATEGORIES_UPDATE => (ForumCategories, Update),
        FORUM_CATEGORIES_DELETE => (ForumCategories, Delete),
        FORUM_CATEGORIES_LIST => (ForumCategories, List),
        FORUM_CATEGORIES_MANAGE => (ForumCategories, Manage),
        FORUM_TOPICS_CREATE => (ForumTopics, Create),
        FORUM_TOPICS_READ => (ForumTopics, Read),
        FORUM_TOPICS_UPDATE => (ForumTopics, Update),
        FORUM_TOPICS_DELETE => (ForumTopics, Delete),
        FORUM_TOPICS_LIST => (ForumTopics, List),
        FORUM_TOPICS_MODERATE => (ForumTopics, Moderate),
        FORUM_TOPICS_MANAGE => (ForumTopics, Manage),
        FORUM_REPLIES_CREATE => (ForumReplies, Create),
        FORUM_REPLIES_READ => (ForumReplies, Read),
        FORUM_REPLIES_UPDATE => (ForumReplies, Update),
        FORUM_REPLIES_DELETE => (ForumReplies, Delete),
        FORUM_REPLIES_LIST => (ForumReplies, List),
        FORUM_REPLIES_MODERATE => (ForumReplies, Moderate),
        FORUM_REPLIES_MANAGE => (ForumReplies, Manage),
        MODERATION_CASES_READ => (ModerationCases, Read),
        MODERATION_CASES_LIST => (ModerationCases, List),
        MODERATION_CASES_OVERRIDE => (ModerationCases, Override),
        MODERATION_CASES_MANAGE => (ModerationCases, Manage),
        INVENTORY_CREATE => (Inventory, Create),
        INVENTORY_READ => (Inventory, Read),
        INVENTORY_UPDATE => (Inventory, Update),
        INVENTORY_DELETE => (Inventory, Delete),
        INVENTORY_LIST => (Inventory, List),
        INVENTORY_MANAGE => (Inventory, Manage),
        ACCOUNTING_READ => (Accounting, Read),
        ACCOUNTING_UPDATE => (Accounting, Update),
        ACCOUNTING_MANAGE => (Accounting, Manage),
        SCRIPTS_CREATE => (Scripts, Create),
        SCRIPTS_READ => (Scripts, Read),
        SCRIPTS_UPDATE => (Scripts, Update),
        SCRIPTS_DELETE => (Scripts, Delete),
        SCRIPTS_LIST => (Scripts, List),
        SCRIPTS_EXECUTE => (Scripts, Execute),
        SCRIPTS_MANAGE => (Scripts, Manage),
        MCP_CREATE => (Mcp, Create),
        MCP_READ => (Mcp, Read),
        MCP_UPDATE => (Mcp, Update),
        MCP_DELETE => (Mcp, Delete),
        MCP_LIST => (Mcp, List),
        MCP_MANAGE => (Mcp, Manage),
        AI_PROVIDERS_READ => (AiProviders, Read),
        AI_PROVIDERS_MANAGE => (AiProviders, Manage),
        AI_TASK_PROFILES_READ => (AiTaskProfiles, Read),
        AI_TASK_PROFILES_MANAGE => (AiTaskProfiles, Manage),
        AI_SESSIONS_READ => (AiSessions, Read),
        AI_SESSIONS_RUN => (AiSessions, Run),
        AI_SESSIONS_MANAGE => (AiSessions, Manage),
        AI_RUNS_CANCEL => (AiRuns, Cancel),
        AI_RUNS_MANAGE => (AiRuns, Manage),
        AI_APPROVALS_RESOLVE => (AiApprovals, Resolve),
        AI_APPROVALS_MANAGE => (AiApprovals, Manage),
        AI_ROUTER_OVERRIDE => (AiRouter, Override),
        AI_ROUTER_MANAGE => (AiRouter, Manage),
        AI_TASKS_TEXT_RUN => (AiTextTasks, Run),
        AI_TASKS_TEXT_MANAGE => (AiTextTasks, Manage),
        AI_TASKS_IMAGE_RUN => (AiImageTasks, Run),
        AI_TASKS_IMAGE_MANAGE => (AiImageTasks, Manage),
        AI_TASKS_CODE_RUN => (AiCodeTasks, Run),
        AI_TASKS_CODE_MANAGE => (AiCodeTasks, Manage),
        AI_TASKS_ALLOY_RUN => (AiAlloyTasks, Run),
        AI_TASKS_ALLOY_MANAGE => (AiAlloyTasks, Manage),
        AI_TASKS_MULTIMODAL_RUN => (AiMultimodalTasks, Run),
        AI_TASKS_MULTIMODAL_MANAGE => (AiMultimodalTasks, Manage),
        WORKFLOWS_CREATE => (Workflows, Create),
        WORKFLOWS_READ => (Workflows, Read),
        WORKFLOWS_UPDATE => (Workflows, Update),
        WORKFLOWS_DELETE => (Workflows, Delete),
        WORKFLOWS_LIST => (Workflows, List),
        WORKFLOWS_EXECUTE => (Workflows, Execute),
        WORKFLOWS_MANAGE => (Workflows, Manage),
        WORKFLOW_EXECUTIONS_READ => (WorkflowExecutions, Read),
        WORKFLOW_EXECUTIONS_LIST => (WorkflowExecutions, List),
        WORKFLOW_EXECUTIONS_MANAGE => (WorkflowExecutions, Manage),
        CATEGORIES_CREATE => (Categories, Create),
        CATEGORIES_READ => (Categories, Read),
        CATEGORIES_UPDATE => (Categories, Update),
        CATEGORIES_DELETE => (Categories, Delete),
        CATEGORIES_LIST => (Categories, List),
        CATEGORIES_MANAGE => (Categories, Manage),
        DISCOUNTS_CREATE => (Discounts, Create),
        DISCOUNTS_READ => (Discounts, Read),
        DISCOUNTS_UPDATE => (Discounts, Update),
        DISCOUNTS_DELETE => (Discounts, Delete),
        DISCOUNTS_LIST => (Discounts, List),
        DISCOUNTS_MANAGE => (Discounts, Manage),
        MEDIA_CREATE => (Media, Create),
        MEDIA_READ => (Media, Read),
        MEDIA_UPDATE => (Media, Update),
        MEDIA_DELETE => (Media, Delete),
        MEDIA_LIST => (Media, List),
        MEDIA_MANAGE => (Media, Manage),
        COMMENTS_CREATE => (Comments, Create),
        COMMENTS_READ => (Comments, Read),
        COMMENTS_UPDATE => (Comments, Update),
        COMMENTS_DELETE => (Comments, Delete),
        COMMENTS_LIST => (Comments, List),
        COMMENTS_MODERATE => (Comments, Moderate),
        COMMENTS_MANAGE => (Comments, Manage),
        WEBHOOKS_CREATE => (Webhooks, Create),
        WEBHOOKS_READ => (Webhooks, Read),
        WEBHOOKS_UPDATE => (Webhooks, Update),
        WEBHOOKS_DELETE => (Webhooks, Delete),
        WEBHOOKS_LIST => (Webhooks, List),
        WEBHOOKS_MANAGE => (Webhooks, Manage),
        TRANSLATIONS_CREATE => (Translations, Create),
        TRANSLATIONS_READ => (Translations, Read),
        TRANSLATIONS_UPDATE => (Translations, Update),
        TRANSLATIONS_DELETE => (Translations, Delete),
        TRANSLATIONS_LIST => (Translations, List),
        TRANSLATIONS_RESOLVE => (Translations, Resolve),
        TRANSLATIONS_PUBLISH => (Translations, Publish),
        TRANSLATIONS_IMPORT => (Translations, Import),
        TRANSLATIONS_EXPORT => (Translations, Export),
        TRANSLATIONS_RUN => (Translations, Run),
        TRANSLATIONS_MANAGE => (Translations, Manage),
        TRANSLATION_MEMORY_CREATE => (TranslationMemory, Create),
        TRANSLATION_MEMORY_READ => (TranslationMemory, Read),
        TRANSLATION_MEMORY_UPDATE => (TranslationMemory, Update),
        TRANSLATION_MEMORY_DELETE => (TranslationMemory, Delete),
        TRANSLATION_MEMORY_LIST => (TranslationMemory, List),
        TRANSLATION_MEMORY_IMPORT => (TranslationMemory, Import),
        TRANSLATION_MEMORY_EXPORT => (TranslationMemory, Export),
        TRANSLATION_MEMORY_MANAGE => (TranslationMemory, Manage),
        TRANSLATION_GLOSSARIES_CREATE => (TranslationGlossaries, Create),
        TRANSLATION_GLOSSARIES_READ => (TranslationGlossaries, Read),
        TRANSLATION_GLOSSARIES_UPDATE => (TranslationGlossaries, Update),
        TRANSLATION_GLOSSARIES_DELETE => (TranslationGlossaries, Delete),
        TRANSLATION_GLOSSARIES_LIST => (TranslationGlossaries, List),
        TRANSLATION_GLOSSARIES_IMPORT => (TranslationGlossaries, Import),
        TRANSLATION_GLOSSARIES_EXPORT => (TranslationGlossaries, Export),
        TRANSLATION_GLOSSARIES_MANAGE => (TranslationGlossaries, Manage),
        CONVERSATIONS_CREATE => (Conversations, Create),
        CONVERSATIONS_READ => (Conversations, Read),
        CONVERSATIONS_UPDATE => (Conversations, Update),
        CONVERSATIONS_DELETE => (Conversations, Delete),
        CONVERSATIONS_LIST => (Conversations, List),
        CONVERSATIONS_MANAGE => (Conversations, Manage),
        MESSAGES_CREATE => (Messages, Create),
        MESSAGES_READ => (Messages, Read),
        MESSAGES_DELETE => (Messages, Delete),
        MESSAGES_LIST => (Messages, List),
        MESSAGES_MANAGE => (Messages, Manage),
        NEWSLETTER_CREATE => (Newsletter, Create),
        NEWSLETTER_READ => (Newsletter, Read),
        NEWSLETTER_UPDATE => (Newsletter, Update),
        NEWSLETTER_DELETE => (Newsletter, Delete),
        NEWSLETTER_LIST => (Newsletter, List),
        NEWSLETTER_MANAGE => (Newsletter, Manage),
        DIGITAL_KEYS_CREATE => (DigitalKeys, Create),
        DIGITAL_KEYS_READ => (DigitalKeys, Read),
        DIGITAL_KEYS_UPDATE => (DigitalKeys, Update),
        DIGITAL_KEYS_EXECUTE => (DigitalKeys, Execute),
        DIGITAL_KEYS_RESOLVE => (DigitalKeys, Resolve),
        DIGITAL_KEYS_MANAGE => (DigitalKeys, Manage),
        DIGITAL_KEY_SECRETS_READ => (DigitalKeySecrets, Read),
        DIGITAL_KEY_SECRETS_MANAGE => (DigitalKeySecrets, Manage),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_catalog_has_unique_round_trippable_permissions() {
        let unique: std::collections::HashSet<_> = Permission::CATALOG.iter().copied().collect();
        assert_eq!(unique.len(), Permission::CATALOG.len());
        assert!(!unique.is_empty());
        for permission in Permission::CATALOG {
            assert_eq!(
                permission.to_string().parse::<Permission>().unwrap(),
                *permission
            );
        }
        assert!(unique.contains(&Permission::MESSAGES_MANAGE));
        assert!(unique.contains(&Permission::AI_TASKS_TEXT_MANAGE));
        assert!(!unique.contains(&Permission::new(Resource::Messages, Action::Run)));
    }

    #[test]
    fn parse_permission_from_str_canonical() {
        let perm: Permission = "products:read".parse().expect("parse products:read");
        assert_eq!(perm, Permission::PRODUCTS_READ);
        assert_eq!(perm.to_string(), "products:read");

        let manage: Permission = "settings:manage".parse().expect("parse settings:manage");
        assert_eq!(manage, Permission::SETTINGS_MANAGE);
    }

    #[test]
    fn parse_newsletter_permissions_round_trip() {
        let perm: Permission = "newsletter:manage"
            .parse()
            .expect("parse newsletter:manage");
        assert_eq!(perm, Permission::NEWSLETTER_MANAGE);
        assert_eq!(perm.to_string(), "newsletter:manage");
        assert!(has_effective_permission(
            &[Permission::NEWSLETTER_MANAGE],
            &Permission::NEWSLETTER_READ
        ));
    }

    #[test]
    fn parse_permission_wildcard_manage() {
        let perm: Permission = "users:*".parse().expect("parse users:*");
        assert_eq!(perm, Permission::USERS_MANAGE);
    }

    #[test]
    fn parse_permission_multisegment_ai_resource() {
        let perm: Permission = "ai:tasks:text:run"
            .parse()
            .expect("parse ai:tasks:text:run");
        assert_eq!(perm, Permission::AI_TASKS_TEXT_RUN);
        assert_eq!(perm.to_string(), "ai:tasks:text:run");

        let provider_manage: Permission = "ai:providers:manage"
            .parse()
            .expect("parse ai:providers:manage");
        assert_eq!(provider_manage, Permission::AI_PROVIDERS_MANAGE);
    }

    #[test]
    fn parse_permission_whitespace_tolerant() {
        let perm: Permission = "  products:read \t".parse().expect("parse with whitespace");
        assert_eq!(perm, Permission::PRODUCTS_READ);

        let perm2: Permission = "categories : list"
            .parse()
            .expect("parse with inner whitespace");
        assert_eq!(perm2, Permission::CATEGORIES_LIST);
    }

    #[test]
    fn parse_permission_rejects_malformed_inputs() {
        assert!("".parse::<Permission>().is_err());
        assert!("nocolon".parse::<Permission>().is_err());
        assert!("unknown_resource:read".parse::<Permission>().is_err());
        assert!("products:invalid_action".parse::<Permission>().is_err());
    }

    #[test]
    fn missing_constants_have_correct_resource_and_action() {
        assert_eq!(Permission::CATEGORIES_READ.resource, Resource::Categories);
        assert_eq!(Permission::CATEGORIES_READ.action, Action::Read);
        assert_eq!(Permission::CATEGORIES_MANAGE.action, Action::Manage);

        assert_eq!(Permission::DISCOUNTS_MANAGE.resource, Resource::Discounts);
        assert_eq!(Permission::MEDIA_MANAGE.resource, Resource::Media);
        assert_eq!(Permission::COMMENTS_MODERATE.resource, Resource::Comments);
        assert_eq!(Permission::COMMENTS_MODERATE.action, Action::Moderate);
        assert_eq!(Permission::WEBHOOKS_MANAGE.resource, Resource::Webhooks);

        assert_eq!(
            Permission::TRANSLATIONS_MANAGE.resource,
            Resource::Translations
        );
        assert_eq!(
            Permission::TRANSLATION_MEMORY_MANAGE.resource,
            Resource::TranslationMemory
        );
        assert_eq!(
            Permission::TRANSLATION_GLOSSARIES_MANAGE.resource,
            Resource::TranslationGlossaries
        );
    }

    #[test]
    fn serde_json_roundtrip() {
        let perm = Permission::TRANSLATIONS_PUBLISH;
        let serialized = serde_json::to_string(&perm).expect("serialize");
        let deserialized: Permission = serde_json::from_str(&serialized).expect("deserialize");
        assert_eq!(perm, deserialized);
    }
}
