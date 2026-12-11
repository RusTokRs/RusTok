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

/// Metadata classifies the error, never message text. An uncertain write is
/// not evidence that the owner rejected or rolled back the operation.
fn public_owner_error(
    message: &str,
    code: Option<&str>,
    outcome: Option<&str>,
    is_mutation: bool,
    locale: Option<&str>,
) -> String {
    use crate::i18n::t;
    let message = message.trim();
    if matches!(outcome, None | Some("rejected")) {
        match code {
            Some("BAD_USER_INPUT" | "CONFLICT" | "NOT_FOUND" | "PERMISSION_DENIED")
                if !message.is_empty() =>
            {
                return message.to_owned();
            }
            Some("UNAUTHENTICATED") => {
                return t(locale, "rbac.error.signInRequired", "Sign in to continue");
            }
            _ => {}
        }
    }
    if is_mutation {
        t(
            locale,
            "rbac.mutation.unconfirmed",
            "Could not confirm the role change. Check the current role before trying again.",
        )
    } else {
        t(
            locale,
            "rbac.error.unavailable",
            "RBAC data could not be loaded",
        )
    }
}

#[cfg(test)]
#[test]
fn owner_error_projection_preserves_refusals_but_not_uncertain_or_internal_details() {
    let marker = "non-public transport details";
    for (code, outcome) in [
        (Some("INTERNAL_ERROR"), None),
        (None, None),
        (Some("CONFLICT"), Some("unknown")),
    ] {
        let message = public_owner_error(marker, code, outcome, true, Some("en"));
        assert!(message.starts_with("Could not confirm"));
        assert!(!message.contains(marker));
    }
    assert_eq!(
        public_owner_error("Reload the role", Some("CONFLICT"), None, true, Some("en")),
        "Reload the role"
    );
}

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

async fn fetch_bootstrap_native_checked() -> Result<RbacAdminBootstrap, String> {
    fetch_bootstrap_native()
        .await
        .map_err(|error| error.to_string())?
        .validate_catalog()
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
        fetch_bootstrap_native_checked,
        || graphql_adapter::fetch_bootstrap(token, tenant_slug, locale, user),
    )
    .await
}

/// Reconciliation of a write only reads through the form's selected transport.
pub async fn refresh_role_catalog(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: Option<String>,
    user: Option<AuthUser>,
) -> UiTransportResult<RbacAdminBootstrap> {
    execute_transport_policy(
        "rbac.refresh_role_catalog",
        selected_transport_path(),
        UiTransportRetrySafety::SafeToRetry,
        false,
        fetch_bootstrap_native_checked,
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
    use crate::model::AssignableRole;
    use rustok_ui_transport::UiTransportError;
    let path = selected_transport_path();
    if user_id.is_nil() {
        let error = "User ID must be a non-nil UUID";
        return Err(match path {
            UiTransportPath::NativeServer => {
                UiTransportError::native("rbac.assignable_roles", error)
            }
            UiTransportPath::Graphql => UiTransportError::graphql("rbac.assignable_roles", error),
        });
    }
    let native_scope = scope.clone();
    execute_transport_policy(
        "rbac.assignable_roles",
        path,
        UiTransportRetrySafety::SafeToRetry,
        false,
        || async {
            let choices = native_server_adapter::assignable_roles_native(native_scope, user_id)
                .await
                .map_err(|error| error.to_string())?;
            AssignableRole::validate_choices(choices).map_err(str::to_owned)
        },
        || async {
            let choices =
                graphql_adapter::fetch_assignable_roles(token, tenant_slug, locale, scope, user_id)
                    .await?;
            AssignableRole::validate_choices(choices).map_err(str::to_owned)
        },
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
