pub(crate) mod access_signing;
pub mod native_server_adapter;

pub use native_server_adapter::ApiError;

use base64::{Engine, engine::general_purpose::STANDARD};
use rustok_ui_transport::UiTransportPath;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::core::{AuthTransportErrorKind, classify_auth_transport_error};
pub use crate::model::{CreateOAuthAppInput, UpdateOAuthAppInput};
use crate::model::{
    USER_ADMIN_SCOPE_CHANGED, UserAdminScope, UserCreationFailure, UserDetailsSnapshot,
};

pub(crate) async fn login_tenant() -> Result<rustok_api::context::LoginTenant, ()> {
    rustok_auth_ui::transport::login_tenant()
        .await
        .map_err(|error| {
            tracing::warn!(%error, "Could not load the admin login binding");
        })
}

#[cfg(feature = "ssr")]
pub(crate) const SIGN_IN_FORM: &str = "/api/fn/auth/sign-in-form";

#[cfg(feature = "ssr")]
#[leptos::prelude::server(prefix = "/api/fn", endpoint = "auth/sign-in-form")]
async fn sign_in_form(
    tenant: Option<String>,
    email: String,
    password: String,
) -> Result<(), leptos::prelude::ServerFnError> {
    use leptos::prelude::{ServerFnError, use_context};
    use rustok_auth_ui::ui::leptos::ssr::require_same_origin_form;

    if use_context::<UiTransportPath>() != Some(UiTransportPath::Graphql) {
        return Err(ServerFnError::new("Standalone sign-in form is unavailable"));
    }
    require_same_origin_form().await?;
    let binding = login_tenant()
        .await
        .map_err(|_| ServerFnError::new("Sign-in settings unavailable"))?;
    let slug = crate::core::login_tenant_slug(&binding, tenant.unwrap_or_default());
    let request = crate::core::prepare_login_request(slug, email, password)
        .map_err(|_| ServerFnError::new("Enter your sign-in details"))?;
    rustok_auth_ui::transport::sign_in(request.email, request.password, request.tenant)
        .await
        .map_err(|error| ServerFnError::new(error.to_string()))?;
    leptos_axum::redirect("/dashboard");
    Ok(())
}

fn selected_transport_path() -> UiTransportPath {
    if cfg!(all(target_arch = "wasm32", not(feature = "hydrate"))) {
        UiTransportPath::Graphql
    } else {
        UiTransportPath::NativeServer
    }
}

pub async fn request_password_reset(email: String, tenant: String) -> Result<String, String> {
    rustok_auth_ui::transport::forgot_password(email, tenant)
        .await
        .map_err(|error| error.to_string())
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct ApiRequestContext {
    pub token: Option<String>,
    pub tenant_slug: Option<String>,
    pub locale: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ServerGraphqlRequest {
    pub query: String,
    pub variables: Value,
    pub persisted_query_sha256: Option<String>,
    pub context: ApiRequestContext,
}

impl std::fmt::Debug for ApiRequestContext {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ApiRequestContext")
            .field("token", &self.token.as_ref().map(|_| "<redacted>"))
            .field("tenant_slug", &self.tenant_slug)
            .field("locale", &self.locale)
            .finish()
    }
}

impl std::fmt::Debug for ServerGraphqlRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ServerGraphqlRequest")
            .field("query", &self.query)
            .field("variables", &"<redacted>")
            .field("persisted_query_sha256", &self.persisted_query_sha256)
            .field("context", &self.context)
            .finish()
    }
}

pub fn get_graphql_url() -> String {
    if let Some(url) = option_env!("RUSTOK_GRAPHQL_URL") {
        return url.to_string();
    }

    if let Some(base) = option_env!("RUSTOK_API_URL") {
        return format!("{}/api/graphql", base.trim_end_matches('/'));
    }

    #[cfg(target_arch = "wasm32")]
    {
        let origin = web_sys::window()
            .and_then(|w| w.location().origin().ok())
            .unwrap_or_else(|| "http://localhost:5150".to_string());
        format!("{}/api/graphql", origin)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let base =
            std::env::var("RUSTOK_API_URL").unwrap_or_else(|_| "http://localhost:5150".to_string());
        format!("{}/api/graphql", base)
    }
}

pub fn api_base_url() -> String {
    get_graphql_url()
        .trim_end_matches("/api/graphql")
        .trim_end_matches('/')
        .to_string()
}

fn build_request_context(token: Option<String>, tenant_slug: Option<String>) -> ApiRequestContext {
    ApiRequestContext {
        token,
        tenant_slug,
        locale: None,
    }
}

#[cfg(any(
    all(target_arch = "wasm32", feature = "csr", not(feature = "hydrate")),
    feature = "ssr"
))]
pub(super) async fn execute_server_graphql(
    request: ServerGraphqlRequest,
) -> Result<Value, rustok_graphql::GraphqlHttpError> {
    let mut graphql_request =
        rustok_graphql::GraphqlRequest::new(request.query, Some(request.variables));

    if let Some(sha256_hash) = request.persisted_query_sha256.as_deref() {
        graphql_request =
            graphql_request.with_extensions(rustok_graphql::persisted_query_extension(sha256_hash));
    }

    rustok_graphql::execute(
        &get_graphql_url(),
        graphql_request,
        request.context.token,
        request.context.tenant_slug,
        request.context.locale,
    )
    .await
}

async fn execute_auth_graphql(
    request: ServerGraphqlRequest,
) -> Result<Value, rustok_graphql::GraphqlHttpError> {
    #[cfg(all(target_arch = "wasm32", not(feature = "hydrate")))]
    {
        execute_server_graphql(request).await
    }

    #[cfg(not(all(target_arch = "wasm32", not(feature = "hydrate"))))]
    {
        native_server_adapter::auth_graphql(request)
            .await
            .map_err(|err| {
                let message = err.to_string();
                if message == "Unauthorized" {
                    rustok_graphql::GraphqlHttpError::Unauthorized
                } else if message == "Network error" {
                    rustok_graphql::GraphqlHttpError::Network
                } else if let Some(value) = message.strip_prefix("Http error: ") {
                    rustok_graphql::GraphqlHttpError::Http(value.to_string())
                } else if let Some(value) = message.strip_prefix("GraphQL error: ") {
                    rustok_graphql::GraphqlHttpError::Graphql(value.to_string())
                } else {
                    rustok_graphql::GraphqlHttpError::Graphql(message)
                }
            })
    }
}

