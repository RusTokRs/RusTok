mod documents;
mod graphql_adapter;
mod native_server_adapter;

use rustok_auth_ui::model::AuthUser;
use rustok_ui_transport::{
    UiTransportPath, UiTransportResult, UiTransportRetrySafety, execute_transport_policy,
};

use crate::model::{
    RbacAdminBootstrap, RbacAssignmentScope, RbacRoleAssignment, RbacRoleDeletion, RbacRoleInfo,
    RbacRoleUpdate,
};

pub use native_server_adapter::{
    assign_user_role_native, create_role_native, delete_role_native, fetch_bootstrap_native,
    update_role_native,
};

fn selected_transport_path() -> UiTransportPath {
    #[cfg(all(target_arch = "wasm32", not(feature = "hydrate")))]
    {
        UiTransportPath::Graphql
    }
    #[cfg(not(all(target_arch = "wasm32", not(feature = "hydrate"))))]
    {
        UiTransportPath::NativeServer
    }
}

/// Read-only bootstrap is safe to retry through the other transport.
pub async fn fetch_bootstrap(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
    user: Option<AuthUser>,
) -> UiTransportResult<RbacAdminBootstrap> {
    execute_transport_policy(
        "rbac.bootstrap",
        selected_transport_path(),
        UiTransportRetrySafety::SafeToRetry,
        true,
        fetch_bootstrap_native,
        || graphql_adapter::fetch_bootstrap(token, tenant_slug, locale, user),
    )
    .await
}

/// Mutations are at-most-once. Never retry through another transport after an
/// uncertain response because the owner may already have committed the transaction.
pub async fn create_role(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
    name: String,
    slug: String,
    description: Option<String>,
    permissions: Vec<String>,
) -> UiTransportResult<RbacRoleInfo> {
    let native_name = name.clone();
    let native_slug = slug.clone();
    let native_description = description.clone();
    let native_permissions = permissions.clone();
    execute_transport_policy(
        "rbac.create_role",
        selected_transport_path(),
        UiTransportRetrySafety::AtMostOnce,
        false,
        || {
            create_role_native(
                native_name,
                native_slug,
                native_description,
                native_permissions,
            )
        },
        || {
            graphql_adapter::create_role(
                token,
                tenant_slug,
                locale,
                name,
                slug,
                description,
                permissions,
            )
        },
    )
    .await
}

pub async fn update_role(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
    update: RbacRoleUpdate,
) -> UiTransportResult<RbacRoleInfo> {
    let native_update = update.clone();
    execute_transport_policy(
        "rbac.update_role",
        selected_transport_path(),
        UiTransportRetrySafety::AtMostOnce,
        false,
        || update_role_native(native_update),
        || graphql_adapter::update_role(token, tenant_slug, locale, update),
    )
    .await
}

pub async fn delete_role(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
    target: RbacRoleDeletion,
) -> UiTransportResult<()> {
    let native_target = target.clone();
    execute_transport_policy(
        "rbac.delete_role",
        selected_transport_path(),
        UiTransportRetrySafety::AtMostOnce,
        false,
        || delete_role_native(native_target),
        || graphql_adapter::delete_role(token, tenant_slug, locale, target),
    )
    .await
}

/// Read fallback can render the catalog, but it cannot authorize a different write transport.
pub fn assignment_scope_for_selected_path(
    scope: Option<RbacAssignmentScope>,
) -> Option<RbacAssignmentScope> {
    scope.filter(|scope| {
        matches!(
            (selected_transport_path(), scope),
            (
                UiTransportPath::NativeServer,
                RbacAssignmentScope::Native { .. }
            ) | (
                UiTransportPath::Graphql,
                RbacAssignmentScope::Graphql { .. }
            )
        )
    })
}

pub async fn assign_user_role(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
    scope: RbacAssignmentScope,
    intent: RbacRoleAssignment,
) -> UiTransportResult<()> {
    let native_scope = scope.clone();
    let native_intent = intent.clone();
    execute_transport_policy(
        "rbac.assign_user_role",
        selected_transport_path(),
        UiTransportRetrySafety::AtMostOnce,
        false,
        || assign_user_role_native(native_scope, native_intent),
        || graphql_adapter::assign_user_role(token, tenant_slug, locale, scope, intent),
    )
    .await
}
