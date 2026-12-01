use std::collections::{BTreeMap, BTreeSet};

use async_graphql::{Context, FieldError, Object, Result};
use rustok_api::{
    AuthContext, AuthPrincipalContext, Permission, TenantContext,
    graphql::GraphQLError, has_effective_permission,
};
use rustok_core::i18n::Locale;
use sea_orm::{ConnectionTrait, DatabaseConnection};
use super::control_plane::{
    availability_snapshot, prepare_statement, require_direct_control_plane_user,
};
use super::types::{PlatformPermissionItem, RoleInfo};
use crate::services::relation_permission_resolver::decode_permission;

/// Map a storage failure to a generic internal error. Raw database errors
/// are logged server-side and never returned to GraphQL clients, and a failed
/// read must never masquerade as empty data (an operator saving a role from
/// a falsely-empty permission list would wipe its grants).
fn internal_db_error<E: std::fmt::Display>(operation: &str, error: E) -> FieldError {
    tracing::error!(%error, operation, "RBAC role query storage operation failed");
    <FieldError as GraphQLError>::internal_error("RBAC role storage is temporarily unavailable")
}

#[derive(Default)]
pub struct RbacQuery;

#[Object]
impl RbacQuery {
    /// List all platform roles with their permission sets.
    /// Requires a direct, session-bound user principal with `settings:read` or `users:read`.
    async fn roles(&self, ctx: &Context<'_>) -> Result<Vec<RoleInfo>> {
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let principal_context = ctx
            .data::<AuthPrincipalContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let tenant = ctx.data::<TenantContext>()?;

        require_direct_control_plane_user(auth, *principal_context, tenant.id)?;

        if !has_effective_permission(&auth.permissions, &Permission::SETTINGS_READ)
            && !has_effective_permission(&auth.permissions, &Permission::USERS_READ)
        {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "settings:read or users:read required to list roles",
            ));
        }

        let db = ctx.data::<DatabaseConnection>()?;
        let locale = ctx.data_opt::<Locale>().copied().unwrap_or_default();
        let availability = availability_snapshot(ctx, tenant.id).await;
        let roles = crate::load_tenant_roles_overview_on(
            db, tenant.id, availability.as_ref(), Some(locale.as_str()),
        )
        .await
        .map_err(|error| internal_db_error("list roles", error))?;

        Ok(roles.into_iter().map(|role| RoleInfo {
            id: role.id.map(|id| id.to_string()),
            slug: role.slug,
            display_name: role.display_name,
            description: role.description,
            is_system: role.is_system,
            permissions: role.permissions,
            inactive_permissions: role.inactive_permissions,
        }).collect())
    }

    /// List all platform permissions grouped by module / resource.
    /// Requires a direct, session-bound user principal with `settings:read` or `users:read`.
    async fn platform_permissions(&self, ctx: &Context<'_>) -> Result<Vec<PlatformPermissionItem>> {
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let principal_context = ctx
            .data::<AuthPrincipalContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let tenant = ctx.data::<TenantContext>()?;

        require_direct_control_plane_user(auth, *principal_context, tenant.id)?;

        if !has_effective_permission(&auth.permissions, &Permission::SETTINGS_READ)
            && !has_effective_permission(&auth.permissions, &Permission::USERS_READ)
        {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "settings:read or users:read required to inspect platform permissions",
            ));
        }

        let availability = availability_snapshot(ctx, tenant.id).await;
        let availability_fields = |perm_id: &str| -> (Option<String>, String) {
            match availability.as_ref() {
                Some(snapshot) => {
                    let status = snapshot.status(perm_id);
                    (
                        status.module_slug().map(ToString::to_string),
                        status.as_str().to_string(),
                    )
                }
                None => (None, "core".to_string()),
            }
        };
        let mut permissions_map: BTreeMap<String, PlatformPermissionItem> = BTreeMap::new();

        // 1. Seed canonical platform catalog
        for permission in Permission::CATALOG {
            let perm_id = permission.to_string();
            let (module_slug, module_status) = availability_fields(&perm_id);
            permissions_map.insert(
                perm_id.clone(),
                PlatformPermissionItem {
                    id: perm_id,
                    resource: permission.resource.to_string(),
                    action: permission.action.to_string(),
                    description: None,
                    module_slug,
                    module_status,
                },
            );
        }

        // 2. Overlay persisted static vocabulary and descriptions. Artifact grants
        // have a separate owner catalog and must not enter this typed surface.
        let db = ctx.data::<DatabaseConnection>()?;
        let backend = db.get_database_backend();
        let perm_query_sql = "SELECT DISTINCT resource, action, description FROM permissions WHERE tenant_id = ? ORDER BY resource ASC, action ASC";
        let rows = db
            .query_all_raw(prepare_statement(
                backend,
                perm_query_sql,
                vec![tenant.id.into()],
            ))
            .await
            .map_err(|error| internal_db_error("list tenant permissions", error))?;
        {
            let mut overlaid = BTreeSet::new();
            for row in rows {
                let permission = decode_permission(&row)
                    .map_err(|error| internal_db_error("decode tenant permission", error))?;
                let resource = permission.resource.to_string();
                let action = permission.action.to_string();
                let permission_id = permission.to_string();
                let stored_resource: String = row
                    .try_get("", "resource")
                    .map_err(|error| internal_db_error("read tenant permission", error))?;
                let stored_action: String = row
                    .try_get("", "action")
                    .map_err(|error| internal_db_error("read tenant permission", error))?;
                // Prefer canonical metadata when stored spellings collide.
                let first = overlaid.insert(permission_id.clone());
                if !first && (stored_resource != resource || stored_action != action) {
                    continue;
                }
                let description: Option<String> = row
                    .try_get("", "description")
                    .map_err(|error| internal_db_error("read tenant permission", error))?;
                let (module_slug, module_status) = availability_fields(&permission_id);
                permissions_map.insert(
                    permission_id.clone(),
                    PlatformPermissionItem {
                        id: permission_id,
                        resource,
                        action,
                        description,
                        module_slug,
                        module_status,
                    },
                );
            }
        }

        Ok(permissions_map.into_values().collect())
    }
}
