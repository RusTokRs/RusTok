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

#[tokio::test]
async fn inactive_tenant_blocks_refresh_but_does_not_suppress_stale_replay_revocation() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Refresh fence tenant", "refresh-fence-tenant")
        .insert(&db)
        .await
        .expect("tenant");
    let password_hash = hash_password("Password123!").expect("hash password");
    let user = users::ActiveModel::new(tenant.id, "refresh-fence@example.com", &password_hash)
        .insert(&db)
        .await
        .expect("user");
    let config = test_auth_config("refresh-fence-tenant-secret", 600, 3600);
    let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
    let (_, first) = AuthLifecycleService::login_with_config(
        &ctx,
        &config,
        tenant.id,
        &user.email,
        "Password123!",
        None,
        None,
        false,
    )
    .await
    .expect("login");
    let first_hash = hash_refresh_token(&first.refresh_token);
    let (_, rotated) = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        tenant.id,
        &first.refresh_token,
        false,
        None,
        None,
    )
    .await
    .expect("initial refresh rotation");
    let history = session_refresh_history::Entity::find_by_id(first_hash.clone())
        .one(&db)
        .await
        .expect("load refresh history")
        .expect("history row");
    let session_id = history.session_id;

    let mut aged_history: session_refresh_history::ActiveModel = history.into();
    aged_history.rotated_at = Set(Some((Utc::now() - Duration::minutes(2)).into()));
    age_history_fixture(&db, aged_history).await;

    let (_, second) = AuthLifecycleService::login_with_config(
        &ctx,
        &config,
        tenant.id,
        &user.email,
        "Password123!",
        None,
        None,
        false,
    )
    .await
    .expect("second login");
    let second_hash = hash_refresh_token(&second.refresh_token);
    let second_preflight = sessions::Entity::find()
        .filter(sessions::Column::TenantId.eq(tenant.id))
        .filter(sessions::Column::TokenHash.eq(&second_hash))
        .one(&db)
        .await
        .expect("load second preflight session")
        .expect("second preflight session");
    let (_second_rotated, _) = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        tenant.id,
        &second.refresh_token,
        false,
        None,
        None,
    )
    .await
    .expect("second refresh rotation");
    let second_history = session_refresh_history::Entity::find_by_id(second_hash.clone())
        .one(&db)
        .await
        .expect("load second refresh history")
        .expect("second history row");
    let second_session_id = second_history.session_id;
    let mut aged_second_history: session_refresh_history::ActiveModel = second_history.into();
    aged_second_history.rotated_at = Set(Some((Utc::now() - Duration::minutes(2)).into()));
    age_history_fixture(&db, aged_second_history).await;

    let mut inactive_tenant: tenants::ActiveModel = tenant.clone().into();
    inactive_tenant.is_active = Set(false);
    inactive_tenant
        .update(&db)
        .await
        .expect("deactivate tenant");

    let current_before = sessions::Entity::find_by_id(session_id)
        .one(&db)
        .await
        .expect("load current session")
        .expect("current session");
    let current_attempt = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        tenant.id,
        &rotated.refresh_token,
        false,
        None,
        Some(session_id),
    )
    .await;
    assert!(matches!(
        current_attempt,
        Err(AuthLifecycleError::TenantInactive)
    ));
    let current_after = sessions::Entity::find_by_id(session_id)
        .one(&db)
        .await
        .expect("reload current session")
        .expect("current session");
    assert_eq!(current_after.token_hash, current_before.token_hash);
    assert!(current_after.revoked_at.is_none());

    AuthLifecycleService::detect_refresh_reuse_after_tenant_deactivation(
        &db,
        &config,
        tenant.id,
        &second_preflight,
        &second_hash,
    )
    .await
    .expect("security-only replay check must re-read the session after tenant deactivation");
    let second_revoked = sessions::Entity::find_by_id(second_session_id)
        .one(&db)
        .await
        .expect("reload second revoked session")
        .expect("second session");
    assert!(second_revoked.revoked_at.is_some());
    assert!(second_revoked.previous_token_hash.is_none());

    let stale_attempt = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        tenant.id,
        &first.refresh_token,
        false,
        None,
        Some(session_id),
    )
    .await;
    assert!(matches!(
        stale_attempt,
        Err(AuthLifecycleError::TenantInactive)
    ));
    let revoked = sessions::Entity::find_by_id(session_id)
        .one(&db)
        .await
        .expect("reload revoked session")
        .expect("session");
    assert!(revoked.revoked_at.is_some());
    assert!(revoked.previous_token_hash.is_none());
}

