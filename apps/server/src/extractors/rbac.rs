use axum::http::StatusCode;
use rustok_api::Permission;

use crate::extractors::auth::CurrentUser;

/// A CurrentUser is admitted evidence, not a perpetual permission grant.
fn checked_scope_permissions(
    user: &CurrentUser,
) -> Result<Option<Vec<Permission>>, (StatusCode, String)> {
    let unavailable = || {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "Request authority is temporarily unavailable".to_string(),
        )
    };
    if !rustok_auth::application_clock::local_now()
        .is_ok_and(|now| now < user.access_token_expires_at)
        || crate::services::rbac_runtime::request_authority_epoch(user.user.tenant_id, user.user.id)
            != Some(user.rbac_epoch)
    {
        return Err(unavailable());
    }
    crate::services::rbac_request_scope::checked_permissions_for(
        &user.user.tenant_id,
        &user.user.id,
    )
    .map_err(|_| unavailable())
}

fn has_effective_permission(
    user: &CurrentUser,
    scope: Option<&[Permission]>,
    permission: &Permission,
) -> bool {
    rustok_rbac::has_effective_permission_in_set(&user.permissions, permission)
        && scope.is_none_or(|permissions| {
            rustok_rbac::has_effective_permission_in_set(permissions, permission)
        })
}

/// Extractor that enforces a specific permission
///
/// This extractor will:
/// 1. Extract the CurrentUser (which handles authentication)
/// 2. Check if the user has the required permission
/// 3. Return 403 Forbidden if permission is denied
///
/// # Example
/// ```rust,ignore
/// async fn create_product(
///     State(ctx): State<AppState>,
///     RequirePermission(user, Permission::PRODUCTS_CREATE): RequirePermission,
///     Json(input): Json<CreateProductInput>,
/// ) -> Result<Json<ProductResponse>> {
///     // User is guaranteed to have PRODUCTS_CREATE permission
///     // ...
/// }
/// ```
/// Helper macro to create permission-checking extractors
///
/// Since Rust doesn't support const generics for complex types yet,
/// we need to create wrapper types for each permission check.
///
/// # Example
/// ```rust,ignore
/// // In controller
/// async fn create_product(
///     State(ctx): State<AppState>,
///     RequireProductCreate(user): RequireProductCreate,
///     Json(input): Json<CreateProductInput>,
/// ) -> Result<Json<ProductResponse>> {
///     // User has PRODUCTS_CREATE permission
/// }
/// ```
#[macro_export]
macro_rules! define_permission_extractor {
    ($name:ident, $permission:expr) => {
        pub struct $name(pub $crate::extractors::auth::CurrentUser);

        impl<S> axum::extract::FromRequestParts<S> for $name
        where
            S: Send + Sync,
            $crate::services::server_runtime_context::ServerAuthRuntime: axum::extract::FromRef<S>,
        {
            type Rejection = (axum::http::StatusCode, String);

            async fn from_request_parts(
                parts: &mut axum::http::request::Parts,
                state: &S,
            ) -> Result<Self, Self::Rejection> {
                let user = $crate::extractors::auth::CurrentUser::from_request_parts(parts, state)
                    .await
                    .map_err(|(code, msg)| (code, msg.to_string()))?;

                $crate::extractors::rbac::check_permission(&user, $permission)?;

                Ok($name(user))
            }
        }
    };
}

// Define common permission extractors
define_permission_extractor!(RequirePostsCreate, rustok_api::Permission::POSTS_CREATE);
define_permission_extractor!(RequirePostsRead, rustok_api::Permission::POSTS_READ);
define_permission_extractor!(RequirePostsUpdate, rustok_api::Permission::POSTS_UPDATE);
define_permission_extractor!(RequirePostsDelete, rustok_api::Permission::POSTS_DELETE);
define_permission_extractor!(RequirePostsList, rustok_api::Permission::POSTS_LIST);

define_permission_extractor!(RequireNodesCreate, rustok_api::Permission::NODES_CREATE);
define_permission_extractor!(RequireNodesRead, rustok_api::Permission::NODES_READ);
define_permission_extractor!(RequireNodesUpdate, rustok_api::Permission::NODES_UPDATE);
define_permission_extractor!(RequireNodesDelete, rustok_api::Permission::NODES_DELETE);
define_permission_extractor!(RequireNodesList, rustok_api::Permission::NODES_LIST);

