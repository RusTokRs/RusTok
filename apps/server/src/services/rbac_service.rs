use crate::error::Result;
use sea_orm::{ConnectionTrait, DatabaseConnection};
use tracing::{debug, warn};

use rustok_core::UserRole;

use rustok_api::Permission;
use rustok_rbac::{
    PermissionResolver, evaluate_all_permissions, evaluate_any_permission,
    evaluate_single_permission,
};
use rustok_telemetry::metrics;

use super::rbac_persistence::replace_user_role_via_store;
use super::rbac_request_scope::{
    checked_permissions_for, checked_role_for, ensure_scope_authority,
};
pub use super::rbac_runtime::RbacResolverMetricsSnapshot;
use super::rbac_runtime::{
    AuthorizationCheck, ServerRuntimePermissionResolver,
    authorize_request as authorize_rbac_request,
    invalidate_user_permissions_cache as invalidate_permission_runtime_cache,
    invalidate_user_rbac_caches as invalidate_rbac_runtime_caches,
    metrics_snapshot as rbac_metrics_snapshot,
    observe_authorization_decision as observe_rbac_authorization_decision,
    record_claim_role_mismatch as record_rbac_claim_role_mismatch, record_permission_cache_result,
    record_permission_lookup_latency as record_rbac_permission_lookup_latency,
    resolver as rbac_runtime_resolver,
};

pub struct RbacService;

impl RbacService {
    pub async fn invalidate_user_permissions_cache(tenant_id: &uuid::Uuid, user_id: &uuid::Uuid) {
        debug!(
            tenant_id = %tenant_id,
            user_id = %user_id,
            "Invalidating user permissions cache"
        );
        invalidate_permission_runtime_cache(tenant_id, user_id).await;
    }

    pub async fn invalidate_user_rbac_caches(tenant_id: &uuid::Uuid, user_id: &uuid::Uuid) {
        debug!(
            tenant_id = %tenant_id,
            user_id = %user_id,
            "Invalidating user RBAC caches"
        );
        invalidate_rbac_runtime_caches(tenant_id, user_id).await;
    }

    pub fn record_claim_role_mismatch() {
        record_rbac_claim_role_mismatch();
    }

    fn record_authz_entrypoint_call(entry_point: &str, path: &str) {
        metrics::record_module_entrypoint_call("rbac", entry_point, path);
    }

    pub fn metrics_snapshot() -> RbacResolverMetricsSnapshot {
        rbac_metrics_snapshot()
    }

    pub async fn has_permission(
        db: &DatabaseConnection,
        tenant_id: &uuid::Uuid,
        user_id: &uuid::Uuid,
        required_permission: &Permission,
    ) -> Result<bool> {
        Self::record_authz_entrypoint_call("has_permission", "library");

        // Retain the original request ceiling, but corroborate its durable
        // static authority before evaluating the snapshot.
        ensure_scope_authority(Some(db), tenant_id, user_id).await?;
        if let Some(permissions) = checked_permissions_for(tenant_id, user_id)? {
            let allowed = evaluate_single_permission(&permissions, required_permission).allowed;
            debug!(
                tenant_id = %tenant_id,
                user_id = %user_id,
                required_permission = %required_permission,
                permissions_count = permissions.len(),
                allowed,
                "rbac request-scoped permission check"
            );
            return Ok(allowed);
        }

        let outcome = authorize_rbac_request(
            db,
            tenant_id,
            user_id,
            AuthorizationCheck::Single(required_permission),
        )
        .await?;
        let decision = outcome.decision;
        let allowed = decision.allowed;
        let denied = decision.denied_reason.clone();
        let permissions_count = decision.permissions_count;
        let cache_hit = decision.cache_hit;
        let latency_ms = outcome.latency_ms;

        debug!(
            tenant_id = %tenant_id,
            user_id = %user_id,
            required_permission = %required_permission,
            engine = ?decision.engine,
            permissions_count,
            cache_hit,
            denied_reason = denied.as_ref().map(|(_, reason)| reason.as_str()),
            allowed,
            latency_ms,
            "rbac resolver decision (single permission check)"
        );

        if let Some((_, denied_reason)) = denied {
            warn!(
                tenant_id = %tenant_id,
                user_id = %user_id,
                required_permission = %required_permission,
                denied_reason = %denied_reason,
                "rbac deny: missing required permission"
            );
        }

        observe_rbac_authorization_decision(&decision, latency_ms);

        Ok(allowed)
    }

