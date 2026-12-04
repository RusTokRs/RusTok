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
async fn session_revocation_requires_live_admitted_authority_but_not_active_tenant() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Revocation authority", "revocation-authority")
        .insert(&db)
        .await
        .expect("tenant");
    let user = users::ActiveModel::new(tenant.id, "revocation@example.com", "hash")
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
        hash_refresh_token("revocation-other"),
        Utc::now() + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("other session");
    let ctx = ServerRuntimeContext::new(db.clone(), Default::default());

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
        let single = AuthLifecycleService::revoke_session_runtime(
            &ctx,
            tenant.id,
            user.id,
            evidence.clone(),
            other.id,
        )
        .await;
        let bulk = AuthLifecycleService::revoke_all_other_sessions_runtime(
            &ctx, tenant.id, user.id, evidence,
        )
        .await;
        assert!(matches!(
            single,
            Err(AuthLifecycleError::InvalidCredentials | AuthLifecycleError::SessionExpired)
        ));
        assert!(matches!(
            bulk,
            Err(AuthLifecycleError::InvalidCredentials | AuthLifecycleError::SessionExpired)
        ));
    }
    let unchanged = sessions::Entity::find_by_id(other.id)
        .one(&db)
        .await
        .expect("read other session")
        .expect("other session");
    assert_eq!(unchanged, other);

    let mut inactive: tenants::ActiveModel = tenant.clone().into();
    inactive.is_active = Set(false);
    inactive.update(&db).await.expect("deactivate tenant");
    assert_eq!(
        AuthLifecycleService::revoke_all_other_sessions_runtime(
            &ctx,
            tenant.id,
            user.id,
            authority.clone(),
        )
        .await
        .expect("protective revocation after tenant deactivation"),
        1
    );
    assert!(
        AuthLifecycleService::revoke_session_runtime(
            &ctx,
            tenant.id,
            user.id,
            authority.clone(),
            session_id,
        )
        .await
        .expect("explicit self-revocation")
    );
    let second = AuthLifecycleService::revoke_all_other_sessions_runtime(
        &ctx, tenant.id, user.id, authority,
    )
    .await;
    assert!(matches!(second, Err(AuthLifecycleError::SessionExpired)));
    let persisted = sessions::Entity::find_by_id(session_id)
        .one(&db)
        .await
        .expect("read proving session")
        .expect("session");
    assert!(persisted.revoked_at.is_some());
}

#[tokio::test]
#[serial]
async fn revoke_session_returns_true_when_found_and_false_when_not() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Revoke Session Tenant", "revoke-session-tenant")
        .insert(&db)
        .await
        .expect("create tenant");
    let user = users::ActiveModel::new(tenant.id, "revoke@example.com", "hash")
        .insert(&db)
        .await
        .expect("create user");
    let now = Utc::now();
    let session = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "tok-revoke".to_string(),
        now + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("create session");

    let authority = profile_authority(&db, &user).await;
    let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
    assert!(
        AuthLifecycleService::revoke_session_runtime(
            &ctx,
            tenant.id,
            user.id,
            authority.clone(),
            session.id,
        )
        .await
        .expect("first revocation")
    );
    let revoked = sessions::Entity::find_by_id(session.id)
        .one(&db)
        .await
        .expect("read session")
        .expect("session");
    assert_eq!(revoked.revoked_at, Some(revoked.updated_at));
    assert!(
        !AuthLifecycleService::revoke_session_runtime(
            &ctx, tenant.id, user.id, authority, session.id,
        )
        .await
        .expect("repeat revocation")
    );
    assert_eq!(
        sessions::Entity::find_by_id(session.id)
            .one(&db)
            .await
            .expect("read repeated revocation")
            .expect("session"),
        revoked,
    );
}

#[tokio::test]
#[serial]
async fn revoke_session_rejects_suppressed_or_changed_settlement() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Revocation settlement", "revoke-settlement")
        .insert(&db)
        .await
        .expect("tenant");
    let user = users::ActiveModel::new(tenant.id, "revoke-settlement@example.com", "hash")
        .insert(&db)
        .await
        .expect("user");
    let target = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "revoke-settlement-token".to_string(),
        Utc::now() + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("target");
    let authority = profile_authority(&db, &user).await;
    let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
    for trigger in [
        "CREATE TRIGGER revoke_settlement_fault BEFORE UPDATE ON sessions
         WHEN OLD.token_hash = 'revoke-settlement-token'
           AND OLD.revoked_at IS NULL AND NEW.revoked_at IS NOT NULL
         BEGIN SELECT RAISE(IGNORE); END;",
        "CREATE TRIGGER revoke_settlement_fault AFTER UPDATE ON sessions
         WHEN OLD.token_hash = 'revoke-settlement-token'
           AND OLD.revoked_at IS NULL AND NEW.revoked_at IS NOT NULL
         BEGIN UPDATE sessions SET user_agent = 'unexpected mutation'
               WHERE id = NEW.id; END;",
    ] {
        db.execute_unprepared(trigger).await.expect("inject fault");
        let result = AuthLifecycleService::revoke_session_runtime(
            &ctx,
            tenant.id,
            user.id,
            authority.clone(),
            target.id,
        )
        .await;
        assert!(matches!(result, Err(AuthLifecycleError::Internal(_))));
        db.execute_unprepared("DROP TRIGGER revoke_settlement_fault")
            .await
            .expect("remove fault");
        assert_eq!(
            sessions::Entity::find_by_id(target.id)
                .one(&db)
                .await
                .unwrap(),
            Some(target.clone()),
            "failed settlement must roll back the exact target"
        );
    }
    assert!(
        AuthLifecycleService::revoke_session_runtime(
            &ctx,
            tenant.id,
            user.id,
            authority.clone(),
            target.id,
        )
        .await
        .expect("retry after fault remediation")
    );
    assert!(
        !AuthLifecycleService::revoke_session_runtime(
            &ctx, tenant.id, user.id, authority, target.id,
        )
        .await
        .expect("already revoked")
    );
}

