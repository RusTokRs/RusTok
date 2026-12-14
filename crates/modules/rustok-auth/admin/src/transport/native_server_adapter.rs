use leptos::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::{
    CreateOAuthAppInput, GraphqlUser, GraphqlUsersResponse, OAuthApp, UpdateOAuthAppInput,
    UserAdminScope, UserCreationFailure, UserDetailsSnapshot,
};

#[cfg(feature = "ssr")]
use crate::model::{
    AppType, GraphqlPageInfo, GraphqlUserEdge, GraphqlUsersConnection, USER_ADMIN_SCOPE_CHANGED,
};
#[cfg(feature = "ssr")]
use rustok_api::HostRuntimeContext;
#[cfg(feature = "ssr")]
use sea_orm::{ConnectionTrait, DbBackend, Statement};
#[cfg(feature = "ssr")]
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ApiError {
    ServerFn(String),
    Unauthorized,
    Http(String),
    Network,
    Graphql(String),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ServerFn(error) => write!(f, "{error}"),
            Self::Unauthorized => write!(f, "Unauthorized"),
            Self::Http(error) => write!(f, "HTTP error: {error}"),
            Self::Network => write!(f, "Network error"),
            Self::Graphql(error) => write!(f, "GraphQL error: {error}"),
        }
    }
}

impl std::error::Error for ApiError {}

impl From<ServerFnError> for ApiError {
    fn from(value: ServerFnError) -> Self {
        Self::ServerFn(value.to_string())
    }
}

#[cfg(feature = "ssr")]
fn server_error(message: impl Into<String>) -> ServerFnError {
    ServerFnError::ServerError(message.into())
}

#[cfg(feature = "ssr")]
fn require_auth_admin_tenant_scope(
    auth_tenant_id: Uuid,
    resolved_tenant_id: Uuid,
) -> Result<(), ServerFnError> {
    rustok_auth::require_auth_admin_tenant_match(auth_tenant_id, resolved_tenant_id).map_err(|_| {
        tracing::warn!(
            auth_tenant_id = %auth_tenant_id,
            resolved_tenant_id = %resolved_tenant_id,
            code = "auth.admin_tenant_scope_mismatch",
            boundary = "auth_admin_native_transport",
            "auth admin permissions cannot cross the resolved tenant boundary"
        );
        ServerFnError::new("Auth admin access is denied")
    })
}

#[cfg(feature = "ssr")]
struct AuthAdminRuntime {
    db: sea_orm::DatabaseConnection,
    host: HostRuntimeContext,
}

#[cfg(feature = "ssr")]
impl AuthAdminRuntime {
    fn from_host(host: HostRuntimeContext) -> Self {
        Self {
            db: host.db_clone(),
            host,
        }
    }

    fn module_runtime_extensions(
        &self,
    ) -> Result<std::sync::Arc<rustok_core::ModuleRuntimeExtensions>, ServerFnError> {
        self.host
            .shared_get::<std::sync::Arc<rustok_core::ModuleRuntimeExtensions>>()
            .ok_or_else(|| server_error("ModuleRuntimeExtensions not initialized"))
    }
}

