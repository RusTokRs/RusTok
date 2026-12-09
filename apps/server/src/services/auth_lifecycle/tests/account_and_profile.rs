use super::fixtures::{profile_authority, test_auth_config};
use super::{
    AUTH_CHANGE_PASSWORD_SESSIONS_REVOKED_TOTAL, AUTH_FLOW_INCONSISTENCY_TOTAL,
    AUTH_LOGIN_INACTIVE_USER_ATTEMPT_TOTAL, AUTH_PASSWORD_RESET_SESSIONS_REVOKED_TOTAL,
    ActiveModelTrait, AuthLifecycleError, AuthLifecycleMetricsSnapshot, AuthLifecycleService,
    ColumnTrait, ConnectionTrait, Duration, EntityTrait, Error, Migrator, Ordering, PaginatorTrait,
    PreparedSessionTokens, QueryFilter, RbacService, ServerRuntimeContext, Set, TransactionTrait,
    UserStatus, Utc, Uuid, hash_password, serial, sessions, setup_test_db_with_migrations, tenants,
    user_roles, users,
};
use crate::services::event_bus::outbox_test_context;

#[test]
fn unconfirmed_commit_never_escapes_as_a_precommit_database_error() {
    let error = super::unconfirmed_auth_commit(
        "test_settlement",
        sea_orm::DbErr::RecordNotFound("private driver detail".into()),
    );
    assert!(matches!(&error, Error::Message(_)));
    assert_eq!(
        error.to_string(),
        "Auth transaction commit was not confirmed"
    );
    let mapped = AuthLifecycleError::from(error);
    assert!(matches!(
        &mapped,
        AuthLifecycleError::Internal(Error::Message(_))
    ));
    assert!(!mapped.to_string().contains("private driver detail"));
}

#[test]
#[serial]
fn metrics_snapshot_reads_current_auth_lifecycle_counters() {
    AuthLifecycleService::reset_metrics_for_tests();
    let before = AuthLifecycleService::metrics_snapshot();

    AUTH_PASSWORD_RESET_SESSIONS_REVOKED_TOTAL.fetch_add(2, Ordering::Relaxed);
    AUTH_CHANGE_PASSWORD_SESSIONS_REVOKED_TOTAL.fetch_add(3, Ordering::Relaxed);
    AUTH_FLOW_INCONSISTENCY_TOTAL.fetch_add(1, Ordering::Relaxed);
    AUTH_LOGIN_INACTIVE_USER_ATTEMPT_TOTAL.fetch_add(4, Ordering::Relaxed);

    let after = AuthLifecycleService::metrics_snapshot();
    assert!(
        after.password_reset_sessions_revoked_total
            >= before.password_reset_sessions_revoked_total + 2
    );
    assert_eq!(
        after.change_password_sessions_revoked_total,
        before.change_password_sessions_revoked_total + 3
    );
    assert_eq!(
        after.flow_inconsistency_total,
        before.flow_inconsistency_total + 1
    );
    assert!(
        after.login_inactive_user_attempt_total >= before.login_inactive_user_attempt_total + 4
    );
}

#[test]
#[serial]
fn flow_inconsistency_counter_can_be_incremented() {
    AuthLifecycleService::reset_metrics_for_tests();
    let before = AuthLifecycleService::metrics_snapshot();
    AuthLifecycleService::record_flow_inconsistency();
    let after = AuthLifecycleService::metrics_snapshot();
    assert_eq!(
        after.flow_inconsistency_total,
        before.flow_inconsistency_total + 1
    );
}

#[test]
#[serial]
fn auth_lifecycle_metrics_snapshot_default_is_zeroed() {
    AuthLifecycleService::reset_metrics_for_tests();
    let snapshot = AuthLifecycleMetricsSnapshot::default();
    assert_eq!(snapshot.password_reset_sessions_revoked_total, 0);
    assert_eq!(snapshot.change_password_sessions_revoked_total, 0);
    assert_eq!(snapshot.flow_inconsistency_total, 0);
    assert_eq!(snapshot.login_inactive_user_attempt_total, 0);
}

