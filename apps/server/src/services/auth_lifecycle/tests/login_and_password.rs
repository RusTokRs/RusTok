use super::fixtures::{
    age_history_fixture, profile_authority, revocation_authority, rotated_session_fixture,
    test_auth_config, unleased_test_auth_config,
};
use super::{
    AUTH_CHANGE_PASSWORD_SESSIONS_REVOKED_TOTAL, AUTH_FLOW_INCONSISTENCY_TOTAL,
    AUTH_LOGIN_INACTIVE_USER_ATTEMPT_TOTAL, AUTH_PASSWORD_RESET_SESSIONS_REVOKED_TOTAL, AuthConfig,
    AuthLifecycleError, AuthLifecycleMetricsSnapshot, AuthLifecycleService, ColumnTrait,
    ConnectionTrait, Duration, EntityTrait, Error, MAX_FAILED_LOGIN_ATTEMPTS,
    MAX_PASSWORD_LENGTH_BYTES, Migrator, Ordering, PaginatorTrait, PreparedSessionTokens,
    ProvingSessionUse, QueryFilter, REFRESH_REUSE_GRACE_SECONDS, ServerRuntimeContext, Set,
    TimeZone, TransactionTrait, UserStatus, Utc, Uuid, decode_access_token, hash_password,
    hash_refresh_token, serial, session_refresh_history, sessions, setup_test_db_with_migrations,
    tenants, unconfirmed_auth_commit, users,
};

#[test]
fn failed_login_timing_mask_covers_short_circuits_and_legacy_hashes() {
    let current_hash = hash_password("valid current password").expect("current hash");
    assert!(AuthLifecycleService::requires_password_timing_mask(
        "",
        &current_hash
    ));
    assert!(AuthLifecycleService::requires_password_timing_mask(
        &"x".repeat(MAX_PASSWORD_LENGTH_BYTES + 1),
        &current_hash,
    ));
    assert!(AuthLifecycleService::requires_password_timing_mask(
        "candidate",
        "malformed-hash",
    ));
    let incomplete = "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHQ";
    let over_budget = format!(
        "$argon2id$v=19$m=65537,t=2,p=1$c29tZXNhbHQ${}",
        "A".repeat(43),
    );
    for rejected in [incomplete, over_budget.as_str()] {
        assert!(AuthLifecycleService::requires_password_timing_mask(
            "candidate",
            rejected,
        ));
    }
    assert!(!AuthLifecycleService::requires_password_timing_mask(
        "candidate",
        &current_hash,
    ));
}

#[test]
fn login_lockout_deadline_uses_subsecond_precision() {
    let now = Utc
        .timestamp_opt(1_800_000_000, 500_000_000)
        .single()
        .expect("fixed timestamp");
    let mut user = users::Model::default_service_user(Uuid::new_v4(), Uuid::new_v4());
    user.locked_until = Some((now.clone() + Duration::nanoseconds(1)).into());
    assert!(AuthLifecycleService::is_login_locked_at(&user, now.clone()));
    user.locked_until = Some(now.clone().into());
    assert!(!AuthLifecycleService::is_login_locked_at(&user, now));
}

#[tokio::test]
async fn unknown_login_still_returns_invalid_credentials_after_dummy_verification() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let config = test_auth_config("unknown-account-secret", 3600, 86400);
    let result = AuthLifecycleService::login_with_config(
        &ServerRuntimeContext::new(db.clone(), Default::default()),
        &config,
        uuid::Uuid::new_v4(),
        "unknown@example.com",
        "NotTheRightPassword123!",
        None,
        None,
        false,
    )
    .await;
    assert!(matches!(
        result,
        Err(AuthLifecycleError::InvalidCredentials)
    ));
}