#[server(prefix = "/api/fn", endpoint = "auth/graphql")]
pub(super) async fn auth_graphql(
    request: super::ServerGraphqlRequest,
) -> Result<Value, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        super::execute_server_graphql(request)
            .await
            .map_err(|err| ServerFnError::ServerError(err.to_string()))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = request;
        Err(ServerFnError::ServerError(
            "SSR feature not enabled".to_string(),
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/list-users")]
pub async fn list_users_native(
    page: i64,
    limit: i64,
    search: String,
    role: String,
    status: String,
) -> Result<GraphqlUsersResponse, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use base64::{Engine, engine::general_purpose::STANDARD};
        use leptos::prelude::expect_context;
        use rustok_api::Permission;
        use rustok_api::{AuthContext, TenantContext, has_effective_permission};

        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(|err| server_error(err.to_string()))?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(|err| server_error(err.to_string()))?;
        require_auth_admin_tenant_scope(auth.tenant_id, tenant.id)?;

        if !has_effective_permission(&auth.permissions, &Permission::USERS_LIST) {
            return Err(ServerFnError::new("users:list required"));
        }

        let app_ctx = AuthAdminRuntime::from_host(expect_context::<HostRuntimeContext>());
        let backend = app_ctx.db.get_database_backend();
        let page = page.max(1);
        let limit = limit.clamp(1, crate::core::USER_LIST_MAX_PAGE_SIZE as i64);
        let offset = crate::core::user_list_offset(page, limit)
            .ok_or_else(|| server_error("User directory page is out of range"))?;
        let search = search.trim();
        let role_slug = rustok_auth::validation::normalize_user_role_filter(&role)
            .map_err(|error| server_error(error.to_string()))?;
        let status = match crate::core::user_list_status(&status) {
            Some(status) => Some(status),
            None if status.trim().is_empty() => None,
            None => return Err(server_error("Unsupported user status")),
        };

        let placeholder = |index: usize| match backend {
            DbBackend::Sqlite => format!("?{index}"),
            _ => format!("${index}"),
        };

        let mut values = Vec::new();
        let mut conditions = Vec::new();
        if let Some(role_slug) = role_slug {
            // The shared, bound subquery comes first so its placeholder positions
            // remain intact when the outer directory filters add their values.
            let membership = backend.build(&rustok_rbac::tenant_role_user_ids_query(
                tenant.id, &role_slug,
            ));
            conditions.push(format!("u.id IN ({})", membership.sql));
            if let Some(bindings) = membership.values {
                values.extend(bindings.0);
            }
        }
        conditions.push(format!("u.tenant_id = {}", placeholder(values.len() + 1)));
        values.push(tenant.id.into());
        let mut next_index = values.len() + 1;

        if let Some(status) = status {
            conditions.push(format!(
                "LOWER(CAST(u.status AS TEXT)) = {}",
                placeholder(next_index)
            ));
            values.push(status.into());
            next_index += 1;
        }

        if !search.is_empty() {
            let search_placeholder = placeholder(next_index);
            conditions.push(format!(
                "(u.email LIKE {search_placeholder} ESCAPE '|' OR u.name LIKE {search_placeholder} ESCAPE '|')"
            ));
            values.push(rustok_auth::validation::literal_user_search_pattern(search).into());
            next_index += 1;
        }

        let where_sql = conditions.join(" AND ");

        let count_statement = Statement::from_sql_and_values(
            backend,
            format!(
                r#"
                SELECT COUNT(*) AS total_count
                FROM users u
                WHERE {where_sql}
                "#
            ),
            values.clone(),
        );

        let total_count = app_ctx
            .db
            .query_one_raw(count_statement)
            .await
            .map_err(|err| server_error(err.to_string()))?
            .ok_or_else(|| server_error("User directory count is unavailable"))?
            .try_get::<i64>("", "total_count")
            .map_err(|err| server_error(err.to_string()))?;

        let mut page_values = values;
        let limit_placeholder = placeholder(next_index);
        page_values.push(limit.into());
        next_index += 1;
        let offset_placeholder = placeholder(next_index);
        page_values.push(offset.into());

        let page_statement = Statement::from_sql_and_values(
            backend,
            format!(
                r#"
                SELECT
                    u.id,
                    u.email,
                    u.name,
                    u.status,
                    u.created_at
                FROM users u
                WHERE {where_sql}
                ORDER BY u.created_at ASC, u.id ASC
                LIMIT {limit_placeholder}
                OFFSET {offset_placeholder}
                "#
            ),
            page_statement_values(page_values),
        );

        let rows = app_ctx
            .db
            .query_all_raw(page_statement)
            .await
            .map_err(|err| server_error(err.to_string()))?;
        let user_ids = rows
            .iter()
            .map(|row| row.try_get::<Uuid>("", "id"))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| server_error(err.to_string()))?;
        // Project the bounded page in one RBAC query, not once per user.
        let mut primary_roles =
            rustok_rbac::resolve_persisted_role_slugs_on(&app_ctx.db, tenant.id, &user_ids)
                .await
                .map_err(|err| server_error(err.to_string()))?;
        let edges = rows
            .into_iter()
            .zip(user_ids)
            .enumerate()
            .map(|(index, (row, user_id))| {
                let role = primary_roles
                    .remove(&user_id)
                    .ok_or_else(|| server_error("User directory changed; reload the page"))?;
                Ok(GraphqlUserEdge {
                    node: GraphqlUser {
                        id: user_id.to_string(),
                        email: row
                            .try_get("", "email")
                            .map_err(|err| server_error(err.to_string()))?,
                        name: row
                            .try_get("", "name")
                            .map_err(|err| server_error(err.to_string()))?,
                        role,
                        status: row
                            .try_get::<rustok_core::UserStatus>("", "status")
                            .map(|value| value.to_string())
                            .map_err(|err| server_error(err.to_string()))?,
                        created_at: row
                            .try_get::<chrono::DateTime<chrono::FixedOffset>>("", "created_at")
                            .map(|value| value.to_rfc3339())
                            .map_err(|err| server_error(err.to_string()))?,
                        tenant_name: None,
                    },
                    cursor: STANDARD.encode((offset + index as i64).to_string()),
                })
            })
            .collect::<Result<Vec<_>, ServerFnError>>()?;

        Ok(GraphqlUsersResponse {
            users: GraphqlUsersConnection {
                edges,
                page_info: GraphqlPageInfo { total_count },
            },
        })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (page, limit, search, role, status);
        Err(ServerFnError::new(
            "admin/list-users requires the `ssr` feature",
        ))
    }
}