#[tokio::test]
async fn inactive_tenant_blocks_registration_and_login_session_issuance() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Inactive auth tenant", "inactive-auth-tenant")
        .insert(&db)
        .await
        .expect("tenant");
    let password_hash = hash_password("Password123!").expect("hash password");
    let user = users::ActiveModel::new(tenant.id, "inactive-login@example.com", &password_hash)
        .insert(&db)
        .await
        .expect("user");
    let mut inactive_tenant: tenants::ActiveModel = tenant.clone().into();
    inactive_tenant.is_active = Set(false);
    inactive_tenant
        .update(&db)
        .await
        .expect("deactivate tenant");

    let ctx = outbox_test_context(db.clone(), Default::default());
    let config = test_auth_config("inactive-auth-tenant-secret", 600, 3600);
    let register = AuthLifecycleService::register_runtime(
        &ctx,
        &config,
        tenant.id,
        "new-inactive@example.com",
        "Password123!",
        None,
    )
    .await;
    assert!(matches!(register, Err(AuthLifecycleError::TenantInactive)));

    let login = AuthLifecycleService::login_with_config(
        &ctx,
        &config,
        tenant.id,
        &user.email,
        "Password123!",
        None,
        None,
        false,
    )
    .await;
    assert!(matches!(login, Err(AuthLifecycleError::TenantInactive)));

    let failed_login = AuthLifecycleService::login_with_config(
        &ctx,
        &config,
        tenant.id,
        &user.email,
        "WrongPassword123!",
        None,
        None,
        false,
    )
    .await;
    assert!(matches!(
        failed_login,
        Err(AuthLifecycleError::TenantInactive)
    ));
    let unchanged_user = users::Entity::find_by_id(user.id)
        .one(&db)
        .await
        .expect("reload user")
        .expect("user");
    assert_eq!(
        unchanged_user.failed_login_count, 0,
        "a request that loses tenant admission must not mutate login lockout state"
    );

    assert_eq!(
        users::Entity::find()
            .filter(users::Column::TenantId.eq(tenant.id))
            .count(&db)
            .await
            .expect("count users"),
        1,
        "registration must not create a user after tenant deactivation"
    );
    assert_eq!(
        sessions::Entity::find()
            .filter(sessions::Column::TenantId.eq(tenant.id))
            .count(&db)
            .await
            .expect("count sessions"),
        0,
        "login must not issue a session after tenant deactivation"
    );
}

#[test]
fn session_list_limit_is_bounded() {
    assert_eq!(AuthLifecycleService::clamp_session_list_limit(0), 1);
    assert_eq!(AuthLifecycleService::clamp_session_list_limit(50), 50);
    assert_eq!(AuthLifecycleService::clamp_session_list_limit(100), 100);
    assert_eq!(AuthLifecycleService::clamp_session_list_limit(101), 100);
    assert_eq!(
        AuthLifecycleService::clamp_session_list_limit(u64::MAX),
        100
    );
}

#[test]
fn refresh_lifetime_is_measured_at_finalization_and_rejects_zero_seconds() {
    let issued = Utc::now();
    let deadline = issued + Duration::seconds(10);
    assert_eq!(
        AuthLifecycleService::remaining_refresh_lifetime(
            deadline,
            issued + Duration::milliseconds(3400),
        )
        .unwrap(),
        6
    );
    for now in [
        deadline - Duration::milliseconds(1),
        deadline,
        deadline + Duration::seconds(1),
    ] {
        assert!(matches!(
            AuthLifecycleService::remaining_refresh_lifetime(deadline, now),
            Err(AuthLifecycleError::SessionExpired)
        ));
    }
}

#[test]
fn prepared_session_reports_remaining_signed_and_refresh_lifetimes() {
    let now = Utc::now();
    let make = || PreparedSessionTokens {
        access_token: "access".to_string(),
        refresh_token: "refresh".to_string(),
        access_deadline: now + Duration::seconds(5),
        refresh_deadline: now + Duration::seconds(10),
        effective_role: rustok_core::UserRole::Customer,
        permissions: vec![],
    };
    let tokens = make().finish(now + Duration::milliseconds(2100)).unwrap();
    assert_eq!(tokens.expires_in, 2);
    let deadline = now + Duration::seconds(10);
    assert_eq!(tokens.refresh_expires_at(), deadline);
    let later = make().finish(now + Duration::milliseconds(3500)).unwrap();
    assert!(later.expires_in < tokens.expires_in);
    assert_eq!(later.refresh_expires_at(), deadline);
    assert!(matches!(
        make().finish(now + Duration::seconds(5)),
        Err(AuthLifecycleError::SessionExpired)
    ));
}