#[tokio::test]
async fn locked_login_does_not_disclose_password_validity() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Tenant", "locked-login-oracle")
        .insert(&db)
        .await
        .expect("tenant");
    let password = "CorrectPassword123!";
    let password_hash = crate::auth::hash_password_async(password.to_string())
        .await
        .expect("password hash");
    let user = users::ActiveModel::new(tenant.id, "locked-login@example.com", &password_hash)
        .insert(&db)
        .await
        .expect("user");
    let mut locked: users::ActiveModel = user.into();
    locked.locked_until = Set(Some((Utc::now() + Duration::minutes(10)).into()));
    let locked_user = locked.update(&db).await.expect("lock user");
    let config = test_auth_config("locked-login-oracle", 3600, 86400);

    for candidate in [password, "WrongPassword123!"] {
        let result = AuthLifecycleService::login_with_config(
            &ServerRuntimeContext::new(db.clone(), Default::default()),
            &config,
            tenant.id,
            "locked-login@example.com",
            candidate,
            None,
            None,
            false,
        )
        .await;
        assert!(matches!(
            result,
            Err(AuthLifecycleError::InvalidCredentials)
        ));
    }

    let unchanged = users::Entity::find_by_id(locked_user.id)
        .one(&db)
        .await
        .expect("query")
        .expect("locked user");
    assert!(AuthLifecycleService::is_login_locked(&unchanged));
    assert_eq!(unchanged.failed_login_count, locked_user.failed_login_count);
}

#[tokio::test]
async fn failed_attempts_lock_atomically_and_ignore_obsolete_credentials() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Tenant", "failed-login-lock")
        .insert(&db)
        .await
        .expect("tenant");
    let user = users::ActiveModel::new(tenant.id, "lock@example.com", "old-hash")
        .insert(&db)
        .await
        .expect("user");

    for _ in 0..super::MAX_FAILED_LOGIN_ATTEMPTS {
        AuthLifecycleService::register_failed_login_attempt(&db, tenant.id, &user)
            .await
            .expect("record failure");
    }
    let locked = users::Entity::find_by_id(user.id)
        .one(&db)
        .await
        .expect("query")
        .expect("user");
    assert!(AuthLifecycleService::is_login_locked(&locked));
    assert_eq!(locked.failed_login_count, 0);

    users::ActiveModel {
        id: Set(user.id),
        password_hash: Set("new-hash".to_string()),
        locked_until: Set(None),
        ..Default::default()
    }
    .update(&db)
    .await
    .expect("change credentials");
    AuthLifecycleService::register_failed_login_attempt(&db, tenant.id, &user)
        .await
        .expect("ignore stale attempt");
    let changed = users::Entity::find_by_id(user.id)
        .one(&db)
        .await
        .expect("query")
        .expect("user");
    assert_eq!(changed.failed_login_count, 0);
    assert!(changed.locked_until.is_none());
}

#[tokio::test]
async fn failed_attempt_observed_before_mailbox_change_does_not_charge_the_new_identity() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Tenant", "failed-login-mailbox-change")
        .insert(&db)
        .await
        .unwrap();
    let original = users::ActiveModel::new(tenant.id, "prior@example.test", "hash")
        .insert(&db)
        .await
        .unwrap();
    let mut active: users::ActiveModel = original.clone().into();
    active.email = Set("current@example.test".to_string());
    active.update(&db).await.unwrap();

    AuthLifecycleService::register_failed_login_attempt(&db, tenant.id, &original)
        .await
        .unwrap();
    let current = users::Entity::find_by_id(original.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current.password_hash, original.password_hash);
    assert!(current.recovery_revision > original.recovery_revision);
    assert_eq!(current.failed_login_count, 0);
    AuthLifecycleService::register_failed_login_attempt(&db, tenant.id, &current)
        .await
        .unwrap();
    assert_eq!(
        users::Entity::find_by_id(current.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap()
            .failed_login_count,
        1
    );
}