#[tokio::test]
async fn publication_refuses_rotated_and_revoked_session_credentials() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Publication tenant", "publication-fence")
        .insert(&db)
        .await
        .expect("tenant");
    let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
    let config = test_auth_config("publication-fence", 600, 3600);
    let (user, mut original) = AuthLifecycleService::register_runtime(
        &ctx,
        &config,
        tenant.id,
        "publish@example.com",
        "Password123!",
        None,
    )
    .await
    .expect("register");
    // Registration does not require the address to be verified.
    original
        .revalidate_persisted_for_publication(&db, &config, &user)
        .await
        .expect("current credential");

    let (user, mut rotated) = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        tenant.id,
        &original.refresh_token,
        false,
        None,
        None,
    )
    .await
    .expect("rotate");
    assert!(matches!(
        original
            .revalidate_persisted_for_publication(&db, &config, &user)
            .await,
        Err(AuthLifecycleError::RefreshAlreadyRotated)
    ));
    rotated
        .revalidate_persisted_for_publication(&db, &config, &user)
        .await
        .expect("successor remains live");

    AuthLifecycleService::logout_by_refresh_token_runtime(
        &ctx,
        tenant.id,
        &rotated.refresh_token,
        None,
    )
    .await
    .expect("logout");
    assert!(matches!(
        rotated
            .revalidate_persisted_for_publication(&db, &config, &user)
            .await,
        Err(AuthLifecycleError::SessionExpired)
    ));
}

#[tokio::test]
async fn publication_refuses_inactive_tenant_or_user() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Publication tenant", "publication-inactive")
        .insert(&db)
        .await
        .expect("tenant");
    let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
    let config = test_auth_config("publication-inactive", 600, 3600);
    let (user, mut tokens) = AuthLifecycleService::register_runtime(
        &ctx,
        &config,
        tenant.id,
        "publish-inactive@example.com",
        "Password123!",
        None,
    )
    .await
    .expect("register");
    let mut inactive: users::ActiveModel = user.clone().into();
    inactive.status = Set(UserStatus::Banned);
    inactive.update(&db).await.expect("deactivate user");
    assert!(
        tokens
            .revalidate_persisted_for_publication(&db, &config, &user)
            .await
            .is_err()
    );

    // Use another still-active user to isolate the tenant predicate.
    let (other, mut other_tokens) = AuthLifecycleService::register_runtime(
        &ctx,
        &config,
        tenant.id,
        "publish-other@example.com",
        "Password123!",
        None,
    )
    .await
    .expect("register other");
    let mut inactive: tenants::ActiveModel = tenant.into();
    inactive.is_active = Set(false);
    inactive.update(&db).await.expect("deactivate tenant");
    assert!(
        other_tokens
            .revalidate_persisted_for_publication(&db, &config, &other)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn refresh_cookie_lifetime_never_exceeds_the_issued_session_deadline() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Cookie tenant", "cookie-lifetime")
        .insert(&db)
        .await
        .expect("tenant");
    let password_hash = hash_password("Password123!").expect("hash password");
    let user = users::ActiveModel::new(tenant.id, "cookie@example.com", &password_hash)
        .insert(&db)
        .await
        .expect("user");
    let config = test_auth_config("cookie-lifetime-secret", 600, 365 * 24 * 3600);
    let (_user, login_tokens) = AuthLifecycleService::login_with_config(
        &ServerRuntimeContext::new(db.clone(), Default::default()),
        &config,
        tenant.id,
        &user.email,
        "Password123!",
        None,
        None,
        false,
    )
    .await
    .expect("login");

    let maximum = (sessions::SESSION_ABSOLUTE_LIFETIME_DAYS * 24 * 3600) as u64;
    assert!(login_tokens.refresh_expires_in > maximum - 5);
    assert!(login_tokens.refresh_expires_in <= maximum);

    let session = sessions::Entity::find()
        .filter(sessions::Column::TokenHash.eq(hash_refresh_token(&login_tokens.refresh_token)))
        .one(&db)
        .await
        .expect("read session")
        .expect("session should exist");

    assert_eq!(
        session.expires_at.with_timezone(&Utc),
        session.absolute_deadline(),
        "new rows must not persist sliding expiry beyond the absolute cap"
    );

    // Simulate a lineage approaching its absolute deadline; rotation
    // must return only the remaining lifetime, not a fresh 90 days.
    let mut active: sessions::ActiveModel = session.into();
    active.absolute_expires_at = Set(Some((Utc::now() + Duration::days(1)).into()));
    active.update(&db).await.expect("age the session");

    let (_user, rotated) = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        tenant.id,
        &login_tokens.refresh_token,
        false,
        None,
        None,
    )
    .await
    .expect("refresh");
    assert!(rotated.refresh_expires_in > 0);
    assert!(rotated.refresh_expires_in <= 24 * 3600);
}