#[tokio::test]
async fn expired_new_session_is_not_committed() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Expired issue tenant", "expired-issue")
        .insert(&db)
        .await
        .unwrap();
    let user = users::ActiveModel::new(tenant.id, "expired-issue@example.com", "hash")
        .insert(&db)
        .await
        .unwrap();
    let config = test_auth_config("expired-issue-secret", 600, 0);
    let result = AuthLifecycleService::create_session_and_tokens_db(
        &db, &config, tenant.id, &user, None, None,
    )
    .await;
    assert!(matches!(result, Err(AuthLifecycleError::SessionExpired)));
    assert_eq!(
        sessions::Entity::find()
            .filter(sessions::Column::TenantId.eq(tenant.id))
            .count(&db)
            .await
            .unwrap(),
        0,
        "expired issuance must roll back its session row"
    );
}

#[test]
fn session_expiration_rejects_out_of_range_ttl() {
    let now = Utc::now();

    assert!(AuthLifecycleService::session_expiration(now, u64::MAX).is_err());
    assert!(AuthLifecycleService::session_expiration(now, i64::MAX as u64).is_err());
    assert!(
        AuthLifecycleService::session_expiration(now, 3_600)
            .expect("normal session ttl should be representable")
            > now
    );
    assert_eq!(
        AuthLifecycleService::session_expiration(now, 365 * 24 * 60 * 60)
            .expect("long but valid TTL must be bounded"),
        now + Duration::days(sessions::SESSION_ABSOLUTE_LIFETIME_DAYS)
    );
    // Boundary values must return a typed error rather than panic.
    let extreme = chrono::DateTime::<Utc>::MAX_UTC;
    assert!(AuthLifecycleService::session_expiration(extreme, 1).is_err());
    let almost_extreme = extreme - Duration::days(1);
    assert_eq!(
        AuthLifecycleService::session_expiration(almost_extreme, 60)
            .expect("small TTL near chrono limit is still valid"),
        almost_extreme + Duration::seconds(60)
    );
}

#[test]
fn maps_email_exists_to_bad_request() {
    let err: Error = AuthLifecycleError::EmailAlreadyExists.into();
    match err {
        Error::BadRequest(msg) => assert_eq!(msg, "Email already exists"),
        other => panic!("unexpected error variant: {other:?}"),
    }
}

#[test]
fn maps_invalid_credentials_to_unauthorized() {
    let err: Error = AuthLifecycleError::InvalidCredentials.into();
    match err {
        Error::Unauthorized(msg) => assert_eq!(msg, "Invalid credentials"),
        other => panic!("unexpected error variant: {other:?}"),
    }
}

#[test]
fn maps_user_inactive_to_unauthorized() {
    let err: Error = AuthLifecycleError::UserInactive.into();
    match err {
        Error::Unauthorized(msg) => assert_eq!(msg, "User is inactive"),
        other => panic!("unexpected error variant: {other:?}"),
    }
}

#[test]
fn maps_invalid_reset_token_to_unauthorized() {
    let err: Error = AuthLifecycleError::InvalidResetToken.into();
    match err {
        Error::Unauthorized(msg) => assert_eq!(msg, "Invalid reset token"),
        other => panic!("unexpected error variant: {other:?}"),
    }
}

#[test]
fn maps_user_not_found_to_unauthorized() {
    let err: Error = AuthLifecycleError::UserNotFound.into();
    match err {
        Error::Unauthorized(msg) => assert_eq!(msg, "User not found"),
        other => panic!("unexpected error variant: {other:?}"),
    }
}

#[test]
fn keeps_internal_error_as_is() {
    let err: Error = AuthLifecycleError::Internal(Error::Unauthorized("inner".into())).into();
    match err {
        Error::Unauthorized(msg) => assert_eq!(msg, "inner"),
        other => panic!("unexpected error variant: {other:?}"),
    }
}

