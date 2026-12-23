use leptos::prelude::*;

#[cfg(feature = "ssr")]
use crate::model::{MUTATION_SCOPE_CHANGED, RbacModulePermissionGroup};
use crate::model::{
    RbacAdminBootstrap, RbacMutationScope, RbacRoleAssignment, RbacRoleCreation, RbacRoleDeletion,
    RbacRoleInfo, RbacRoleUpdate,
};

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

#[cfg(feature = "ssr")]
fn rbac_owner_codec_error(
    error: serde_json::Error,
    stage: &'static str,
    public_message: &'static str,
) -> ServerFnError {
    // A codec error may include the value that failed to decode. Log the
    // category and stage, not the value or raw serializer diagnostics.
    tracing::error!(
        category = ?error.classify(),
        stage,
        code = "rbac.admin_owner_codec_failed",
        boundary = RBAC_ADMIN_BOUNDARY,
        "RBAC owner payload could not be encoded or decoded"
    );
    ServerFnError::new(public_message)
}

#[server(prefix = "/api/fn", endpoint = "rbac/bootstrap")]
pub async fn fetch_bootstrap_native() -> Result<RbacAdminBootstrap, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use std::collections::BTreeMap;

        use rustok_api::{
            AuthContext, AuthPrincipalContext, HostRuntimeContext, RequestContext, TenantContext,
        };
        use rustok_core::infer_user_role_from_permissions;
        use rustok_rbac::{
            RbacControlPlanePrincipal, RbacWriteCapabilities,
            graphql::RbacModuleAvailabilityHandle, has_control_plane_read_permission,
            load_tenant_permission_catalog_on, load_tenant_roles_overview_on,
            require_direct_control_plane_user,
        };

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

        if auth.user_id.is_nil() || auth.session_id.is_nil() {
            return Err(ServerFnError::new("RBAC admin access is denied"));
        }

        if !has_control_plane_read_permission(&auth.permissions) {
            return Err(ServerFnError::new(
                "settings:read or users:read required to load RBAC administration bootstrap",
            ));
        }

        // The HTTP route validates at dispatch, but RBAC reads may finish
        // after a role, session or tenant is revoked. SSR resources may also
        // run on another task. Use the host's original protected read scope,
        // and only release the completed bootstrap if it remains admitted.
        let read_scope = leptos_axum::extract::<rustok_api::request::NativeReadScope>()
            .await
            .map_err(|error| {
                rbac_admin_context_error(
                    error,
                    "authority",
                    "RBAC read authority is temporarily unavailable",
                )
            })?;
        read_scope
            .read_authenticated(async move {
                let runtime_ctx = use_context::<HostRuntimeContext>().ok_or_else(|| {
                    ServerFnError::new("RBAC host context is temporarily unavailable")
                })?;
                let provider = runtime_ctx
                    .shared_get::<RbacModuleAvailabilityHandle>()
                    .ok_or_else(|| {
                        ServerFnError::new("RBAC module policy is temporarily unavailable")
                    })?;
                let availability = provider
                    .0
                    .permission_availability(&tenant.id)
                    .await
                    .map_err(|error| {
                        rbac_admin_context_error(
                            error,
                            "module_policy",
                            "RBAC module policy is temporarily unavailable",
                        )
                    })?;
                let catalog = load_tenant_permission_catalog_on(
                    runtime_ctx.db(),
                    tenant.id,
                    Some(&availability),
                )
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
                    let group = groups.entry(module_slug.clone()).or_insert_with(|| {
                        RbacModulePermissionGroup {
                            module_slug,
                            permissions: Vec::new(),
                            inactive_permissions: Vec::new(),
                        }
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
                        metadata_snapshot: record.metadata_snapshot,
                        slug: record.slug,
                        display_name: record.display_name,
                        description: record.description,
                        is_system: record.is_system,
                        permissions: record.permissions,
                        inactive_permissions: record.inactive_permissions,
                    })
                    .collect();

                let write = RbacWriteCapabilities::from_admitted_permissions(&auth.permissions);
                Ok(RbacAdminBootstrap {
                    role_assignment_history_allowed:
                        rustok_rbac::has_role_assignment_history_permission(&auth.permissions),
                    write_capabilities: crate::model::RbacWriteCapabilities {
                        manage_role_definitions: write.manage_role_definitions,
                        assign_user_roles: write.assign_user_roles,
                    },
                    mutation_scope: Some(RbacMutationScope::Native {
                        tenant_id: tenant.id,
                        session_id: auth.session_id,
                    }),
                    tenant_slug: tenant.slug,
                    current_user_id: auth.user_id.to_string(),
                    inferred_role: format!(
                        "{:?}",
                        infer_user_role_from_permissions(&auth.permissions)
                    ),
                    granted_permissions,
                    module_permissions,
                    roles,
                })
            })
            .await
            .map_err(|_| ServerFnError::new("RBAC read authority is temporarily unavailable"))?
    }
    #[cfg(not(feature = "ssr"))]
    {
        Err(ServerFnError::new(
            "rustok-rbac-admin requires the `ssr` feature for native bootstrap",
        ))
    }
}