    pub async fn has_any_permission(
        db: &DatabaseConnection,
        tenant_id: &uuid::Uuid,
        user_id: &uuid::Uuid,
        required_permissions: &[Permission],
    ) -> Result<bool> {
        Self::record_authz_entrypoint_call("has_any_permission", "library");

        ensure_scope_authority(Some(db), tenant_id, user_id).await?;
        if let Some(permissions) = checked_permissions_for(tenant_id, user_id)? {
            // Matches policy-engine semantics: empty "any" set fails closed.
            let allowed = evaluate_any_permission(&permissions, required_permissions).allowed;
            debug!(
                tenant_id = %tenant_id,
                user_id = %user_id,
                required_permissions = ?required_permissions,
                permissions_count = permissions.len(),
                allowed,
                "rbac request-scoped any-permission check"
            );
            return Ok(allowed);
        }

        let outcome = authorize_rbac_request(
            db,
            tenant_id,
            user_id,
            AuthorizationCheck::Any(required_permissions),
        )
        .await?;
        let decision = outcome.decision;
        let allowed = decision.allowed;
        let denied = decision.denied_reason.clone();
        let permissions_count = decision.permissions_count;
        let cache_hit = decision.cache_hit;
        let latency_ms = outcome.latency_ms;

        debug!(
            tenant_id = %tenant_id,
            user_id = %user_id,
            required_permissions = ?required_permissions,
            engine = ?decision.engine,
            permissions_count,
            cache_hit,
            denied_reason = denied.as_ref().map(|(_, reason)| reason.as_str()),
            allowed,
            latency_ms,
            "rbac resolver decision (any-permission check)"
        );

        if let Some((_, denied_reason)) = denied {
            warn!(
                tenant_id = %tenant_id,
                user_id = %user_id,
                required_permissions = ?required_permissions,
                denied_reason = %denied_reason,
                "rbac deny: none of required permissions granted"
            );
        }

        observe_rbac_authorization_decision(&decision, latency_ms);

        Ok(allowed)
    }

    pub async fn has_all_permissions(
        db: &DatabaseConnection,
        tenant_id: &uuid::Uuid,
        user_id: &uuid::Uuid,
        required_permissions: &[Permission],
    ) -> Result<bool> {
        Self::record_authz_entrypoint_call("has_all_permissions", "library");

        ensure_scope_authority(Some(db), tenant_id, user_id).await?;
        if let Some(permissions) = checked_permissions_for(tenant_id, user_id)? {
            // Matches policy-engine semantics: empty "all" set fails closed.
            let allowed = evaluate_all_permissions(&permissions, required_permissions).allowed;
            debug!(
                tenant_id = %tenant_id,
                user_id = %user_id,
                required_permissions = ?required_permissions,
                permissions_count = permissions.len(),
                allowed,
                "rbac request-scoped all-permission check"
            );
            return Ok(allowed);
        }

        let outcome = authorize_rbac_request(
            db,
            tenant_id,
            user_id,
            AuthorizationCheck::All(required_permissions),
        )
        .await?;
        let decision = outcome.decision;
        let allowed = decision.allowed;
        let missing_permissions = decision.missing_permissions.clone();
        let denied = decision.denied_reason.clone();
        let permissions_count = decision.permissions_count;
        let cache_hit = decision.cache_hit;
        let latency_ms = outcome.latency_ms;

        debug!(
            tenant_id = %tenant_id,
            user_id = %user_id,
            required_permissions = ?required_permissions,
            engine = ?decision.engine,
            permissions_count,
            cache_hit,
            denied_reason = denied.as_ref().map(|(_, reason)| reason.as_str()),
            missing_permissions = ?missing_permissions,
            allowed,
            latency_ms,
            "rbac resolver decision (all-permission check)"
        );

        if let Some((_, denied_reason)) = denied {
            warn!(
                tenant_id = %tenant_id,
                user_id = %user_id,
                required_permissions = ?required_permissions,
                denied_reason = %denied_reason,
                missing_permissions = ?missing_permissions,
                "rbac deny: not all required permissions granted"
            );
        }

        observe_rbac_authorization_decision(&decision, latency_ms);

        Ok(allowed)
    }