#[tokio::test]
async fn create_user_assigns_requested_role_relations() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Test tenant", "test-tenant")
        .insert(&db)
        .await
        .expect("failed to create tenant");

    let user = AuthLifecycleService::create_user_db(
        &db,
        tenant.id,
        "manager@example.com",
        "password123",
        Some("Manager".to_string()),
        rustok_core::UserRole::Manager,
        Some(rustok_core::UserStatus::Active),
        rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
    )
    .await
    .expect("failed to create user via auth lifecycle");

    let relations_count = user_roles::Entity::find()
        .filter(user_roles::Column::UserId.eq(user.id))
        .count(&db)
        .await
        .expect("failed to query user role relations");

    assert!(
        relations_count > 0,
        "expected user_roles relation to be created"
    );

    let resolved_permissions = RbacService::get_user_permissions(&db, &tenant.id, &user.id)
        .await
        .expect("failed to resolve user permissions from rustok-rbac");

    assert!(
        resolved_permissions.contains(&rustok_api::Permission::PRODUCTS_CREATE),
        "manager role permissions should be available"
    );
    assert!(
        !resolved_permissions.contains(&rustok_api::Permission::USERS_MANAGE),
        "manager role should not get admin-only permissions"
    );
}

#[tokio::test]
async fn custom_role_creation_has_one_membership_transition_and_no_customer_role() {
    use crate::models::_entities::roles;
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Custom role tenant", "direct-custom-role")
        .insert(&db)
        .await
        .unwrap();
    let role = roles::ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(tenant.id),
        name: Set("Content editor".to_string()),
        slug: Set("content_editor".to_string()),
        description: Set(None),
        is_system: Set(false),
        created_at: Set(Utc::now().into()),
        updated_at: Set(Utc::now().into()),
    }
    .insert(&db)
    .await
    .unwrap();

    let prepared = AuthLifecycleService::prepare_new_user(
        "custom@example.com",
        "Password123!",
        None,
        rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
    )
    .await
    .unwrap();
    let tx = db.begin().await.unwrap();
    let user = AuthLifecycleService::create_user_with_custom_role_in_tx(
        &tx,
        tenant.id,
        prepared.clone(),
        &role.slug,
        Some(UserStatus::Active),
    )
    .await
    .unwrap();
    let memberships = user_roles::Entity::find()
        .filter(user_roles::Column::UserId.eq(user.id))
        .all(&tx)
        .await
        .unwrap();
    assert_eq!(memberships.len(), 1);
    assert_eq!(memberships[0].role_id, role.id);
    prepared
        .verify_creation_settlement(
            &tx,
            tenant.id,
            user.id,
            &UserStatus::Active,
            &role.slug,
            Some(role.id),
        )
        .await
        .expect("settlement retains the expected role UUID");
    assert!(
        prepared
            .verify_creation_settlement(
                &tx,
                tenant.id,
                user.id,
                &UserStatus::Active,
                &role.slug,
                Some(Uuid::new_v4()),
            )
            .await
            .is_err()
    );
    assert_eq!(
        rustok_rbac::read_user_membership_revision_on(&tx, tenant.id, user.id)
            .await
            .unwrap(),
        1
    );
    assert!(
        roles::Entity::find()
            .filter(roles::Column::TenantId.eq(tenant.id))
            .filter(roles::Column::Slug.eq("customer"))
            .one(&tx)
            .await
            .unwrap()
            .is_none()
    );
    tx.commit().await.unwrap();

    let prepared = AuthLifecycleService::prepare_new_user(
        "missing-role@example.com",
        "Password123!",
        None,
        rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
    )
    .await
    .unwrap();
    let tx = db.begin().await.unwrap();
    assert!(
        AuthLifecycleService::create_user_with_custom_role_in_tx(
            &tx,
            tenant.id,
            prepared,
            "missing_role",
            None,
        )
        .await
        .is_err()
    );
    tx.rollback().await.unwrap();
    assert!(
        users::Entity::find_by_email(&db, tenant.id, "missing-role@example.com")
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn deactivating_user_preserves_record_and_marks_it_inactive() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Deactivation tenant", "deactivation-tenant")
        .insert(&db)
        .await
        .expect("failed to create tenant");
    let user = AuthLifecycleService::create_user_db(
        &db,
        tenant.id,
        "deactivate@example.com",
        "Password123!",
        None,
        rustok_core::UserRole::Customer,
        None,
        rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
    )
    .await
    .expect("failed to create user");

    db.execute_unprepared(
        "CREATE TRIGGER suppress_deactivation BEFORE UPDATE OF status ON users
         BEGIN SELECT RAISE(IGNORE); END",
    )
    .await
    .unwrap();
    let tx = db.begin().await.unwrap();
    assert!(
        AuthLifecycleService::deactivate_user_in_tx(&tx, tenant.id, user.id)
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
    assert_eq!(
        users::Entity::find_by_id(user.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap()
            .status,
        user.status
    );
    db.execute_unprepared("DROP TRIGGER suppress_deactivation")
        .await
        .unwrap();
    let tx = db.begin().await.expect("failed to begin transaction");
    AuthLifecycleService::deactivate_user_in_tx(&tx, tenant.id, user.id)
        .await
        .expect("deactivation should succeed");
    tx.commit().await.expect("failed to commit deactivation");

    let persisted = users::Entity::find_by_id(user.id)
        .one(&db)
        .await
        .expect("failed to load deactivated user")
        .expect("deactivated user record should remain");
    assert_eq!(persisted.status, UserStatus::Inactive);
}

#[tokio::test]
async fn update_profile_trims_name_and_allows_clearing_with_blank_value() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Profile tenant", "profile-tenant")
        .insert(&db)
        .await
        .expect("failed to create tenant");

    let user = AuthLifecycleService::create_user_db(
        &db,
        tenant.id,
        "profile@example.com",
        "Password123!",
        Some("Original Name".to_string()),
        rustok_core::UserRole::Customer,
        None,
        rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
    )
    .await
    .expect("failed to create user");

    let authority = profile_authority(&db, &user).await;
    let updated = AuthLifecycleService::update_profile_db(
        &outbox_test_context(db.clone(), Default::default()),
        tenant.id,
        user.id,
        authority.clone(),
        Some("   Updated Name   ".to_string()),
    )
    .await
    .expect("update_profile should trim name");

    assert_eq!(updated.name.as_deref(), Some("Updated Name"));

    let cleared = AuthLifecycleService::update_profile_db(
        &outbox_test_context(db.clone(), Default::default()),
        tenant.id,
        user.id,
        authority.clone(),
        Some("   ".to_string()),
    )
    .await
    .expect("blank profile name should clear value");

    assert_eq!(cleared.name, None);
    let unchanged = AuthLifecycleService::update_profile_db(
        &outbox_test_context(db.clone(), Default::default()),
        tenant.id,
        user.id,
        authority,
        None,
    )
    .await
    .expect("omitted name should succeed without a profile write");
    assert_eq!(unchanged.updated_at, cleared.updated_at);
}

#[tokio::test]
async fn profile_update_rejects_stale_direct_authority_without_mutation() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Profile fence", "profile-fence")
        .insert(&db)
        .await
        .expect("tenant");
    let user = AuthLifecycleService::create_user_db(
        &db,
        tenant.id,
        "profile-fence@example.com",
        "Password123!",
        Some("Original".to_string()),
        rustok_core::UserRole::Customer,
        None,
        rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
    )
    .await
    .expect("user");
    let authority = profile_authority(&db, &user).await;
    let rustok_auth::CredentialAuthority::DirectSession {
        session_id,
        expires_at,
        recovery_revision,
    } = authority.clone()
    else {
        panic!("direct session fixture")
    };
    let ctx = outbox_test_context(db.clone(), Default::default());

    for evidence in [
        rustok_auth::CredentialAuthority::TrustedInternal,
        rustok_auth::CredentialAuthority::DirectSession {
            session_id: Uuid::new_v4(),
            expires_at,
            recovery_revision,
        },
        rustok_auth::CredentialAuthority::DirectSession {
            session_id,
            expires_at: Utc::now() - Duration::seconds(1),
            recovery_revision,
        },
        rustok_auth::CredentialAuthority::DirectSession {
            session_id,
            expires_at,
            recovery_revision: recovery_revision + 1,
        },
    ] {
        let result = AuthLifecycleService::update_profile_runtime(
            &ctx,
            tenant.id,
            user.id,
            evidence,
            Some("Denied".to_string()),
        )
        .await;
        assert!(matches!(
            result,
            Err(AuthLifecycleError::InvalidCredentials | AuthLifecycleError::SessionExpired)
        ));
    }

    sessions::Entity::update_many()
        .col_expr(
            sessions::Column::RevokedAt,
            sea_orm::sea_query::Expr::value(Utc::now()),
        )
        .filter(sessions::Column::Id.eq(session_id))
        .exec(&db)
        .await
        .expect("revoke proving session");
    let result = AuthLifecycleService::update_profile_runtime(
        &ctx,
        tenant.id,
        user.id,
        authority,
        Some("Denied".to_string()),
    )
    .await;
    assert!(matches!(result, Err(AuthLifecycleError::SessionExpired)));
    let persisted = users::Entity::find_by_id(user.id)
        .one(&db)
        .await
        .expect("read user")
        .expect("user");
    assert_eq!(persisted.name, user.name);
    assert_eq!(persisted.updated_at, user.updated_at);
}