#[tokio::test]
async fn refresh_rejects_expired_or_revoked_session() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Expired session tenant", "expired-session-tenant")
        .insert(&db)
        .await
        .expect("failed to create tenant");

    let password_hash = hash_password("Password123!").expect("failed to hash password");
    let user = users::ActiveModel::new(tenant.id, "expired-session@example.com", &password_hash)
        .insert(&db)
        .await
        .expect("failed to create user");

    let expired_token = "expired-refresh-token";
    let mut expired_session = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        hash_refresh_token(expired_token),
        Utc::now() - Duration::minutes(5),
        None,
        None,
    );
    expired_session.revoked_at = Set(Some(Utc::now().into()));
    expired_session
        .insert(&db)
        .await
        .expect("failed to create expired/revoked session");

    let config = test_auth_config("refresh-secret", 600, 3600);

    let result = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        tenant.id,
        expired_token,
        false,
        None,
        None,
    )
    .await;

    assert!(matches!(result, Err(AuthLifecycleError::SessionExpired)));
}

#[test]
fn concurrent_refresh_conflict_maps_to_http_conflict() {
    assert!(matches!(
        Error::from(AuthLifecycleError::RefreshAlreadyRotated),
        Error::Conflict(_)
    ));
}

#[tokio::test]
async fn identical_cookie_envelopes_recover_one_committed_successor() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Cookie recovery", "cookie-recovery")
        .insert(&db)
        .await
        .unwrap();
    let user = users::ActiveModel::new(tenant.id, "cookie@example.com", "hash")
        .insert(&db)
        .await
        .unwrap();
    let token = "a1".repeat(32);
    let cookie = rustok_auth::AuthRefreshCookie::new(&token, "b2".repeat(32)).unwrap();
    let session = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        hash_refresh_token(&token),
        Utc::now() + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .unwrap();
    let config = test_auth_config("cookie-recovery-secret", 600, 3600);
    let proof = cookie.retry_key(tenant.id).unwrap();
    let (_, first) = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        tenant.id,
        cookie.token(),
        false,
        Some(&proof),
        Some(session.id),
    )
    .await
    .unwrap();
    let persisted = sessions::Entity::find_by_id(session.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let replay = rustok_auth::AuthRefreshCookie::parse(&cookie.cookie_value()).unwrap();
    let proof = replay.retry_key(tenant.id).unwrap();
    let (_, recovered) = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        tenant.id,
        replay.token(),
        false,
        Some(&proof),
        Some(session.id),
    )
    .await
    .unwrap();
    assert_eq!(first.refresh_token, recovered.refresh_token);
    let after = sessions::Entity::find_by_id(session.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(persisted.token_hash, after.token_hash);
    assert_eq!(persisted.expires_at, after.expires_at);
    assert_eq!(
        persisted.previous_token_revoked_at,
        after.previous_token_revoked_at
    );
}

