use super::control_plane::{
    availability_snapshot, requested_role_locale, require_direct_control_plane_user,
};
use super::types::{PlatformPermissionItem, RoleInfo};
use crate::{
    RbacWriteCapabilities, has_control_plane_read_permission, load_tenant_permission_catalog_on,
};
use async_graphql::{Context, FieldError, Object, Result};
use rustok_api::{AuthContext, AuthPrincipalContext, TenantContext, graphql::GraphQLError};
use sea_orm::DatabaseConnection;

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
    /// Navigation hint for the admitted principal. This does not grant access
    /// to any operation; the actual read/write resolvers recheck admission.
    async fn rbac_read_allowed(&self, ctx: &Context<'_>) -> bool {
        let (Some(auth), Some(principal), Some(tenant)) = (
            ctx.data_opt::<AuthContext>(),
            ctx.data_opt::<AuthPrincipalContext>(),
            ctx.data_opt::<TenantContext>(),
        ) else {
            return false;
        };
        require_direct_control_plane_user(auth, *principal, tenant.id).is_ok()
            && has_control_plane_read_permission(&auth.permissions)
    }

    /// UI visibility only. Every mutation independently rechecks live authority.
    async fn rbac_write_capabilities(&self, ctx: &Context<'_>) -> RbacWriteCapabilities {
        let (Some(auth), Some(principal), Some(tenant)) = (
            ctx.data_opt::<AuthContext>(),
            ctx.data_opt::<AuthPrincipalContext>(),
            ctx.data_opt::<TenantContext>(),
        ) else {
            return RbacWriteCapabilities::default();
        };
        if auth.user_id.is_nil()
            || auth.session_id.is_nil()
            || require_direct_control_plane_user(auth, *principal, tenant.id).is_err()
        {
            return RbacWriteCapabilities::default();
        }
        RbacWriteCapabilities::from_admitted_permissions(&auth.permissions)
    }

    /// Advisory UI hint; the history query independently revalidates live access.
    async fn rbac_role_assignment_history_allowed(&self, ctx: &Context<'_>) -> bool {
        history_principal(ctx).is_ok()
    }

    /// Newest committed operator replacements in this tenant (up to 20).
    /// Optionally filter by the historical target UUID, actor UUID, and inclusive UTC dates.
    /// Continue with nextAfter in the same tenant and with the same filters.
    async fn rbac_role_assignment_history(
        &self,
        ctx: &Context<'_>,
        after: Option<String>,
        user_id: Option<uuid::Uuid>,
        actor_id: Option<uuid::Uuid>,
        occurred_from: Option<chrono::NaiveDate>,
        occurred_through: Option<chrono::NaiveDate>,
    ) -> Result<crate::RoleAssignmentHistoryPage> {
        let (auth, tenant) = history_principal(ctx)?;
        ctx.data::<super::RbacGraphqlRoleWriterHandle>()?
            .0
            .list_role_assignment_history(
                tenant,
                auth.user_id,
                auth.session_id,
                crate::RoleAssignmentHistoryFilters {
                    user_id,
                    actor_id,
                    occurred_from,
                    occurred_through,
                },
                after,
            )
            .await
            .map_err(super::mutation::map_role_write_error)
    }

    /// Advisory role choices for one target, not permission to write.
    async fn assignable_user_roles(
        &self,
        ctx: &Context<'_>,
        user_id: uuid::Uuid,
    ) -> Result<Vec<super::RbacAssignableRole>> {
        let denied = || <FieldError as GraphQLError>::unauthenticated();
        let auth = ctx.data::<AuthContext>().map_err(|_| denied())?;
        let principal = ctx.data::<AuthPrincipalContext>().map_err(|_| denied())?;
        let tenant = ctx.data::<TenantContext>()?;
        require_direct_control_plane_user(auth, *principal, tenant.id)?;
        if user_id.is_nil() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "User ID must not be nil",
            ));
        }
        if !RbacWriteCapabilities::from_admitted_permissions(&auth.permissions).assign_user_roles {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "users:manage required to list assignment roles",
            ));
        }
        let locale = requested_role_locale(ctx)
            .map_err(|error| internal_db_error("resolve role locale", error))?;
        ctx.data::<super::RbacGraphqlRoleWriterHandle>()?
            .0
            .list_assignable_roles(tenant.id, auth.user_id, user_id, locale.to_string())
            .await
            .map_err(super::mutation::map_role_write_error)
    }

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

        if !has_control_plane_read_permission(&auth.permissions) {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "settings:read or users:read required to list roles",
            ));
        }

        let db = ctx.data::<DatabaseConnection>()?;
        let locale = requested_role_locale(ctx)
            .map_err(|error| internal_db_error("resolve role locale", error))?;
        let availability = availability_snapshot(ctx, tenant.id).await?;
        let roles = crate::load_tenant_roles_overview_on(
            db,
            tenant.id,
            availability.as_ref(),
            Some(locale.as_str()),
        )
        .await
        .map_err(|error| internal_db_error("list roles", error))?;

        Ok(roles
            .into_iter()
            .map(|role| RoleInfo {
                id: role.id.map(|id| id.to_string()),
                grant_snapshot: role.grant_snapshot,
                metadata_snapshot: role.metadata_snapshot,
                slug: role.slug,
                display_name: role.display_name,
                description: role.description,
                is_system: role.is_system,
                permissions: role.permissions,
                inactive_permissions: role.inactive_permissions,
            })
            .collect())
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

        if !has_control_plane_read_permission(&auth.permissions) {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "settings:read or users:read required to inspect platform permissions",
            ));
        }

        let availability = availability_snapshot(ctx, tenant.id).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let catalog = load_tenant_permission_catalog_on(db, tenant.id, availability.as_ref())
            .await
            .map_err(|error| internal_db_error("list tenant permissions", error))?;
        Ok(catalog
            .into_iter()
            .map(|item| PlatformPermissionItem {
                id: item.id,
                resource: item.resource,
                action: item.action,
                description: item.description,
                module_slug: item.module_slug,
                module_status: item.module_status,
            })
            .collect())
    }
}

fn history_principal<'a>(ctx: &'a Context<'_>) -> Result<(&'a AuthContext, uuid::Uuid)> {
    let denied = || <FieldError as GraphQLError>::unauthenticated();
    let auth = ctx.data::<AuthContext>().map_err(|_| denied())?;
    let principal = ctx.data::<AuthPrincipalContext>().map_err(|_| denied())?;
    let tenant = ctx.data::<TenantContext>()?;
    require_direct_control_plane_user(auth, *principal, tenant.id)?;
    if auth.user_id.is_nil() || auth.session_id.is_nil() {
        return Err(denied());
    }
    if !crate::has_role_assignment_history_permission(&auth.permissions) {
        return Err(<FieldError as GraphQLError>::permission_denied(
            "logs:list and users:manage required to view role assignment history",
        ));
    }
    Ok((auth, tenant.id))
}