#[cfg(feature = "ssr")]
fn page_statement_values(vals: Vec<sea_orm::Value>) -> Vec<sea_orm::Value> {
    vals
}

#[cfg(feature = "ssr")]
fn api_base_url() -> String {
    super::api_base_url()
}

#[cfg(feature = "ssr")]
fn require_auth_rest_ok(response: reqwest::Response) -> Result<reqwest::Response, ServerFnError> {
    let status = response.status();
    if status == reqwest::StatusCode::OK {
        return Ok(response);
    }
    // Keep user-facing failures stable and do not expose a proxy response body.
    if matches!(
        status,
        reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN
    ) {
        return Err(server_error("Unauthorized"));
    }
    Err(server_error(format!(
        "Auth HTTP request failed with status {status}"
    )))
}

#[server(prefix = "/api/fn", endpoint = "admin/user-details")]
pub async fn user_details_native(id: String) -> Result<UserDetailsSnapshot, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::Permission;
        use rustok_api::{AuthContext, TenantContext, has_effective_permission};

        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(|err| server_error(err.to_string()))?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(|err| server_error(err.to_string()))?;
        require_auth_admin_tenant_scope(auth.tenant_id, tenant.id)?;

        if !has_effective_permission(&auth.permissions, &Permission::USERS_READ) {
            return Err(ServerFnError::new("users:read required"));
        }

        let user_id =
            Uuid::parse_str(&id).map_err(|err| server_error(format!("invalid user id: {err}")))?;
        if user_id.is_nil() {
            return Err(server_error("user id must not be nil"));
        }
        let app_ctx = AuthAdminRuntime::from_host(expect_context::<HostRuntimeContext>());

        let backend = app_ctx.db.get_database_backend();
        let (user_param, tenant_param) = match backend {
            DbBackend::Sqlite => ("?1", "?2"),
            _ => ("$1", "$2"),
        };
        let statement = Statement::from_sql_and_values(
            backend,
            format!(
                "SELECT u.email, u.name, u.status, u.created_at, t.name AS tenant_name
                 FROM users u
                 JOIN tenants t ON t.id = u.tenant_id
                 WHERE u.id = {user_param} AND u.tenant_id = {tenant_param}"
            ),
            vec![user_id.into(), tenant.id.into()],
        );

        let user = match app_ctx
            .db
            .query_one_raw(statement)
            .await
            .map_err(|err| server_error(err.to_string()))?
        {
            Some(row) => {
                let mut primary_roles = rustok_rbac::resolve_persisted_role_slugs_on(
                    &app_ctx.db,
                    tenant.id,
                    &[user_id],
                )
                .await
                .map_err(|err| server_error(err.to_string()))?;
                primary_roles
                    .remove(&user_id)
                    .map(|role| {
                        Ok::<_, ServerFnError>(GraphqlUser {
                            id: user_id.to_string(),
                            email: row
                                .try_get("", "email")
                                .map_err(|err| server_error(err.to_string()))?,
                            name: row
                                .try_get("", "name")
                                .map_err(|err| server_error(err.to_string()))?,
                            role,
                            status: row
                                .try_get::<rustok_core::UserStatus>("", "status")
                                .map(|value| value.to_string())
                                .map_err(|err| server_error(err.to_string()))?,
                            created_at: row
                                .try_get::<chrono::DateTime<chrono::FixedOffset>>("", "created_at")
                                .map(|value| value.to_rfc3339())
                                .map_err(|err| server_error(err.to_string()))?,
                            tenant_name: row
                                .try_get("", "tenant_name")
                                .map_err(|err| server_error(err.to_string()))?,
                        })
                    })
                    .transpose()?
            }
            None => None,
        };

        // A UI hint only; the RBAC reader still checks its own live session
        // and tenant authority before and after every page read.
        let role_history_allowed = !auth.user_id.is_nil()
            && !auth.session_id.is_nil()
            && rustok_rbac::has_role_assignment_history_permission(&auth.permissions)
            && leptos_axum::extract::<rustok_api::AuthPrincipalContext>()
                .await
                .is_ok_and(|principal| principal.kind.is_direct_user());
        Ok(UserDetailsSnapshot {
            user,
            role_history_allowed,
            scope: (!auth.session_id.is_nil()).then_some(UserAdminScope::Native {
                tenant_id: tenant.id,
                session_id: auth.session_id,
            }),
        })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = id;
        Err(ServerFnError::new(
            "admin/user-details requires the `ssr` feature",
        ))
    }
}

#[cfg(feature = "ssr")]
fn user_from_mutation_record(record: rustok_auth::UserMutationRecord) -> GraphqlUser {
    GraphqlUser {
        id: record.id.to_string(),
        email: record.email,
        name: record.name,
        role: record.role,
        status: record.status,
        created_at: record.created_at.to_rfc3339(),
        tenant_name: record.tenant_name,
    }
}

