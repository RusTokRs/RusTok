mod documents;
mod graphql_adapter;
mod native_server_adapter;

use rustok_auth_ui::model::AuthUser;
use rustok_ui_transport::{
    UiTransportPath, UiTransportResult, UiTransportRetrySafety, execute_transport_policy,
};

use crate::model::{
    RbacAdminBootstrap, RbacMutationScope, RbacRoleAssignment, RbacRoleCreation, RbacRoleDeletion,
    RbacRoleInfo, RbacRoleUpdate,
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
    scope: RbacMutationScope,
    draft: RbacRoleCreation,
) -> UiTransportResult<RbacRoleInfo> {
    let native_scope = scope.clone();
    let native_draft = draft.clone();
    execute_transport_policy(
        "rbac.create_role",
        selected_transport_path(),
        UiTransportRetrySafety::AtMostOnce,
        false,
        || create_role_native(native_scope, native_draft),
        || graphql_adapter::create_role(token, tenant_slug, locale, scope, draft),
    )
    .await
}

pub async fn update_role(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
    scope: RbacMutationScope,
    update: RbacRoleUpdate,
) -> UiTransportResult<RbacRoleInfo> {
    let native_scope = scope.clone();
    let native_update = update.clone();
    execute_transport_policy(
        "rbac.update_role",
        selected_transport_path(),
        UiTransportRetrySafety::AtMostOnce,
        false,
        || update_role_native(native_scope, native_update),
        || graphql_adapter::update_role(token, tenant_slug, locale, scope, update),
    )
    .await
}

pub async fn delete_role(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
    scope: RbacMutationScope,
    target: RbacRoleDeletion,
) -> UiTransportResult<()> {
    let native_scope = scope.clone();
    let native_target = target.clone();
    execute_transport_policy(
        "rbac.delete_role",
        selected_transport_path(),
        UiTransportRetrySafety::AtMostOnce,
        false,
        || delete_role_native(native_scope, native_target),
        || graphql_adapter::delete_role(token, tenant_slug, locale, scope, target),
    )
    .await
}

/// Read fallback can render the catalog, but it cannot authorize a different write transport.
pub fn mutation_scope_for_selected_path(
    scope: Option<RbacMutationScope>,
) -> Option<RbacMutationScope> {
    scope.filter(|scope| {
        matches!(
            (selected_transport_path(), scope),
            (
                UiTransportPath::NativeServer,
                RbacMutationScope::Native { .. }
            ) | (UiTransportPath::Graphql, RbacMutationScope::Graphql { .. })
        )
    })
}

pub async fn assign_user_role(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
    scope: RbacMutationScope,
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

/// Read choices with the same scope as the eventual operation. A fallback
/// transport cannot attest to the authority of that original draft.
pub async fn fetch_assignable_roles(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
    scope: RbacMutationScope,
    user_id: uuid::Uuid,
) -> UiTransportResult<Vec<crate::model::AssignableRole>> {
    let native_scope = scope.clone();
    execute_transport_policy(
        "rbac.assignable_roles",
        selected_transport_path(),
        UiTransportRetrySafety::SafeToRetry,
        false,
        || native_server_adapter::assignable_roles_native(native_scope, user_id),
        || graphql_adapter::fetch_assignable_roles(token, tenant_slug, locale, scope, user_id),
    )
    .await
}

/// Keep journal requests in their verified tenant/session and transport.
pub async fn fetch_role_assignment_history(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
    scope: RbacMutationScope,
    filters: crate::model::RoleAssignmentHistoryFilters,
    after: Option<String>,
) -> UiTransportResult<crate::model::RoleAssignmentHistoryPage> {
    let native_scope = scope.clone();
    let native_after = after.clone();
    execute_transport_policy(
        "rbac.role_assignment_history",
        selected_transport_path(),
        UiTransportRetrySafety::SafeToRetry,
        false,
        || {
            native_server_adapter::role_assignment_history_native(
                native_scope,
                filters.user_id,
                filters.actor_id,
                native_after,
                filters.occurred_from,
                filters.occurred_through,
            )
        },
        || {
            graphql_adapter::fetch_role_assignment_history(
                token,
                tenant_slug,
                locale,
                scope,
                filters,
                after,
            )
        },
    )
    .await
}
