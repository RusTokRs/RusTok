use std::collections::BTreeMap;

use rustok_auth_ui::model::AuthUser;
use rustok_graphql::{
    GraphqlHttpError, GraphqlRequest, default_graphql_url, execute_with_metadata,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::model::{
    MUTATION_SCOPE_CHANGED, RbacAdminBootstrap, RbacModulePermissionGroup, RbacMutationScope,
    RbacRoleAssignment, RbacRoleCreation, RbacRoleDeletion, RbacRoleInfo, RbacRoleUpdate,
    RbacWriteCapabilities,
};

use super::documents::{
    ASSIGN_USER_ROLE_MUTATION, AssignUserRoleData, CREATE_ROLE_MUTATION, DELETE_ROLE_MUTATION,
    DeleteRoleData, RBAC_ADMIN_BOOTSTRAP_QUERY, UPDATE_ROLE_MUTATION,
};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphqlRoleInfo {
    id: Option<String>,
    grant_snapshot: String,
    metadata_snapshot: String,
    slug: String,
    display_name: String,
    description: Option<String>,
    is_system: bool,
    permissions: Vec<String>,
    inactive_permissions: Vec<String>,
}

impl From<GraphqlRoleInfo> for RbacRoleInfo {
    fn from(role: GraphqlRoleInfo) -> Self {
        Self {
            id: role.id,
            grant_snapshot: role.grant_snapshot,
            metadata_snapshot: role.metadata_snapshot,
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
    rbac_write_capabilities: RbacWriteCapabilities,
    rbac_role_assignment_history_allowed: bool,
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
    let is_mutation = request.is_mutation();
    execute_with_metadata(
        &default_graphql_url(),
        request,
        Some(token),
        tenant_slug,
        locale.clone(),
    )
    .await
    .map_err(|error| {
        let (message, code) = match &error.error {
            GraphqlHttpError::Graphql(message) => (
                message.as_str(),
                error
                    .extensions
                    .as_ref()
                    .and_then(|ext| ext.code.as_deref()),
            ),
            GraphqlHttpError::Unauthorized => ("", Some("UNAUTHENTICATED")),
            _ => ("", None),
        };
        super::public_owner_error(
            message,
            code,
            error
                .extensions
                .as_ref()
                .and_then(|ext| ext.outcome.as_deref()),
            is_mutation,
            locale.as_deref(),
        )
    })
}

pub async fn fetch_bootstrap(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
    user: Option<AuthUser>,
) -> Result<RbacAdminBootstrap, String> {
    let user = user.ok_or_else(|| "Authenticated user context is unavailable".to_string())?;
    let mutation_scope =
        session_id(token.as_deref()).map(|session_id| RbacMutationScope::Graphql {
            tenant_slug: tenant_slug.clone(),
            session_id,
        });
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
        if !matches!(item.module_status.as_str(), "core" | "enabled" | "disabled") {
            return Err("Invalid RBAC permission catalog".into());
        }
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
        group.inactive_permissions.sort();
    }

    let mut granted_permissions = user.permissions;
    granted_permissions.sort();
    granted_permissions.dedup();
    let mut roles: Vec<RbacRoleInfo> = response.roles.into_iter().map(RbacRoleInfo::from).collect();
    roles.sort_by(|left, right| left.slug.cmp(&right.slug));

    RbacAdminBootstrap {
        write_capabilities: response.rbac_write_capabilities,
        role_assignment_history_allowed: response.rbac_role_assignment_history_allowed,
        mutation_scope,
        tenant_slug: tenant_slug.unwrap_or_default(),
        current_user_id: user.id,
        inferred_role: user.role,
        granted_permissions,
        module_permissions: groups.into_values().collect(),
        roles,
    }
    .validate_catalog()
}

async fn execute_scoped_graphql_request<V, T>(
    scope: &RbacMutationScope,
    query: &'static str,
    variables: V,
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
) -> Result<T, String>
where
    V: Serialize,
    T: for<'de> Deserialize<'de>,
{
    if !scope.matches_graphql(tenant_slug.as_deref(), session_id(token.as_deref())) {
        return Err(MUTATION_SCOPE_CHANGED.to_string());
    }
    execute_graphql(query, Some(variables), token, tenant_slug, locale).await
}

pub async fn create_role(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
    scope: RbacMutationScope,
    draft: RbacRoleCreation,
) -> Result<RbacRoleInfo, String> {
    let response: GraphqlCreateRoleData = execute_scoped_graphql_request(
        &scope,
        CREATE_ROLE_MUTATION,
        json!({ "input": &draft }),
        token,
        tenant_slug,
        locale,
    )
    .await?;
    if !response.create_role.success {
        return Err("RBAC owner rejected role creation".to_string());
    }
    let role = response
        .create_role
        .role
        .map(RbacRoleInfo::from)
        .ok_or_else(|| "RBAC owner returned no created role payload".to_string())?;
    role.confirm_creation(&draft.slug)
}

pub async fn update_role(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
    scope: RbacMutationScope,
    update: RbacRoleUpdate,
) -> Result<RbacRoleInfo, String> {
    let response: GraphqlUpdateRoleData = execute_scoped_graphql_request(
        &scope,
        UPDATE_ROLE_MUTATION,
        super::documents::role_update_variables(&update),
        token,
        tenant_slug,
        locale,
    )
    .await?;
    if !response.update_role.success {
        return Err("RBAC owner rejected role update".to_string());
    }
    let role = response
        .update_role
        .role
        .map(Into::into)
        .ok_or_else(|| "RBAC owner returned no updated role payload".to_string())?;
    update.target.confirm_update(role)
}

pub async fn delete_role(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
    scope: RbacMutationScope,
    target: RbacRoleDeletion,
) -> Result<(), String> {
    let response: DeleteRoleData = execute_scoped_graphql_request(
        &scope,
        DELETE_ROLE_MUTATION,
        &target,
        token,
        tenant_slug,
        locale,
    )
    .await?;
    response.confirm(&target.target)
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
            "metadataSnapshot": "role-1-metadata",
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

fn session_id(token: Option<&str>) -> Option<uuid::Uuid> {
    token
        .and_then(rustok_auth_ui::core::session_id_from_access_token)
        .and_then(|id| uuid::Uuid::parse_str(&id).ok())
        .filter(|id| !id.is_nil())
}

pub async fn assign_user_role(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
    scope: RbacMutationScope,
    intent: RbacRoleAssignment,
) -> Result<(), String> {
    let response: AssignUserRoleData = execute_scoped_graphql_request(
        &scope,
        ASSIGN_USER_ROLE_MUTATION,
        json!({ "input": &intent }),
        token,
        tenant_slug,
        locale,
    )
    .await?;
    response.confirm(&intent)
}

pub async fn fetch_assignable_roles(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
    scope: RbacMutationScope,
    user_id: uuid::Uuid,
) -> Result<Vec<crate::model::AssignableRole>, String> {
    use super::documents::{ASSIGNABLE_ROLES_QUERY, AssignableRolesData};
    let response: AssignableRolesData = execute_scoped_graphql_request(
        &scope,
        ASSIGNABLE_ROLES_QUERY,
        serde_json::json!({ "userId": user_id }),
        token,
        tenant_slug,
        locale,
    )
    .await?;
    Ok(response.assignable_user_roles)
}

pub(super) async fn fetch_role_assignment_history(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
    scope: RbacMutationScope,
    filters: crate::model::RoleAssignmentHistoryFilters,
    after: Option<String>,
) -> Result<crate::model::RoleAssignmentHistoryPage, String> {
    use super::documents::{ROLE_ASSIGNMENT_HISTORY_QUERY, RoleAssignmentHistoryData};
    let response: RoleAssignmentHistoryData = execute_scoped_graphql_request(
        &scope,
        ROLE_ASSIGNMENT_HISTORY_QUERY,
        json!({
            "after": after,
            "userId": filters.user_id,
            "actorId": filters.actor_id,
            "occurredFrom": filters.occurred_from,
            "occurredThrough": filters.occurred_through,
        }),
        token,
        tenant_slug,
        locale,
    )
    .await?;
    Ok(response.rbac_role_assignment_history)
}