#[cfg(feature = "ssr")]
fn invite_from_record(record: rustok_auth::UserInviteRecord) -> crate::model::UserInvite {
    use crate::model::UserInviteStatus;
    crate::model::UserInvite {
        status: match record.status {
            rustok_auth::UserInviteStatus::Issued => UserInviteStatus::Issued,
            rustok_auth::UserInviteStatus::Used => UserInviteStatus::Used,
            rustok_auth::UserInviteStatus::Expired => UserInviteStatus::Expired,
            rustok_auth::UserInviteStatus::Revoked => UserInviteStatus::Revoked,
        },
        id: record.id.to_string(),
        email: record.email,
        role: record.role,
        issued_by: record.issued_by.map(|id| id.to_string()),
        expires_at: record.expires_at.to_rfc3339(),
        revoked_at: record.revoked_at.map(|at| at.to_rfc3339()),
        created_at: record.created_at.to_rfc3339(),
        consumed_at: record.consumed_at.map(|at| at.to_rfc3339()),
    }
}

#[cfg(feature = "ssr")]
async fn bind_admin_credential(
    extensions: &rustok_core::ModuleRuntimeExtensions,
    auth: &rustok_api::AuthContext,
    locale: Option<String>,
) -> Result<rustok_auth::AuthAdminMutationContext, ServerFnError> {
    let principal = leptos_axum::extract::<rustok_api::AuthPrincipalContext>()
        .await
        .map_err(|_| server_error("Authenticated principal context is required".to_string()))?;
    let resolver = extensions
        .get::<rustok_auth::AuthAdminCredentialResolverHandle>()
        .ok_or_else(|| server_error("Auth admin credential resolver is unavailable".to_string()))?;
    resolver
        .0
        .bind(
            rustok_auth::AdminCredentialRequest {
                tenant_id: auth.tenant_id,
                user_id: auth.user_id,
                session_id: auth.session_id,
                client_id: auth.client_id,
                grant_type: &auth.grant_type,
                scopes: &auth.scopes,
            },
            principal.kind,
            locale,
        )
        .map_err(|_| server_error("Auth admin credential binding failed".to_string()))
}

#[cfg(feature = "ssr")]
async fn extract_auth_admin_tenant()
-> Result<(rustok_api::AuthContext, rustok_api::TenantContext), ServerFnError> {
    let auth = leptos_axum::extract::<rustok_api::AuthContext>()
        .await
        .map_err(|_| ServerFnError::new("Auth admin access is denied"))?;
    let tenant = leptos_axum::extract::<rustok_api::TenantContext>()
        .await
        .map_err(|_| ServerFnError::new("Auth admin access is denied"))?;
    require_auth_admin_tenant_scope(auth.tenant_id, tenant.id)?;
    Ok((auth, tenant))
}

#[cfg(feature = "ssr")]
async fn user_mutation_context(
    expected_scope: &UserAdminScope,
) -> Result<
    (
        rustok_auth::AuthAdminMutationContext,
        rustok_auth::UserAdminMutationRuntime,
    ),
    ServerFnError,
> {
    use leptos::prelude::expect_context;

    let (auth, tenant_context) = extract_auth_admin_tenant().await?;
    if !expected_scope.matches_native(tenant_context.id, auth.session_id) {
        return Err(server_error(USER_ADMIN_SCOPE_CHANGED));
    }
    let locale = leptos_axum::extract::<rustok_api::RequestContext>()
        .await
        .map_or(tenant_context.default_locale, |request_context| {
            request_context.locale
        });
    let app_ctx = AuthAdminRuntime::from_host(expect_context::<HostRuntimeContext>());
    let extensions = app_ctx.module_runtime_extensions()?;
    let runtime = extensions
        .get::<rustok_auth::UserAdminMutationRuntime>()
        .cloned()
        .ok_or_else(|| {
            server_error(
                "UserAdminMutationRuntime is not registered; initialize shared host runtime providers",
            )
        })?;
    Ok((
        bind_admin_credential(&extensions, &auth, Some(locale)).await?,
        runtime,
    ))
}

