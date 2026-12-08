mod documents;
mod graphql_adapter;
mod native_server_adapter;

use rustok_auth_ui::model::AuthUser;
use rustok_ui_transport::{
    UiTransportPath, UiTransportResult, UiTransportRetrySafety, execute_transport_policy,
};

use crate::model::{
    RbacAdminBootstrap, RbacGrantReplacement, RbacRoleDeletionTarget, RbacRoleInfo,
};

pub use native_server_adapter::{
    create_role_native, delete_role_native, fetch_bootstrap_native, update_role_native,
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
    slug: String,
    name: String,
    description: Option<String>,
    grant_replacement: Option<RbacGrantReplacement>,
) -> UiTransportResult<RbacRoleInfo> {
    let native_slug = slug.clone();
    let native_name = name.clone();
    let native_description = description.clone();
    let native_grant_replacement = grant_replacement.clone();
    execute_transport_policy(
        "rbac.update_role",
        selected_transport_path(),
        UiTransportRetrySafety::AtMostOnce,
        false,
        || {
            update_role_native(
                native_slug,
                native_name,
                native_description,
                native_grant_replacement,
            )
        },
        || {
            graphql_adapter::update_role(
                token,
                tenant_slug,
                locale,
                slug,
                name,
                description,
                grant_replacement,
            )
        },
    )
    .await
}

pub async fn delete_role(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
    target: RbacRoleDeletionTarget,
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