    pub async fn get_user_permissions(
        db: &DatabaseConnection,
        tenant_id: &uuid::Uuid,
        user_id: &uuid::Uuid,
    ) -> Result<Vec<Permission>> {
        Self::record_authz_entrypoint_call("get_user_permissions", "library");

        ensure_scope_authority(Some(db), tenant_id, user_id).await?;
        if let Some(permissions) = checked_permissions_for(tenant_id, user_id)? {
            debug!(
                tenant_id = %tenant_id,
                user_id = %user_id,
                permissions_count = permissions.len(),
                "rbac request-scoped permission lookup"
            );
            return Ok(permissions);
        }

        let resolver = Self::resolver(db);
        let started_at = std::time::Instant::now();
        let resolved = resolver.resolve_permissions(tenant_id, user_id).await?;

        record_permission_cache_result(resolved.cache_hit);

        debug!(
            tenant_id = %tenant_id,
            user_id = %user_id,
            cache_hit = resolved.cache_hit,
            permissions_count = resolved.permissions.len(),
            latency_ms = started_at.elapsed().as_millis(),
            "rbac resolver permission lookup"
        );

        record_rbac_permission_lookup_latency(started_at.elapsed().as_millis() as u64);

        Ok(resolved.permissions)
    }

    pub async fn get_user_role(
        db: &DatabaseConnection,
        tenant_id: &uuid::Uuid,
        user_id: &uuid::Uuid,
    ) -> Result<UserRole> {
        Self::record_authz_entrypoint_call("get_user_role", "library");

        debug!(
            tenant_id = %tenant_id,
            user_id = %user_id,
            "Looking up user role"
        );

        ensure_scope_authority(Some(db), tenant_id, user_id).await?;
        if let Some(role) = checked_role_for(tenant_id, user_id)? {
            return Ok(role);
        }

        Self::get_user_role_authoritative(db, tenant_id, user_id).await
    }

    pub async fn get_user_role_slug(
        db: &DatabaseConnection,
        tenant_id: &uuid::Uuid,
        user_id: &uuid::Uuid,
    ) -> Result<String> {
        Self::record_authz_entrypoint_call("get_user_role_slug", "library");
        Self::get_user_role_slug_authoritative(db, tenant_id, user_id).await
    }

    pub async fn get_user_ids_for_role(
        db: &DatabaseConnection,
        tenant_id: &uuid::Uuid,
        role: UserRole,
    ) -> Result<Vec<uuid::Uuid>> {
        Self::record_authz_entrypoint_call("get_user_ids_for_role", "library");
        debug!(
            tenant_id = %tenant_id,
            ?role,
            "Looking up user IDs for role"
        );
        rustok_rbac::load_role_user_ids_on(db, *tenant_id, role)
            .await
            .map_err(Into::into)
    }

    fn resolver(db: &DatabaseConnection) -> ServerRuntimePermissionResolver {
        rbac_runtime_resolver(db)
    }

    #[cfg(test)]
    pub(crate) async fn assign_role_permissions(
        db: &DatabaseConnection,
        user_id: &uuid::Uuid,
        tenant_id: &uuid::Uuid,
        role: UserRole,
    ) -> Result<()> {
        Self::record_authz_entrypoint_call("assign_role_permissions", "internal");
        rustok_rbac::RbacRoleAssignmentDbWriter::assign_role_on(db, *tenant_id, *user_id, role)
            .await
            .map_err(|error| crate::error::Error::Message(error.to_string()))
    }

    /// Assign the initial built-in role inside the caller-owned user-creation transaction.
    /// Existing-user mutations must use `replace_user_role_in_transaction` or
    /// `replace_user_role_committed` so generation reservation and invalidation remain atomic.
    pub(crate) async fn replace_user_role(
        db: &impl ConnectionTrait,
        user_id: &uuid::Uuid,
        tenant_id: &uuid::Uuid,
        role: UserRole,
    ) -> Result<()> {
        Self::record_authz_entrypoint_call("initialize_user_role", "internal");
        debug!(
            tenant_id = %tenant_id,
            user_id = %user_id,
            ?role,
            "Replacing user role in database"
        );
        replace_user_role_via_store(db, user_id, tenant_id, role).await
    }
}

#[cfg(test)]
mod tests {
    use super::RbacService;
    use crate::models::{tenants, users};
    use crate::services::rbac_request_scope::{RbacRequestScope, with_rbac_request_scope};
    use crate::services::rbac_runtime::reset_metrics_for_tests as reset_rbac_metrics_for_tests;
    use chrono::Utc;
    use rustok_api::Permission;
    use rustok_core::{UserRole, UserStatus};
    use rustok_test_utils::db::setup_test_db_with_migrations;
    use sea_orm::{ConnectionTrait, EntityTrait, Set};
    use sea_orm_migration::{MigrationTrait, MigratorTrait};
    use serial_test::serial;