#[cfg(feature = "ssr")]
fn classify_native_user_creation_failure(
    error: rustok_auth::AuthAdminMutationError,
) -> UserCreationFailure {
    use rustok_auth::AuthAdminMutationError;
    match error {
        AuthAdminMutationError::Validation(_)
        | AuthAdminMutationError::Conflict(_)
        | AuthAdminMutationError::CustomFieldsValidation(_) => UserCreationFailure::InvalidInput,
        AuthAdminMutationError::Unauthorized
        | AuthAdminMutationError::Forbidden(_)
        | AuthAdminMutationError::NotFound(_) => UserCreationFailure::Rejected,
        AuthAdminMutationError::Internal(message) => {
            tracing::error!(error = %message, "User creation outcome is unconfirmed");
            UserCreationFailure::Unconfirmed
        }
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/create-user")]
pub async fn create_user_native(
    scope: UserAdminScope,
    input: crate::model::CreateUserInput,
) -> Result<Result<GraphqlUser, UserCreationFailure>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (context, runtime) = user_mutation_context(&scope).await?;
        let result = runtime
            .port()
            .create_user(
                &context,
                rustok_auth::CreateUserCommand {
                    email: input.email,
                    password: input.password,
                    name: input.name,
                    role_target: input.role_target.map(|target| rustok_auth::UserRoleTarget {
                        id: target.id,
                        slug: target.slug,
                    }),
                    status: input.status,
                    custom_fields: None,
                },
            )
            .await
            .map(user_from_mutation_record)
            .map_err(classify_native_user_creation_failure);
        Ok(result)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (scope, input);
        Err(ServerFnError::new(
            "admin/create-user requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/user-role-choices")]
pub async fn user_role_choices_native(
    scope: UserAdminScope,
    target_user_id: Option<uuid::Uuid>,
) -> Result<Vec<crate::model::UserRoleChoice>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (context, runtime) = user_mutation_context(&scope).await?;
        runtime
            .port()
            .list_user_role_choices(&context, target_user_id)
            .await
            .map(|roles| {
                roles
                    .into_iter()
                    .map(|role| crate::model::UserRoleChoice {
                        id: role.id,
                        slug: role.slug,
                        display_name: role.display_name,
                    })
                    .collect()
            })
            .map_err(|error| {
                if matches!(error, rustok_auth::AuthAdminMutationError::Internal(_)) {
                    tracing::error!(%error, "User role choices lookup failed");
                    server_error("User role choices are temporarily unavailable")
                } else {
                    server_error(error.to_string())
                }
            })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (scope, target_user_id);
        Err(ServerFnError::new(
            "admin/user-role-choices requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/invite-role-choices")]
pub async fn invite_role_choices_native(
    scope: UserAdminScope,
) -> Result<Vec<crate::model::UserRoleChoice>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (context, runtime) = user_mutation_context(&scope).await?;
        runtime
            .port()
            .list_invite_role_choices(&context)
            .await
            .map(|roles| {
                roles
                    .into_iter()
                    .map(|role| crate::model::UserRoleChoice {
                        id: role.id,
                        slug: role.slug,
                        display_name: role.display_name,
                    })
                    .collect()
            })
            .map_err(|error| {
                if matches!(error, rustok_auth::AuthAdminMutationError::Internal(_)) {
                    tracing::error!(%error, "Invitation role choices lookup failed");
                    server_error("Invitation role choices are temporarily unavailable")
                } else {
                    server_error(error.to_string())
                }
            })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = scope;
        Err(ServerFnError::new(
            "admin/invite-role-choices requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/update-user")]
pub async fn update_user_native(
    scope: UserAdminScope,
    id: String,
    input: crate::model::UpdateUserInput,
) -> Result<Option<GraphqlUser>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let id = Uuid::parse_str(&id).map_err(|error| server_error(error.to_string()))?;
        if id.is_nil() {
            return Err(server_error("user id must not be nil"));
        }
        let (context, runtime) = user_mutation_context(&scope).await?;
        runtime
            .port()
            .update_user(
                &context,
                rustok_auth::UpdateUserCommand {
                    id,
                    email: None,
                    password: None,
                    name: input.name,
                    role_target: input.role_target.map(|role| rustok_auth::UserRoleTarget {
                        id: role.id,
                        slug: role.slug,
                    }),
                    status: input.status,
                    custom_fields: None,
                },
            )
            .await
            .map(user_from_mutation_record)
            .map(Some)
            .map_err(|error| server_error(error.to_string()))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (scope, id, input);
        Err(ServerFnError::new(
            "admin/update-user requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/delete-user")]
pub async fn delete_user_native(scope: UserAdminScope, id: String) -> Result<bool, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let id = Uuid::parse_str(&id).map_err(|error| server_error(error.to_string()))?;
        if id.is_nil() {
            return Err(server_error("user id must not be nil"));
        }
        let (context, runtime) = user_mutation_context(&scope).await?;
        runtime
            .port()
            .delete_user(&context, id)
            .await
            .map(|()| true)
            .map_err(|error| server_error(error.to_string()))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (scope, id);
        Err(ServerFnError::new(
            "admin/delete-user requires the `ssr` feature",
        ))
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SuccessPayload {
    pub success: bool,
}

#[server(prefix = "/api/fn", endpoint = "admin/issue-user-invite")]
pub async fn issue_user_invite_native(
    scope: UserAdminScope,
    input: crate::model::IssueUserInviteInput,
) -> Result<crate::model::IssuedUserInvite, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (context, runtime) = user_mutation_context(&scope).await?;
        runtime
            .port()
            .issue_user_invite(
                &context,
                rustok_auth::IssueUserInviteCommand {
                    email: input.email,
                    role: None,
                    role_target: input.role_target.map(|target| rustok_auth::UserRoleTarget {
                        id: target.id,
                        slug: target.slug,
                    }),
                },
            )
            .await
            .map(|issued| crate::model::IssuedUserInvite {
                invite: invite_from_record(issued.invite),
                token: issued.token,
            })
            .map_err(|error| server_error(error.to_string()))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (scope, input);
        Err(ServerFnError::new(
            "admin/issue-user-invite requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/revoke-user-invite")]
pub async fn revoke_user_invite_native(
    scope: UserAdminScope,
    id: String,
) -> Result<crate::model::UserInvite, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let id = Uuid::parse_str(&id).map_err(|error| server_error(error.to_string()))?;
        if id.is_nil() {
            return Err(server_error("invite id must not be nil"));
        }
        let (context, runtime) = user_mutation_context(&scope).await?;
        runtime
            .port()
            .revoke_user_invite(&context, id)
            .await
            .map(invite_from_record)
            .map_err(|error| server_error(error.to_string()))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (scope, id);
        Err(ServerFnError::new(
            "admin/revoke-user-invite requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/user-invite-ledger", input = leptos::server_fn::codec::Json)]
pub async fn user_invite_ledger_native(
    scope: UserAdminScope,
    status: Option<crate::model::UserInviteStatus>,
    after: Option<uuid::Uuid>,
    filters: crate::model::InviteLedgerFilters,
) -> Result<crate::model::UserInviteLedgerPage, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use crate::model::UserInviteStatus;
        let (context, runtime) = user_mutation_context(&scope).await?;
        runtime
            .port()
            .list_user_invites(
                &context,
                rustok_auth::UserInviteLedgerQuery {
                    limit: crate::model::INVITE_LEDGER_PAGE_SIZE as u64,
                    status: status.map(|status| match status {
                        UserInviteStatus::Issued => rustok_auth::UserInviteStatus::Issued,
                        UserInviteStatus::Used => rustok_auth::UserInviteStatus::Used,
                        UserInviteStatus::Expired => rustok_auth::UserInviteStatus::Expired,
                        UserInviteStatus::Revoked => rustok_auth::UserInviteStatus::Revoked,
                    }),
                    after,
                    search: filters.search,
                    issued_from: filters.issued_from,
                    issued_through: filters.issued_through,
                },
            )
            .await
            .map(|page| crate::model::UserInviteLedgerPage {
                items: page.items.into_iter().map(invite_from_record).collect(),
                next_after: page.next_after,
            })
            .map_err(|error| server_error(error.to_string()))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (scope, status, after, filters);
        Err(ServerFnError::new(
            "admin/user-invite-ledger requires the `ssr` feature",
        ))
    }
}