#[tokio::test]
async fn profile_update_rolls_back_if_name_or_credential_state_does_not_settle() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Profile settlement", "profile-settlement")
        .insert(&db)
        .await
        .unwrap();
    let user = AuthLifecycleService::create_user_db(
        &db,
        tenant.id,
        "profile-settlement@example.test",
        "Password123!",
        Some("Original".to_string()),
        rustok_core::UserRole::Customer,
        None,
        rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
    )
    .await
    .unwrap();
    let authority = profile_authority(&db, &user).await;
    let rustok_auth::CredentialAuthority::DirectSession { session_id, .. } = &authority else {
        panic!("direct session fixture");
    };
    let session = sessions::Entity::find_by_id(*session_id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let ctx = outbox_test_context(db.clone(), Default::default());

    for effect in [
        "UPDATE users SET name = OLD.name WHERE id = NEW.id;",
        "UPDATE users SET password_hash = 'unexpected-fixture-hash' WHERE id = NEW.id;",
        "UPDATE sessions SET revoked_at = created_at WHERE user_id = NEW.id;",
    ] {
        db.execute_unprepared(&format!(
            "CREATE TRIGGER rewrite_profile AFTER UPDATE OF name ON users
             WHEN NEW.name = 'Changed' BEGIN {effect} END;"
        ))
        .await
        .unwrap();

        let result = AuthLifecycleService::update_profile_runtime(
            &ctx,
            tenant.id,
            user.id,
            authority.clone(),
            Some("Changed".to_string()),
        )
        .await;
        assert!(matches!(result, Err(AuthLifecycleError::Internal(_))));
        let persisted = users::Entity::find_by_id(user.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(persisted, user);
        let persisted_session = sessions::Entity::find_by_id(*session_id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert!(persisted_session == session);

        db.execute_unprepared("DROP TRIGGER rewrite_profile")
            .await
            .unwrap();
    }

    let updated = AuthLifecycleService::update_profile_runtime(
        &ctx,
        tenant.id,
        user.id,
        authority,
        Some("Changed".to_string()),
    )
    .await
    .unwrap();
    assert_eq!(updated.name.as_deref(), Some("Changed"));
}

#[tokio::test]
async fn account_creation_rolls_back_when_event_write_changes_the_account() {
    use rustok_core::events::{EventTransport, ReliabilityLevel};
    use rustok_events::EventEnvelope;
    use sea_orm::sea_query::Expr;
    use std::sync::Arc;

    struct RewritingTransport {
        tenant_id: Uuid,
    }

    #[async_trait::async_trait]
    impl EventTransport for RewritingTransport {
        async fn publish(&self, _envelope: EventEnvelope) -> rustok_core::Result<()> {
            panic!("transactional Auth writes must not publish outside the transaction");
        }

        fn supports_transactional_writes(&self) -> bool {
            true
        }

        async fn write_root_in_transaction(
            &self,
            transaction: &sea_orm::DatabaseTransaction,
            _envelope: EventEnvelope,
        ) -> rustok_core::Result<()> {
            let result = users::Entity::update_many()
                .col_expr(users::Column::Name, Expr::value("Unexpected name"))
                .filter(users::Column::TenantId.eq(self.tenant_id))
                .filter(users::Column::Email.eq("settlement@example.com"))
                .exec(transaction)
                .await
                .map_err(|error| rustok_core::Error::Validation(error.to_string()))?;
            assert_eq!(result.rows_affected, 1);
            Ok(())
        }

        fn reliability_level(&self) -> ReliabilityLevel {
            ReliabilityLevel::Outbox
        }

        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Settlement tenant", "settlement-tenant")
        .insert(&db)
        .await
        .expect("tenant");
    let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
    let transport = RewritingTransport {
        tenant_id: tenant.id,
    };
    ctx.shared_insert(Arc::new(transport) as Arc<dyn EventTransport>);

    let result = AuthLifecycleService::create_user_runtime(
        &ctx,
        tenant.id,
        "settlement@example.com",
        "Password123!",
        Some("Expected name".to_owned()),
        rustok_core::UserRole::Customer,
        None,
        rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
    )
    .await;
    assert!(matches!(
        result,
        Err(AuthLifecycleError::Internal(Error::Message(_)))
    ));
    assert!(
        users::Entity::find_by_email(&db, tenant.id, "settlement@example.com")
            .await
            .expect("query account")
            .is_none()
    );
}

#[tokio::test]
async fn profile_update_rolls_back_when_registered_event_transport_fails() {
    use rustok_core::events::{EventTransport, ReliabilityLevel};
    use rustok_events::EventEnvelope;
    use std::sync::{Arc, atomic::AtomicUsize};

    #[derive(Default)]
    struct FailingTransport(AtomicUsize);

    #[async_trait::async_trait]
    impl EventTransport for FailingTransport {
        async fn publish(&self, _envelope: EventEnvelope) -> rustok_core::Result<()> {
            panic!("transactional Auth writes must not publish outside the transaction");
        }

        fn supports_transactional_writes(&self) -> bool {
            true
        }

        async fn write_root_in_transaction(
            &self,
            _transaction: &sea_orm::DatabaseTransaction,
            _envelope: EventEnvelope,
        ) -> rustok_core::Result<()> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Err(rustok_core::Error::Validation(
                "injected outbox failure".to_string(),
            ))
        }

        fn reliability_level(&self) -> ReliabilityLevel {
            ReliabilityLevel::Outbox
        }

        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Transport tenant", "transport-tenant")
        .insert(&db)
        .await
        .expect("tenant");
    let user = AuthLifecycleService::create_user_db(
        &db,
        tenant.id,
        "transport@example.com",
        "Password123!",
        Some("Original".to_string()),
        rustok_core::UserRole::Customer,
        None,
        rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
    )
    .await
    .expect("user");
    let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
    let failing = Arc::new(FailingTransport::default());
    ctx.shared_insert(failing.clone() as Arc<dyn EventTransport>);

    let authority = profile_authority(&db, &user).await;
    let result = AuthLifecycleService::update_profile_runtime(
        &ctx,
        tenant.id,
        user.id,
        authority,
        Some("Changed".to_string()),
    )
    .await;
    assert!(matches!(result, Err(AuthLifecycleError::Internal(_))));
    assert_eq!(failing.0.load(Ordering::SeqCst), 1);
    let persisted = users::Entity::find_by_id(user.id)
        .one(&db)
        .await
        .expect("read user")
        .expect("user");
    assert_eq!(persisted.name.as_deref(), Some("Original"));
}

#[tokio::test]
async fn update_profile_rejects_user_from_another_tenant() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant_a = tenants::ActiveModel::new("Tenant A", "tenant-a")
        .insert(&db)
        .await
        .expect("failed to create tenant A");
    let tenant_b = tenants::ActiveModel::new("Tenant B", "tenant-b")
        .insert(&db)
        .await
        .expect("failed to create tenant B");

    let user = AuthLifecycleService::create_user_db(
        &db,
        tenant_a.id,
        "tenant-a@example.com",
        "Password123!",
        Some("Tenant A User".to_string()),
        rustok_core::UserRole::Customer,
        None,
        rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
    )
    .await
    .expect("failed to create user in tenant A");

    let result = AuthLifecycleService::update_profile_db(
        &outbox_test_context(db.clone(), Default::default()),
        tenant_b.id,
        user.id,
        profile_authority(&db, &user).await,
        Some("Should fail".to_string()),
    )
    .await;

    assert!(matches!(result, Err(AuthLifecycleError::UserNotFound)));
}

#[tokio::test]
async fn create_user_applies_default_active_status_and_respects_explicit_status() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Status Tenant", "status-tenant")
        .insert(&db)
        .await
        .expect("failed to create tenant");

    let default_status_user = AuthLifecycleService::create_user_db(
        &db,
        tenant.id,
        "default-status@example.com",
        "Password123!",
        Some("Default Status".to_string()),
        rustok_core::UserRole::Customer,
        None,
        rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
    )
    .await
    .expect("create_user with default status should succeed");

    assert_eq!(default_status_user.status, rustok_core::UserStatus::Active);

    let explicit_inactive_user = AuthLifecycleService::create_user_db(
        &db,
        tenant.id,
        "explicit-inactive@example.com",
        "Password123!",
        Some("Explicit Inactive".to_string()),
        rustok_core::UserRole::Customer,
        Some(rustok_core::UserStatus::Inactive),
        rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
    )
    .await
    .expect("create_user with explicit inactive status should succeed");

    assert_eq!(
        explicit_inactive_user.status,
        rustok_core::UserStatus::Inactive
    );
}

#[tokio::test]
#[serial]
async fn create_user_rejects_duplicate_email_with_stable_error_contract() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Duplicate Email Tenant", "duplicate-email-tenant")
        .insert(&db)
        .await
        .expect("failed to create tenant");

    AuthLifecycleService::create_user_db(
        &db,
        tenant.id,
        "dup@example.com",
        "Password123!",
        Some("First User".to_string()),
        rustok_core::UserRole::Customer,
        None,
        rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
    )
    .await
    .expect("first create_user should succeed");

    let result = AuthLifecycleService::create_user_db(
        &db,
        tenant.id,
        "dup@example.com",
        "Password123!",
        Some("Second User".to_string()),
        rustok_core::UserRole::Customer,
        None,
        rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
    )
    .await;

    assert!(matches!(
        result,
        Err(AuthLifecycleError::EmailAlreadyExists)
    ));
}