define_permission_extractor!(
    RequireProductsCreate,
    rustok_api::Permission::PRODUCTS_CREATE
);
define_permission_extractor!(RequireProductsRead, rustok_api::Permission::PRODUCTS_READ);
define_permission_extractor!(
    RequireProductsUpdate,
    rustok_api::Permission::PRODUCTS_UPDATE
);
define_permission_extractor!(
    RequireProductsDelete,
    rustok_api::Permission::PRODUCTS_DELETE
);
define_permission_extractor!(RequireProductsList, rustok_api::Permission::PRODUCTS_LIST);

define_permission_extractor!(RequireOrdersCreate, rustok_api::Permission::ORDERS_CREATE);
define_permission_extractor!(RequireOrdersRead, rustok_api::Permission::ORDERS_READ);
define_permission_extractor!(RequireOrdersUpdate, rustok_api::Permission::ORDERS_UPDATE);
define_permission_extractor!(RequireOrdersDelete, rustok_api::Permission::ORDERS_DELETE);
define_permission_extractor!(RequireOrdersList, rustok_api::Permission::ORDERS_LIST);

define_permission_extractor!(RequireUsersCreate, rustok_api::Permission::USERS_CREATE);
define_permission_extractor!(RequireUsersRead, rustok_api::Permission::USERS_READ);
define_permission_extractor!(RequireUsersUpdate, rustok_api::Permission::USERS_UPDATE);
define_permission_extractor!(RequireUsersDelete, rustok_api::Permission::USERS_DELETE);
define_permission_extractor!(RequireUsersList, rustok_api::Permission::USERS_LIST);

define_permission_extractor!(RequireSettingsRead, rustok_api::Permission::SETTINGS_READ);
define_permission_extractor!(
    RequireSettingsUpdate,
    rustok_api::Permission::SETTINGS_UPDATE
);
define_permission_extractor!(
    RequireFlexSchemasCreate,
    rustok_api::Permission::FLEX_SCHEMAS_CREATE
);
define_permission_extractor!(
    RequireFlexSchemasRead,
    rustok_api::Permission::FLEX_SCHEMAS_READ
);
define_permission_extractor!(
    RequireFlexSchemasUpdate,
    rustok_api::Permission::FLEX_SCHEMAS_UPDATE
);
define_permission_extractor!(
    RequireFlexSchemasDelete,
    rustok_api::Permission::FLEX_SCHEMAS_DELETE
);
define_permission_extractor!(
    RequireFlexSchemasList,
    rustok_api::Permission::FLEX_SCHEMAS_LIST
);
define_permission_extractor!(
    RequireFlexEntriesCreate,
    rustok_api::Permission::FLEX_ENTRIES_CREATE
);
define_permission_extractor!(
    RequireFlexEntriesRead,
    rustok_api::Permission::FLEX_ENTRIES_READ
);
define_permission_extractor!(
    RequireFlexEntriesUpdate,
    rustok_api::Permission::FLEX_ENTRIES_UPDATE
);
define_permission_extractor!(
    RequireFlexEntriesDelete,
    rustok_api::Permission::FLEX_ENTRIES_DELETE
);
define_permission_extractor!(
    RequireFlexEntriesList,
    rustok_api::Permission::FLEX_ENTRIES_LIST
);

define_permission_extractor!(RequireAnalyticsRead, rustok_api::Permission::ANALYTICS_READ);
define_permission_extractor!(
    RequireAnalyticsExport,
    rustok_api::Permission::ANALYTICS_EXPORT
);

define_permission_extractor!(
    RequireBlogPostsCreate,
    rustok_api::Permission::BLOG_POSTS_CREATE
);
define_permission_extractor!(
    RequireBlogPostsRead,
    rustok_api::Permission::BLOG_POSTS_READ
);
define_permission_extractor!(
    RequireBlogPostsUpdate,
    rustok_api::Permission::BLOG_POSTS_UPDATE
);
define_permission_extractor!(
    RequireBlogPostsDelete,
    rustok_api::Permission::BLOG_POSTS_DELETE
);
define_permission_extractor!(
    RequireBlogPostsList,
    rustok_api::Permission::BLOG_POSTS_LIST
);
define_permission_extractor!(
    RequireBlogPostsPublish,
    rustok_api::Permission::BLOG_POSTS_PUBLISH
);