#[cfg(feature = "ssr")]
async fn execute_scoped_owner_request(
    query: &str,
    variables: serde_json::Value,
    scope: RbacMutationScope,
) -> Result<serde_json::Value, ServerFnError> {
    use async_graphql::{EmptySubscription, Request, Schema, Variables};
    use rustok_api::{
        AuthContext, AuthPrincipalContext, HostRuntimeContext, RequestContext, TenantContext,
    };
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
    if !scope.matches_native(tenant.id, auth.session_id) {
        return Err(ServerFnError::new(MUTATION_SCOPE_CHANGED));
    }
    let request_context = leptos_axum::extract::<RequestContext>().await.ok();
    let locale = request_context
        .as_ref()
        .map(|context| context.locale.clone());
    let is_mutation = rustok_graphql::GraphqlRequest::<()>::new(query, None).is_mutation();

    let runtime = use_context::<HostRuntimeContext>()
        .ok_or_else(|| ServerFnError::new("RBAC host context is temporarily unavailable"))?;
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
        .data(module_availability);
    let builder = match request_context {
        Some(context) => builder.data(context),
        None => builder,
    };

    let response = builder
        .finish()
        .execute(Request::new(query).variables(Variables::from_json(variables)))
        .await;
    if let Some(error) = response.errors.first() {
        let extension = |key| match error.extensions.as_ref().and_then(|values| values.get(key)) {
            Some(async_graphql::Value::String(value)) => Some(value.as_str()),
            _ => None,
        };
        let code = extension("code");
        tracing::warn!(
            owner_code = ?code,
            code = "rbac.admin_owner_request_failed",
            boundary = RBAC_ADMIN_BOUNDARY,
            "RBAC admin request did not return a confirmed result"
        );
        return Err(ServerFnError::new(super::public_owner_error(
            &error.message,
            code,
            extension("outcome"),
            is_mutation,
            locale.as_deref(),
        )));
    }

    serde_json::to_value(response.data).map_err(|error| {
        rbac_owner_codec_error(
            error,
            "encode_owner_response",
            "RBAC owner response could not be read",
        )
    })
}