#[tokio::test]
async fn failed_login_attempt_rejects_rewritten_counter() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Tenant", "failed-login-rewritten-counter")
        .insert(&db)
        .await
        .expect("tenant");
    let user = users::ActiveModel::new(tenant.id, "rewritten-count@example.com", "stored-hash")
        .insert(&db)
        .await
        .expect("user");

    db.execute_unprepared(
        "CREATE TRIGGER rewrite_failed_login_count
         AFTER UPDATE OF failed_login_count ON users
         WHEN NEW.failed_login_count <> OLD.failed_login_count
         BEGIN
             UPDATE users
             SET failed_login_count = OLD.failed_login_count
             WHERE id = NEW.id;
         END;",
    )
    .await
    .expect("install counter rewrite trigger");

    let result = AuthLifecycleService::register_failed_login_attempt(&db, tenant.id, &user).await;
    assert!(
        matches!(result, Err(AuthLifecycleError::Internal(_))),
        "a rewritten failure counter must not be reported as a recorded attempt"
    );

    let stored = users::Entity::find_by_id(user.id)
        .one(&db)
        .await
        .expect("reload user")
        .expect("user");
    assert_eq!(stored.failed_login_count, 0);
    assert!(stored.locked_until.is_none());
}

#[tokio::test]
async fn failed_login_clears_expired_lockout_marker() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Tenant", "failed-login-expired-lock")
        .insert(&db)
        .await
        .expect("tenant");
    let user = users::ActiveModel::new(tenant.id, "expired-lock@example.com", "stored-hash")
        .insert(&db)
        .await
        .expect("user");
    let mut expired: users::ActiveModel = user.into();
    expired.locked_until = Set(Some((Utc::now() - Duration::minutes(1)).into()));
    let observed = expired.update(&db).await.expect("expire lockout");

    AuthLifecycleService::register_failed_login_attempt(&db, tenant.id, &observed)
        .await
        .expect("record failure after expired lockout");

    let stored = users::Entity::find_by_id(observed.id)
        .one(&db)
        .await
        .expect("reload user")
        .expect("user");
    assert_eq!(stored.failed_login_count, 1);
    assert!(stored.locked_until.is_none());
}

#[tokio::test]
#[serial]
async fn login_rejects_inactive_user_and_increments_metric() {
    AuthLifecycleService::reset_metrics_for_tests();
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Inactive tenant", "inactive-tenant")
        .insert(&db)
        .await
        .expect("failed to create tenant");

    let password_hash = hash_password("Password123!").expect("failed to hash password");
    let mut user = users::ActiveModel::new(tenant.id, "inactive@example.com", &password_hash);
    user.status = sea_orm::Set(UserStatus::Inactive);
    user.insert(&db)
        .await
        .expect("failed to create inactive user");

    let config = test_auth_config("test-secret", 3600, 3600);

    let metrics_before = AuthLifecycleService::metrics_snapshot();
    let result = AuthLifecycleService::login_with_config(
        &ServerRuntimeContext::new(db.clone(), Default::default()),
        &config,
        tenant.id,
        "inactive@example.com",
        "Password123!",
        None,
        None,
        false,
    )
    .await;
    assert!(matches!(result, Err(AuthLifecycleError::UserInactive)));

    let metrics_after = AuthLifecycleService::metrics_snapshot();
    assert!(
        metrics_after.login_inactive_user_attempt_total
            > metrics_before.login_inactive_user_attempt_total
    );
}

#[tokio::test]
async fn register_rolls_back_user_and_session_when_token_issuance_fails() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Atomic register tenant", "atomic-register-tenant")
        .insert(&db)
        .await
        .expect("failed to create tenant");
    let ctx = ServerRuntimeContext::new(
        db.clone(),
        crate::common::settings::RustokSettings::default(),
    );
    let config = unleased_test_auth_config("register-atomic-secret-key-for-tests!");

    let result = AuthLifecycleService::register_runtime(
        &ctx,
        &config,
        tenant.id,
        "atomic@example.com",
        "Password123!",
        Some("Atomic Register".to_string()),
    )
    .await;

    assert!(matches!(result, Err(AuthLifecycleError::Internal(_))));

    let users = users::Entity::find()
        .filter(users::Column::TenantId.eq(tenant.id))
        .filter(users::Column::Email.eq("atomic@example.com"))
        .all(&db)
        .await
        .expect("failed to inspect rolled-back users");
    assert!(users.is_empty());

    let session_count = sessions::Entity::find()
        .filter(sessions::Column::TenantId.eq(tenant.id))
        .count(&db)
        .await
        .expect("failed to inspect sessions");
    assert_eq!(session_count, 0);
}