#[tokio::test]
async fn expected_lineage_refuses_foreign_current_and_historical_credentials_before_mutation() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Lineage tenant", "lineage-tenant")
        .insert(&db)
        .await
        .unwrap();
    let user = users::ActiveModel::new(tenant.id, "lineage@example.com", "hash")
        .insert(&db)
        .await
        .unwrap();
    let current = "a1".repeat(32);
    let previous = "b2".repeat(32);
    let expected = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        hash_refresh_token(&"c3".repeat(32)),
        Utc::now() + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .unwrap();
    let actual = rotated_session_fixture(
        &db,
        &user,
        hash_refresh_token(&previous),
        hash_refresh_token(&current),
        Utc::now() - Duration::seconds(60),
    )
    .await;
    let config = test_auth_config("lineage-secret", 600, 3600);
    let runtime = ServerRuntimeContext::new(db.clone(), crate::common::RustokSettings::default());
    for token in [&current, &previous] {
        let result = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            token,
            false,
            None,
            Some(expected.id),
        )
        .await;
        assert!(matches!(
            result,
            Err(AuthLifecycleError::SessionLineageMismatch)
        ));
        let result = AuthLifecycleService::logout_by_refresh_token_runtime(
            &runtime,
            tenant.id,
            token,
            Some(expected.id),
        )
        .await;
        assert!(matches!(
            result,
            Err(AuthLifecycleError::SessionLineageMismatch)
        ));
    }
    for row in [&actual, &expected] {
        let after = sessions::Entity::find_by_id(row.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert!(after.is_active());
        assert_eq!(after.token_hash, row.token_hash);
        assert_eq!(after.expires_at, row.expires_at);
    }
    AuthLifecycleService::logout_by_refresh_token_runtime(
        &runtime,
        tenant.id,
        &previous,
        Some(actual.id),
    )
    .await
    .unwrap();
    let revoked = sessions::Entity::find_by_id(actual.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert!(revoked.revoked_at.is_some());
    for token in [&current, &previous] {
        assert!(matches!(
            AuthLifecycleService::logout_by_refresh_token_runtime(
                &runtime,
                tenant.id,
                token,
                Some(actual.id),
            )
            .await,
            Err(AuthLifecycleError::SessionExpired)
        ));
    }
    for (requested_tenant, token) in [
        (tenant.id, "not-a-lineage-credential"),
        (Uuid::new_v4(), current.as_str()),
    ] {
        assert!(matches!(
            AuthLifecycleService::logout_by_refresh_token_runtime(
                &runtime,
                requested_tenant,
                token,
                Some(actual.id),
            )
            .await,
            Err(AuthLifecycleError::SessionLineageMismatch)
        ));
    }
    let after_retry = sessions::Entity::find_by_id(actual.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after_retry.revoked_at, revoked.revoked_at);
    assert_eq!(after_retry.token_hash, revoked.token_hash);

    let tx = db.begin().await.unwrap();
    assert!(
        AuthLifecycleService::find_session_by_id_for_update_in_tx(&tx, tenant.id, actual.id,)
            .await
            .unwrap()
            .is_none(),
        "active-only callers must not see revoked session records"
    );
    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn refresh_reuse_inside_grace_is_rejected_without_revoking_live_session() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Refresh grace tenant", "refresh-grace")
        .insert(&db)
        .await
        .expect("tenant");
    let user = users::ActiveModel::new(tenant.id, "refresh-grace@example.com", "hash")
        .insert(&db)
        .await
        .expect("user");
    let previous_token = "refresh-token-inside-grace";
    let current_token = "current-refresh-token-inside-grace";
    let session = rotated_session_fixture(
        &db,
        &user,
        hash_refresh_token(previous_token),
        hash_refresh_token(current_token),
        Utc::now() - Duration::seconds(5),
    )
    .await;
    let config = test_auth_config("refresh-grace-secret", 600, 3600);

    let result = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        tenant.id,
        previous_token,
        false,
        None,
        None,
    )
    .await;

    assert!(matches!(
        result,
        Err(AuthLifecycleError::RefreshAlreadyRotated)
    ));
    let stored = sessions::Entity::find_by_id(session.id)
        .one(&db)
        .await
        .expect("read session")
        .expect("session remains present");
    assert!(stored.is_active());
    assert_eq!(stored.token_hash, hash_refresh_token(current_token));
    assert_eq!(
        stored.previous_token_hash,
        Some(hash_refresh_token(previous_token))
    );
}

