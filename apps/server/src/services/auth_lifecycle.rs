use crate::auth::{AuthConfig, validate_password_policy};
use crate::error::Error;
use crate::models::users;
use crate::services::server_runtime_context::ServerRuntimeContext;
use rustok_auth::CredentialAuthority;
use sea_orm::ConnectionTrait;

use super::rbac_service::RbacService;

mod account;
mod login;
mod metrics;
mod password;
mod recovery;
mod refresh;
mod sessions;
mod types;

pub use metrics::AuthLifecycleMetricsSnapshot;
#[cfg(test)]
pub(crate) use metrics::{
    AUTH_CHANGE_PASSWORD_SESSIONS_REVOKED_TOTAL, AUTH_FLOW_INCONSISTENCY_TOTAL,
    AUTH_LOGIN_INACTIVE_USER_ATTEMPT_TOTAL, AUTH_PASSWORD_RESET_SESSIONS_REVOKED_TOTAL,
    MAX_FAILED_LOGIN_ATTEMPTS, REFRESH_REUSE_GRACE_SECONDS,
};
#[cfg(test)]
pub(crate) use recovery::unconfirmed_auth_commit;
pub(crate) use recovery::{
    commit_auth_transaction, expected_password_replacement, recovery_persisted_timestamp,
    verify_exact_role_settlement, verify_recovery_credential_retirement,
    verify_recovery_user_settlement,
};
#[cfg(test)]
pub(crate) use types::PreparedSessionTokens;
pub use types::{AuthLifecycleError, AuthTokens};
pub(crate) use types::{BulkSessionRevocation, PreparedNewUser, ProvingSessionUse};

pub struct AuthLifecycleService;

impl AuthLifecycleService {
    pub(crate) async fn create_user_in_tx<C>(
        db: &C,
        tenant_id: uuid::Uuid,
        prepared: PreparedNewUser,
        role: rustok_core::UserRole,
        status: Option<rustok_core::UserStatus>,
    ) -> std::result::Result<users::Model, AuthLifecycleError>
    where
        C: ConnectionTrait,
    {
        let user = Self::insert_new_user_in_tx(db, tenant_id, prepared, status).await?;
        RbacService::replace_user_role(db, &user.id, &tenant_id, role)
            .await
            .map_err(AuthLifecycleError::from)?;
        Ok(user)
    }

    #[instrument(skip(ctx, authority, name))]
    pub async fn update_profile_runtime(
        ctx: &ServerRuntimeContext,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        authority: CredentialAuthority,
        name: Option<String>,
    ) -> std::result::Result<users::Model, AuthLifecycleError> {
        Self::update_profile_db(ctx, tenant_id, user_id, authority, name).await
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AUTH_CHANGE_PASSWORD_SESSIONS_REVOKED_TOTAL, AUTH_FLOW_INCONSISTENCY_TOTAL,
        AUTH_LOGIN_INACTIVE_USER_ATTEMPT_TOTAL, AUTH_PASSWORD_RESET_SESSIONS_REVOKED_TOTAL,
        AuthLifecycleError, AuthLifecycleMetricsSnapshot, AuthLifecycleService, Error,
        MAX_FAILED_LOGIN_ATTEMPTS, PreparedSessionTokens, ProvingSessionUse,
        REFRESH_REUSE_GRACE_SECONDS, unconfirmed_auth_commit,
    };
    use crate::auth::{
        AuthConfig, MAX_PASSWORD_LENGTH_BYTES, decode_access_token, hash_password,
        hash_refresh_token,
    };
    use crate::models::_entities::{session_refresh_history, user_roles};
    use crate::models::{sessions, tenants, users};
    use crate::services::rbac_service::RbacService;
    use crate::services::server_runtime_context::ServerRuntimeContext;
    use chrono::{Duration, TimeZone, Utc};
    use rustok_core::UserStatus;
    use rustok_migrations::SqliteTestMigrator as Migrator;
    use rustok_test_utils::db::setup_test_db_with_migrations;
    use sea_orm::{
        ActiveModelTrait, ColumnTrait, ConnectionTrait, EntityTrait, PaginatorTrait, QueryFilter,
        Set, TransactionTrait,
    };
    use serial_test::serial;
    use std::sync::atomic::Ordering;
    use uuid::Uuid;

    mod account_and_profile;
    mod bulk_revocation;
    mod direct_revocation;
    mod fixtures;
    mod login_and_password;
    mod refresh_core;
    mod refresh_replay;
    mod sessions_logout;

    #[tokio::test]
    async fn user_permissions_are_consistent_for_same_role_across_creation_paths() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Permission Parity Tenant", "permission-parity")
            .insert(&db)
            .await
            .expect("failed to create tenant");

        let lifecycle_user = AuthLifecycleService::create_user_db(
            &db,
            tenant.id,
            "lifecycle@example.com",
            "Password123!",
            Some("Lifecycle User".to_string()),
            rustok_core::UserRole::Manager,
            None,
            rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
        )
        .await
        .expect("create_user via lifecycle path should succeed");

        let password_hash = hash_password("Password123!").expect("failed to hash password");
        let legacy_user = users::ActiveModel::new(tenant.id, "legacy@example.com", &password_hash);
        let legacy_user = legacy_user
            .insert(&db)
            .await
            .expect("legacy user insert should succeed");

        RbacService::replace_user_role(
            &db,
            &legacy_user.id,
            &tenant.id,
            rustok_core::UserRole::Manager,
        )
        .await
        .expect("legacy path should assign manager relations");

        let lifecycle_permissions =
            RbacService::get_user_permissions(&db, &tenant.id, &lifecycle_user.id)
                .await
                .expect("failed to fetch permissions for lifecycle user");
        let legacy_permissions =
            RbacService::get_user_permissions(&db, &tenant.id, &legacy_user.id)
                .await
                .expect("failed to fetch permissions for legacy user");

        assert_eq!(
            lifecycle_permissions, legacy_permissions,
            "same role should resolve to identical permissions independent of creation path"
        );
        assert!(
            lifecycle_permissions.contains(&rustok_api::Permission::PRODUCTS_CREATE),
            "manager permission baseline should include PRODUCTS_CREATE"
        );
    }

    #[tokio::test]
    async fn access_token_role_is_derived_from_relations() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Relation Role Tenant", "relation-role-tenant")
            .insert(&db)
            .await
            .expect("failed to create tenant");

        let password_hash = hash_password("Password123!").expect("failed to hash password");
        let user = users::ActiveModel::new(tenant.id, "relation-role@example.com", &password_hash);
        let user = user.insert(&db).await.expect("user insert should succeed");

        RbacService::replace_user_role(&db, &user.id, &tenant.id, rustok_core::UserRole::Manager)
            .await
            .expect("manager relation assignment should succeed");

        let config = test_auth_config("relation-role-secret", 600, 3600);

        let tokens = AuthLifecycleService::create_session_and_tokens_db(
            &db, &config, tenant.id, &user, None, None,
        )
        .await
        .expect("token issuance should succeed");

        let claims =
            decode_access_token(&config, &tokens.access_token).expect("access token should decode");

        assert_eq!(tokens.effective_role, rustok_core::UserRole::Manager);
        assert_eq!(claims.role, rustok_core::UserRole::Manager);
    }
}