#[tokio::test]
async fn login_and_register_reject_unexpected_session_birth_or_event_effects() {
    use rustok_outbox::entity as sys_events;
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Issuance settlement", "issuance-settlement")
        .insert(&db)
        .await
        .unwrap();
    let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
    let config = test_auth_config("issuance-settlement-secret", 600, 3600);
    let hash = hash_password("Password123!").unwrap();
    let original = users::ActiveModel::new(tenant.id, "login-settlement@example.com", &hash)
        .insert(&db)
        .await
        .unwrap();
    let events = || sys_events::Entity::find().filter(sys_events::Column::TenantId.eq(tenant.id));
    let before = events().count(&db).await.unwrap();

    for trigger in [
        "CREATE TRIGGER issuance_fault AFTER INSERT ON sessions
         BEGIN UPDATE sessions SET user_agent = 'unexpected' WHERE id = NEW.id; END;",
        "CREATE TRIGGER issuance_fault AFTER INSERT ON sys_events
         BEGIN UPDATE sessions SET user_agent = 'unexpected'; END;",
        "CREATE TRIGGER issuance_fault AFTER INSERT ON sys_events
         BEGIN UPDATE users SET last_login_at = NULL; END;",
    ] {
        db.execute_unprepared(trigger).await.unwrap();
        let result = AuthLifecycleService::login_with_config(
            &ctx,
            &config,
            tenant.id,
            &original.email,
            "Password123!",
            None,
            None,
            false,
        )
        .await;
        assert!(matches!(result, Err(AuthLifecycleError::Internal(_))));
        db.execute_unprepared("DROP TRIGGER issuance_fault")
            .await
            .unwrap();
        let stored = users::Entity::find_by_id(original.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.last_login_at, original.last_login_at);
        assert_eq!(stored.password_hash, original.password_hash);
        assert_eq!(stored.recovery_revision, original.recovery_revision);
        assert_eq!(sessions::Entity::find().count(&db).await.unwrap(), 0);
        assert_eq!(events().count(&db).await.unwrap(), before);
    }
    for trigger in [
        "CREATE TRIGGER issuance_fault AFTER INSERT ON sessions
         BEGIN UPDATE sessions SET user_agent = 'unexpected' WHERE id = NEW.id; END;",
        "CREATE TRIGGER issuance_fault AFTER INSERT ON sys_events
         BEGIN UPDATE users SET name = 'unexpected' WHERE email = 'register-settlement@example.com'; END;",
        "CREATE TRIGGER issuance_fault AFTER INSERT ON sys_events
         BEGIN DELETE FROM user_roles WHERE user_id IN
             (SELECT id FROM users WHERE email = 'register-settlement@example.com'); END;",
    ] {
        db.execute_unprepared(trigger).await.unwrap();
        let result = AuthLifecycleService::register_runtime(
            &ctx, &config, tenant.id, "register-settlement@example.com",
            "Password123!", None,
        ).await;
        assert!(matches!(result, Err(AuthLifecycleError::Internal(_))));
        db.execute_unprepared("DROP TRIGGER issuance_fault").await.unwrap();
        assert!(users::Entity::find()
            .filter(users::Column::Email.eq("register-settlement@example.com"))
            .one(&db).await.unwrap().is_none());
        assert_eq!(sessions::Entity::find().count(&db).await.unwrap(), 0);
        assert_eq!(events().count(&db).await.unwrap(), before);
    }
    AuthLifecycleService::login_with_config(
        &ctx,
        &config,
        tenant.id,
        &original.email,
        "Password123!",
        None,
        None,
        false,
    )
    .await
    .expect("login after fault remediation");
    AuthLifecycleService::register_runtime(
        &ctx,
        &config,
        tenant.id,
        "register-settlement@example.com",
        "Password123!",
        None,
    )
    .await
    .expect("registration after fault remediation");
    assert_eq!(sessions::Entity::find().count(&db).await.unwrap(), 2);
}