define_permission_extractor!(
    RequireForumTopicsCreate,
    rustok_api::Permission::FORUM_TOPICS_CREATE
);
define_permission_extractor!(
    RequireForumTopicsRead,
    rustok_api::Permission::FORUM_TOPICS_READ
);
define_permission_extractor!(
    RequireForumTopicsUpdate,
    rustok_api::Permission::FORUM_TOPICS_UPDATE
);
define_permission_extractor!(
    RequireForumTopicsDelete,
    rustok_api::Permission::FORUM_TOPICS_DELETE
);
define_permission_extractor!(
    RequireForumTopicsList,
    rustok_api::Permission::FORUM_TOPICS_LIST
);
define_permission_extractor!(
    RequireForumTopicsModerate,
    rustok_api::Permission::FORUM_TOPICS_MODERATE
);

define_permission_extractor!(
    RequireForumRepliesCreate,
    rustok_api::Permission::FORUM_REPLIES_CREATE
);
define_permission_extractor!(
    RequireForumRepliesRead,
    rustok_api::Permission::FORUM_REPLIES_READ
);
define_permission_extractor!(
    RequireForumRepliesModerate,
    rustok_api::Permission::FORUM_REPLIES_MODERATE
);

define_permission_extractor!(
    RequireForumCategoriesCreate,
    rustok_api::Permission::FORUM_CATEGORIES_CREATE
);
define_permission_extractor!(
    RequireForumCategoriesList,
    rustok_api::Permission::FORUM_CATEGORIES_LIST
);
define_permission_extractor!(
    RequireForumCategoriesUpdate,
    rustok_api::Permission::FORUM_CATEGORIES_UPDATE
);
define_permission_extractor!(
    RequireForumCategoriesDelete,
    rustok_api::Permission::FORUM_CATEGORIES_DELETE
);

define_permission_extractor!(RequirePagesCreate, rustok_api::Permission::PAGES_CREATE);
define_permission_extractor!(RequirePagesRead, rustok_api::Permission::PAGES_READ);
define_permission_extractor!(RequirePagesUpdate, rustok_api::Permission::PAGES_UPDATE);
define_permission_extractor!(RequirePagesDelete, rustok_api::Permission::PAGES_DELETE);

define_permission_extractor!(RequireInventoryRead, rustok_api::Permission::INVENTORY_READ);
define_permission_extractor!(
    RequireInventoryUpdate,
    rustok_api::Permission::INVENTORY_UPDATE
);
define_permission_extractor!(RequireInventoryList, rustok_api::Permission::INVENTORY_LIST);

define_permission_extractor!(RequireScriptsCreate, rustok_api::Permission::SCRIPTS_CREATE);
define_permission_extractor!(RequireScriptsRead, rustok_api::Permission::SCRIPTS_READ);
define_permission_extractor!(RequireScriptsList, rustok_api::Permission::SCRIPTS_LIST);
define_permission_extractor!(RequireScriptsManage, rustok_api::Permission::SCRIPTS_MANAGE);

define_permission_extractor!(RequireMcpRead, rustok_api::Permission::MCP_READ);
define_permission_extractor!(RequireMcpManage, rustok_api::Permission::MCP_MANAGE);

define_permission_extractor!(
    RequireWorkflowsCreate,
    rustok_api::Permission::WORKFLOWS_CREATE
);
define_permission_extractor!(RequireWorkflowsRead, rustok_api::Permission::WORKFLOWS_READ);
define_permission_extractor!(
    RequireWorkflowsUpdate,
    rustok_api::Permission::WORKFLOWS_UPDATE
);
define_permission_extractor!(
    RequireWorkflowsDelete,
    rustok_api::Permission::WORKFLOWS_DELETE
);
define_permission_extractor!(RequireWorkflowsList, rustok_api::Permission::WORKFLOWS_LIST);
define_permission_extractor!(
    RequireWorkflowsExecute,
    rustok_api::Permission::WORKFLOWS_EXECUTE
);
define_permission_extractor!(
    RequireWorkflowExecutionsRead,
    rustok_api::Permission::WORKFLOW_EXECUTIONS_READ
);
define_permission_extractor!(
    RequireWorkflowExecutionsList,
    rustok_api::Permission::WORKFLOW_EXECUTIONS_LIST
);

define_permission_extractor!(RequireLogsRead, rustok_api::Permission::LOGS_READ);
define_permission_extractor!(RequireLogsList, rustok_api::Permission::LOGS_LIST);

