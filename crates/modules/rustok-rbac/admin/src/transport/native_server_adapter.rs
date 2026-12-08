use leptos::prelude::*;

#[cfg(feature = "ssr")]
use crate::model::RbacModulePermissionGroup;
use crate::model::{RbacAdminBootstrap, RbacGrantReplacement, RbacRoleInfo, RbacRoleTarget};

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
                grant_snapshot: record.grant_snapshot,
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

#[cfg(feature = "ssr")]
async fn execute_owner_mutation(
    query: &str,
    variables: serde_json::Value,
) -> Result<serde_json::Value, ServerFnError> {
    use async_graphql::{EmptySubscription, Request, Schema, Variables};
    use rustok_api::{
        AuthContext, AuthPrincipalContext, HostRuntimeContext, RequestContext, TenantContext,
    };
    use rustok_core::i18n::Locale;
    use rustok_rbac::graphql::{
        RbacGraphqlRoleWriterHandle, RbacModuleAvailabilityHandle, RbacMutation,
        RbacMutationAuthorityHandle, RbacQuery,
    };

    let auth = leptos_axum::extract::<AuthContext>()
        .await
        .map_err(|error| {
            rbac_admin_context_error(error, "auth", "RBAC authentication context is unavailable")
        })?;
    let principal = leptos_axum::extract::<AuthPrincipalContext>()
        .await
        .map_err(|error| {
            rbac_admin_context_error(
                error,
                "principal_kind",
                "RBAC principal context is unavailable",
            )
        })?;
    let tenant = leptos_axum::extract::<TenantContext>()
        .await
        .map_err(|error| {
            rbac_admin_context_error(error, "tenant", "RBAC tenant context is unavailable")
        })?;
    let locale = leptos_axum::extract::<RequestContext>()
        .await
        .ok()
        .and_then(|context| Locale::parse(&context.locale))
        .unwrap_or_default();

    let runtime = expect_context::<HostRuntimeContext>();
    let authority = runtime
        .shared_get::<RbacMutationAuthorityHandle>()
        .ok_or_else(|| ServerFnError::new("RBAC mutation authority is temporarily unavailable"))?;
    let role_writer = runtime
        .shared_get::<RbacGraphqlRoleWriterHandle>()
        .ok_or_else(|| ServerFnError::new("RBAC role writer is temporarily unavailable"))?;
    let module_availability = runtime
        .shared_get::<RbacModuleAvailabilityHandle>()
        .ok_or_else(|| ServerFnError::new("RBAC module availability is temporarily unavailable"))?;

    let builder = Schema::build(RbacQuery, RbacMutation, EmptySubscription)
        .data(auth)
        .data(principal)
        .data(tenant)
        .data(runtime.db().clone())
        .data(authority)
        .data(role_writer)
        .data(module_availability)
        .data(locale);

    let response = builder
        .finish()
        .execute(Request::new(query).variables(Variables::from_json(variables)))
        .await;
    if let Some(error) = response.errors.first() {
        tracing::warn!(
            message = %error.message,
            code = "rbac.admin_owner_mutation_rejected",
            boundary = RBAC_ADMIN_BOUNDARY,
            "RBAC admin mutation was rejected by the owner"
        );
        return Err(ServerFnError::new(error.message.clone()));
    }

    serde_json::to_value(response.data).map_err(|error| {
        ServerFnError::new(format!("RBAC owner response could not be encoded: {error}"))
    })
}

#[cfg(feature = "ssr")]
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct OwnerRoleInfo {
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

#[cfg(feature = "ssr")]
impl From<OwnerRoleInfo> for RbacRoleInfo {
    fn from(role: OwnerRoleInfo) -> Self {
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

#[cfg(feature = "ssr")]
#[derive(serde::Deserialize)]
struct OwnerRoleMutationPayload {
    success: bool,
    role: Option<OwnerRoleInfo>,
}

#[cfg(feature = "ssr")]
fn decode_owner_role_mutation(
    data: serde_json::Value,
    field: &str,
) -> Result<RbacRoleInfo, ServerFnError> {
    let payload = data.get(field).cloned().ok_or_else(|| {
        ServerFnError::new("RBAC owner response omitted the role mutation payload")
    })?;
    let payload: OwnerRoleMutationPayload = serde_json::from_value(payload).map_err(|error| {
        ServerFnError::new(format!("RBAC owner role response was invalid: {error}"))
    })?;
    if !payload.success {
        return Err(ServerFnError::new("RBAC owner rejected the role mutation"));
    }
    payload
        .role
        .map(Into::into)
        .ok_or_else(|| ServerFnError::new("RBAC owner returned no role after mutation"))
}

#[server(prefix = "/api/fn", endpoint = "rbac/create-role")]
pub async fn create_role_native(
    name: String,
    slug: String,
    description: Option<String>,
    permissions: Vec<String>,
) -> Result<RbacRoleInfo, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use super::documents::CREATE_ROLE_MUTATION;

        let data = execute_owner_mutation(
            CREATE_ROLE_MUTATION,
            serde_json::json!({
                "input": {
                    "name": name,
                    "slug": slug,
                    "description": description,
                    "permissions": permissions,
                }
            }),
        )
        .await?;
        decode_owner_role_mutation(data, "createRole")
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (name, slug, description, permissions);
        Err(ServerFnError::new(
            "Native RBAC mutations require the SSR adapter",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "rbac/update-role")]
pub async fn update_role_native(
    target: RbacRoleTarget,
    name: String,
    description: Option<String>,
    grant_replacement: Option<RbacGrantReplacement>,
) -> Result<RbacRoleInfo, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use super::documents::UPDATE_ROLE_MUTATION;

        let data = execute_owner_mutation(
            UPDATE_ROLE_MUTATION,
            serde_json::json!({
                "input": {
                    "slug": target.slug,
                    "roleId": target.role_id,
                    "name": name,
                    "description": description,
                    "permissions": grant_replacement.as_ref().map(|patch| &patch.permissions),
                    "expectedGrantSnapshot": grant_replacement.as_ref().map(|patch| &patch.expected_snapshot),
                }
            }),
        )
        .await?;
        let role = decode_owner_role_mutation(data, "updateRole")?;
        target.confirm_update(role).map_err(ServerFnError::new)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (target, name, description, grant_replacement);
        Err(ServerFnError::new(
            "Native RBAC mutations require the SSR adapter",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "rbac/delete-role")]
pub async fn delete_role_native(target: RbacRoleTarget) -> Result<(), ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use super::documents::{DELETE_ROLE_MUTATION, DeleteRoleData};

        let variables = serde_json::to_value(&target).map_err(ServerFnError::new)?;
        let data = execute_owner_mutation(DELETE_ROLE_MUTATION, variables).await?;
        let receipt: DeleteRoleData = serde_json::from_value(data).map_err(ServerFnError::new)?;
        receipt.confirm(&target).map_err(ServerFnError::new)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = target;
        Err(ServerFnError::new(
            "Native RBAC mutations require the SSR adapter",
        ))
    }
}
