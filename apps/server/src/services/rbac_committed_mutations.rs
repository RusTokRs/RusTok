use rustok_cache::CacheService;
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, IsolationLevel, TransactionTrait};

use crate::error::{Error, Result};

use super::oauth_token_service::revoke_user_delegated_tokens_in_tx;
use super::rbac_cache_invalidation::publish_user_rbac_invalidation;
use super::rbac_invalidation_generation::flush_rbac_static_relation_generation;
use super::rbac_persistence::replace_user_role_via_store;
use super::rbac_service::RbacService;

impl RbacService {
    /// Replace a role inside a transaction owned by the caller.
    ///
    /// This operation neither commits nor invalidates process-local
    /// authorization caches. The transaction owner must invalidate the user's
    /// RBAC caches only after a successful commit.
    pub(crate) async fn replace_user_role_in_transaction<C>(
        db: &C,
        user_id: &uuid::Uuid,
        tenant_id: &uuid::Uuid,
        role: rustok_core::UserRole,
    ) -> Result<()>
    where
        C: ConnectionTrait,
    {
        replace_user_role_via_store(db, user_id, tenant_id, role).await
    }

    /// Replace a role outside an enclosing transaction and invalidate the
    /// authorization snapshot after confirmed commit, locally and across replicas.
    /// On effective change, the same transaction retires delegated OAuth
    /// credentials before it commits the new membership.
    /// An unconfirmed commit expires local authority without fan-out or retry.
    ///
    /// The target user and the tenant's built-in super-admin role row are
    /// locked before continuity is checked. Concurrent role changes for one
    /// user therefore serialize, and an exact single-role no-op does not
    /// advance the global invalidation generation. This SQL-only library path
    /// retries typed pre-commit conflicts only after a successful rollback;
    /// request credential admission remains the responsibility of its caller.
    pub async fn replace_user_role_committed(
        db: &DatabaseConnection,
        cache_service: &CacheService,
        user_id: &uuid::Uuid,
        tenant_id: &uuid::Uuid,
        role: rustok_core::UserRole,
    ) -> Result<()> {
        Self::record_committed_mutation_entrypoint();
        let mut attempt = 1;
        let durable_generation = loop {
            let tx = if db.get_database_backend() == DbBackend::Postgres {
                // A credential issuance that released the target user fence
                // while we waited must be visible to the revocation statements.
                db.begin_with_config(Some(IsolationLevel::ReadCommitted), None)
                    .await?
            } else {
                db.begin().await?
            };
            // Recompute the locked target and continuity facts on each attempt.
            let result = async {
                let changed = rustok_rbac::replace_persisted_user_role_on(
                    &tx,
                    *tenant_id,
                    *user_id,
                    role.clone(),
                )
                .await
                .map_err(role_persistence_error)?;
                if !changed {
                    return Ok(None);
                }
                // The RBAC writer retained the target user lock used by OAuth
                // issuance. Keep the retirement in this transaction even for
                // callers outside the authenticated user-admin provider.
                let now = rustok_auth::application_clock::verified_now(&tx).await?;
                revoke_user_delegated_tokens_in_tx(&tx, *tenant_id, *user_id, now).await?;
                flush_rbac_static_relation_generation(&tx).await.map(Some)
            }
            .await;
            match result {
                Ok(Some(generation)) => {
                    // A failed commit may have succeeded remotely. Never expose
                    // a retryable driver conflict or publish an unconfirmed marker.
                    let settlement = tx.commit().await.map_err(|_| {
                        tracing::error!(
                            operation = "replace_user_role_committed",
                            error_code = "rbac_commit_unconfirmed",
                            "RBAC transaction commit was not confirmed"
                        );
                        Error::Message("RBAC transaction commit was not confirmed".into())
                    });
                    fence_unconfirmed_user_rbac_commit(settlement, tenant_id, user_id, true)
                        .await?;
                    break generation;
                }
                Ok(None) => {
                    tx.rollback().await?;
                    return Ok(());
                }
                Err(Error::Database(error)) => {
                    if rustok_core::resilience::retry::rollback_for_transaction_retry(
                        tx, &error, attempt,
                    )
                    .await?
                    {
                        attempt += 1;
                        continue;
                    }
                    return Err(Error::Database(error));
                }
                Err(error) => {
                    tx.rollback().await?;
                    return Err(error);
                }
            }
        };
        Self::invalidate_user_rbac_caches(tenant_id, user_id).await;
        if let Err(error) =
            publish_user_rbac_invalidation(cache_service, tenant_id, user_id, durable_generation)
                .await
        {
            tracing::warn!(
                %error,
                durable_generation,
                %tenant_id,
                %user_id,
                "RBAC fast invalidation fan-out failed after committed role replacement; durable generation reconciliation will recover"
            );
            rustok_telemetry::metrics::record_event_error(
                "rbac.permissions.durable_generation.v1",
                "post_commit_fanout",
            );
        }
        Ok(())
    }