#[tokio::test]
async fn refresh_reuse_after_grace_revokes_live_session_lineage() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Refresh reuse tenant", "refresh-reuse")
        .insert(&db)
        .await
        .expect("tenant");
    let user = users::ActiveModel::new(tenant.id, "refresh-reuse@example.com", "hash")
        .insert(&db)
        .await
        .expect("user");
    let previous_token = "refresh-token-after-grace";
    let current_token = "current-refresh-token-after-grace";
    let session = rotated_session_fixture(
        &db,
        &user,
        hash_refresh_token(previous_token),
        hash_refresh_token(current_token),
        Utc::now() - Duration::seconds(60),
    )
    .await;
    let config = test_auth_config("refresh-reuse-secret", 600, 3600);

    let result = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        tenant.id,
        previous_token,
        false,
        None,
        None,
    )
    .await;

    assert!(matches!(
        result,
        Err(AuthLifecycleError::InvalidRefreshToken)
    ));
    let stored = sessions::Entity::find_by_id(session.id)
        .one(&db)
        .await
        .expect("read session")
        .expect("session remains as revocation evidence");
    assert!(!stored.is_active());
    assert!(stored.revoked_at.is_some());
    assert!(stored.previous_token_hash.is_none());
    assert_eq!(stored.token_hash, hash_refresh_token(current_token));
    assert_eq!(stored.revoked_at, Some(stored.updated_at));
    assert_eq!(stored.last_used_at, session.last_used_at);
}

#[tokio::test]
async fn refresh_reuse_revocation_failure_is_propagated_without_false_success() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Refresh reuse failure tenant", "refresh-reuse-failure")
        .insert(&db)
        .await
        .expect("tenant");
    let user = users::ActiveModel::new(tenant.id, "refresh-reuse-failure@example.com", "hash")
        .insert(&db)
        .await
        .expect("user");
    let previous_token = "refresh-token-revocation-failure";
    let current_token = "current-refresh-token-revocation-failure";
    let session = rotated_session_fixture(
        &db,
        &user,
        hash_refresh_token(previous_token),
        hash_refresh_token(current_token),
        Utc::now() - Duration::seconds(60),
    )
    .await;

    let config = test_auth_config("refresh-reuse-failure-secret", 600, 3600);
    for trigger in [
        "CREATE TRIGGER fail_refresh_reuse_revocation BEFORE UPDATE ON sessions
         WHEN OLD.revoked_at IS NULL AND NEW.revoked_at IS NOT NULL
         BEGIN SELECT RAISE(ABORT, 'simulated refresh-reuse revocation failure'); END;",
        "CREATE TRIGGER fail_refresh_reuse_revocation BEFORE UPDATE ON sessions
         WHEN OLD.revoked_at IS NULL AND NEW.revoked_at IS NOT NULL
         BEGIN SELECT RAISE(IGNORE); END;",
        "CREATE TRIGGER fail_refresh_reuse_revocation AFTER UPDATE ON sessions
         WHEN OLD.revoked_at IS NULL AND NEW.revoked_at IS NOT NULL
         BEGIN UPDATE sessions SET user_agent = 'unexpected mutation'
               WHERE id = NEW.id; END;",
    ] {
        db.execute_unprepared(trigger).await.expect("install fault");
        let result = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            previous_token,
            false,
            None,
            None,
        )
        .await;
        assert!(matches!(result, Err(AuthLifecycleError::Internal(_))));
        db.execute_unprepared("DROP TRIGGER fail_refresh_reuse_revocation")
            .await
            .expect("remove fault");
        let stored = sessions::Entity::find_by_id(session.id)
            .one(&db)
            .await
            .expect("read session")
            .expect("session");
        assert_eq!(stored, session, "failed replay revocation must roll back");
    }
    let result = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        tenant.id,
        previous_token,
        false,
        None,
        None,
    )
    .await;
    assert!(matches!(
        result,
        Err(AuthLifecycleError::InvalidRefreshToken)
    ));
    let stored = sessions::Entity::find_by_id(session.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert!(stored.revoked_at.is_some());
    assert!(stored.previous_token_hash.is_none());
    assert_eq!(stored.token_hash, session.token_hash);
}