#[cfg(feature = "ssr")]
static HTTP_CLIENT: std::sync::LazyLock<Result<reqwest::Client, reqwest::Error>> =
    std::sync::LazyLock::new(|| {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(10))
            .build()
    });

#[cfg(feature = "ssr")]
fn auth_rest_client() -> Result<&'static reqwest::Client, ServerFnError> {
    HTTP_CLIENT
        .as_ref()
        .map_err(|_| server_error("Auth REST client is unavailable"))
}

/// Credential ingress is attached to the server function's generated route.
#[cfg(feature = "ssr")]
pub const CHANGE_PASSWORD_SERVER_FN_PATH: &str =
    <ChangePasswordNative as leptos::server_fn::ServerFn>::PATH;

#[server(prefix = "/api/fn", endpoint = "admin/change-password")]
pub async fn change_password_native(
    token: String,
    tenant: String,
    current_password: String,
    new_password: String,
) -> Result<SuccessPayload, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};

        #[derive(Deserialize)]
        struct RestStatusResponse {
            status: String,
        }

        let response = auth_rest_client()?
            .post(format!("{}/api/auth/change-password", api_base_url()))
            .header(AUTHORIZATION, format!("Bearer {token}"))
            .header(CONTENT_TYPE, "application/json")
            .header(rustok_graphql::TENANT_HEADER, tenant)
            .json(&serde_json::json!({
                "current_password": current_password,
                "new_password": new_password,
            }))
            .send()
            .await
            .map_err(ServerFnError::new)?;

        let response = require_auth_rest_ok(response)?;
        let payload = response
            .json::<RestStatusResponse>()
            .await
            .map_err(ServerFnError::new)?;

        Ok(SuccessPayload {
            success: payload.status == "ok",
        })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (token, tenant, current_password, new_password);
        Err(ServerFnError::new(
            "admin/change-password requires the `ssr` feature",
        ))
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProfileUser {
    pub id: String,
    pub email: String,
    pub name: Option<String>,
    pub role: String,
}