    /// Compose the real schemas exercised here; optional PostgreSQL-only
    /// product migrations do not belong to this RBAC request-boundary fixture.
    struct Migrator;

    #[async_trait::async_trait]
    impl MigratorTrait for Migrator {
        fn migrations() -> Vec<Box<dyn MigrationTrait>> {
            let mut migrations: Vec<_> = rustok_migrations::Migrator::migrations()
                .into_iter()
                .filter(|migration| {
                    matches!(
                        migration.name(),
                        "m20250101_000001_create_tenants"
                            | "m20250101_000002_create_users"
                            | "m20250101_000005_create_roles_and_permissions"
                            | "m20250101_000006_add_metadata_to_tenants_and_users"
                            | "m20261025_000001_add_user_login_lockout"
                            | "m20261101_000001_add_user_password_changed_at"
                    )
                })
                .collect();
            migrations.extend(rustok_core::MigrationSource::migrations(
                &rustok_rbac::RbacModule,
            ));
            migrations.sort_by_key(|migration| migration.name().to_string());
            migrations
        }
    }

    async fn insert_tenant_and_user(
        db: &impl ConnectionTrait,
        tenant_slug: &str,
        email: &str,
    ) -> (uuid::Uuid, uuid::Uuid) {
        let tenant_id = rustok_core::generate_id();
        let user_id = rustok_core::generate_id();

        tenants::Entity::insert(tenants::ActiveModel {
            id: Set(tenant_id),
            name: Set("Test tenant".to_string()),
            slug: Set(tenant_slug.to_string()),
            domain: Set(None),
            settings: Set(serde_json::json!({})),
            default_locale: Set("en".to_string()),
            is_active: Set(true),
            created_at: Set(Utc::now().into()),
            updated_at: Set(Utc::now().into()),
        })
        .exec(db)
        .await
        .expect("failed to insert tenant");

        users::Entity::insert(users::ActiveModel {
            failed_login_count: Set(0),
            locked_until: Set(None),
            password_changed_at: Set(None),
            recovery_revision: sea_orm::ActiveValue::NotSet,
            id: Set(user_id),
            tenant_id: Set(tenant_id),
            email: Set(email.to_string()),
            password_hash: Set("hash".to_string()),
            name: Set(None),
            status: Set(UserStatus::Active),
            email_verified_at: Set(None),
            last_login_at: Set(None),
            metadata: Set(serde_json::json!({})),
            created_at: Set(Utc::now().into()),
            updated_at: Set(Utc::now().into()),
        })
        .exec(db)
        .await
        .expect("failed to insert user");

        (tenant_id, user_id)
    }

