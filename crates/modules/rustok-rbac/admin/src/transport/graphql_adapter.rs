use std::collections::BTreeMap;

use rustok_auth_ui::model::AuthUser;
use rustok_graphql::{GraphqlRequest, default_graphql_url, execute};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::model::{RbacAdminBootstrap, RbacGrantReplacement, RbacModulePermissionGroup, RbacRoleInfo};

use super::documents::{
    CREATE_ROLE_MUTATION, DELETE_ROLE_MUTATION, RBAC_ADMIN_BOOTSTRAP_QUERY, UPDATE_ROLE_MUTATION,
};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphqlRoleInfo {
    id: Option<String>,
    grant_snapshot: String,
    slug: String,
    display_name: String,
    description: Option<String>,
    is_system: bool,
    permissions: Vec<String>,
    #[serde(default)]
    inactive_permissions: Vec<String>,
}

impl From<GraphqlRoleInfo> for RbacRoleInfo {
    fn from(role: GraphqlRoleInfo) -> Self {
        Self {
            id: role.id,
            grant_snapshot: role.grant_snapshot,
            slug: role.slug,
            display_name: role.display_name,
            description: role.description,
            is_system: role.is_system,
            permissions: role.permissions,
            inactive_permissions: role.inactive_permissions,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphqlPermissionItem {
    id: String,
    resource: String,
    module_slug: Option<String>,
    module_status: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphqlBootstrapData {
    roles: Vec<GraphqlRoleInfo>,
    platform_permissions: Vec<GraphqlPermissionItem>,
}

#[derive(Debug, Deserialize)]
struct GraphqlRoleMutation {
    success: bool,
    role: Option<GraphqlRoleInfo>,
}

#[derive(Debug, Deserialize)]
struct GraphqlCreateRoleData {
    #[serde(rename = "createRole")]
    create_role: GraphqlRoleMutation,
}

#[derive(Debug, Deserialize)]
struct GraphqlUpdateRoleData {
    #[serde(rename = "updateRole")]
    update_role: GraphqlRoleMutation,
}

#[derive(Debug, Deserialize)]
struct GraphqlDeleteRoleData {
    #[serde(rename = "deleteRole")]
    delete_role: GraphqlDeleteRolePayload,
}

#[derive(Debug, Deserialize)]
struct GraphqlDeleteRolePayload {
    success: bool,
}

async fn execute_graphql<V, T>(
    query: &'static str,
    variables: Option<V>,
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
) -> Result<T, String>
where
    V: Serialize,
    T: for<'de> Deserialize<'de>,
{
    let Some(token) = token else {
        return Err("Authentication is required to manage RBAC".to_string());
    };
    let request = GraphqlRequest::new(query, variables);
    execute(
        &default_graphql_url(),
        request,
        Some(token),
        tenant_slug,
        locale,
    )
    .await
    .map_err(|error| error.to_string())
}

pub async fn fetch_bootstrap(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
    user: Option<AuthUser>,
) -> Result<RbacAdminBootstrap, String> {
    let user = user.ok_or_else(|| "Authenticated user context is unavailable".to_string())?;
    let response: GraphqlBootstrapData = execute_graphql(
        RBAC_ADMIN_BOOTSTRAP_QUERY,
        None::<serde_json::Value>,
        token,
        tenant_slug.clone(),
        locale,
    )
    .await?;

    let mut groups = BTreeMap::<String, RbacModulePermissionGroup>::new();
    for item in response.platform_permissions {
        let module_slug = item.module_slug.unwrap_or(item.resource);
        let group =
            groups
                .entry(module_slug.clone())
                .or_insert_with(|| RbacModulePermissionGroup {
                    module_slug,
                    permissions: Vec::new(),
                    inactive_permissions: Vec::new(),
                });
        if item.module_status == "disabled" {
            group.inactive_permissions.push(item.id.clone());
        }
        group.permissions.push(item.id);
    }
    for group in groups.values_mut() {
        group.permissions.sort();
        group.permissions.dedup();
        group.inactive_permissions.sort();
        group.inactive_permissions.dedup();
    }

    let mut granted_permissions = user.permissions;
    granted_permissions.sort();
    granted_permissions.dedup();
    let mut roles: Vec<RbacRoleInfo> = response.roles.into_iter().map(RbacRoleInfo::from).collect();
    roles.sort_by(|left, right| left.slug.cmp(&right.slug));

    Ok(RbacAdminBootstrap {
        tenant_slug: tenant_slug.unwrap_or_default(),
        current_user_id: user.id,
        inferred_role: user.role,
        granted_permissions,
        module_permissions: groups.into_values().collect(),
        roles,
    })
}

pub async fn create_role(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
    name: String,
    slug: String,
    description: Option<String>,
    permissions: Vec<String>,
) -> Result<RbacRoleInfo, String> {
    let response: GraphqlCreateRoleData = execute_graphql(
        CREATE_ROLE_MUTATION,
        Some(json!({
            "input": {
                "name": name,
                "slug": slug,
                "description": description,
                "permissions": permissions,
            }
        })),
        token,
        tenant_slug,
        locale,
    )
    .await?;
    if !response.create_role.success {
        return Err("RBAC owner rejected role creation".to_string());
    }
    response
        .create_role
        .role
        .map(Into::into)
        .ok_or_else(|| "RBAC owner returned no created role payload".to_string())
}

pub async fn update_role(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
    slug: String,
    name: String,
    description: Option<String>,
    grant_replacement: Option<RbacGrantReplacement>,
) -> Result<RbacRoleInfo, String> {
    let response: GraphqlUpdateRoleData = execute_graphql(
        UPDATE_ROLE_MUTATION,
        Some(json!({
            "input": {
                "slug": slug,
                "name": name,
                "description": description,
                "permissions": grant_replacement.as_ref().map(|patch| &patch.permissions),
                "expectedGrantSnapshot": grant_replacement.as_ref().map(|patch| &patch.expected_snapshot),
            }
        })),
        token,
        tenant_slug,
        locale,
    )
    .await?;
    if !response.update_role.success {
        return Err("RBAC owner rejected role update".to_string());
    }
    response
        .update_role
        .role
        .map(Into::into)
        .ok_or_else(|| "RBAC owner returned no updated role payload".to_string())
}

pub async fn delete_role(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
    slug: String,
) -> Result<(), String> {
    let response: GraphqlDeleteRoleData = execute_graphql(
        DELETE_ROLE_MUTATION,
        Some(json!({ "slug": slug })),
        token,
        tenant_slug,
        locale,
    )
    .await?;
    if response.delete_role.success {
        Ok(())
    } else {
        Err("RBAC owner rejected role deletion".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::GraphqlRoleInfo;
    use crate::model::RbacRoleInfo;

    #[test]
    fn graphql_role_projection_decodes_owner_camel_case_without_changing_native_dto() {
        let role: GraphqlRoleInfo = serde_json::from_value(serde_json::json!({
            "id": "role-1",
            "grantSnapshot": "role-1:0",
            "slug": "support",
            "displayName": "Support",
            "description": "Support operators",
            "isSystem": false,
            "permissions": ["users:read"],
            "inactivePermissions": []
        }))
        .expect("GraphQL owner role projection should decode");

        let role: RbacRoleInfo = role.into();
        assert_eq!(role.display_name, "Support");
        assert_eq!(role.slug, "support");
        assert_eq!(role.permissions, vec!["users:read"]);
    }
}
