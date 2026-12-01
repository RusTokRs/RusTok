use leptos::prelude::*;

use crate::model::RbacAdminBootstrap;
#[cfg(feature = "ssr")]
use crate::model::{RbacModulePermissionGroup, RbacRoleInfo};

#[cfg(feature = "ssr")]
const RBAC_ADMIN_BOUNDARY: &str = "rbac_admin_native_transport";

#[cfg(feature = "ssr")]
fn rbac_admin_context_error<E: std::fmt::Debug>(
    error: E,
    context_kind: &'static str,
    public_message: &'static str,
) -> ServerFnError {
    tracing::error!(
        error = ?error,
        context_kind,
        code = "rbac.admin_context_unavailable",
        boundary = RBAC_ADMIN_BOUNDARY,
        "RBAC admin request context extraction failed"
    );
    ServerFnError::new(public_message)
}

#[server(prefix = "/api/fn", endpoint = "rbac/bootstrap")]
pub async fn fetch_bootstrap_native() -> Result<RbacAdminBootstrap, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use std::collections::{BTreeMap, BTreeSet};

        use rustok_api::{
            AuthContext, AuthPrincipalContext, HostRuntimeContext, RequestContext, TenantContext,
        };
        use rustok_core::{ModuleRegistry, infer_user_role_from_permissions};
        use rustok_modules::{ModuleControlPlane, SharedModuleEffectivePolicyReader};
        use rustok_rbac::{
            PermissionAvailability, RbacControlPlanePrincipal, has_control_plane_read_permission,
            load_tenant_permission_catalog_on, load_tenant_roles_overview_on,
            require_direct_control_plane_user,
        };

        let registry = expect_context::<ModuleRegistry>();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(|error| {
                rbac_admin_context_error(
                    error,
                    "auth",
                    "RBAC authentication context is temporarily unavailable",
                )
            })?;
        let principal_context = leptos_axum::extract::<AuthPrincipalContext>()
            .await
            .map_err(|error| {
                rbac_admin_context_error(
                    error,
                    "principal_kind",
                    "RBAC principal context is temporarily unavailable",
                )
            })?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(|error| {
                rbac_admin_context_error(
                    error,
                    "tenant",
                    "RBAC tenant context is temporarily unavailable",
                )
            })?;
        let principal = RbacControlPlanePrincipal {
            tenant_id: auth.tenant_id,
            principal_kind: principal_context.kind,
        };
        require_direct_control_plane_user(principal, tenant.id).map_err(|error| {
            tracing::warn!(
                reason = ?error,
                auth_tenant_id = %auth.tenant_id,
                resolved_tenant_id = %tenant.id,
                code = "rbac.admin_control_plane_denied",
                boundary = RBAC_ADMIN_BOUNDARY,
                "RBAC admin bootstrap principal is not eligible for control-plane access"
            );
            ServerFnError::new("RBAC admin access is denied")
        })?;

        if auth.user_id.is_nil() {
            return Err(ServerFnError::new("RBAC admin access is denied"));
        }

        if !has_control_plane_read_permission(&auth.permissions) {
            return Err(ServerFnError::new(
                "settings:read or users:read required to load RBAC administration bootstrap",
            ));
        }

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let catalog = ModuleControlPlane::new(runtime_ctx.db().clone())
            .catalog(&registry)
            .map_err(|error| {
                rbac_admin_context_error(
                    error,
                    "module_catalog",
                    "RBAC module catalog is temporarily unavailable",
                )
            })?;
        let mut ownership = BTreeMap::new();
        for definition in catalog.definitions() {
            for permission in &definition.permissions {
                ownership
                    .entry(permission.key.clone())
                    .or_insert_with(|| definition.slug.clone());
            }
        }

        let policy_reader = runtime_ctx
            .shared_get::<SharedModuleEffectivePolicyReader>()
            .ok_or_else(|| ServerFnError::new("RBAC module policy is temporarily unavailable"))?;
        let policy = policy_reader.0.resolve(tenant.id).await.map_err(|error| {
            rbac_admin_context_error(
                error,
                "module_policy",
                "RBAC module policy is temporarily unavailable",
            )
        })?;
        let enabled_modules = policy
            .enabled_module_slugs()
            .into_iter()
            .collect::<BTreeSet<String>>();
        let availability = PermissionAvailability::new(ownership, enabled_modules);
        let catalog =
            load_tenant_permission_catalog_on(runtime_ctx.db(), tenant.id, Some(&availability))
                .await
                .map_err(|error| {
                    rbac_admin_context_error(
                        error,
                        "permissions",
                        "RBAC permission catalog is temporarily unavailable",
                    )
                })?;
        let mut groups = BTreeMap::<String, RbacModulePermissionGroup>::new();
        for item in catalog {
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
        let module_permissions = groups.into_values().collect();

        let mut granted_permissions = auth
            .permissions
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        granted_permissions.sort();
        granted_permissions.dedup();

        let locale = leptos_axum::extract::<RequestContext>()
            .await
            .ok()
            .map(|ctx| ctx.locale);
        let role_records = load_tenant_roles_overview_on(
            runtime_ctx.db(),
            tenant.id,
            Some(&availability),
            locale.as_deref(),
        )
        .await
        .map_err(|error| {
            rbac_admin_context_error(
                error,
                "roles",
                "RBAC role directory is temporarily unavailable",
            )
        })?;

        let roles = role_records
            .into_iter()
            .map(|record| RbacRoleInfo {
                id: record.id.map(|id| id.to_string()),
                slug: record.slug,
                display_name: record.display_name,
                description: record.description,
                is_system: record.is_system,
                permissions: record.permissions,
                inactive_permissions: record.inactive_permissions,
            })
            .collect();

        Ok(RbacAdminBootstrap {
            tenant_slug: tenant.slug,
            current_user_id: auth.user_id.to_string(),
            inferred_role: format!("{:?}", infer_user_role_from_permissions(&auth.permissions)),
            granted_permissions,
            module_permissions,
            roles,
        })
    }
    #[cfg(not(feature = "ssr"))]
    {
        Err(ServerFnError::new(
            "rustok-rbac-admin requires the `ssr` feature for native bootstrap",
        ))
    }
}