    #[tokio::test]
    #[serial]
    async fn artifact_data_purge_checks_owner_context_and_current_grants() {
        use crate::services::artifact_purge_recovery_host::ServerArtifactDataPurgeAuthorizer;
        use rustok_modules::{
            ArtifactDataError, ArtifactDataPurgeAuthorizationContext, ArtifactDataPurgeAuthorizer,
            ArtifactDataPurgeRequest, ArtifactDataScope, ModuleCommandContext,
        };
        use sea_orm::{ColumnTrait, QueryFilter, TransactionTrait};

        let db = setup_test_db_with_migrations::<Migrator>().await;
        let (tenant_id, user_id) =
            insert_tenant_and_user(&db, "purge-policy", "purge-policy@example.com").await;
        RbacService::assign_role_permissions(&db, &user_id, &tenant_id, UserRole::SuperAdmin)
            .await
            .expect("role assignment should succeed");
        assert!(
            RbacService::has_permission(&db, &tenant_id, &user_id, &Permission::MODULES_MANAGE)
                .await
                .expect("warm permission cache")
        );
        let installation_id = uuid::Uuid::new_v4();
        let request = ArtifactDataPurgeRequest {
            installation_id,
            expected_namespace_revision: 1,
            context: ModuleCommandContext {
                actor_id: user_id,
                tenant_id: Some(tenant_id),
                trace_id: "purge-policy-test".to_string(),
                correlation_id: uuid::Uuid::new_v4(),
                idempotency_key: uuid::Uuid::new_v4(),
            },
            reason: "Retire retained test data".to_string(),
        };
        let data_owner_id = uuid::Uuid::new_v4();
        let owner = ArtifactDataPurgeAuthorizationContext {
            installation_id,
            data_owner_id,
            installation_revision: 2,
            scope: ArtifactDataScope {
                tenant_id,
                data_owner_id,
                namespace_instance_id: uuid::Uuid::new_v4(),
                data_contract_digest:
                    "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                        .to_string(),
                module_slug: "blog".to_string(),
                data_contract_revision: 1,
                policy_revision: 1,
            },
        };
        let provider = std::sync::Arc::new(
            crate::services::auth_admin_mutation_provider::ServerAuthAdminMutationProvider::new(
                &crate::services::server_runtime_context::ServerRuntimeContext::new(
                    db.clone(),
                    Default::default(),
                ),
                crate::auth::test_auth_config(
                    "test-secret-key-for-unit-tests-only-32bytes!".to_string(),
                ),
            ),
        );
        let authorizer = ServerArtifactDataPurgeAuthorizer(
            rustok_rbac::graphql::RbacMutationAuthorityHandle(provider),
        );
        authorizer.prepare_purge().await.expect("prepare purge");
        let transaction = db.begin().await.expect("policy transaction");
        let authority = authorizer
            .lock_purge_authority_on(&transaction, &request)
            .await
            .expect("lock purge authority");
        assert_eq!(
            authorizer
                .authorize_purge_on(&transaction, &request, &owner, &authority)
                .await,
            Ok(())
        );
        let mut foreign_owner = owner.clone();
        foreign_owner.scope.tenant_id = uuid::Uuid::new_v4();
        assert_eq!(
            authorizer
                .authorize_purge_on(&transaction, &request, &foreign_owner, &authority)
                .await,
            Err(ArtifactDataError::PolicyDenied)
        );
        let mut changed_owner = owner.clone();
        changed_owner.installation_id = uuid::Uuid::new_v4();
        assert_eq!(
            authorizer
                .authorize_purge_on(&transaction, &request, &changed_owner, &authority)
                .await,
            Err(ArtifactDataError::PolicyDenied)
        );
        changed_owner = owner.clone();
        changed_owner.data_owner_id = uuid::Uuid::nil();
        assert_eq!(
            authorizer
                .authorize_purge_on(&transaction, &request, &changed_owner, &authority)
                .await,
            Err(ArtifactDataError::PolicyDenied)
        );

        // Remove membership inside the supplied transaction without invalidating
        // the warmed cache. A policy read on a separate connection is incorrect.
        crate::models::_entities::user_roles::Entity::delete_many()
            .filter(crate::models::_entities::user_roles::Column::UserId.eq(user_id))
            .exec(&transaction)
            .await
            .expect("remove membership");
        let scope = RbacRequestScope::new(
            tenant_id,
            user_id,
            vec![Permission::MODULES_MANAGE],
            UserRole::SuperAdmin,
        );
        with_rbac_request_scope(Some(scope), async {
            assert_eq!(
                authorizer
                    .lock_purge_authority_on(&transaction, &request)
                    .await
                    .err(),
                Some(ArtifactDataError::PolicyDenied)
            );
        })
        .await;
        transaction.rollback().await.expect("policy rollback");
    }

    #[tokio::test]
    #[serial]
    async fn has_permission_records_cache_miss_then_hit() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let (tenant_id, user_id) = insert_tenant_and_user(
            &db,
            "test-tenant-cache-metrics",
            "cache-metrics@example.com",
        )
        .await;

        RbacService::assign_role_permissions(&db, &user_id, &tenant_id, UserRole::Manager)
            .await
            .expect("role assignment should succeed");
        RbacService::invalidate_user_rbac_caches(&tenant_id, &user_id).await;
        reset_rbac_metrics_for_tests();

        assert!(
            RbacService::has_permission(&db, &tenant_id, &user_id, &Permission::PRODUCTS_CREATE)
                .await
                .expect("first permission check should succeed")
        );
        let after_first = RbacService::metrics_snapshot();
        assert_eq!(after_first.permission_cache_misses, 1);
        assert_eq!(after_first.permission_cache_hits, 0);

