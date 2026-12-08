use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RbacAdminBootstrap {
    pub tenant_slug: String,
    pub current_user_id: String,
    pub inferred_role: String,
    pub granted_permissions: Vec<String>,
    pub module_permissions: Vec<RbacModulePermissionGroup>,
    pub roles: Vec<RbacRoleInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RbacModulePermissionGroup {
    pub module_slug: String,
    pub permissions: Vec<String>,
    #[serde(default)]
    pub inactive_permissions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RbacRoleInfo {
    #[serde(default)]
    pub id: Option<String>,
    pub grant_snapshot: String,
    pub slug: String,
    pub display_name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub is_system: bool,
    pub permissions: Vec<String>,
    #[serde(default)]
    pub inactive_permissions: Vec<String>,
}

/// A complete grant replacement from the role version opened by the operator.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RbacGrantReplacement {
    pub permissions: Vec<String>,
    pub expected_snapshot: String,
}

/// Persisted role identity captured by an editor or deletion confirmation.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RbacRoleTarget {
    pub slug: String,
    pub role_id: String,
}

impl RbacRoleTarget {
    pub fn matches(&self, role_id: &str, slug: &str) -> bool {
        role_id.eq_ignore_ascii_case(&self.role_id) && slug.eq_ignore_ascii_case(self.slug.trim())
    }

    pub fn confirm_update(&self, role: RbacRoleInfo) -> Result<RbacRoleInfo, String> {
        if role
            .id
            .as_deref()
            .is_some_and(|id| self.matches(id, &role.slug))
        {
            Ok(role)
        } else {
            Err("Role update was not confirmed for the requested identity".to_string())
        }
    }
}