pub async fn request<V, T>(
    query: &str,
    variables: V,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<T, rustok_graphql::GraphqlHttpError>
where
    V: Serialize,
    T: for<'de> Deserialize<'de>,
{
    let response = execute_auth_graphql(ServerGraphqlRequest {
        query: query.to_string(),
        variables: serde_json::to_value(variables)
            .map_err(|err| rustok_graphql::GraphqlHttpError::Graphql(err.to_string()))?,
        persisted_query_sha256: None,
        context: build_request_context(token, tenant_slug),
    })
    .await?;

    serde_json::from_value(response)
        .map_err(|err| rustok_graphql::GraphqlHttpError::Graphql(err.to_string()))
}

pub async fn request_with_persisted<V, T>(
    query: &str,
    variables: V,
    sha256_hash: &str,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<T, rustok_graphql::GraphqlHttpError>
where
    V: Serialize,
    T: for<'de> Deserialize<'de>,
{
    let response = execute_auth_graphql(ServerGraphqlRequest {
        query: query.to_string(),
        variables: serde_json::to_value(variables)
            .map_err(|err| rustok_graphql::GraphqlHttpError::Graphql(err.to_string()))?,
        persisted_query_sha256: Some(sha256_hash.to_string()),
        context: build_request_context(token, tenant_slug),
    })
    .await?;

    serde_json::from_value(response)
        .map_err(|err| rustok_graphql::GraphqlHttpError::Graphql(err.to_string()))
}

use crate::model::{GraphqlUserResponse, GraphqlUsersResponse, OAuthApp};

pub const USERS_QUERY: &str = "query Users($pagination: PaginationInput, $filter: UsersFilter, $search: String) { users(pagination: $pagination, filter: $filter, search: $search) { edges { cursor node { id email name role status createdAt tenantName } } pageInfo { totalCount hasNextPage endCursor } } }";
pub const USERS_QUERY_HASH: &str =
    "ff1e132e28d2e1c804d8d5ade5966307e17685b9f4b39262d70ecaa4d49abb66";

pub const USER_DETAILS_QUERY: &str = "query User($id: UUID!) { rbacRoleAssignmentHistoryAllowed user(id: $id) { id email name role status createdAt tenantName } }";
pub const USER_DETAILS_QUERY_HASH: &str =
    "e7eb73b1e1e7002f6aa94692bdb89bc65497ab2acb8c70f002df6e66613ce086";

pub const OAUTH_APPS_QUERY: &str = r#"
query OAuthApps($limit: Int) {
  oauthApps(limit: $limit) {
    id
    name
    slug
    description
    iconUrl
    appType
    clientId
    redirectUris
    scopes
    grantTypes
    grantedPermissions
    manifestRef
    autoCreated
    managedByManifest
    isActive
    canEdit
    canRotateSecret
    canRevoke
    activeTokenCount
    lastUsedAt
    createdAt
  }
}
"#;

#[derive(serde::Serialize)]
struct UsersVariables {
    pagination: PaginationInput,
    filter: Option<UsersFilterInput>,
    search: Option<String>,
}

#[derive(serde::Serialize)]
struct PaginationInput {
    first: i64,
    after: Option<String>,
}

#[derive(serde::Serialize)]
struct UsersFilterInput {
    #[serde(rename = "roleSlug")]
    role_slug: Option<String>,
    status: Option<String>,
}

#[derive(serde::Serialize)]
struct UserVariables {
    id: String,
}

#[derive(serde::Serialize, Default)]
struct OAuthAppsVariables {
    limit: Option<i64>,
}

#[derive(serde::Deserialize)]
struct OAuthAppsResponse {
    #[serde(rename = "oauthApps")]
    oauth_apps: Vec<OAuthApp>,
}

async fn fetch_users_graphql(
    page: i64,
    limit: i64,
    search: String,
    role: String,
    status: String,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<GraphqlUsersResponse, ApiError> {
    let limit = limit.clamp(1, crate::core::USER_LIST_MAX_PAGE_SIZE as i64);
    let offset = crate::core::user_list_offset(page.max(1), limit)
        .ok_or_else(|| ApiError::Graphql("User directory page is out of range".into()))?;
    let after = (offset > 0).then(|| STANDARD.encode((offset - 1).to_string()));
    let status = match crate::core::user_list_status(&status) {
        Some(status) => Some(status.to_ascii_uppercase()),
        None if status.trim().is_empty() => None,
        None => return Err(ApiError::Graphql("Unsupported user status".into())),
    };

    request_with_persisted::<UsersVariables, GraphqlUsersResponse>(
        USERS_QUERY,
        UsersVariables {
            pagination: PaginationInput {
                first: limit,
                after,
            },
            filter: Some(UsersFilterInput {
                role_slug: (!role.trim().is_empty()).then(|| role.trim().to_string()),
                status,
            }),
            search: if search.is_empty() {
                None
            } else {
                Some(search)
            },
        },
        USERS_QUERY_HASH,
        token,
        tenant_slug,
    )
    .await
    .map_err(|err| ApiError::Graphql(err.to_string()))
}

async fn fetch_user_graphql(
    user_id: String,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<GraphqlUserResponse, ApiError> {
    request_with_persisted::<UserVariables, GraphqlUserResponse>(
        USER_DETAILS_QUERY,
        UserVariables { id: user_id },
        USER_DETAILS_QUERY_HASH,
        token,
        tenant_slug,
    )
    .await
    .map_err(|err| ApiError::Graphql(err.to_string()))
}

async fn list_oauth_apps_graphql(
    token: Option<String>,
    tenant: Option<String>,
) -> Result<Vec<OAuthApp>, ApiError> {
    let response = request::<OAuthAppsVariables, OAuthAppsResponse>(
        OAUTH_APPS_QUERY,
        OAuthAppsVariables { limit: Some(100) },
        token,
        tenant,
    )
    .await
    .map_err(|err| ApiError::Graphql(err.to_string()))?;

    Ok(response.oauth_apps)
}

pub async fn fetch_users(
    page: i64,
    limit: i64,
    search: String,
    role: String,
    status: String,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<GraphqlUsersResponse, AuthTransportErrorKind> {
    match selected_transport_path() {
        UiTransportPath::NativeServer => {
            native_server_adapter::list_users_native(page, limit, search, role, status)
                .await
                .map_err(|err| classify_auth_transport_error(&err.to_string()))
        }
        UiTransportPath::Graphql => {
            fetch_users_graphql(page, limit, search, role, status, token, tenant_slug)
                .await
                .map_err(|err| classify_auth_transport_error(&err.to_string()))
        }
    }
}

/// Pin creation to the original browser credential without a directory read.
/// None of these claims grants authority: the selected transport must
/// independently authenticate and validate this tenant/session at the write.
pub fn user_creation_scope(
    token: Option<&str>,
    tenant_slug: Option<String>,
) -> Option<UserAdminScope> {
    match selected_transport_path() {
        UiTransportPath::NativeServer => {
            let tenant_id = rustok_auth_ui::core::tenant_id_from_access_token(token?)?
                .parse::<uuid::Uuid>()
                .ok()
                .filter(|id| !id.is_nil())?;
            Some(UserAdminScope::Native {
                tenant_id,
                session_id: admin_bearer_session(token)?,
            })
        }
        UiTransportPath::Graphql => graphql_admin_scope(token, tenant_slug),
    }
}

fn admin_bearer_session(token: Option<&str>) -> Option<uuid::Uuid> {
    token
        .and_then(rustok_auth_ui::core::session_id_from_access_token)
        .and_then(|id| uuid::Uuid::parse_str(&id).ok())
        .filter(|id| !id.is_nil())
}

fn graphql_admin_scope(token: Option<&str>, tenant_slug: Option<String>) -> Option<UserAdminScope> {
    admin_bearer_session(token).map(|session_id| UserAdminScope::Graphql {
        tenant_slug,
        session_id,
    })
}

fn require_graphql_admin_scope(
    scope: &UserAdminScope,
    token: Option<&str>,
    tenant: Option<&str>,
) -> Result<(), ApiError> {
    if scope.matches_graphql(tenant, admin_bearer_session(token)) {
        Ok(())
    } else {
        Err(ApiError::Graphql(USER_ADMIN_SCOPE_CHANGED.to_string()))
    }
}

pub async fn fetch_user(
    user_id: String,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<UserDetailsSnapshot, AuthTransportErrorKind> {
    let response = match selected_transport_path() {
        UiTransportPath::NativeServer => {
            native_server_adapter::user_details_native(user_id.clone())
                .await
                .map_err(|err| classify_auth_transport_error(&err.to_string()))?
        }
        UiTransportPath::Graphql => {
            let scope = graphql_admin_scope(token.as_deref(), tenant_slug.clone());
            let response = fetch_user_graphql(user_id.clone(), token, tenant_slug)
                .await
                .map_err(|err| classify_auth_transport_error(&err.to_string()))?;
            UserDetailsSnapshot {
                user: response.user,
                scope,
                role_history_allowed: response.role_history_allowed,
            }
        }
    };
    if response
        .user
        .as_ref()
        .is_some_and(|user| !crate::model::matches_user_identity(&user_id, &user.id))
    {
        return Err(AuthTransportErrorKind::Unknown);
    }
    Ok(response)
}

pub async fn list_oauth_apps(
    token: Option<String>,
    tenant: Option<String>,
) -> Result<Vec<OAuthApp>, String> {
    let scope =
        oauth_request_scope(token.as_deref(), tenant.clone()).map_err(|error| error.to_string())?;
    match selected_transport_path() {
        UiTransportPath::NativeServer => native_server_adapter::list_oauth_apps_native(scope, 100)
            .await
            .map_err(|err| err.to_string()),
        UiTransportPath::Graphql => list_oauth_apps_graphql(token, tenant)
            .await
            .map_err(|err| err.to_string()),
    }
}

pub const UPDATE_PROFILE_MUTATION: &str = r#"
mutation UpdateProfile($input: UpdateProfileInput!) {
    updateProfile(input: $input) {
        id
        email
        name
        role
    }
}
"#;

#[derive(serde::Serialize)]
struct UpdateProfileInput {
    input: ProfileData,
}

#[derive(serde::Serialize)]
struct ProfileData {
    name: String,
}

#[derive(serde::Deserialize)]
struct UpdateProfileResponse {
    #[serde(rename = "updateProfile")]
    update_profile: native_server_adapter::ProfileUser,
}

pub async fn update_profile(
    token: String,
    tenant: String,
    name: String,
) -> Result<native_server_adapter::ProfileUser, String> {
    match selected_transport_path() {
        UiTransportPath::NativeServer => {
            native_server_adapter::update_profile_native(token, tenant, name)
                .await
                .map_err(|err| err.to_string())
        }
        UiTransportPath::Graphql => update_profile_graphql(token, tenant, name)
            .await
            .map_err(|err| err.to_string()),
    }
}

async fn update_profile_graphql(
    token: String,
    tenant: String,
    name: String,
) -> Result<native_server_adapter::ProfileUser, ApiError> {
    let response = request::<UpdateProfileInput, UpdateProfileResponse>(
        UPDATE_PROFILE_MUTATION,
        UpdateProfileInput {
            input: ProfileData { name },
        },
        Some(token),
        Some(tenant),
    )
    .await
    .map_err(|err| ApiError::Graphql(err.to_string()))?;

    Ok(response.update_profile)
}

pub const REQUEST_EMAIL_CHANGE_MUTATION: &str = r#"
mutation RequestEmailChange($input: RequestEmailChangeInput!) {
    requestEmailChange(input: $input) {
        success
    }
}
"#;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RequestEmailChangeVariables {
    input: RequestEmailChangeInput,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RequestEmailChangeInput {
    new_email: String,
    current_password: String,
}

#[derive(Deserialize)]
struct RequestEmailChangeResponse {
    #[serde(rename = "requestEmailChange")]
    request_email_change: native_server_adapter::SuccessPayload,
}

pub async fn request_email_change(
    token: String,
    tenant: String,
    new_email: String,
    current_password: String,
) -> Result<(), String> {
    let response = request::<RequestEmailChangeVariables, RequestEmailChangeResponse>(
        REQUEST_EMAIL_CHANGE_MUTATION,
        RequestEmailChangeVariables {
            input: RequestEmailChangeInput {
                new_email,
                current_password,
            },
        },
        Some(token),
        Some(tenant),
    )
    .await
    .map_err(|error| error.to_string())?;

    if response.request_email_change.success {
        Ok(())
    } else {
        Err("Email change request was not accepted".to_string())
    }
}

pub const CONFIRM_EMAIL_CHANGE_MUTATION: &str = r#"
mutation ConfirmEmailChange($input: ConfirmEmailChangeInput!) {
    confirmEmailChange(input: $input) {
        success
        email
    }
}
"#;

#[derive(Serialize)]
struct ConfirmEmailChangeVariables {
    input: ConfirmEmailChangeInput,
}

#[derive(Serialize)]
struct ConfirmEmailChangeInput {
    token: String,
}

#[derive(Deserialize)]
struct ConfirmEmailChangeResponse {
    #[serde(rename = "confirmEmailChange")]
    confirm_email_change: ConfirmEmailChangePayload,
}

#[derive(Deserialize)]
struct ConfirmEmailChangePayload {
    success: bool,
    email: String,
}

pub async fn confirm_email_change(
    token: String,
    tenant: String,
    confirmation_token: String,
) -> Result<String, String> {
    let response = request::<ConfirmEmailChangeVariables, ConfirmEmailChangeResponse>(
        CONFIRM_EMAIL_CHANGE_MUTATION,
        ConfirmEmailChangeVariables {
            input: ConfirmEmailChangeInput {
                token: confirmation_token,
            },
        },
        Some(token),
        Some(tenant),
    )
    .await
    .map_err(|error| error.to_string())?;

    if response.confirm_email_change.success
        && !response.confirm_email_change.email.trim().is_empty()
    {
        Ok(response.confirm_email_change.email)
    } else {
        Err("Email change confirmation was not accepted".to_string())
    }
}

pub const CHANGE_PASSWORD_MUTATION: &str = r#"
mutation ChangePassword($input: ChangePasswordInput!) {
    changePassword(input: $input) {
        success
    }
}
"#;

#[derive(serde::Serialize)]
struct ChangePasswordVariables {
    input: ChangePasswordInput,
}

#[derive(serde::Serialize)]
struct ChangePasswordInput {
    #[serde(rename = "currentPassword")]
    current_password: String,
    #[serde(rename = "newPassword")]
    new_password: String,
}

#[derive(serde::Deserialize)]
struct ChangePasswordResponse {
    #[serde(rename = "changePassword")]
    change_password: native_server_adapter::SuccessPayload,
}

pub async fn change_password(
    token: String,
    tenant: String,
    current_password: String,
    new_password: String,
) -> Result<(), String> {
    let receipt = match selected_transport_path() {
        UiTransportPath::NativeServer => native_server_adapter::change_password_native(
            token,
            tenant,
            current_password,
            new_password,
        )
        .await
        .map_err(|err| err.to_string()),
        UiTransportPath::Graphql => {
            change_password_graphql(token, tenant, current_password, new_password)
                .await
                .map_err(|err| err.to_string())
        }
    }?;
    confirm_password_change(receipt)
}

fn confirm_password_change(receipt: native_server_adapter::SuccessPayload) -> Result<(), String> {
    if receipt.success {
        Ok(())
    } else {
        Err("Password change could not be confirmed".to_string())
    }
}

#[cfg(test)]
mod password_change_tests {
    use super::{confirm_password_change, native_server_adapter::SuccessPayload};

    #[test]
    fn only_a_positive_receipt_confirms_password_change() {
        assert!(confirm_password_change(SuccessPayload { success: true }).is_ok());
        assert!(confirm_password_change(SuccessPayload { success: false }).is_err());
    }
}

async fn change_password_graphql(
    token: String,
    tenant: String,
    current_password: String,
    new_password: String,
) -> Result<native_server_adapter::SuccessPayload, ApiError> {
    let response = request::<ChangePasswordVariables, ChangePasswordResponse>(
        CHANGE_PASSWORD_MUTATION,
        ChangePasswordVariables {
            input: ChangePasswordInput {
                current_password,
                new_password,
            },
        },
        Some(token),
        Some(tenant),
    )
    .await
    .map_err(|err| ApiError::Graphql(err.to_string()))?;

    Ok(response.change_password)
}

pub const CREATE_USER_MUTATION: &str = r#"
mutation CreateUser($input: CreateUserInput!) {
    createUser(input: $input) {
        id email name role status createdAt tenantName
    }
}
"#;

#[derive(serde::Serialize)]
struct CreateUserVariables {
    input: crate::model::CreateUserInput,
}

#[derive(serde::Deserialize)]
struct CreateUserResponse {
    #[serde(rename = "createUser")]
    create_user: Option<crate::model::GraphqlUser>,
}

// An error code without explicit owner outcome is not proof of rollback.
pub(crate) fn classify_user_creation_graphql_failure(
    error: &rustok_graphql::GraphqlOperationError,
) -> UserCreationFailure {
    use rustok_graphql::GraphqlHttpError;
    if !matches!(&error.error, GraphqlHttpError::Graphql(_)) {
        return UserCreationFailure::Unconfirmed;
    }
    let Some(metadata) = &error.extensions else {
        return UserCreationFailure::Unconfirmed;
    };
    if metadata.outcome.as_deref() != Some("rejected") {
        return UserCreationFailure::Unconfirmed;
    }
    match metadata.code.as_deref() {
        Some("BAD_USER_INPUT" | "CUSTOM_FIELD_VALIDATION_FAILED" | "CONFLICT") => {
            UserCreationFailure::InvalidInput
        }
        Some("UNAUTHENTICATED" | "PERMISSION_DENIED" | "NOT_FOUND") => {
            UserCreationFailure::Rejected
        }
        _ => UserCreationFailure::Unconfirmed,
    }
}

// The selected direct GraphQL path is CSR. SSR/hydrate uses the typed
// native server function, without proxying GraphQL or dropping its metadata.
async fn create_user_graphql(
    token: Option<String>,
    tenant: Option<String>,
    input: crate::model::CreateUserInput,
) -> Result<Option<crate::model::GraphqlUser>, UserCreationFailure> {
    let response: CreateUserResponse = rustok_graphql::execute_with_metadata(
        &get_graphql_url(),
        rustok_graphql::GraphqlRequest::new(
            CREATE_USER_MUTATION,
            Some(CreateUserVariables { input }),
        ),
        token,
        tenant,
        None,
    )
    .await
    .map_err(|error| classify_user_creation_graphql_failure(&error))?;
    Ok(response.create_user)
}

pub async fn create_user(
    token: Option<String>,
    tenant: Option<String>,
    scope: UserAdminScope,
    input: crate::model::CreateUserInput,
) -> Result<crate::model::GraphqlUser, UserCreationFailure> {
    let email = input.email.clone();
    let role = input.role_target.clone();
    let status = input.status.clone();
    let response = match selected_transport_path() {
        UiTransportPath::NativeServer => Some(
            native_server_adapter::create_user_native(scope, input)
                .await
                .map_err(|_| UserCreationFailure::Unconfirmed)??,
        ),
        UiTransportPath::Graphql => {
            require_graphql_admin_scope(&scope, token.as_deref(), tenant.as_deref())
                .map_err(|_| UserCreationFailure::Rejected)?;
            create_user_graphql(token, tenant, input).await?
        }
    };
    crate::model::confirm_user_creation(&email, role.as_ref(), status.as_deref(), response)
        .ok_or(UserCreationFailure::Unconfirmed)
}

const USER_ROLE_CHOICES_QUERY: &str = r#"
query UserRoleChoices($targetUserId: UUID) {
    userRoleChoices(targetUserId: $targetUserId) { id slug displayName }
}
"#;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UserRoleChoicesResponse {
    user_role_choices: Vec<crate::model::UserRoleChoice>,
}

pub async fn fetch_user_role_choices(
    token: Option<String>,
    tenant: Option<String>,
    scope: UserAdminScope,
    target_user_id: Option<uuid::Uuid>,
) -> Result<Vec<crate::model::UserRoleChoice>, ApiError> {
    use crate::model::UserRoleChoice;
    let path = selected_transport_path();
    let choices = match path {
        UiTransportPath::NativeServer => {
            native_server_adapter::user_role_choices_native(scope, target_user_id)
                .await
                .map_err(ApiError::from)
        }
        UiTransportPath::Graphql => {
            require_graphql_admin_scope(&scope, token.as_deref(), tenant.as_deref())?;
            request::<Value, UserRoleChoicesResponse>(
                USER_ROLE_CHOICES_QUERY,
                serde_json::json!({ "targetUserId": target_user_id }),
                token,
                tenant,
            )
            .await
            .map(|response| response.user_role_choices)
            .map_err(|error| ApiError::Graphql(error.to_string()))
        }
    }?;
    if !UserRoleChoice::valid_choices(&choices) {
        let message = "Invalid user role choices".into();
        return Err(match path {
            UiTransportPath::NativeServer => ApiError::ServerFn(message),
            UiTransportPath::Graphql => ApiError::Graphql(message),
        });
    }
    Ok(choices)
}

pub const UPDATE_USER_MUTATION: &str = r#"
mutation UpdateUser($id: UUID!, $input: UpdateUserInput!) {
    updateUser(id: $id, input: $input) {
        id email name role status createdAt tenantName
    }
}
"#;

pub const DELETE_USER_MUTATION: &str = r#"
mutation DeleteUser($id: UUID!) {
    deleteUser(id: $id) {
        success
    }
}
"#;

#[derive(serde::Serialize)]
struct UpdateUserVariables {
    id: String,
    input: crate::model::UpdateUserInput,
}

#[derive(serde::Deserialize)]
struct UpdateUserResponse {
    #[serde(rename = "updateUser")]
    update_user: Option<crate::model::GraphqlUser>,
}

#[derive(serde::Serialize)]
struct DeleteUserVariables {
    id: String,
}

#[derive(serde::Deserialize)]
struct DeleteUserResponse {
    #[serde(rename = "deleteUser")]
    delete_user: Option<DeleteResult>,
}

#[derive(serde::Deserialize)]
struct DeleteResult {
    success: bool,
}

async fn update_user_graphql(
    token: Option<String>,
    tenant: Option<String>,
    id: String,
    input: crate::model::UpdateUserInput,
) -> Result<Option<crate::model::GraphqlUser>, ApiError> {
    let response = request::<UpdateUserVariables, UpdateUserResponse>(
        UPDATE_USER_MUTATION,
        UpdateUserVariables { id, input },
        token,
        tenant,
    )
    .await
    .map_err(|err| ApiError::Graphql(err.to_string()))?;

    Ok(response.update_user)
}

async fn delete_user_graphql(
    token: Option<String>,
    tenant: Option<String>,
    id: String,
) -> Result<bool, ApiError> {
    let response = request::<DeleteUserVariables, DeleteUserResponse>(
        DELETE_USER_MUTATION,
        DeleteUserVariables { id },
        token,
        tenant,
    )
    .await
    .map_err(|err| ApiError::Graphql(err.to_string()))?;

    Ok(response.delete_user.map(|res| res.success).unwrap_or(false))
}

pub async fn update_user_details(
    token: Option<String>,
    tenant: Option<String>,
    scope: UserAdminScope,
    id: String,
    input: crate::model::UpdateUserInput,
) -> Result<crate::model::GraphqlUser, ApiError> {
    let expected_role = input.role_target.clone();
    let expected_status = input.status.clone();
    let expected_name = input.name.clone();
    let response = match selected_transport_path() {
        UiTransportPath::NativeServer => {
            native_server_adapter::update_user_native(scope, id.clone(), input)
                .await
                .map_err(ApiError::from)?
        }
        UiTransportPath::Graphql => {
            require_graphql_admin_scope(&scope, token.as_deref(), tenant.as_deref())?;
            update_user_graphql(token, tenant, id.clone(), input).await?
        }
    };
    crate::model::confirm_user_update(
        &id,
        expected_role.as_ref(),
        expected_status.as_deref(),
        expected_name.as_deref(),
        response,
    )
    .ok_or_else(|| {
        ApiError::Graphql(
            "User update was not confirmed for the requested user, role, status and name"
                .to_string(),
        )
    })
}

pub async fn delete_user_details(
    token: Option<String>,
    tenant: Option<String>,
    scope: UserAdminScope,
    id: String,
) -> Result<(), ApiError> {
    let confirmed = match selected_transport_path() {
        UiTransportPath::NativeServer => native_server_adapter::delete_user_native(scope, id)
            .await
            .map_err(ApiError::from)?,
        UiTransportPath::Graphql => {
            require_graphql_admin_scope(&scope, token.as_deref(), tenant.as_deref())?;
            delete_user_graphql(token, tenant, id).await?
        }
    };
    if confirmed {
        Ok(())
    } else {
        Err(ApiError::Graphql(
            "User deletion was not confirmed".to_string(),
        ))
    }
}

const INVITE_ROLE_CHOICES_QUERY: &str = r#"
query InviteRoleChoices {
    inviteRoleChoices { id slug displayName }
}
"#;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InviteRoleChoicesResponse {
    invite_role_choices: Vec<crate::model::UserRoleChoice>,
}

pub async fn fetch_invite_role_choices(
    scope: UserAdminScope,
    token: Option<String>,
    tenant: Option<String>,
) -> Result<Vec<crate::model::UserRoleChoice>, ApiError> {
    use crate::model::UserRoleChoice;
    let path = selected_transport_path();
    let choices = match path {
        UiTransportPath::NativeServer => native_server_adapter::invite_role_choices_native(scope)
            .await
            .map_err(ApiError::from),
        UiTransportPath::Graphql => {
            require_graphql_admin_scope(&scope, token.as_deref(), tenant.as_deref())?;
            request::<Value, InviteRoleChoicesResponse>(
                INVITE_ROLE_CHOICES_QUERY,
                serde_json::json!({}),
                token,
                tenant,
            )
            .await
            .map(|response| response.invite_role_choices)
            .map_err(|error| ApiError::Graphql(error.to_string()))
        }
    }?;
    if !UserRoleChoice::valid_invite_choices(&choices) {
        let message = "Invalid invitation role choices".into();
        return Err(match path {
            UiTransportPath::NativeServer => ApiError::ServerFn(message),
            UiTransportPath::Graphql => ApiError::Graphql(message),
        });
    }
    Ok(choices)
}

pub const ISSUE_USER_INVITE_MUTATION: &str = r#"
mutation IssueUserInvite($input: IssueUserInviteInput!) {
    issueUserInvite(input: $input) {
        token
        invite { id email role issuedBy expiresAt revokedAt createdAt consumedAt status }
    }
}
"#;

pub const REVOKE_USER_INVITE_MUTATION: &str = r#"
mutation RevokeUserInvite($id: UUID!) {
    revokeUserInvite(id: $id) {
        id email role issuedBy expiresAt revokedAt createdAt consumedAt status
    }
}
"#;

const USER_INVITE_LEDGER_QUERY: &str = r#"
query UserInviteLedger(
    $limit: Int, $status: UserInviteStatus, $after: UUID, $search: String,
    $issuedFrom: NaiveDate, $issuedThrough: NaiveDate
) {
    userInviteLedger(
        limit: $limit, status: $status, after: $after, search: $search,
        issuedFrom: $issuedFrom, issuedThrough: $issuedThrough
    ) {
        items { id email role issuedBy expiresAt revokedAt createdAt consumedAt status }
        nextAfter
    }
}
"#;

#[derive(serde::Serialize)]
struct IssueUserInviteVariables {
    input: crate::model::IssueUserInviteInput,
}

#[derive(serde::Deserialize)]
struct IssueUserInviteResponse {
    #[serde(rename = "issueUserInvite")]
    issue_user_invite: crate::model::IssuedUserInvite,
}

#[derive(serde::Serialize)]
struct RevokeUserInviteVariables {
    id: String,
}

#[derive(serde::Deserialize)]
struct RevokeUserInviteResponse {
    #[serde(rename = "revokeUserInvite")]
    revoke_user_invite: crate::model::UserInvite,
}

#[derive(serde::Serialize)]
struct InviteLedgerVariables {
    limit: usize,
    status: Option<crate::model::UserInviteStatus>,
    after: Option<uuid::Uuid>,
    #[serde(flatten)]
    filters: crate::model::InviteLedgerFilters,
}

#[derive(serde::Deserialize)]
struct InviteLedgerResponse {
    #[serde(rename = "userInviteLedger")]
    user_invite_ledger: crate::model::UserInviteLedgerPage,
}

async fn issue_user_invite_graphql(
    token: Option<String>,
    tenant: Option<String>,
    input: crate::model::IssueUserInviteInput,
) -> Result<crate::model::IssuedUserInvite, ApiError> {
    let response = request::<IssueUserInviteVariables, IssueUserInviteResponse>(
        ISSUE_USER_INVITE_MUTATION,
        IssueUserInviteVariables { input },
        token,
        tenant,
    )
    .await
    .map_err(|err| ApiError::Graphql(err.to_string()))?;

    Ok(response.issue_user_invite)
}

pub async fn issue_user_invite(
    scope: UserAdminScope,
    token: Option<String>,
    tenant: Option<String>,
    input: crate::model::IssueUserInviteInput,
) -> Result<crate::model::IssuedUserInvite, ApiError> {
    match selected_transport_path() {
        UiTransportPath::NativeServer => {
            native_server_adapter::issue_user_invite_native(scope, input)
                .await
                .map_err(ApiError::from)
        }
        UiTransportPath::Graphql => {
            require_graphql_admin_scope(&scope, token.as_deref(), tenant.as_deref())?;
            issue_user_invite_graphql(token, tenant, input).await
        }
    }
}

async fn revoke_user_invite_graphql(
    token: Option<String>,
    tenant: Option<String>,
    id: String,
) -> Result<crate::model::UserInvite, ApiError> {
    let response = request::<RevokeUserInviteVariables, RevokeUserInviteResponse>(
        REVOKE_USER_INVITE_MUTATION,
        RevokeUserInviteVariables { id },
        token,
        tenant,
    )
    .await
    .map_err(|err| ApiError::Graphql(err.to_string()))?;

    Ok(response.revoke_user_invite)
}

pub async fn revoke_user_invite(
    scope: UserAdminScope,
    token: Option<String>,
    tenant: Option<String>,
    id: String,
) -> Result<crate::model::UserInvite, ApiError> {
    match selected_transport_path() {
        UiTransportPath::NativeServer => {
            native_server_adapter::revoke_user_invite_native(scope, id)
                .await
                .map_err(ApiError::from)
        }
        UiTransportPath::Graphql => {
            require_graphql_admin_scope(&scope, token.as_deref(), tenant.as_deref())?;
            revoke_user_invite_graphql(token, tenant, id).await
        }
    }
}

pub async fn fetch_invite_ledger(
    scope: UserAdminScope,
    token: Option<String>,
    tenant: Option<String>,
    status: Option<crate::model::UserInviteStatus>,
    after: Option<uuid::Uuid>,
    filters: crate::model::InviteLedgerFilters,
) -> Result<crate::model::UserInviteLedgerPage, ApiError> {
    let page = match selected_transport_path() {
        UiTransportPath::NativeServer => {
            native_server_adapter::user_invite_ledger_native(scope, status, after, filters)
                .await
                .map_err(ApiError::from)?
        }
        UiTransportPath::Graphql => {
            require_graphql_admin_scope(&scope, token.as_deref(), tenant.as_deref())?;
            request::<InviteLedgerVariables, InviteLedgerResponse>(
                USER_INVITE_LEDGER_QUERY,
                InviteLedgerVariables {
                    limit: crate::model::INVITE_LEDGER_PAGE_SIZE,
                    status,
                    after,
                    filters,
                },
                token,
                tenant,
            )
            .await
            .map_err(|error| ApiError::Graphql(error.to_string()))?
            .user_invite_ledger
        }
    };
    if !page.matches_request(after, status) {
        return Err(ApiError::Graphql("Invalid invitation ledger page".into()));
    }
    Ok(page)
}

pub const CREATE_OAUTH_APP_MUTATION: &str = r#"
mutation CreateOAuthApp($input: CreateOAuthAppInput!) {
  createOAuthApp(input: $input) {
    app {
      id
      name
      slug
      description
      iconUrl
      appType
      clientId
      redirectUris
      scopes
      grantTypes
      grantedPermissions
      manifestRef
      autoCreated
      managedByManifest
      isActive
      canEdit
      canRotateSecret
      canRevoke
      activeTokenCount
      lastUsedAt
      createdAt
    }
    clientSecret
  }
}
"#;

pub const UPDATE_OAUTH_APP_MUTATION: &str = r#"
mutation UpdateOAuthApp($id: UUID!, $input: UpdateOAuthAppInput!) {
  updateOAuthApp(id: $id, input: $input) {
    id
    name
    slug
    description
    iconUrl
    appType
    clientId
    redirectUris
    scopes
    grantTypes
    grantedPermissions
    manifestRef
    autoCreated
    managedByManifest
    isActive
    canEdit
    canRotateSecret
    canRevoke
    activeTokenCount
    lastUsedAt
    createdAt
  }
}
"#;

pub const ROTATE_OAUTH_APP_SECRET_MUTATION: &str = r#"
mutation RotateOAuthAppSecret($id: UUID!) {
  rotateOAuthAppSecret(id: $id) {
    app {
      id
      name
      slug
      description
      iconUrl
      appType
      clientId
      redirectUris
      scopes
      grantTypes
      grantedPermissions
      manifestRef
      autoCreated
      managedByManifest
      isActive
      canEdit
      canRotateSecret
      canRevoke
      activeTokenCount
      lastUsedAt
      createdAt
    }
    clientSecret
  }
}
"#;

pub const REVOKE_OAUTH_APP_MUTATION: &str = r#"
mutation RevokeOAuthApp($id: UUID!) {
  revokeOAuthApp(id: $id) {
    id
  }
}
"#;

#[derive(serde::Serialize)]
pub struct CreateOAuthAppVariables {
    pub input: CreateOAuthAppInput,
}

#[derive(serde::Deserialize)]
pub struct CreateOAuthAppResponse {
    #[serde(rename = "createOAuthApp")]
    pub create_oauth_app: CreateOAuthAppResult,
}

#[derive(serde::Serialize, serde::Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CreateOAuthAppResult {
    pub app: OAuthApp,
    pub client_secret: Option<String>,
}

impl std::fmt::Debug for CreateOAuthAppResult {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CreateOAuthAppResult")
            .field("app", &self.app)
            .field("client_secret", &"<redacted>")
            .finish()
    }
}

#[derive(serde::Serialize)]
pub struct UpdateOAuthAppVariables {
    pub id: uuid::Uuid,
    pub input: UpdateOAuthAppInput,
}

#[derive(serde::Deserialize)]
pub struct UpdateOAuthAppResponse {
    #[serde(rename = "updateOAuthApp")]
    pub update_oauth_app: OAuthApp,
}

#[derive(serde::Serialize)]
pub struct OAuthAppIdVariables {
    pub id: uuid::Uuid,
}

#[derive(serde::Deserialize)]
pub struct RotateOAuthAppSecretResponse {
    #[serde(rename = "rotateOAuthAppSecret")]
    pub rotate_oauth_app_secret: RotateOAuthAppSecretResult,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct RotateOAuthAppSecretResult {
    pub app: OAuthApp,
    pub client_secret: String,
}

impl std::fmt::Debug for RotateOAuthAppSecretResult {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RotateOAuthAppSecretResult")
            .field("app", &self.app)
            .field("client_secret", &"<redacted>")
            .finish()
    }
}

#[derive(serde::Deserialize)]
pub struct RevokeOAuthAppResponse {
    #[serde(rename = "revokeOAuthApp")]
    pub revoke_oauth_app: RevokeOAuthAppPayload,
}

#[derive(serde::Deserialize)]
pub struct RevokeOAuthAppPayload {
    pub id: uuid::Uuid,
}

async fn create_oauth_app_graphql(
    token: Option<String>,
    tenant: Option<String>,
    input: CreateOAuthAppInput,
) -> Result<CreateOAuthAppResult, ApiError> {
    let response = request::<CreateOAuthAppVariables, CreateOAuthAppResponse>(
        CREATE_OAUTH_APP_MUTATION,
        CreateOAuthAppVariables { input },
        token,
        tenant,
    )
    .await
    .map_err(|err| ApiError::Graphql(err.to_string()))?;

    Ok(response.create_oauth_app)
}

async fn update_oauth_app_graphql(
    token: Option<String>,
    tenant: Option<String>,
    id: uuid::Uuid,
    input: UpdateOAuthAppInput,
) -> Result<OAuthApp, ApiError> {
    let response = request::<UpdateOAuthAppVariables, UpdateOAuthAppResponse>(
        UPDATE_OAUTH_APP_MUTATION,
        UpdateOAuthAppVariables { id, input },
        token,
        tenant,
    )
    .await
    .map_err(|err| ApiError::Graphql(err.to_string()))?;

    Ok(response.update_oauth_app)
}

async fn rotate_oauth_app_secret_graphql(
    token: Option<String>,
    tenant: Option<String>,
    id: uuid::Uuid,
) -> Result<RotateOAuthAppSecretResult, ApiError> {
    let response = request::<OAuthAppIdVariables, RotateOAuthAppSecretResponse>(
        ROTATE_OAUTH_APP_SECRET_MUTATION,
        OAuthAppIdVariables { id },
        token,
        tenant,
    )
    .await
    .map_err(|err| ApiError::Graphql(err.to_string()))?;

    Ok(response.rotate_oauth_app_secret)
}

async fn revoke_oauth_app_graphql(
    token: Option<String>,
    tenant: Option<String>,
    id: uuid::Uuid,
) -> Result<uuid::Uuid, ApiError> {
    let response = request::<OAuthAppIdVariables, RevokeOAuthAppResponse>(
        REVOKE_OAUTH_APP_MUTATION,
        OAuthAppIdVariables { id },
        token,
        tenant,
    )
    .await
    .map_err(|err| ApiError::Graphql(err.to_string()))?;

    Ok(response.revoke_oauth_app.id)
}

// Claims bind an intent to a session; only the server owner grants authority.
fn oauth_request_scope(
    token: Option<&str>,
    tenant: Option<String>,
) -> Result<UserAdminScope, ApiError> {
    if tenant
        .as_deref()
        .is_none_or(|value| value.trim().is_empty())
    {
        return Err(ApiError::Graphql(USER_ADMIN_SCOPE_CHANGED.to_string()));
    }
    user_creation_scope(token, tenant)
        .ok_or_else(|| ApiError::Graphql(USER_ADMIN_SCOPE_CHANGED.to_string()))
}

pub async fn create_oauth_app(
    token: Option<String>,
    tenant: Option<String>,
    input: CreateOAuthAppInput,
) -> Result<CreateOAuthAppResult, ApiError> {
    let scope = oauth_request_scope(token.as_deref(), tenant.clone())?;
    let receipt = match selected_transport_path() {
        UiTransportPath::NativeServer => {
            native_server_adapter::create_oauth_app_native(scope, input)
                .await
                .map_err(ApiError::from)
        }
        UiTransportPath::Graphql => create_oauth_app_graphql(token, tenant, input).await,
    }?;
    if receipt.app.id.is_nil()
        || receipt.app.client_id.is_nil()
        || receipt
            .client_secret
            .as_ref()
            .is_some_and(|secret| secret.trim().is_empty())
    {
        return Err(ApiError::Graphql(
            "OAuth creation acknowledgement was not confirmed".to_string(),
        ));
    }
    Ok(receipt)
}

pub async fn update_oauth_app(
    token: Option<String>,
    tenant: Option<String>,
    id: uuid::Uuid,
    input: UpdateOAuthAppInput,
) -> Result<OAuthApp, ApiError> {
    let scope = oauth_request_scope(token.as_deref(), tenant.clone())?;
    let receipt = match selected_transport_path() {
        UiTransportPath::NativeServer => {
            native_server_adapter::update_oauth_app_native(scope, id, input)
                .await
                .map_err(ApiError::from)
        }
        UiTransportPath::Graphql => update_oauth_app_graphql(token, tenant, id, input).await,
    }?;
    confirm_oauth_target(id, receipt.id)?;
    Ok(receipt)
}

pub async fn rotate_oauth_app_secret(
    token: Option<String>,
    tenant: Option<String>,
    id: uuid::Uuid,
) -> Result<RotateOAuthAppSecretResult, ApiError> {
    let scope = oauth_request_scope(token.as_deref(), tenant.clone())?;
    let receipt = match selected_transport_path() {
        UiTransportPath::NativeServer => {
            native_server_adapter::rotate_oauth_app_secret_native(scope, id)
                .await
                .map_err(ApiError::from)
        }
        UiTransportPath::Graphql => rotate_oauth_app_secret_graphql(token, tenant, id).await,
    }?;

    confirm_oauth_secret_rotation(id, receipt.app.id, &receipt.client_secret)?;
    Ok(receipt)
}

fn confirm_oauth_target(expected: uuid::Uuid, actual: uuid::Uuid) -> Result<(), ApiError> {
    if expected.is_nil() || expected != actual {
        return Err(ApiError::Graphql(
            "OAuth operation acknowledgement was not confirmed".to_string(),
        ));
    }
    Ok(())
}

fn confirm_oauth_secret_rotation(
    expected_app: uuid::Uuid,
    returned_app: uuid::Uuid,
    secret: &str,
) -> Result<(), ApiError> {
    if confirm_oauth_target(expected_app, returned_app).is_err() || secret.trim().is_empty() {
        return Err(ApiError::Graphql(
            "OAuth secret rotation acknowledgement was not confirmed".to_string(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod oauth_secret_rotation_tests {
    use super::{confirm_oauth_secret_rotation, confirm_oauth_target, oauth_request_scope};
    use uuid::Uuid;

    #[test]
    fn oauth_receipts_and_request_scope_fail_closed() {
        let id = Uuid::from_u128(1);
        assert!(confirm_oauth_target(id, id).is_ok());
        assert!(confirm_oauth_target(id, Uuid::from_u128(2)).is_err());
        assert!(confirm_oauth_target(Uuid::nil(), Uuid::nil()).is_err());
        assert!(oauth_request_scope(None, Some("tenant".into())).is_err());
        assert!(oauth_request_scope(Some("invalid"), None).is_err());
    }

    #[test]
    fn only_a_matching_app_and_nonblank_secret_confirm_rotation() {
        let app = Uuid::from_u128(1);
        assert!(confirm_oauth_secret_rotation(app, app, "new-secret").is_ok());
        assert!(confirm_oauth_secret_rotation(app, app, "").is_err());
        assert!(confirm_oauth_secret_rotation(app, app, "  ").is_err());
        assert!(confirm_oauth_secret_rotation(app, Uuid::from_u128(2), "new-secret").is_err());
    }
}

pub async fn revoke_oauth_app(
    token: Option<String>,
    tenant: Option<String>,
    id: uuid::Uuid,
) -> Result<uuid::Uuid, ApiError> {
    let scope = oauth_request_scope(token.as_deref(), tenant.clone())?;
    let receipt = match selected_transport_path() {
        UiTransportPath::NativeServer => native_server_adapter::revoke_oauth_app_native(scope, id)
            .await
            .map_err(ApiError::from),
        UiTransportPath::Graphql => revoke_oauth_app_graphql(token, tenant, id).await,
    }?;
    confirm_oauth_target(id, receipt)?;
    Ok(receipt)
}

pub const SESSIONS_QUERY: &str = r#"
query Sessions($limit: Int, $after: String) {
    sessions(limit: $limit, after: $after) {
        sessions {
            id
            ipAddress
            userAgent
            lastUsedAt
            expiresAt
            createdAt
            current
        }
    }
}
"#;

pub const REVOKE_SESSION_MUTATION: &str = r#"
mutation RevokeSession($sessionId: String!) {
    revokeSession(sessionId: $sessionId) {
        success
        revoked
    }
}
"#;

pub const REVOKE_OTHER_SESSIONS_MUTATION: &str = r#"
mutation RevokeOtherSessions {
    revokeAllSessions {
        success
        revokedCount
    }
}
"#;

#[derive(Serialize)]
struct SessionsVariables {
    limit: Option<i32>,
    after: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RevokeSessionVariables {
    session_id: String,
}

const SESSION_DISPLAY_LIMIT: usize = 50;

pub async fn list_sessions(
    token: String,
    tenant: String,
    after: Option<String>,
) -> Result<crate::model::SessionListSnapshot, ApiError> {
    let expected = rustok_auth_ui::core::session_id_from_access_token(&token)
        .filter(|id| rustok_auth_ui::core::canonical_session_id(id))
        .ok_or_else(unconfirmed_session_list)?;
    let response = request::<SessionsVariables, crate::model::SessionsQueryData>(
        SESSIONS_QUERY,
        SessionsVariables {
            limit: Some(SESSION_DISPLAY_LIMIT as i32 + 1),
            after: after.clone(),
        },
        Some(token),
        Some(tenant),
    )
    .await
    .map_err(|err| ApiError::Graphql(err.to_string()))?;

    project_session_list(response.sessions.sessions, &expected, after.as_deref())
}

fn unconfirmed_session_list() -> ApiError {
    ApiError::Graphql("Active session list was not confirmed".to_string())
}

fn project_session_list(
    mut sessions: Vec<crate::model::AuthSessionItem>,
    expected_session_id: &str,
    after: Option<&str>,
) -> Result<crate::model::SessionListSnapshot, ApiError> {
    let mut ids = std::collections::HashSet::with_capacity(sessions.len());
    if sessions.len() > SESSION_DISPLAY_LIMIT + 1
        || !sessions
            .first()
            .is_some_and(|row| row.current && row.id == expected_session_id)
        || sessions
            .iter()
            .skip(1)
            .any(|row| row.current || Some(row.id.as_str()) == after)
        || sessions
            .iter()
            .any(|row| !rustok_auth_ui::core::canonical_session_id(&row.id) || !ids.insert(&row.id))
    {
        return Err(unconfirmed_session_list());
    }
    let next_after = if sessions.len() > SESSION_DISPLAY_LIMIT {
        sessions
            .get(SESSION_DISPLAY_LIMIT - 1)
            .map(|row| row.id.clone())
    } else {
        None
    };
    sessions.truncate(SESSION_DISPLAY_LIMIT);
    Ok(crate::model::SessionListSnapshot {
        sessions,
        next_after,
    })
}

pub async fn revoke_session(
    token: Option<String>,
    tenant: Option<String>,
    session_id: String,
) -> Result<crate::model::SessionRevocation, ApiError> {
    let response = request::<RevokeSessionVariables, crate::model::RevokeSessionResponse>(
        REVOKE_SESSION_MUTATION,
        RevokeSessionVariables { session_id },
        token,
        tenant,
    )
    .await
    .map_err(|err| ApiError::Graphql(err.to_string()))?;

    confirmed_session_revocation(response.revoke_session)
}

fn confirmed_session_revocation(
    payload: crate::model::RevokeSessionPayload,
) -> Result<crate::model::SessionRevocation, ApiError> {
    use crate::model::SessionRevocation;

    if !payload.success {
        return Err(ApiError::Graphql(
            "Session revocation was not confirmed".to_string(),
        ));
    }
    Ok(if payload.revoked {
        SessionRevocation::Revoked
    } else {
        SessionRevocation::AlreadyEnded
    })
}

pub async fn revoke_other_sessions(
    token: Option<String>,
    tenant: Option<String>,
) -> Result<u32, ApiError> {
    let response = request::<serde_json::Value, crate::model::RevokeAllSessionsResponse>(
        REVOKE_OTHER_SESSIONS_MUTATION,
        serde_json::json!({}),
        token,
        tenant,
    )
    .await
    .map_err(|err| ApiError::Graphql(err.to_string()))?;

    confirmed_revoked_count(response.revoke_all_sessions)
}

fn confirmed_revoked_count(
    payload: crate::model::RevokeAllSessionsPayload,
) -> Result<u32, ApiError> {
    u32::try_from(payload.revoked_count)
        .ok()
        .filter(|_| payload.success)
        .ok_or_else(|| ApiError::Graphql("Session revocation was not confirmed".to_string()))
}

#[cfg(test)]
mod session_revocation_tests {
    use super::{confirmed_revoked_count, confirmed_session_revocation};
    use crate::model::{RevokeAllSessionsPayload, RevokeSessionPayload, SessionRevocation};

    #[test]
    fn bounded_session_view_requires_the_proving_row_and_reports_lookahead() {
        let session = |index: usize| crate::model::AuthSessionItem {
            id: format!("3ec4abfa-1f91-4dbc-8f06-{index:012x}"),
            ip_address: None,
            user_agent: None,
            last_used_at: None,
            expires_at: String::new(),
            created_at: String::new(),
            current: index == 0,
        };
        let expected = session(0).id;
        let mut rows: Vec<_> = (0..=super::SESSION_DISPLAY_LIMIT).map(session).collect();
        let capped = super::project_session_list(rows.clone(), &expected, None).unwrap();
        assert_eq!(capped.sessions.len(), super::SESSION_DISPLAY_LIMIT);
        assert_eq!(
            capped.next_after,
            Some(session(super::SESSION_DISPLAY_LIMIT - 1).id)
        );
        assert_eq!(capped.sessions[0].id, expected);

        rows.pop();
        assert!(
            super::project_session_list(rows.clone(), &expected, None)
                .unwrap()
                .next_after
                .is_none()
        );
        assert!(super::project_session_list(rows.clone(), &expected, Some(&rows[1].id)).is_err());
        assert!(super::project_session_list(rows.clone(), &session(1).id, None).is_err());
        assert!(super::project_session_list(vec![], &expected, None).is_err());
        rows[1].current = true;
        assert!(super::project_session_list(rows.clone(), &expected, None).is_err());
        rows[1].current = false;
        rows[1].id = rows[0].id.clone();
        assert!(super::project_session_list(rows, &expected, None).is_err());
    }

    #[test]
    fn single_revocation_distinguishes_new_revocation_from_an_ended_session() {
        for (revoked, expected) in [
            (true, SessionRevocation::Revoked),
            (false, SessionRevocation::AlreadyEnded),
        ] {
            assert_eq!(
                confirmed_session_revocation(RevokeSessionPayload {
                    success: true,
                    revoked,
                })
                .unwrap(),
                expected,
            );
            assert!(
                confirmed_session_revocation(RevokeSessionPayload {
                    success: false,
                    revoked,
                })
                .is_err()
            );
        }
        assert!(
            serde_json::from_value::<RevokeSessionPayload>(serde_json::json!({ "success": true }))
                .is_err()
        );
    }

    #[test]
    fn revoke_all_requires_a_successful_coherent_response() {
        assert_eq!(
            confirmed_revoked_count(RevokeAllSessionsPayload {
                success: true,
                revoked_count: 2,
            })
            .unwrap(),
            2
        );
        assert_eq!(
            confirmed_revoked_count(RevokeAllSessionsPayload {
                success: true,
                revoked_count: 0,
            })
            .unwrap(),
            0
        );
        for (success, revoked_count) in [(false, 0), (false, 2), (true, -1)] {
            assert!(
                confirmed_revoked_count(RevokeAllSessionsPayload {
                    success,
                    revoked_count,
                })
                .is_err()
            );
        }
    }
}