define_permission_extractor!(
    RequireTaxonomyCreate,
    rustok_api::Permission::TAXONOMY_CREATE
);
define_permission_extractor!(RequireTaxonomyRead, rustok_api::Permission::TAXONOMY_READ);
define_permission_extractor!(
    RequireTaxonomyUpdate,
    rustok_api::Permission::TAXONOMY_UPDATE
);
define_permission_extractor!(
    RequireTaxonomyDelete,
    rustok_api::Permission::TAXONOMY_DELETE
);
define_permission_extractor!(RequireTaxonomyList, rustok_api::Permission::TAXONOMY_LIST);
define_permission_extractor!(
    RequireTaxonomyManage,
    rustok_api::Permission::TAXONOMY_MANAGE
);

define_permission_extractor!(
    RequireNavigationCreate,
    rustok_api::Permission::NAVIGATION_CREATE
);
define_permission_extractor!(
    RequireNavigationRead,
    rustok_api::Permission::NAVIGATION_READ
);
define_permission_extractor!(
    RequireNavigationUpdate,
    rustok_api::Permission::NAVIGATION_UPDATE
);
define_permission_extractor!(
    RequireNavigationDelete,
    rustok_api::Permission::NAVIGATION_DELETE
);
define_permission_extractor!(
    RequireNavigationList,
    rustok_api::Permission::NAVIGATION_LIST
);
define_permission_extractor!(
    RequireNavigationManage,
    rustok_api::Permission::NAVIGATION_MANAGE
);

define_permission_extractor!(RequireFormsRead, rustok_api::Permission::FORMS_READ);
define_permission_extractor!(RequireFormsList, rustok_api::Permission::FORMS_LIST);
define_permission_extractor!(RequireFormsUpdate, rustok_api::Permission::FORMS_UPDATE);
define_permission_extractor!(RequireFormsManage, rustok_api::Permission::FORMS_MANAGE);

define_permission_extractor!(RequireSeoRead, rustok_api::Permission::SEO_READ);
define_permission_extractor!(RequireSeoUpdate, rustok_api::Permission::SEO_UPDATE);
define_permission_extractor!(RequireSeoPublish, rustok_api::Permission::SEO_PUBLISH);
define_permission_extractor!(RequireSeoManage, rustok_api::Permission::SEO_MANAGE);

define_permission_extractor!(RequireMediaCreate, rustok_api::Permission::MEDIA_CREATE);
define_permission_extractor!(RequireMediaRead, rustok_api::Permission::MEDIA_READ);
define_permission_extractor!(RequireMediaUpdate, rustok_api::Permission::MEDIA_UPDATE);
define_permission_extractor!(RequireMediaDelete, rustok_api::Permission::MEDIA_DELETE);
define_permission_extractor!(RequireMediaList, rustok_api::Permission::MEDIA_LIST);
define_permission_extractor!(RequireMediaManage, rustok_api::Permission::MEDIA_MANAGE);

define_permission_extractor!(
    RequireWebhooksCreate,
    rustok_api::Permission::WEBHOOKS_CREATE
);
define_permission_extractor!(RequireWebhooksRead, rustok_api::Permission::WEBHOOKS_READ);
define_permission_extractor!(
    RequireWebhooksUpdate,
    rustok_api::Permission::WEBHOOKS_UPDATE
);
define_permission_extractor!(
    RequireWebhooksDelete,
    rustok_api::Permission::WEBHOOKS_DELETE
);
define_permission_extractor!(RequireWebhooksList, rustok_api::Permission::WEBHOOKS_LIST);
define_permission_extractor!(
    RequireWebhooksManage,
    rustok_api::Permission::WEBHOOKS_MANAGE
);

define_permission_extractor!(
    RequireTranslationsCreate,
    rustok_api::Permission::TRANSLATIONS_CREATE
);
define_permission_extractor!(
    RequireTranslationsRead,
    rustok_api::Permission::TRANSLATIONS_READ
);
define_permission_extractor!(
    RequireTranslationsUpdate,
    rustok_api::Permission::TRANSLATIONS_UPDATE
);
define_permission_extractor!(
    RequireTranslationsDelete,
    rustok_api::Permission::TRANSLATIONS_DELETE
);
define_permission_extractor!(
    RequireTranslationsList,
    rustok_api::Permission::TRANSLATIONS_LIST
);
define_permission_extractor!(
    RequireTranslationsManage,
    rustok_api::Permission::TRANSLATIONS_MANAGE
);