#[server(prefix = "/api/fn", endpoint = "admin/update-profile")]
pub async fn update_profile_native(
    token: String,
    tenant: String,
    name: String,
) -> Result<ProfileUser, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};

        #[derive(Deserialize)]
        struct RestProfileUser {
            id: String,
            email: String,
            name: Option<String>,
            role: String,
        }

        let response = auth_rest_client()?
            .post(format!("{}/api/auth/profile", api_base_url()))
            .header(AUTHORIZATION, format!("Bearer {token}"))
            .header(CONTENT_TYPE, "application/json")
            .header(rustok_graphql::TENANT_HEADER, tenant)
            .json(&serde_json::json!({ "name": name }))
            .send()
            .await
            .map_err(ServerFnError::new)?;

        let response = require_auth_rest_ok(response)?;
        let user = response
            .json::<RestProfileUser>()
            .await
            .map_err(ServerFnError::new)?;

        Ok(ProfileUser {
            id: user.id,
            email: user.email,
            name: user.name,
            role: user.role,
        })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (token, tenant, name);
        Err(ServerFnError::new(
            "admin/update-profile requires the `ssr` feature",
        ))
    }
}

#[cfg(feature = "ssr")]
fn parse_app_type(value: &str) -> AppType {
    match value {
        "embedded" => AppType::Embedded,
        "first_party" => AppType::FirstParty,
        "mobile" => AppType::Mobile,
        "service" => AppType::Service,
        _ => AppType::ThirdParty,
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/list-oauth-apps")]
pub async fn list_oauth_apps_native(scope: UserAdminScope, limit: i64) -> Result<Vec<OAuthApp>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (context, runtime) = oauth_mutation_context(&scope).await?;
        let limit = u64::try_from(limit.clamp(1, 100))
            .map_err(|_| server_error("OAuth app limit is out of range"))?;
        let records = runtime
            .port()
            .list_oauth_apps(&context, None, limit)
            .await
            .map_err(|error| server_error(error.to_string()))?;
        Ok(records
            .into_iter()
            .map(oauth_app_from_mutation_record)
            .collect())
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (scope, limit);
        Err(ServerFnError::new(
            "admin/list-oauth-apps requires the `ssr` feature",
        ))
    }
}

#[cfg(feature = "ssr")]
fn oauth_app_from_mutation_record(record: rustok_auth::OAuthAppMutationRecord) -> OAuthApp {
    let app_type = parse_app_type(&record.app_type);
    let is_manual = !record.auto_created;
    let can_manage = is_manual
        && matches!(
            record.app_type.as_str(),
            "third_party" | "mobile" | "service"
        );
    OAuthApp {
        id: record.id,
        name: record.name,
        slug: record.slug,
        description: record.description,
        icon_url: record.icon_url,
        app_type,
        client_id: record.client_id,
        redirect_uris: record.redirect_uris,
        scopes: record.scopes,
        grant_types: record.grant_types,
        granted_permissions: record.granted_permissions,
        manifest_ref: record.manifest_ref.clone(),
        auto_created: record.auto_created,
        managed_by_manifest: record.auto_created && record.manifest_ref.is_some(),
        is_active: record.is_active,
        can_edit: can_manage,
        can_rotate_secret: record.can_rotate_secret,
        can_revoke: can_manage,
        active_token_count: record.active_token_count,
        last_used_at: record.last_used_at,
        created_at: record.created_at,
    }
}

#[cfg(feature = "ssr")]
async fn oauth_mutation_context(expected_scope: &UserAdminScope) -> Result<
    (
        rustok_auth::AuthAdminMutationContext,
        rustok_auth::OAuthAdminRuntime,
    ),
    ServerFnError,
> {
    use leptos::prelude::expect_context;
    use rustok_api::RequestContext;

    let (auth, tenant) = extract_auth_admin_tenant().await?;
    if !expected_scope.matches_native(tenant.id, auth.session_id) {
        return Err(server_error(USER_ADMIN_SCOPE_CHANGED));
    }
    let request_context = leptos_axum::extract::<RequestContext>()
        .await
        .map_err(|error| server_error(error.to_string()))?;
    let app_ctx = AuthAdminRuntime::from_host(expect_context::<HostRuntimeContext>());
    let extensions = app_ctx.module_runtime_extensions()?;
    let runtime = extensions
        .get::<rustok_auth::OAuthAdminRuntime>()
        .cloned()
        .ok_or_else(|| {
            server_error(
                "OAuthAdminRuntime is not registered; initialize shared host runtime providers",
            )
        })?;

    Ok((
        bind_admin_credential(&extensions, &auth, Some(request_context.locale)).await?,
        runtime,
    ))
}

