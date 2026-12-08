use async_graphql::{Enum, InputObject, MaybeUndefined, SimpleObject};
use rustok_core::UserRole;
use uuid::Uuid;

#[derive(Enum, Copy, Clone, Debug, Eq, PartialEq)]
#[graphql(rename_items = "SCREAMING_SNAKE_CASE")]
pub enum RbacGraphqlUserRole {
    SuperAdmin,
    Admin,
    Manager,
    Customer,
}

impl From<RbacGraphqlUserRole> for UserRole {
    fn from(role: RbacGraphqlUserRole) -> Self {
        match role {
            RbacGraphqlUserRole::SuperAdmin => UserRole::SuperAdmin,
            RbacGraphqlUserRole::Admin => UserRole::Admin,
            RbacGraphqlUserRole::Manager => UserRole::Manager,
            RbacGraphqlUserRole::Customer => UserRole::Customer,
        }
    }
}

#[derive(Debug, Clone, SimpleObject)]
pub struct RoleInfo {
    /// Role ID if persisted in database
    pub id: Option<String>,
    /// Opaque identity and revision of the persisted static grant set.
    pub grant_snapshot: String,
    /// Role slug, e.g. "super_admin", "admin", "manager", "customer"
    pub slug: String,
    /// Human-readable display name
    pub display_name: String,
    /// Role description
    pub description: Option<String>,
    /// Whether this is a platform-owned built-in role that cannot be deleted
    pub is_system: bool,
    /// All permissions granted to this role (e.g. "users:create")
    pub permissions: Vec<String>,
    /// Granted permissions whose owning module is currently disabled for
    /// this tenant. They remain persisted on the role but are not effective
    /// until the module is enabled again.
    pub inactive_permissions: Vec<String>,
}

#[derive(Debug, Clone, SimpleObject)]
pub struct PlatformPermissionItem {
    /// Canonical permission identifier, e.g. "users:create"
    pub id: String,
    /// Resource name, e.g. "users"
    pub resource: String,
    /// Action name, e.g. "create"
    pub action: String,
    /// Optional permission description
    pub description: Option<String>,
    /// Slug of the module that owns this permission, when one is registered.
    pub module_slug: Option<String>,
    /// Availability for the current tenant: "core" (platform permission,
    /// always active), "enabled" or "disabled" (owning module state).
    pub module_status: String,
}

#[derive(InputObject)]
pub struct CreateRoleInput {
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    pub permissions: Vec<String>,
}

#[derive(InputObject)]
pub struct UpdateRoleInput {
    pub slug: String,
    /// UUID of the role the caller selected, including for metadata-only edits.
    pub role_id: Uuid,
    pub name: Option<String>,
    pub description: MaybeUndefined<String>,
    pub permissions: Option<Vec<String>>,
    /// Required with permissions, including an empty list; omit for metadata-only edits.
    pub expected_grant_snapshot: Option<String>,
}

#[derive(Debug, Clone, SimpleObject)]
pub struct RoleMutationPayload {
    pub success: bool,
    pub role: Option<RoleInfo>,
}

#[derive(Debug, Clone, SimpleObject)]
pub struct DeleteRolePayload {
    pub success: bool,
    pub role_id: Uuid,
    pub slug: String,
}

#[derive(Debug, Clone, SimpleObject)]
pub struct AssignUserRolePayload {
    pub success: bool,
    pub user_id: String,
    pub role: String,
}