/// Helper to check permission inline without extractor
///
/// # Example
/// ```rust,ignore
/// pub async fn some_handler(
///     user: CurrentUser,
///     // ...
/// ) -> Result<Response> {
///     check_permission(&user, Permission::PRODUCTS_UPDATE)?;
///     // ...
/// }
/// ```
pub fn check_permission(
    user: &CurrentUser,
    permission: Permission,
) -> Result<(), (StatusCode, String)> {
    let scope = checked_scope_permissions(user)?;
    if !has_effective_permission(user, scope.as_deref(), &permission) {
        return Err((
            StatusCode::FORBIDDEN,
            format!("Insufficient permissions. Required: {}", permission),
        ));
    }
    Ok(())
}

/// Helper to check if user has any of the provided permissions
pub fn check_any_permission(
    user: &CurrentUser,
    permissions: &[Permission],
) -> Result<(), (StatusCode, String)> {
    let scope = checked_scope_permissions(user)?;
    if !permissions
        .iter()
        .any(|permission| has_effective_permission(user, scope.as_deref(), permission))
    {
        let perms_str = permissions
            .iter()
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        return Err((
            StatusCode::FORBIDDEN,
            format!("Insufficient permissions. Required any of: {}", perms_str),
        ));
    }
    Ok(())
}