#[server(prefix = "/api/fn", endpoint = "admin/create-oauth-app")]
pub async fn create_oauth_app_native(
    scope: UserAdminScope, input: CreateOAuthAppInput,
) -> Result<super::CreateOAuthAppResult, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (context, runtime) = oauth_mutation_context(&scope).await?;
        let result = runtime
            .port()
            .create_oauth_app(
                &context,
                rustok_auth::CreateOAuthAppCommand {
                    name: input.name,
                    slug: input.slug,
                    description: input.description,
                    icon_url: input.icon_url,
                    app_type: match input.app_type {
                        AppType::Embedded => "embedded",
                        AppType::FirstParty => "first_party",
                        AppType::Mobile => "mobile",
                        AppType::Service => "service",
                        AppType::ThirdParty => "third_party",
                    }
                    .to_string(),
                    redirect_uris: input.redirect_uris.unwrap_or_default(),
                    scopes: input.scopes,
                    grant_types: input.grant_types,
                    granted_permissions: input.granted_permissions,
                },
            )
            .await
            .map_err(|error| server_error(error.to_string()))?;
        Ok(super::CreateOAuthAppResult {
            app: oauth_app_from_mutation_record(result.app),
            client_secret: result.client_secret,
        })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (scope, input);
        Err(ServerFnError::new(
            "admin/create-oauth-app requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/update-oauth-app")]
pub async fn update_oauth_app_native(
    scope: UserAdminScope, id: uuid::Uuid,
    input: UpdateOAuthAppInput,
) -> Result<OAuthApp, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        if id.is_nil() {
            return Err(server_error("oauth app id must not be nil"));
        }
        let (context, runtime) = oauth_mutation_context(&scope).await?;
        let result = runtime
            .port()
            .update_oauth_app(
                &context,
                rustok_auth::UpdateOAuthAppCommand {
                    id,
                    name: input.name,
                    description: input.description,
                    icon_url: input.icon_url,
                    redirect_uris: input.redirect_uris,
                    scopes: input.scopes,
                    grant_types: input.grant_types,
                    granted_permissions: input.granted_permissions,
                },
            )
            .await
            .map_err(|error| server_error(error.to_string()))?;
        Ok(oauth_app_from_mutation_record(result))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (scope, id, input);
        Err(ServerFnError::new(
            "admin/update-oauth-app requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/rotate-oauth-app-secret")]
pub async fn rotate_oauth_app_secret_native(
    scope: UserAdminScope, id: uuid::Uuid,
) -> Result<super::RotateOAuthAppSecretResult, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        if id.is_nil() {
            return Err(server_error("oauth app id must not be nil"));
        }
        let (context, runtime) = oauth_mutation_context(&scope).await?;
        let result = runtime
            .port()
            .rotate_oauth_app_secret(&context, id)
            .await
            .map_err(|error| server_error(error.to_string()))?;
        Ok(super::RotateOAuthAppSecretResult {
            app: oauth_app_from_mutation_record(result.app),
            client_secret: result.client_secret,
        })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (scope, id);
        Err(ServerFnError::new(
            "admin/rotate-oauth-app-secret requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/revoke-oauth-app")]
pub async fn revoke_oauth_app_native(scope: UserAdminScope, id: uuid::Uuid) -> Result<uuid::Uuid, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        if id.is_nil() {
            return Err(server_error("oauth app id must not be nil"));
        }
        let (context, runtime) = oauth_mutation_context(&scope).await?;
        runtime
            .port()
            .revoke_oauth_app(&context, id)
            .await
            .map(|app| app.id)
            .map_err(|error| server_error(error.to_string()))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (scope, id);
        Err(ServerFnError::new(
            "admin/revoke-oauth-app requires the `ssr` feature",
        ))
    }
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::{oauth_app_from_mutation_record, require_auth_admin_tenant_scope};
    use chrono::Utc;
    use rustok_auth::OAuthAppMutationRecord;
    use uuid::Uuid;

    #[test]
    fn auth_admin_scope_requires_matching_tenant() {
        let tenant_id = Uuid::new_v4();
        assert!(require_auth_admin_tenant_scope(tenant_id, tenant_id).is_ok());
        assert!(require_auth_admin_tenant_scope(tenant_id, Uuid::new_v4()).is_err());
        assert!(require_auth_admin_tenant_scope(Uuid::nil(), Uuid::nil()).is_err());
    }

    #[test]
    fn oauth_transport_preserves_permissions_and_rotate_capability() {
        let record = OAuthAppMutationRecord {
            id: Uuid::new_v4(),
            name: "Test app".to_string(),
            slug: "test-app".to_string(),
            description: None,
            icon_url: None,
            app_type: "service".to_string(),
            client_id: Uuid::new_v4(),
            redirect_uris: vec![],
            scopes: vec![],
            grant_types: vec!["client_credentials".to_string()],
            granted_permissions: vec!["catalog:read".to_string()],
            manifest_ref: None,
            auto_created: false,
            managed_by_manifest: false,
            is_active: true,
            can_edit: true,
            can_rotate_secret: false,
            can_revoke: true,
            active_token_count: 0,
            last_used_at: None,
            created_at: Utc::now(),
        };

        let app = oauth_app_from_mutation_record(record);
        assert!(!app.can_rotate_secret);
        assert_eq!(app.granted_permissions, vec!["catalog:read".to_string()]);
    }
}