#[tokio::test]
#[serial]
async fn revoke_session_cross_user_ownership_check() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Xuser Tenant", "revoke-xuser-tenant")
        .insert(&db)
        .await
        .expect("create tenant");
    let owner = users::ActiveModel::new(tenant.id, "owner@example.com", "hash")
        .insert(&db)
        .await
        .expect("create owner");
    let attacker = users::ActiveModel::new(tenant.id, "attacker@example.com", "hash2")
        .insert(&db)
        .await
        .expect("create attacker");
    let now = Utc::now();
    let session = sessions::ActiveModel::new(
        tenant.id,
        owner.id,
        "tok-owner".to_string(),
        now + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("create session");

    let authority = profile_authority(&db, &attacker).await;
    let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
    assert!(
        !AuthLifecycleService::revoke_session_runtime(
            &ctx,
            tenant.id,
            attacker.id,
            authority,
            session.id,
        )
        .await
        .expect("cross-user revoke attempt")
    );

    // Owner's session should still be active
    let still_active = sessions::Entity::find()
        .filter(sessions::Column::Id.eq(session.id))
        .filter(sessions::Column::RevokedAt.is_null())
        .one(&db)
        .await
        .expect("query session");
    assert!(
        still_active.is_some(),
        "session should remain active after failed cross-user revocation"
    );
}

#[tokio::test]
#[serial]
async fn revoke_all_other_sessions_preserves_current_session() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Revoke All Tenant", "revoke-all-sessions-tenant")
        .insert(&db)
        .await
        .expect("create tenant");
    let user = users::ActiveModel::new(tenant.id, "revoke-all@example.com", "hash")
        .insert(&db)
        .await
        .expect("create user");
    let now = Utc::now();

    let current = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "tok-current".to_string(),
        now + Duration::hours(3),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("create current session");

    let other1 = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "tok-other-1".to_string(),
        now + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("create other session 1");

    sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "tok-other-2".to_string(),
        now + Duration::hours(2),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("create other session 2");

    let revoked = AuthLifecycleService::revoke_admitted_sessions_db(
        &db,
        tenant.id,
        user.id,
        revocation_authority(&user, current.id),
        None,
    )
    .await
    .expect("revoke all other sessions through service");
    assert_eq!(revoked, 2, "both other sessions should be revoked");

    // Current session must still be active
    let still_active = sessions::Entity::find()
        .filter(sessions::Column::Id.eq(current.id))
        .filter(sessions::Column::RevokedAt.is_null())
        .one(&db)
        .await
        .expect("query current session");
    assert!(
        still_active.is_some(),
        "current session must survive revoke_all_other_sessions"
    );

    // other1 must be revoked
    let revoked = sessions::Entity::find()
        .filter(sessions::Column::Id.eq(other1.id))
        .filter(sessions::Column::RevokedAt.is_not_null())
        .one(&db)
        .await
        .expect("query revoked session");
    assert!(revoked.is_some(), "other sessions must be revoked");
}

#[tokio::test]
#[serial]
async fn revoke_all_other_sessions_isolates_across_tenants() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant_a = tenants::ActiveModel::new("Tenant A Sessions", "revoke-all-tenant-a")
        .insert(&db)
        .await
        .expect("create tenant A");
    let tenant_b = tenants::ActiveModel::new("Tenant B Sessions", "revoke-all-tenant-b")
        .insert(&db)
        .await
        .expect("create tenant B");
    let user_a = users::ActiveModel::new(tenant_a.id, "usera@example.com", "hash")
        .insert(&db)
        .await
        .expect("create user A");
    let user_b = users::ActiveModel::new(tenant_b.id, "userb@example.com", "hash")
        .insert(&db)
        .await
        .expect("create user B");
    let now = Utc::now();

    let session_a = sessions::ActiveModel::new(
        tenant_a.id,
        user_a.id,
        "tok-a".to_string(),
        now + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("create session A");

    let session_b = sessions::ActiveModel::new(
        tenant_b.id,
        user_b.id,
        "tok-b".to_string(),
        now + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("create session B");

    // Exercise the tenant-scoped service rather than duplicating its SQL.
    let revoked = AuthLifecycleService::revoke_user_sessions_db(&db, tenant_a.id, user_a.id)
        .await
        .expect("revoke tenant A sessions through service");
    assert_eq!(revoked, 1);

    let a_revoked = sessions::Entity::find_by_id(session_a.id)
        .one(&db)
        .await
        .expect("query session A")
        .expect("session A");
    assert!(a_revoked.revoked_at.is_some());

    // session_b must still be active
    let b_still_active = sessions::Entity::find()
        .filter(sessions::Column::Id.eq(session_b.id))
        .filter(sessions::Column::RevokedAt.is_null())
        .one(&db)
        .await
        .expect("query session B");
    assert!(
        b_still_active.is_some(),
        "tenant B session must not be affected"
    );

    // session_a should be revoked
    let a_revoked = sessions::Entity::find()
        .filter(sessions::Column::Id.eq(session_a.id))
        .filter(sessions::Column::RevokedAt.is_not_null())
        .one(&db)
        .await
        .expect("query session A");
    assert!(a_revoked.is_some(), "tenant A session should be revoked");
}