#[cfg(feature = "ssr")]
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct OwnerRoleInfo {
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

#[cfg(feature = "ssr")]
impl From<OwnerRoleInfo> for RbacRoleInfo {
    fn from(role: OwnerRoleInfo) -> Self {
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
        rbac_owner_codec_error(
            error,
            "decode_role_mutation",
            "RBAC role mutation was not confirmed",
        )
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
    scope: RbacMutationScope,
    draft: RbacRoleCreation,
) -> Result<RbacRoleInfo, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use super::documents::CREATE_ROLE_MUTATION;

        let data = execute_scoped_owner_request(
            CREATE_ROLE_MUTATION,
            serde_json::json!({ "input": &draft }),
            scope,
        )
        .await?;
        let role = decode_owner_role_mutation(data, "createRole")?;
        draft.confirm_receipt(role).map_err(ServerFnError::new)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (scope, draft);
        Err(ServerFnError::new(
            "Native RBAC mutations require the SSR adapter",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "rbac/update-role")]
pub async fn update_role_native(
    scope: RbacMutationScope,
    update: RbacRoleUpdate,
) -> Result<RbacRoleInfo, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use super::documents::{UPDATE_ROLE_MUTATION, role_update_variables};

        let data = execute_scoped_owner_request(
            UPDATE_ROLE_MUTATION,
            role_update_variables(&update),
            scope,
        )
        .await?;
        let role = decode_owner_role_mutation(data, "updateRole")?;
        update.confirm_receipt(role).map_err(ServerFnError::new)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (scope, update);
        Err(ServerFnError::new(
            "Native RBAC mutations require the SSR adapter",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "rbac/delete-role")]
pub async fn delete_role_native(
    scope: RbacMutationScope,
    target: RbacRoleDeletion,
) -> Result<(), ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use super::documents::{DELETE_ROLE_MUTATION, DeleteRoleData};

        let variables = serde_json::to_value(&target).map_err(|error| {
            rbac_owner_codec_error(
                error,
                "encode_delete_role",
                "RBAC role deletion could not be sent",
            )
        })?;
        let data = execute_scoped_owner_request(DELETE_ROLE_MUTATION, variables, scope).await?;
        let receipt: DeleteRoleData = serde_json::from_value(data).map_err(|error| {
            rbac_owner_codec_error(
                error,
                "decode_delete_role",
                "RBAC role deletion was not confirmed",
            )
        })?;
        receipt.confirm(&target.target).map_err(ServerFnError::new)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (scope, target);
        Err(ServerFnError::new(
            "Native RBAC mutations require the SSR adapter",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "rbac/assign-user-role")]
pub async fn assign_user_role_native(
    scope: RbacMutationScope,
    intent: RbacRoleAssignment,
) -> Result<(), ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use super::documents::{ASSIGN_USER_ROLE_MUTATION, AssignUserRoleData};

        let data = execute_scoped_owner_request(
            ASSIGN_USER_ROLE_MUTATION,
            serde_json::json!({ "input": &intent }),
            scope,
        )
        .await?;
        let receipt: AssignUserRoleData = serde_json::from_value(data).map_err(|error| {
            rbac_owner_codec_error(
                error,
                "decode_assign_role",
                "RBAC role assignment was not confirmed",
            )
        })?;
        receipt.confirm(&intent).map_err(ServerFnError::new)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (scope, intent);
        Err(ServerFnError::new(
            "Native RBAC mutations require the SSR adapter",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "rbac/assignable-user-roles")]
pub async fn assignable_roles_native(
    scope: RbacMutationScope,
    user_id: uuid::Uuid,
) -> Result<Vec<crate::model::AssignableRole>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use super::documents::{ASSIGNABLE_ROLES_QUERY, AssignableRolesData};
        let data = execute_scoped_owner_request(
            ASSIGNABLE_ROLES_QUERY,
            serde_json::json!({ "userId": user_id }),
            scope,
        )
        .await?;
        serde_json::from_value::<AssignableRolesData>(data)
            .map(|response| response.assignable_user_roles)
            .map_err(|error| {
                rbac_owner_codec_error(
                    error,
                    "decode_assignable_roles",
                    "Assignable roles could not be read",
                )
            })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (scope, user_id);
        Err(ServerFnError::new(
            "Native RBAC reads require the SSR adapter",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "rbac/role-assignment-history")]
pub async fn role_assignment_history_native(
    scope: RbacMutationScope,
    user_id: Option<uuid::Uuid>,
    actor_id: Option<uuid::Uuid>,
    after: Option<String>,
    occurred_from: Option<chrono::NaiveDate>,
    occurred_through: Option<chrono::NaiveDate>,
) -> Result<crate::model::RoleAssignmentHistoryPage, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use super::documents::{ROLE_ASSIGNMENT_HISTORY_QUERY, RoleAssignmentHistoryData};
        let data = execute_scoped_owner_request(
            ROLE_ASSIGNMENT_HISTORY_QUERY,
            serde_json::json!({
                "after": after,
                "userId": user_id,
                "actorId": actor_id,
                "occurredFrom": occurred_from,
                "occurredThrough": occurred_through,
            }),
            scope,
        )
        .await?;
        serde_json::from_value::<RoleAssignmentHistoryData>(data)
            .map(|response| response.rbac_role_assignment_history)
            .map_err(|error| {
                rbac_owner_codec_error(
                    error,
                    "decode_role_history",
                    "Invalid RBAC role history response",
                )
            })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (
            scope,
            user_id,
            actor_id,
            after,
            occurred_from,
            occurred_through,
        );
        Err(ServerFnError::new(
            "Native RBAC reads require the SSR adapter",
        ))
    }
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;

    #[test]
    fn malformed_role_receipt_does_not_expose_invalid_value() {
        let marker = "private-owner-value";
        let data = serde_json::json!({ "createRole": { "success": marker } });
        let error = decode_owner_role_mutation(data, "createRole").unwrap_err();
        assert!(
            error
                .to_string()
                .contains("RBAC role mutation was not confirmed")
        );
        assert!(!error.to_string().contains(marker));
    }
}