#[tokio::test]
async fn replay_of_an_older_generation_revokes_only_its_session() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("History tenant", "refresh-history")
        .insert(&db)
        .await
        .expect("tenant");
    let other = tenants::ActiveModel::new("Other tenant", "refresh-history-other")
        .insert(&db)
        .await
        .expect("other tenant");
    let user = users::ActiveModel::new(
        tenant.id,
        "history@example.com",
        &hash_password("Password123!").expect("hash"),
    )
    .insert(&db)
    .await
    .expect("user");
    let config = test_auth_config("refresh-history-secret", 600, 3600);
    let (_, first) = AuthLifecycleService::login_with_config(
        &ServerRuntimeContext::new(db.clone(), Default::default()),
        &config,
        tenant.id,
        &user.email,
        "Password123!",
        None,
        None,
        false,
    )
    .await
    .expect("login");
    let (_, second) = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        tenant.id,
        &first.refresh_token,
        false,
        None,
        None,
    )
    .await
    .expect("first rotation");
    let (_, third) = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        tenant.id,
        &second.refresh_token,
        false,
        None,
        None,
    )
    .await
    .expect("second rotation");

    let first_hash = hash_refresh_token(&first.refresh_token);
    let history = session_refresh_history::Entity::find_by_id(first_hash.clone())
        .one(&db)
        .await
        .expect("read history")
        .expect("first generation retained");
    let session_id = history.session_id;
    let mut aged: session_refresh_history::ActiveModel = history.into();
    aged.rotated_at = Set(Some((Utc::now() - Duration::seconds(60)).into()));
    age_history_fixture(&db, aged).await;

    let wrong_tenant = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        other.id,
        &first.refresh_token,
        false,
        None,
        None,
    )
    .await;
    assert!(matches!(
        wrong_tenant,
        Err(AuthLifecycleError::InvalidRefreshToken)
    ));
    let session = sessions::Entity::find_by_id(session_id)
        .one(&db)
        .await
        .expect("read session")
        .expect("session");
    assert!(session.is_active());
    assert_eq!(
        session.previous_token_hash,
        Some(hash_refresh_token(&second.refresh_token))
    );

    let replay = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        tenant.id,
        &first.refresh_token,
        false,
        None,
        None,
    )
    .await;
    assert!(matches!(
        replay,
        Err(AuthLifecycleError::InvalidRefreshToken)
    ));
    let session = sessions::Entity::find_by_id(session_id)
        .one(&db)
        .await
        .expect("read session")
        .expect("session");
    assert!(!session.is_active());
    assert_eq!(session.token_hash, hash_refresh_token(&third.refresh_token));

    sessions::Entity::delete_by_id(session_id)
        .exec(&db)
        .await
        .expect("purge session");
    assert!(
        session_refresh_history::Entity::find_by_id(first_hash)
            .one(&db)
            .await
            .expect("read history after purge")
            .is_none()
    );
}

#[tokio::test]
async fn future_refresh_rotation_evidence_does_not_revoke_lineage() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Future rotation tenant", "future-rotation")
        .insert(&db)
        .await
        .unwrap();
    let user = users::ActiveModel::new(tenant.id, "future-rotation@example.com", "hash")
        .insert(&db)
        .await
        .unwrap();
    let current = "a1".repeat(32);
    let previous = "b2".repeat(32);
    let future = Utc::now() + Duration::minutes(1);
    let session = rotated_session_fixture(
        &db,
        &user,
        hash_refresh_token(&previous),
        hash_refresh_token(&current),
        future,
    )
    .await;
    let config = test_auth_config("future-rotation-secret", 600, 3600);
    let result = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        tenant.id,
        &previous,
        false,
        None,
        Some(session.id),
    )
    .await;
    assert!(matches!(result, Err(AuthLifecycleError::Internal(_))));
    let persisted = sessions::Entity::find_by_id(session.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(persisted.token_hash, session.token_hash);
    assert_eq!(persisted.previous_token_hash, session.previous_token_hash);
    assert!(persisted.revoked_at.is_none());
}