#[tokio::test]
async fn create_user_scopes_duplicate_email_check_per_tenant() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant_a = tenants::ActiveModel::new("Tenant A", "tenant-a-scope")
        .insert(&db)
        .await
        .expect("failed to create tenant A");
    let tenant_b = tenants::ActiveModel::new("Tenant B", "tenant-b-scope")
        .insert(&db)
        .await
        .expect("failed to create tenant B");

    AuthLifecycleService::create_user_db(
        &db,
        tenant_a.id,
        "shared@example.com",
        "Password123!",
        Some("Tenant A User".to_string()),
        rustok_core::UserRole::Customer,
        None,
        rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
    )
    .await
    .expect("create_user in tenant A should succeed");

    AuthLifecycleService::create_user_db(
        &db,
        tenant_b.id,
        "shared@example.com",
        "Password123!",
        Some("Tenant B User".to_string()),
        rustok_core::UserRole::Manager,
        None,
        rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
    )
    .await
    .expect("same email in another tenant should be allowed");

    let tenant_a_users = users::Entity::find()
        .filter(users::Column::TenantId.eq(tenant_a.id))
        .filter(users::Column::Email.eq("shared@example.com"))
        .count(&db)
        .await
        .expect("failed to query users in tenant A");
    assert_eq!(tenant_a_users, 1);

    let tenant_b_users = users::Entity::find()
        .filter(users::Column::TenantId.eq(tenant_b.id))
        .filter(users::Column::Email.eq("shared@example.com"))
        .count(&db)
        .await
        .expect("failed to query users in tenant B");
    assert_eq!(tenant_b_users, 1);
}