#[tokio::test]
async fn login_rolls_back_last_login_and_session_when_token_issuance_fails() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Atomic login tenant", "atomic-login-tenant")
        .insert(&db)
        .await
        .expect("failed to create tenant");
    let password_hash = hash_password("Password123!").expect("failed to hash password");
    let user = users::ActiveModel::new(tenant.id, "atomic-login@example.com", &password_hash)
        .insert(&db)
        .await
        .expect("failed to create user");

    let config = unleased_test_auth_config("login-atomic-secret-key-for-tests-32b!");

    let result = AuthLifecycleService::login_with_config(
        &ServerRuntimeContext::new(db.clone(), Default::default()),
        &config,
        tenant.id,
        "atomic-login@example.com",
        "Password123!",
        None,
        None,
        false,
    )
    .await;

    assert!(matches!(result, Err(AuthLifecycleError::Internal(_))));

    let persisted_user = users::Entity::find_by_id(user.id)
        .one(&db)
        .await
        .expect("failed to inspect rolled-back login user")
        .expect("login user should still exist");
    assert!(
        persisted_user.last_login_at.is_none(),
        "failed token issuance must not persist login timestamp"
    );

    let session_count = sessions::Entity::find()
        .filter(sessions::Column::TenantId.eq(tenant.id))
        .filter(sessions::Column::UserId.eq(user.id))
        .count(&db)
        .await
        .expect("failed to inspect login sessions");
    assert_eq!(session_count, 0);
}

#[tokio::test]
#[serial]
async fn current_session_fence_rejects_expired_absolute_deadline_with_live_sliding_expiry() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Tenant", "absolute-session-fence")
        .insert(&db)
        .await
        .expect("tenant");
    let user = users::ActiveModel::new(tenant.id, "absolute-fence@example.com", "hash")
        .insert(&db)
        .await
        .expect("user");
    let now = Utc::now();
    let mut active_sliding = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "absolute-expired-refresh-hash".to_string(),
        now + Duration::hours(1),
        None,
        None,
    );
    active_sliding.absolute_expires_at = Set(Some((now - Duration::minutes(1)).into()));
    let session = active_sliding.insert(&db).await.expect("session");

    let tx = db.begin().await.expect("transaction");
    let found = AuthLifecycleService::find_current_session_for_password_change_in_tx(
        &tx,
        tenant.id,
        user.id,
        session.id,
        ProvingSessionUse::ReadOnly,
    )
    .await
    .expect("session fence");
    assert!(
        found.is_none(),
        "an expired absolute deadline must override a live sliding expiry"
    );
    tx.rollback().await.expect("rollback");
}

#[tokio::test]
async fn change_password_rejects_expired_current_session() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Tenant", "password-expired-session")
        .insert(&db)
        .await
        .expect("tenant");
    let old_hash = hash_password("OldPassword123!").expect("password hash");
    let user = users::ActiveModel::new(tenant.id, "expired-session@example.com", &old_hash)
        .insert(&db)
        .await
        .expect("user");
    let session = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "expired-refresh-token-hash".to_string(),
        Utc::now() - Duration::minutes(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("expired session");

    let result = AuthLifecycleService::change_password_db(
        &ServerRuntimeContext::new(db.clone(), Default::default()),
        tenant.id,
        user.id,
        rustok_auth::CredentialAuthority::DirectSession {
            session_id: session.id,
            expires_at: Utc::now() + Duration::minutes(5),
            recovery_revision: user.recovery_revision,
        },
        "OldPassword123!",
        "NewPassword123!",
        8,
    )
    .await;

    assert!(matches!(result, Err(AuthLifecycleError::SessionExpired)));
    let unchanged = users::Entity::find_by_id(user.id)
        .one(&db)
        .await
        .expect("read user")
        .expect("user");
    assert_eq!(unchanged.password_hash, old_hash);
}