    fn record_committed_mutation_entrypoint() {
        rustok_telemetry::metrics::record_module_entrypoint_call(
            "rbac",
            "replace_user_role_committed",
            "library",
        );
    }
}

/// An outer commit error does not establish rollback. Expire the affected
/// local cache and matching request scopes, without acknowledging a generation
/// or dispatching a notification. A confirmed settlement follows the normal
/// post-commit notification path. Never retry a mutation here.
pub(crate) async fn fence_unconfirmed_user_rbac_commit(
    settlement: Result<()>,
    tenant_id: &uuid::Uuid,
    user_id: &uuid::Uuid,
    changes_authority: bool,
) -> Result<()> {
    if settlement.is_err() && changes_authority {
        RbacService::invalidate_user_rbac_caches(tenant_id, user_id).await;
    }
    settlement
}

fn role_persistence_error(error: rustok_rbac::RbacRolePersistenceError) -> Error {
    match error {
        rustok_rbac::RbacRolePersistenceError::Database(error)
        | rustok_rbac::RbacRolePersistenceError::Assignment(
            rustok_rbac::RbacRoleAssignmentError::Statement(error),
        ) => Error::Database(error),
        rustok_rbac::RbacRolePersistenceError::TargetNotFound => Error::NotFound,
        rustok_rbac::RbacRolePersistenceError::Policy(policy) => {
            Error::BadRequest(policy.to_string())
        }
        other => Error::Message(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::RbacService;
    use crate::error::Error;
    use crate::models::{tenants, users};
    use crate::services::rbac_invalidation_generation::read_rbac_invalidation_generation;
    use chrono::Utc;
    use rustok_api::Permission;
    use rustok_cache::CacheService;
    use rustok_core::{UserRole, UserStatus};
    use rustok_migrations::SqliteTestMigrator as Migrator;
    use rustok_test_utils::db::setup_test_db_with_migrations;
    use sea_orm::{ActiveModelTrait, ConnectionTrait, EntityTrait, Set};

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
    #[serial_test::serial]
    async fn uncertain_settlement_expires_only_authority_changing_local_snapshot() {
        use super::fence_unconfirmed_user_rbac_commit;
        use crate::services::rbac_request_scope::{
            RbacRequestScope, ensure_scope_not_invalidated, with_rbac_request_scope,
        };
        use crate::services::rbac_runtime::MokaPermissionCache;
        use rustok_rbac::PermissionCache;

        let tenant = uuid::Uuid::new_v4();
        let user = uuid::Uuid::new_v4();
        let cache = MokaPermissionCache;
        for changes_authority in [false, true] {
            cache
                .insert(&tenant, &user, vec![Permission::USERS_MANAGE])
                .await;
            let scope = RbacRequestScope::new(
                tenant,
                user,
                vec![Permission::USERS_MANAGE],
                UserRole::Admin,
            );
            with_rbac_request_scope(Some(scope), async {
                let error = fence_unconfirmed_user_rbac_commit(
                    Err(Error::Message("unconfirmed commit".into())),
                    &tenant,
                    &user,
                    changes_authority,
                )
                .await
                .unwrap_err();
                assert!(
                    matches!(error, Error::Message(message) if message == "unconfirmed commit")
                );
                assert_eq!(
                    ensure_scope_not_invalidated(&tenant, &user).is_err(),
                    changes_authority
                );
                assert_eq!(cache.get(&tenant, &user).await.is_none(), changes_authority);
            })
            .await;
        }
    }

    #[tokio::test]
    async fn committed_role_replacement_invalidates_primed_permission_cache() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let cache_service = CacheService::from_url(None);
        let (tenant_id, user_id) = insert_tenant_and_user(
            &db,
            "committed-role-cache-invalidation",
            "committed-role-cache@example.com",
        )
        .await;

        RbacService::assign_role_permissions(&db, &user_id, &tenant_id, UserRole::Admin)
            .await
            .expect("admin role assignment should succeed");

        assert!(
            RbacService::has_permission(&db, &tenant_id, &user_id, &Permission::SETTINGS_MANAGE,)
                .await
                .expect("admin permission lookup should succeed")
        );
        let baseline = read_rbac_invalidation_generation(&db).await.unwrap();

        RbacService::replace_user_role_committed(
            &db,
            &cache_service,
            &user_id,
            &tenant_id,
            UserRole::Customer,
        )
        .await
        .expect("committed demotion should succeed");

        assert!(read_rbac_invalidation_generation(&db).await.unwrap() >= baseline + 2);
        assert!(
            !RbacService::has_permission(&db, &tenant_id, &user_id, &Permission::SETTINGS_MANAGE,)
                .await
                .expect("post-demotion permission lookup should succeed")
        );
        assert!(
            RbacService::has_permission(&db, &tenant_id, &user_id, &Permission::PRODUCTS_READ,)
                .await
                .expect("customer permission lookup should succeed")
        );
    }

    #[tokio::test]
    async fn committed_role_change_retires_delegation_but_preserves_direct_sessions() {
        use crate::models::{oauth_apps, oauth_authorization_codes, oauth_tokens, sessions};
        use crate::services::oauth_app::{CreateOAuthAppInput, OAuthAppService};
        use uuid::Uuid;

        let db = setup_test_db_with_migrations::<Migrator>().await;
        let cache_service = CacheService::from_url(None);
        let (tenant_id, user_id) =
            insert_tenant_and_user(&db, "role-oauth-retirement", "role-oauth@example.test").await;
        RbacService::assign_role_permissions(&db, &user_id, &tenant_id, UserRole::Admin)
            .await
            .unwrap();
        let redirect_uri = "com.example.mobile:/oauth/callback".to_string();
        let app = oauth_apps::scope_runtime_copy_locale(
            "en".to_string(),
            OAuthAppService::create_app(
                &db,
                tenant_id,
                CreateOAuthAppInput {
                    name: "Mobile client".to_string(),
                    slug: "mobile-client".to_string(),
                    description: None,
                    app_type: "mobile".to_string(),
                    icon_url: None,
                    redirect_uris: vec![redirect_uri.clone()],
                    scopes: vec!["openid".to_string()],
                    grant_types: vec![
                        "authorization_code".to_string(),
                        "refresh_token".to_string(),
                    ],
                    granted_permissions: vec![],
                },
            ),
        )
        .await
        .unwrap()
        .app;

        let now = Utc::now();
        let expires_at = now + chrono::Duration::minutes(10);
        let token_id = Uuid::new_v4();
        let code_id = Uuid::new_v4();
        oauth_tokens::ActiveModel {
            id: Set(token_id),
            app_id: Set(app.id),
            user_id: Set(Some(user_id)),
            tenant_id: Set(tenant_id),
            token_hash: Set("role-change-token-fixture".to_string()),
            family_id: Set(token_id),
            authorization_code_id: Set(None),
            grant_type: Set("authorization_code".to_string()),
            token_kind: Set(oauth_tokens::TOKEN_KIND_REFRESH.to_string()),
            consent_granted_at: Set(None),
            scopes: Set(serde_json::json!(["openid"])),
            expires_at: Set(expires_at.into()),
            revoked_at: Set(None),
            last_used_at: Set(None),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        }
        .insert(&db)
        .await
        .unwrap();
        oauth_authorization_codes::ActiveModel {
            id: Set(code_id),
            app_id: Set(app.id),
            user_id: Set(user_id),
            tenant_id: Set(tenant_id),
            code_hash: Set("role-change-code-fixture".to_string()),
            consent_id: Set(None),
            redirect_uri: Set(redirect_uri),
            scopes: Set(serde_json::json!(["openid"])),
            code_challenge: Set("role-change-pkce-fixture".to_string()),
            code_challenge_method: Set("S256".to_string()),
            expires_at: Set(expires_at.into()),
            used_at: Set(None),
            created_at: Set(now.into()),
        }
        .insert(&db)
        .await
        .unwrap();
        let session = sessions::ActiveModel::new(
            tenant_id,
            user_id,
            "role-change-direct-session-fixture".to_string(),
            expires_at,
            None,
            None,
        )
        .insert(&db)
        .await
        .unwrap();

        let generation = read_rbac_invalidation_generation(&db).await.unwrap();
        db.execute_unprepared(
            "CREATE TRIGGER suppress_code_retirement
             BEFORE UPDATE OF used_at ON oauth_authorization_codes
             BEGIN SELECT RAISE(IGNORE); END;",
        )
        .await
        .unwrap();
        let err = RbacService::replace_user_role_committed(
            &db,
            &cache_service,
            &user_id,
            &tenant_id,
            UserRole::Customer,
        )
        .await
        .expect_err("incomplete OAuth retirement must roll back membership replacement");
        assert!(
            err.to_string()
                .contains("delegated credential revocation left an outstanding credential")
        );
        assert_eq!(
            rustok_rbac::resolve_persisted_role_slug_on(&db, tenant_id, user_id)
                .await
                .unwrap(),
            UserRole::Admin.to_string()
        );
        assert_eq!(
            read_rbac_invalidation_generation(&db).await.unwrap(),
            generation
        );
        db.execute_unprepared("DROP TRIGGER suppress_code_retirement")
            .await
            .unwrap();

        for (role, revokes) in [(UserRole::Admin, false), (UserRole::Customer, true)] {
            RbacService::replace_user_role_committed(
                &db,
                &cache_service,
                &user_id,
                &tenant_id,
                role,
            )
            .await
            .unwrap();
            let token = oauth_tokens::Entity::find_by_id(token_id)
                .one(&db)
                .await
                .unwrap()
                .unwrap();
            let code = oauth_authorization_codes::Entity::find_by_id(code_id)
                .one(&db)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(token.revoked_at.is_some(), revokes);
            assert_eq!(code.used_at.is_some(), revokes);
        }
        assert!(
            sessions::Entity::find_by_id(session.id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .revoked_at
                .is_none()
        );
    }

    #[tokio::test]
    async fn exact_single_role_replacement_is_a_generation_noop() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let cache_service = CacheService::from_url(None);
        let (tenant_id, user_id) = insert_tenant_and_user(
            &db,
            "committed-role-exact-noop",
            "committed-role-noop@example.com",
        )
        .await;
        RbacService::assign_role_permissions(&db, &user_id, &tenant_id, UserRole::Customer)
            .await
            .unwrap();

        let baseline = read_rbac_invalidation_generation(&db).await.unwrap();
        RbacService::replace_user_role_committed(
            &db,
            &cache_service,
            &user_id,
            &tenant_id,
            UserRole::Customer,
        )
        .await
        .unwrap();

        assert_eq!(
            read_rbac_invalidation_generation(&db).await.unwrap(),
            baseline
        );
    }

    #[tokio::test]
    async fn matching_role_among_multiple_assignments_is_not_treated_as_noop() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let cache_service = CacheService::from_url(None);
        let (tenant_id, user_id) = insert_tenant_and_user(
            &db,
            "committed-role-multiple",
            "committed-role-multiple@example.com",
        )
        .await;
        RbacService::assign_role_permissions(&db, &user_id, &tenant_id, UserRole::Customer)
            .await
            .unwrap();
        RbacService::assign_role_permissions(&db, &user_id, &tenant_id, UserRole::Manager)
            .await
            .unwrap();

        let baseline = read_rbac_invalidation_generation(&db).await.unwrap();
        RbacService::replace_user_role_committed(
            &db,
            &cache_service,
            &user_id,
            &tenant_id,
            UserRole::Customer,
        )
        .await
        .unwrap();

        assert!(read_rbac_invalidation_generation(&db).await.unwrap() > baseline);
        assert!(
            !RbacService::has_permission(&db, &tenant_id, &user_id, &Permission::PRODUCTS_CREATE,)
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn rejected_last_super_admin_demotion_preserves_authority() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let cache_service = CacheService::from_url(None);
        let (tenant_id, user_id) = insert_tenant_and_user(
            &db,
            "last-super-admin-rollback",
            "last-super-admin@example.com",
        )
        .await;

        RbacService::assign_role_permissions(&db, &user_id, &tenant_id, UserRole::SuperAdmin)
            .await
            .expect("super-admin role assignment should succeed");
        assert!(
            RbacService::has_permission(&db, &tenant_id, &user_id, &Permission::SETTINGS_MANAGE,)
                .await
                .expect("super-admin permission lookup should succeed")
        );
        let baseline = read_rbac_invalidation_generation(&db).await.unwrap();

        let error = RbacService::replace_user_role_committed(
            &db,
            &cache_service,
            &user_id,
            &tenant_id,
            UserRole::Customer,
        )
        .await
        .expect_err("last active super-admin demotion must be rejected");
        assert!(matches!(error, Error::BadRequest(_)));
        assert_eq!(
            read_rbac_invalidation_generation(&db).await.unwrap(),
            baseline
        );

        let authoritative =
            RbacService::get_user_permissions_authoritative(&db, &tenant_id, &user_id)
                .await
                .expect("authoritative permissions should remain readable");
        assert!(authoritative.contains(&Permission::SETTINGS_MANAGE));
        assert!(
            RbacService::has_permission(&db, &tenant_id, &user_id, &Permission::SETTINGS_MANAGE,)
                .await
                .expect("cached permission lookup should remain valid")
        );
    }
}