        assert!(
            RbacService::has_permission(&db, &tenant_id, &user_id, &Permission::PRODUCTS_CREATE)
                .await
                .expect("second permission check should succeed")
        );
        let after_second = RbacService::metrics_snapshot();
        assert_eq!(after_second.permission_cache_misses, 1);
        assert_eq!(after_second.permission_cache_hits, 1);
    }

    #[tokio::test]
    async fn request_scope_prevents_database_permission_restoration() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let (tenant_id, user_id) =
            insert_tenant_and_user(&db, "test-request-scope", "request-scope@example.com").await;
        RbacService::assign_role_permissions(&db, &user_id, &tenant_id, UserRole::Admin)
            .await
            .expect("admin role assignment should succeed");

        let scope = RbacRequestScope::new(
            tenant_id,
            user_id,
            vec![Permission::USERS_READ],
            UserRole::Admin,
        );
        with_rbac_request_scope(Some(scope), async {
            let outcome = crate::services::rbac_runtime::authorize_request(
                &db,
                &tenant_id,
                &user_id,
                crate::services::rbac_runtime::AuthorizationCheck::Single(&Permission::USERS_READ),
            )
            .await
            .expect("scoped owner policy decision");
            assert_eq!(outcome.decision.engine, rustok_rbac::AuthzEngine::Policy);
            assert_eq!(
                outcome.decision.resolved_permissions,
                vec![Permission::USERS_READ]
            );
            assert!(outcome.decision.allowed);
            assert!(
                RbacService::has_permission(&db, &tenant_id, &user_id, &Permission::USERS_READ)
                    .await
                    .expect("scoped read check")
            );
            assert!(
                !RbacService::has_permission(
                    &db,
                    &tenant_id,
                    &user_id,
                    &Permission::SETTINGS_MANAGE
                )
                .await
                .expect("scoped manage check")
            );
            assert!(
                RbacService::has_any_permission(
                    &db,
                    &tenant_id,
                    &user_id,
                    &[Permission::USERS_READ, Permission::SETTINGS_MANAGE],
                )
                .await
                .expect("scoped any check")
            );
            assert!(
                !RbacService::has_all_permissions(
                    &db,
                    &tenant_id,
                    &user_id,
                    &[Permission::USERS_READ, Permission::SETTINGS_MANAGE],
                )
                .await
                .expect("scoped all check")
            );
            assert_eq!(
                RbacService::get_user_permissions(&db, &tenant_id, &user_id)
                    .await
                    .expect("scoped permission lookup"),
                vec![Permission::USERS_READ]
            );
            assert_eq!(
                RbacService::get_user_role(&db, &tenant_id, &user_id)
                    .await
                    .expect("scoped role lookup"),
                UserRole::Admin
            );
        })
        .await;
    }

    #[tokio::test]
    async fn request_scope_has_all_permissions_fails_closed_on_empty_slice() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let (tenant_id, user_id) = insert_tenant_and_user(
            &db,
            "request-scope-empty-all",
            "request-scope-empty-all@example.com",
        )
        .await;
        let scope = RbacRequestScope::new(
            tenant_id,
            user_id,
            vec![Permission::USERS_MANAGE],
            UserRole::Admin,
        );
        with_rbac_request_scope(Some(scope), async {
            assert!(
                !RbacService::has_all_permissions(&db, &tenant_id, &user_id, &[])
                    .await
                    .expect("empty all-permissions set fails closed"),
                "request-scoped has_all_permissions(&[]) must fail closed like PermissionEvaluator"
            );
            assert!(
                !RbacService::has_any_permission(&db, &tenant_id, &user_id, &[])
                    .await
                    .expect("empty any-permissions set fails closed"),
            );
            assert!(
                RbacService::has_all_permissions(
                    &db,
                    &tenant_id,
                    &user_id,
                    &[Permission::USERS_READ]
                )
                .await
                .expect("non-empty permission check succeeds"),
            );
        })
        .await;
    }

    #[tokio::test]
    #[serial]
    async fn invalidated_request_scope_never_falls_back_to_unscoped_grants() {
        use crate::error::Error;
        use crate::services::rbac_runtime::{AuthorizationCheck, authorize_request};

        let db = setup_test_db_with_migrations::<Migrator>().await;
        let (tenant_id, user_id) = insert_tenant_and_user(
            &db,
            "invalidated-request-ceiling",
            "invalidated-request-ceiling@example.com",
        )
        .await;
        RbacService::assign_role_permissions(&db, &user_id, &tenant_id, UserRole::SuperAdmin)
            .await
            .expect("assign persisted privileges");
        assert!(
            RbacService::has_permission(&db, &tenant_id, &user_id, &Permission::SETTINGS_MANAGE)
                .await
                .expect("unscoped persisted permission")
        );

        let scope = RbacRequestScope::new(
            tenant_id,
            user_id,
            vec![Permission::USERS_READ],
            UserRole::SuperAdmin,
        );
        with_rbac_request_scope(Some(scope), async {
            assert!(
                RbacService::has_permission(&db, &tenant_id, &user_id, &Permission::USERS_READ)
                    .await
                    .expect("valid scoped grant")
            );
            assert!(
                !RbacService::has_permission(
                    &db,
                    &tenant_id,
                    &user_id,
                    &Permission::SETTINGS_MANAGE
                )
                .await
                .expect("scope restricts persisted grant")
            );

            // Exercise the real host invalidation adapter, not just the state helper.
            RbacService::invalidate_user_rbac_caches(&tenant_id, &user_id).await;
            assert!(matches!(
                RbacService::has_permission(
                    &db,
                    &tenant_id,
                    &user_id,
                    &Permission::SETTINGS_MANAGE
                )
                .await,
                Err(Error::Cache(_))
            ));
            assert!(matches!(
                RbacService::has_any_permission(
                    &db,
                    &tenant_id,
                    &user_id,
                    &[Permission::USERS_READ, Permission::SETTINGS_MANAGE]
                )
                .await,
                Err(Error::Cache(_))
            ));
            assert!(matches!(
                RbacService::has_all_permissions(
                    &db,
                    &tenant_id,
                    &user_id,
                    &[Permission::USERS_READ, Permission::SETTINGS_MANAGE]
                )
                .await,
                Err(Error::Cache(_))
            ));
            assert!(matches!(
                RbacService::has_all_permissions(&db, &tenant_id, &user_id, &[]).await,
                Err(Error::Cache(_))
            ));
            assert!(matches!(
                RbacService::get_user_permissions(&db, &tenant_id, &user_id).await,
                Err(Error::Cache(_))
            ));
            assert!(matches!(
                RbacService::get_user_role(&db, &tenant_id, &user_id).await,
                Err(Error::Cache(_))
            ));
            assert!(matches!(
                authorize_request(
                    &db,
                    &tenant_id,
                    &user_id,
                    AuthorizationCheck::Single(&Permission::SETTINGS_MANAGE)
                )
                .await,
                Err(Error::Cache(_))
            ));
            assert!(matches!(
                authorize_request(
                    &db,
                    &tenant_id,
                    &user_id,
                    AuthorizationCheck::Any(&[Permission::SETTINGS_MANAGE])
                )
                .await,
                Err(Error::Cache(_))
            ));
            assert!(matches!(
                authorize_request(
                    &db,
                    &tenant_id,
                    &user_id,
                    AuthorizationCheck::All(&[Permission::SETTINGS_MANAGE])
                )
                .await,
                Err(Error::Cache(_))
            ));

            // An unrelated identity does not inherit this actor's invalidation.
            let other = uuid::Uuid::new_v4();
            assert!(
                RbacService::get_user_permissions(&db, &tenant_id, &other)
                    .await
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(
                RbacService::get_user_role(&db, &tenant_id, &other)
                    .await
                    .unwrap(),
                UserRole::Customer
            );
        })
        .await;

        let scope = RbacRequestScope::new(
            tenant_id,
            user_id,
            vec![Permission::USERS_READ],
            UserRole::SuperAdmin,
        );
        with_rbac_request_scope(Some(scope), async {
            crate::services::rbac_runtime::invalidate_all_user_permissions_cache().await;
            assert!(matches!(
                RbacService::has_permission(
                    &db,
                    &tenant_id,
                    &user_id,
                    &Permission::SETTINGS_MANAGE
                )
                .await,
                Err(Error::Cache(_))
            ));
        })
        .await;

        // Outside the invalidated scope, persisted access remains unchanged.
        assert!(
            RbacService::has_permission(&db, &tenant_id, &user_id, &Permission::SETTINGS_MANAGE)
                .await
                .expect("unscoped access after request")
        );
    }

    #[test]
    #[serial]
    fn claim_role_mismatch_counter_increments() {
        let before = RbacService::metrics_snapshot().claim_role_mismatch_total;
        RbacService::record_claim_role_mismatch();
        let after = RbacService::metrics_snapshot().claim_role_mismatch_total;

        assert_eq!(after, before + 1);
    }
}