#[tokio::test]
async fn change_password_rejects_revoked_current_session() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Password session tenant", "password-session-tenant")
        .insert(&db)
        .await
        .expect("failed to create tenant");
    let password_hash = hash_password("OldPassword123!").expect("failed to hash password");
    let user = users::ActiveModel::new(tenant.id, "password-session@example.com", &password_hash)
        .insert(&db)
        .await
        .expect("failed to create user");

    let session = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "password-session-token".to_string(),
        Utc::now() + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("failed to create session");

    sessions::Entity::update_many()
        .col_expr(
            sessions::Column::RevokedAt,
            sea_orm::sea_query::Expr::value(Utc::now()),
        )
        .filter(sessions::Column::TenantId.eq(tenant.id))
        .filter(sessions::Column::Id.eq(session.id))
        .exec(&db)
        .await
        .expect("failed to revoke current session");

    let result = AuthLifecycleService::change_password_db(
        &ServerRuntimeContext::new(db.clone(), Default::default()),
        tenant.id,
        user.id,
        rustok_auth::CredentialAuthority::DirectSession {
            session_id: session.id,
            expires_at: Utc::now() + Duration::minutes(5),
            recovery_revision: user.recovery_revision,
        },
        "OldPassword123!",
        "NewPassword123!",
        rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
    )
    .await;

    assert!(matches!(result, Err(AuthLifecycleError::SessionExpired)));
}

#[tokio::test]
async fn password_change_rolls_back_if_the_password_write_is_rewritten() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Tenant", "change-password-settlement")
        .insert(&db)
        .await
        .unwrap();
    let old_hash = hash_password("OldPassword123!").unwrap();
    let user = users::ActiveModel::new(tenant.id, "change-settlement@example.test", &old_hash)
        .insert(&db)
        .await
        .unwrap();
    let authority = profile_authority(&db, &user).await;
    let other = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "change-password-settlement-other-session".to_string(),
        Utc::now() + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .unwrap();
    let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
    db.execute_unprepared(
        "CREATE TRIGGER rewrite_password_change AFTER UPDATE OF password_hash ON users
         WHEN NEW.password_hash <> 'unexpected-fixture-hash'
         BEGIN UPDATE users SET password_hash = 'unexpected-fixture-hash' WHERE id = NEW.id; END;",
    )
    .await
    .unwrap();

    assert!(matches!(
        AuthLifecycleService::change_password_db(
            &ctx,
            tenant.id,
            user.id,
            authority.clone(),
            "OldPassword123!",
            "NewPassword123!",
            8,
        )
        .await,
        Err(AuthLifecycleError::Internal(_))
    ));
    let stored = users::Entity::find_by_id(user.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.password_hash, user.password_hash);
    assert_eq!(stored.recovery_revision, user.recovery_revision);
    let other = sessions::Entity::find_by_id(other.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert!(other.revoked_at.is_none());

    db.execute_unprepared("DROP TRIGGER rewrite_password_change")
        .await
        .unwrap();
    AuthLifecycleService::change_password_db(
        &ctx,
        tenant.id,
        user.id,
        authority,
        "OldPassword123!",
        "NewPassword123!",
        8,
    )
    .await
    .expect("password replacement succeeds after rollback");
}