/// Helper to check if user has all of the provided permissions
pub fn check_all_permissions(
    user: &CurrentUser,
    permissions: &[Permission],
) -> Result<(), (StatusCode, String)> {
    // Fail closed: an empty requirement set at an authorization gate is a
    // caller bug, never a grant (same convention as `check_any_permission`).
    if permissions.is_empty() {
        return Err((
            StatusCode::FORBIDDEN,
            "Insufficient permissions. Required all of: ".to_string(),
        ));
    }
    let scope = checked_scope_permissions(user)?;
    if !permissions
        .iter()
        .all(|permission| has_effective_permission(user, scope.as_deref(), permission))
    {
        let perms_str = permissions
            .iter()
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        return Err((
            StatusCode::FORBIDDEN,
            format!("Insufficient permissions. Required all of: {}", perms_str),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;
    use rustok_api::{AuthPrincipalKind, Permission};
    use rustok_core::UserRole;

    fn create_test_user(role: UserRole) -> CurrentUser {
        use crate::models::users;
        let user = users::Model {
            id: rustok_core::generate_id(),
            tenant_id: rustok_core::generate_id(),
            email: "test@example.com".to_string(),
            password_hash: "hash".to_string(),
            name: None,
            status: rustok_core::UserStatus::Active,
            email_verified_at: None,
            last_login_at: None,
            failed_login_count: 0,
            locked_until: None,
            password_changed_at: None,
            recovery_revision: 0,
            metadata: serde_json::json!({}),
            created_at: chrono::Utc::now().into(),
            updated_at: chrono::Utc::now().into(),
        };

        let permissions = rustok_core::Rbac::permissions_for_role(&role)
            .iter()
            .cloned()
            .collect();

        let rbac_epoch =
            crate::services::rbac_runtime::request_authority_epoch(user.tenant_id, user.id)
                .expect("fixture authority epoch");
        CurrentUser {
            user,
            session_id: rustok_core::generate_id(),
            permissions,
            inferred_role: role,
            actor_kind: rustok_core::SecurityActorKind::User,
            principal_kind: AuthPrincipalKind::DirectUser,
            client_id: None,
            scopes: vec![],
            grant_type: "direct".to_string(),
            access_token_expires_at: chrono::Utc::now() + chrono::Duration::hours(1),
            rbac_epoch,
            static_authority_revision: None,
            oauth_credential: None,
            module_policy_authority: None,
        }
    }

    #[test]
    fn test_check_permission_allows_authorized() {
        let admin_user = create_test_user(UserRole::Admin);
        let result = check_permission(&admin_user, Permission::POSTS_CREATE);
        assert!(result.is_ok());
    }

    #[test]
    fn test_check_permission_denies_unauthorized() {
        let customer_user = create_test_user(UserRole::Customer);
        let result = check_permission(&customer_user, Permission::PRODUCTS_DELETE);
        assert!(result.is_err());
        if let Err((code, _msg)) = result {
            assert_eq!(code, StatusCode::FORBIDDEN);
        }
    }

    #[test]
    fn test_check_any_permission_success() {
        let customer_user = create_test_user(UserRole::Customer);
        let result = check_any_permission(
            &customer_user,
            &[Permission::POSTS_READ, Permission::PRODUCTS_CREATE],
        );
        assert!(result.is_ok()); // Customer has POSTS_READ
    }

    #[test]
    fn test_check_any_permission_failure() {
        let customer_user = create_test_user(UserRole::Customer);
        let result = check_any_permission(
            &customer_user,
            &[Permission::PRODUCTS_DELETE, Permission::USERS_DELETE],
        );
        assert!(result.is_err());
    }

    #[test]
    fn test_check_all_permissions_success() {
        let manager_user = create_test_user(UserRole::Manager);
        let result = check_all_permissions(
            &manager_user,
            &[Permission::PRODUCTS_READ, Permission::PRODUCTS_CREATE],
        );
        assert!(result.is_ok());
    }

    #[test]
    fn test_check_all_permissions_failure() {
        let customer_user = create_test_user(UserRole::Customer);
        let result = check_all_permissions(
            &customer_user,
            &[Permission::PRODUCTS_READ, Permission::PRODUCTS_DELETE],
        );
        assert!(result.is_err()); // Customer doesn't have DELETE
    }

    #[test]
    fn test_check_all_permissions_empty_is_forbidden() {
        let customer_user = create_test_user(UserRole::Customer);
        let result = check_all_permissions(&customer_user, &[]);
        assert!(result.is_err());
    }

    #[test]
    fn test_check_any_permission_empty_is_forbidden() {
        let customer_user = create_test_user(UserRole::Customer);
        let result = check_any_permission(&customer_user, &[]);
        assert!(result.is_err());
        if let Err((code, _msg)) = result {
            assert_eq!(code, StatusCode::FORBIDDEN);
        }
    }

    #[test]
    fn expired_or_superseded_current_user_cannot_authorize() {
        let mut admin = create_test_user(UserRole::SuperAdmin);
        admin.access_token_expires_at = chrono::Utc::now() - chrono::Duration::seconds(1);
        assert_eq!(
            check_permission(&admin, Permission::USERS_DELETE)
                .unwrap_err()
                .0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        admin.access_token_expires_at = chrono::Utc::now() + chrono::Duration::hours(1);
        admin.rbac_epoch = 0; // Zero is never an admitted epoch.
        assert_eq!(
            check_any_permission(&admin, &[Permission::USERS_DELETE])
                .unwrap_err()
                .0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            check_all_permissions(&admin, &[Permission::USERS_DELETE])
                .unwrap_err()
                .0,
            StatusCode::SERVICE_UNAVAILABLE
        );
    }

    #[tokio::test]
    async fn current_user_permission_gate_respects_matching_scope_ceiling() {
        use crate::services::rbac_request_scope::{
            RbacRequestScope, invalidate_current_rbac_request_scope, with_rbac_request_scope,
        };

        let admin = create_test_user(UserRole::SuperAdmin);
        let tenant = admin.user.tenant_id;
        let actor = admin.user.id;
        let scope = RbacRequestScope::new(
            tenant,
            actor,
            vec![Permission::USERS_READ],
            UserRole::SuperAdmin,
        );
        with_rbac_request_scope(Some(scope), async {
            assert!(check_permission(&admin, Permission::USERS_READ).is_ok());
            assert_eq!(
                check_permission(&admin, Permission::USERS_DELETE)
                    .unwrap_err()
                    .0,
                StatusCode::FORBIDDEN
            );
            assert!(
                check_any_permission(&admin, &[Permission::USERS_DELETE, Permission::USERS_READ],)
                    .is_ok()
            );
            assert!(
                check_all_permissions(&admin, &[Permission::USERS_DELETE, Permission::USERS_READ],)
                    .is_err()
            );
            invalidate_current_rbac_request_scope(&tenant, &actor);
            assert_eq!(
                check_permission(&admin, Permission::USERS_READ)
                    .unwrap_err()
                    .0,
                StatusCode::SERVICE_UNAVAILABLE
            );
        })
        .await;
    }

    #[test]
    fn test_super_admin_has_effective_permissions() {
        let admin = create_test_user(UserRole::SuperAdmin);
        assert!(check_permission(&admin, Permission::USERS_DELETE).is_ok());
        assert!(check_permission(&admin, Permission::SETTINGS_UPDATE).is_ok());
    }
}