#[tokio::test]
async fn change_password_requires_original_access_authority_and_active_tenant() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Password authority", "password-authority")
        .insert(&db)
        .await
        .expect("tenant");
    let old_hash = hash_password("OldPassword123!").expect("hash");
    let user = users::ActiveModel::new(tenant.id, "password-authority@example.com", &old_hash)
        .insert(&db)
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
    let other = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        hash_refresh_token("other-password-session"),
        Utc::now() + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("other session");
    let ctx = ServerRuntimeContext::new(db.clone(), Default::default());

    let expired = AuthLifecycleService::change_password_db(
        &ctx,
        tenant.id,
        user.id,
        rustok_auth::CredentialAuthority::DirectSession {
            session_id,
            expires_at: Utc::now() - Duration::seconds(1),
            recovery_revision,
        },
        "OldPassword123!",
        "NewPassword123!",
        8,
    )
    .await;
    assert!(matches!(expired, Err(AuthLifecycleError::SessionExpired)));

    // A status ABA changes the DB-owned revision without changing the
    // password hash. The originally admitted request must still fail.
    let mut inactive: users::ActiveModel = user.clone().into();
    inactive.status = Set(UserStatus::Inactive);
    let inactive = inactive.update(&db).await.expect("deactivate");
    let mut active: users::ActiveModel = inactive.into();
    active.status = Set(UserStatus::Active);
    active.update(&db).await.expect("reactivate");
    let current = users::Entity::find_by_id(user.id)
        .one(&db)
        .await
        .expect("read user")
        .expect("user");
    assert!(current.recovery_revision > recovery_revision);
    assert_eq!(current.password_hash, old_hash);
    let stale = AuthLifecycleService::change_password_db(
        &ctx,
        tenant.id,
        user.id,
        authority,
        "OldPassword123!",
        "NewPassword123!",
        8,
    )
    .await;
    assert!(matches!(stale, Err(AuthLifecycleError::InvalidCredentials)));

    let fresh = rustok_auth::CredentialAuthority::DirectSession {
        session_id,
        expires_at,
        recovery_revision: current.recovery_revision,
    };
    let mut inactive_tenant: tenants::ActiveModel = tenant.clone().into();
    inactive_tenant.is_active = Set(false);
    inactive_tenant
        .update(&db)
        .await
        .expect("deactivate tenant");
    let denied = AuthLifecycleService::change_password_db(
        &ctx,
        tenant.id,
        user.id,
        fresh.clone(),
        "OldPassword123!",
        "NewPassword123!",
        8,
    )
    .await;
    assert!(matches!(denied, Err(AuthLifecycleError::TenantInactive)));
    let unchanged = users::Entity::find_by_id(user.id)
        .one(&db)
        .await
        .expect("read user")
        .expect("user");
    assert_eq!(unchanged.password_hash, old_hash);
    assert_eq!(unchanged.recovery_revision, current.recovery_revision);
    let still_live = sessions::Entity::find_by_id(other.id)
        .one(&db)
        .await
        .expect("read other session")
        .expect("other session");
    assert!(still_live.revoked_at.is_none());

    let mut active_tenant: tenants::ActiveModel = tenant.into();
    active_tenant.is_active = Set(true);
    active_tenant.update(&db).await.expect("reactivate tenant");
    AuthLifecycleService::change_password_db(
        &ctx,
        unchanged.tenant_id,
        user.id,
        fresh,
        "OldPassword123!",
        "NewPassword123!",
        8,
    )
    .await
    .expect("valid authority can change password");
    let changed = users::Entity::find_by_id(user.id)
        .one(&db)
        .await
        .expect("read changed user")
        .expect("user");
    assert_ne!(changed.password_hash, old_hash);
    assert!(changed.recovery_revision > current.recovery_revision);
    let other = sessions::Entity::find_by_id(other.id)
        .one(&db)
        .await
        .expect("read other session")
        .expect("other session");
    assert!(other.revoked_at.is_some());
    let proving = sessions::Entity::find_by_id(session_id)
        .one(&db)
        .await
        .expect("read proving session")
        .expect("proving session");
    assert!(proving.is_active_at(Utc::now()));
}

#[test]
fn confirm_password_reset_rejects_invalid_token_payload() {
    let config = test_auth_config("reset-secret", 3600, 7200);

    let err = crate::auth::decode_password_reset_token(&config, "not-a-jwt")
        .expect_err("invalid token payload must be rejected");

    assert!(matches!(err, crate::error::Error::Unauthorized(_)));
}
