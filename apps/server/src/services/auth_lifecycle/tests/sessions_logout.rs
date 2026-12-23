use super::fixtures::{profile_authority, revocation_authority, rotated_session_fixture};
use super::{
    ActiveModelTrait, AuthLifecycleError, AuthLifecycleService, ColumnTrait, ConnectionTrait,
    Duration, EntityTrait, Migrator, PaginatorTrait, QueryFilter, Set, TransactionTrait,
    UserStatus, Utc, Uuid, hash_refresh_token, serial, sessions, setup_test_db_with_migrations,
    tenants, users,
};
use crate::services::event_bus::outbox_test_context;

#[tokio::test]
async fn malformed_refresh_credentials_cannot_confirm_expected_logout() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let ctx = outbox_test_context(db, Default::default());
    let oversized = "x".repeat(rustok_auth::MAX_PRESENTED_REFRESH_TOKEN_BYTES + 1);
    for token in ["", "a b", oversized.as_str()] {
        assert!(matches!(
            AuthLifecycleService::logout_by_refresh_token_runtime(
                &ctx,
                Uuid::new_v4(),
                token,
                None
            )
            .await,
            Err(AuthLifecycleError::InvalidRefreshToken)
        ));
        assert!(matches!(
            AuthLifecycleService::logout_by_refresh_token_runtime(
                &ctx,
                Uuid::new_v4(),
                token,
                Some(Uuid::new_v4())
            )
            .await,
            Err(AuthLifecycleError::SessionLineageMismatch)
        ));
    }
}

#[tokio::test]
async fn logout_can_find_previous_rotated_token_without_crossing_tenant() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Logout rotation", "logout-rotation")
        .insert(&db)
        .await
        .expect("tenant");
    let user = users::ActiveModel::new(tenant.id, "logout-rotation@example.com", "hash")
        .insert(&db)
        .await
        .expect("user");
    let old_hash = hash_refresh_token("previous-logout-cookie");
    let session = rotated_session_fixture(
        &db,
        &user,
        old_hash.clone(),
        hash_refresh_token("new-active-cookie"),
        Utc::now(),
    )
    .await;

    let tx = db.begin().await.expect("transaction");
    assert!(
        AuthLifecycleService::find_refresh_session_for_update_in_tx(&tx, tenant.id, &old_hash)
            .await
            .expect("current-token query")
            .is_none()
    );
    assert!(
        AuthLifecycleService::find_previous_refresh_session_for_update_in_tx(
            &tx,
            Uuid::new_v4(),
            &old_hash,
        )
        .await
        .expect("other-tenant query")
        .is_none()
    );
    let selected = AuthLifecycleService::find_previous_refresh_session_for_update_in_tx(
        &tx, tenant.id, &old_hash,
    )
    .await
    .expect("previous-token lookup")
    .expect("previous token must resolve the active lineage");
    assert_eq!(selected.id, session.id);
    assert!(selected.is_active());

    let mut active: sessions::ActiveModel = selected.into();
    active.revoked_at = Set(Some(Utc::now().into()));
    active.update(&tx).await.expect("revoke locked session");
    tx.commit().await.expect("commit");

    let stored = sessions::Entity::find_by_id(session.id)
        .one(&db)
        .await
        .expect("read")
        .expect("session");
    assert!(!stored.is_active());
}

// ── Phase 1.5: logout / list_sessions / revoke_session / revoke_all_other_sessions ──

#[tokio::test]
#[serial]
async fn logout_marks_session_revoked() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Logout Tenant", "logout-tenant")
        .insert(&db)
        .await
        .expect("create tenant");
    let user = users::ActiveModel::new(tenant.id, "logout@example.com", "hash")
        .insert(&db)
        .await
        .expect("create user");
    let now = Utc::now();
    let session = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "tok-logout".to_string(),
        now + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("create session");

    let ctx = outbox_test_context(db.clone(), Default::default());
    let authority = revocation_authority(&user, session.id);
    AuthLifecycleService::logout_runtime(&ctx, tenant.id, user.id, authority.clone())
        .await
        .expect("logout");
    let revoked = sessions::Entity::find_by_id(session.id)
        .one(&db)
        .await
        .expect("read revoked")
        .expect("session");
    assert_eq!(revoked.revoked_at, Some(revoked.updated_at));
    assert!(revoked.revoked_at.is_some());
    AuthLifecycleService::logout_runtime(&ctx, tenant.id, user.id, authority)
        .await
        .expect("repeated logout");
    assert_eq!(
        sessions::Entity::find_by_id(session.id)
            .one(&db)
            .await
            .expect("read repeat")
            .expect("session"),
        revoked,
    );
}

#[tokio::test]
#[serial]
async fn logout_rolls_back_if_event_write_changes_revoked_session() {
    use rustok_outbox::entity as sys_events;

    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Logout settlement", "logout-settlement")
        .insert(&db)
        .await
        .unwrap();
    let user = users::ActiveModel::new(tenant.id, "logout-settlement@example.com", "hash")
        .insert(&db)
        .await
        .unwrap();
    let token = "logout-settlement-token";
    let session = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        hash_refresh_token(token),
        Utc::now() + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .unwrap();
    let ctx = outbox_test_context(db.clone(), Default::default());
    let count_before = sys_events::Entity::find()
        .filter(sys_events::Column::TenantId.eq(tenant.id))
        .count(&db)
        .await
        .unwrap();

    db.execute_unprepared(&format!(
        "CREATE TRIGGER logout_settlement_fault AFTER INSERT ON sys_events
         BEGIN UPDATE sessions SET user_agent = 'unexpected mutation'
         WHERE token_hash = '{}'; END;",
        hash_refresh_token(token),
    ))
    .await
    .unwrap();

    // Both admitted ID logout and token logout share the event boundary.
    for by_token in [false, true] {
        let result = if by_token {
            AuthLifecycleService::logout_by_refresh_token_runtime(&ctx, tenant.id, token, None)
                .await
        } else {
            AuthLifecycleService::logout_db(&ctx, tenant.id, user.id, session.id).await
        };
        assert!(matches!(result, Err(AuthLifecycleError::Internal(_))));
        assert_eq!(
            sessions::Entity::find_by_id(session.id)
                .one(&db)
                .await
                .unwrap(),
            Some(session.clone()),
        );
        assert_eq!(
            sys_events::Entity::find()
                .filter(sys_events::Column::TenantId.eq(tenant.id))
                .count(&db)
                .await
                .unwrap(),
            count_before,
        );
    }
    db.execute_unprepared("DROP TRIGGER logout_settlement_fault")
        .await
        .unwrap();
    AuthLifecycleService::logout_by_refresh_token_runtime(&ctx, tenant.id, token, None)
        .await
        .expect("logout after fault remediation");
    let revoked = sessions::Entity::find_by_id(session.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert!(revoked.revoked_at.is_some());
    assert_eq!(revoked.user_agent, session.user_agent);
    assert_eq!(
        sys_events::Entity::find()
            .filter(sys_events::Column::TenantId.eq(tenant.id))
            .count(&db)
            .await
            .unwrap(),
        count_before + 1,
    );
}

#[tokio::test]
#[serial]
async fn logout_by_session_id_revokes_under_lock_and_is_idempotent() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Logout by session id", "logout-by-session-id")
        .insert(&db)
        .await
        .expect("tenant");
    let user = users::ActiveModel::new(tenant.id, "logout-by-id@example.com", "hash")
        .insert(&db)
        .await
        .expect("user");
    let session = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        hash_refresh_token("logout-by-id-refresh-token"),
        Utc::now() + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("session");

    AuthLifecycleService::logout_db(
        &outbox_test_context(db.clone(), Default::default()),
        tenant.id,
        user.id,
        session.id,
    )
    .await
    .expect("logout active session");

    let revoked = sessions::Entity::find_by_id(session.id)
        .one(&db)
        .await
        .expect("read revoked session")
        .expect("session remains as revocation evidence");
    let revoked_at = revoked.revoked_at.expect("session was revoked");
    assert_eq!(
        revoked.token_hash,
        hash_refresh_token("logout-by-id-refresh-token"),
        "logout must not overwrite the current token digest"
    );

    AuthLifecycleService::logout_db(
        &outbox_test_context(db.clone(), Default::default()),
        tenant.id,
        user.id,
        session.id,
    )
    .await
    .expect("repeated logout is idempotent");
    let after_repeat = sessions::Entity::find_by_id(session.id)
        .one(&db)
        .await
        .expect("read session after repeated logout")
        .expect("session remains present");
    assert_eq!(after_repeat.revoked_at, Some(revoked_at));
}

#[tokio::test]
async fn logout_binds_actor_and_remains_protective_after_admission() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Logout authority", "logout-authority")
        .insert(&db)
        .await
        .expect("tenant");
    let owner = users::ActiveModel::new(tenant.id, "logout-owner@example.com", "hash")
        .insert(&db)
        .await
        .expect("owner");
    let other = users::ActiveModel::new(tenant.id, "logout-other@example.com", "hash")
        .insert(&db)
        .await
        .expect("other user");
    let session = sessions::ActiveModel::new(
        tenant.id,
        owner.id,
        hash_refresh_token("logout-authority-token"),
        Utc::now() - Duration::minutes(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("expired session");
    let ctx = outbox_test_context(db.clone(), Default::default());

    let wrong_actor = AuthLifecycleService::logout_runtime(
        &ctx,
        tenant.id,
        other.id,
        revocation_authority(&other, session.id),
    )
    .await;
    assert!(matches!(
        wrong_actor,
        Err(AuthLifecycleError::InvalidCredentials)
    ));
    let internal = AuthLifecycleService::logout_runtime(
        &ctx,
        tenant.id,
        owner.id,
        rustok_auth::CredentialAuthority::TrustedInternal,
    )
    .await;
    assert!(matches!(
        internal,
        Err(AuthLifecycleError::InvalidCredentials)
    ));
    let unchanged = sessions::Entity::find_by_id(session.id)
        .one(&db)
        .await
        .expect("read session")
        .expect("session");
    assert_eq!(unchanged, session);

    let mut inactive: tenants::ActiveModel = tenant.clone().into();
    inactive.is_active = Set(false);
    inactive.update(&db).await.expect("disable tenant");
    let mut inactive_owner: users::ActiveModel = owner.clone().into();
    inactive_owner.status = Set(UserStatus::Inactive);
    inactive_owner.update(&db).await.expect("disable owner");
    // Simulate time passing and account state changing after admission.
    let admitted = rustok_auth::CredentialAuthority::DirectSession {
        session_id: session.id,
        expires_at: Utc::now() - Duration::seconds(1),
        recovery_revision: owner.recovery_revision,
    };
    AuthLifecycleService::logout_runtime(&ctx, tenant.id, owner.id, admitted.clone())
        .await
        .expect("protective logout");
    let revoked = sessions::Entity::find_by_id(session.id)
        .one(&db)
        .await
        .expect("read revoked")
        .expect("session");
    assert!(revoked.revoked_at.is_some());
    assert_eq!(revoked.revoked_at, Some(revoked.updated_at));
    AuthLifecycleService::logout_runtime(&ctx, tenant.id, owner.id, admitted)
        .await
        .expect("idempotent logout");
    assert_eq!(
        sessions::Entity::find_by_id(session.id)
            .one(&db)
            .await
            .expect("read repeat")
            .expect("session"),
        revoked,
    );
}

#[tokio::test]
#[serial]
async fn logout_with_previous_cookie_revokes_the_rotated_active_session() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Lost refresh response", "lost-refresh-response")
        .insert(&db)
        .await
        .expect("tenant");
    let user = users::ActiveModel::new(tenant.id, "lost-response@example.com", "hash")
        .insert(&db)
        .await
        .expect("user");

    let old_cookie = "cookie-before-rotation";
    let session = rotated_session_fixture(
        &db,
        &user,
        hash_refresh_token(old_cookie),
        hash_refresh_token("new-cookie-not-yet-received"),
        Utc::now(),
    )
    .await;

    let runtime = outbox_test_context(db.clone(), crate::common::RustokSettings::default());
    AuthLifecycleService::logout_by_refresh_token_runtime(&runtime, tenant.id, old_cookie, None)
        .await
        .expect("previous cookie still revokes the current session");

    let stored = sessions::Entity::find_by_id(session.id)
        .one(&db)
        .await
        .expect("read session")
        .expect("session exists");
    assert!(stored.revoked_at.is_some());

    assert!(matches!(
        AuthLifecycleService::logout_by_refresh_token_runtime(
            &runtime, tenant.id, old_cookie, None
        )
        .await,
        Err(AuthLifecycleError::InvalidRefreshToken)
    ));
}

#[tokio::test]
#[serial]
async fn token_only_logout_revalidates_preflight_digest_after_concurrent_rotation() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Logout race", "logout-race")
        .insert(&db)
        .await
        .expect("tenant");
    let user = users::ActiveModel::new(tenant.id, "logout-race@example.com", "hash")
        .insert(&db)
        .await
        .expect("user");
    let original = "logout-race-original";
    let original_hash = hash_refresh_token(original);
    let at = Utc::now() - Duration::seconds(5);
    let observed = rotated_session_fixture(
        &db,
        &user,
        original_hash.clone(),
        hash_refresh_token("logout-race-successor"),
        at,
    )
    .await;

    // Interleave a committed rotation between routing and locking.
    let mut next: sessions::ActiveModel = observed.clone().into();
    let rotated_at = at + Duration::seconds(1);
    next.token_hash = Set(hash_refresh_token("logout-race-latest"));
    next.previous_token_hash = Set(Some(observed.token_hash.clone()));
    next.previous_token_revoked_at = Set(Some(rotated_at.into()));
    next.last_used_at = Set(Some(rotated_at.into()));
    next.updated_at = Set(rotated_at.into());
    let latest = next.update(&db).await.expect("concurrent rotation");

    let ctx = outbox_test_context(db.clone(), Default::default());
    assert!(matches!(
        AuthLifecycleService::logout_by_refresh_token_runtime(&ctx, tenant.id, original, None,)
            .await,
        Err(AuthLifecycleError::InvalidRefreshToken)
    ));
    assert_eq!(
        sessions::Entity::find_by_id(latest.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap(),
        latest,
    );
    AuthLifecycleService::logout_observed_session(&ctx, tenant.id, &original_hash, None, observed)
        .await
        .expect("in-flight logout follows exact lineage");
    let revoked = sessions::Entity::find_by_id(latest.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert!(revoked.revoked_at.is_some());
    assert_eq!(revoked.token_hash, latest.token_hash);
    assert_eq!(revoked.previous_token_hash, latest.previous_token_hash);
}

#[tokio::test]
#[serial]
async fn logout_by_refresh_token_revokes_expired_unrevoked_sessions() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Expired Logout Tenant", "expired-logout-tenant")
        .insert(&db)
        .await
        .expect("tenant");
    let user = users::ActiveModel::new(tenant.id, "expired-logout@example.com", "hash")
        .insert(&db)
        .await
        .expect("user");
    let now = Utc::now();

    let sliding_token = "expired-sliding-refresh-token";
    let sliding = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        hash_refresh_token(sliding_token),
        now - Duration::minutes(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("expired sliding session");

    let absolute_token = "expired-absolute-refresh-token";
    let mut absolute_model = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        hash_refresh_token(absolute_token),
        now + Duration::hours(1),
        None,
        None,
    );
    absolute_model.absolute_expires_at = Set(Some((now - Duration::minutes(1)).into()));
    let absolute = absolute_model
        .insert(&db)
        .await
        .expect("absolute-expired session");

    let runtime = outbox_test_context(db.clone(), crate::common::RustokSettings::default());
    AuthLifecycleService::logout_by_refresh_token_runtime(&runtime, tenant.id, sliding_token, None)
        .await
        .expect("expired sliding session remains revocable");

    AuthLifecycleService::logout_by_refresh_token_runtime(
        &runtime,
        tenant.id,
        absolute_token,
        Some(absolute.id),
    )
    .await
    .expect("expired absolute session remains revocable");

    for session_id in [sliding.id, absolute.id] {
        let stored = sessions::Entity::find_by_id(session_id)
            .one(&db)
            .await
            .expect("read session")
            .expect("session");
        assert!(
            stored.revoked_at.is_some(),
            "expired session must be revoked"
        );
    }
}

#[tokio::test]
#[serial]
async fn logout_by_refresh_token_is_tenant_scoped_and_single_transaction() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant_a = tenants::ActiveModel::new("Logout Token Tenant A", "logout-token-a")
        .insert(&db)
        .await
        .expect("create tenant A");
    let tenant_b = tenants::ActiveModel::new("Logout Token Tenant B", "logout-token-b")
        .insert(&db)
        .await
        .expect("create tenant B");

    let user_a = users::ActiveModel::new(tenant_a.id, "logout-token-a@example.com", "hash")
        .insert(&db)
        .await
        .expect("create user A");
    let user_b = users::ActiveModel::new(tenant_b.id, "logout-token-b@example.com", "hash")
        .insert(&db)
        .await
        .expect("create user B");

    let refresh_token = "logout-refresh-token";
    let token_hash = hash_refresh_token(refresh_token);
    let now = Utc::now();

    let session_a = sessions::ActiveModel::new(
        tenant_a.id,
        user_a.id,
        token_hash.clone(),
        now + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("create tenant A session");
    // Permanent digest witnesses are global, not tenant-local.
    assert!(
        sessions::ActiveModel::new(
            tenant_b.id,
            user_b.id,
            token_hash,
            now + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .is_err()
    );
    let session_b = sessions::ActiveModel::new(
        tenant_b.id,
        user_b.id,
        hash_refresh_token("logout-refresh-token-b"),
        now + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("create tenant B session");

    db.execute_unprepared("CREATE TABLE logout_fence_probe (seen INTEGER NOT NULL)")
        .await
        .expect("create probe");
    db.execute_unprepared(
        "CREATE TRIGGER record_logout_user_fence AFTER UPDATE ON users
         BEGIN INSERT INTO logout_fence_probe VALUES (1); END;",
    )
    .await
    .expect("record user fence");
    db.execute_unprepared(
        "CREATE TRIGGER require_logout_user_fence BEFORE UPDATE ON sessions
         WHEN NOT EXISTS (SELECT 1 FROM logout_fence_probe)
         BEGIN SELECT RAISE(ABORT, 'session locked before user'); END;",
    )
    .await
    .expect("require user fence");

    let runtime = outbox_test_context(db.clone(), crate::common::RustokSettings::default());

    AuthLifecycleService::logout_by_refresh_token_runtime(
        &runtime,
        tenant_a.id,
        refresh_token,
        None,
    )
    .await
    .expect("tenant A logout should succeed");
    assert!(matches!(
        AuthLifecycleService::logout_by_refresh_token_runtime(
            &runtime,
            tenant_b.id,
            refresh_token,
            None,
        )
        .await,
        Err(AuthLifecycleError::InvalidRefreshToken)
    ));

    let session_a = sessions::Entity::find_by_id(session_a.id)
        .one(&db)
        .await
        .expect("read tenant A session")
        .expect("tenant A session should exist");
    let session_b = sessions::Entity::find_by_id(session_b.id)
        .one(&db)
        .await
        .expect("read tenant B session")
        .expect("tenant B session should exist");

    assert!(session_a.revoked_at.is_some());
    assert!(session_b.revoked_at.is_none());

    assert!(matches!(
        AuthLifecycleService::logout_by_refresh_token_runtime(
            &runtime,
            tenant_a.id,
            refresh_token,
            None,
        )
        .await,
        Err(AuthLifecycleError::InvalidRefreshToken)
    ));
}

#[tokio::test]
#[serial]
async fn list_sessions_returns_only_active_non_expired() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("List Sessions Tenant", "list-sessions-tenant")
        .insert(&db)
        .await
        .expect("create tenant");
    let user = users::ActiveModel::new(tenant.id, "sessions@example.com", "hash")
        .insert(&db)
        .await
        .expect("create user");
    let now = Utc::now();

    // Active session (future expiry, not revoked)
    let active = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "tok-active".to_string(),
        now + Duration::hours(2),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("create active session");

    // Expired session (past expiry)
    sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "tok-expired".to_string(),
        now - Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("create expired session");

    // Revoked session
    let revoked_session = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "tok-revoked".to_string(),
        now + Duration::hours(3),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("create to-be-revoked session");
    sessions::Entity::update_many()
        .col_expr(
            sessions::Column::RevokedAt,
            sea_orm::sea_query::Expr::value(now),
        )
        .filter(sessions::Column::Id.eq(revoked_session.id))
        .exec(&db)
        .await
        .expect("revoke session");

    // An explicitly expired absolute lineage must not appear as active,
    // even if its sliding expiry is still in the future.
    let mut expired_absolute = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "tok-expired-absolute".to_string(),
        now + Duration::hours(2),
        None,
        None,
    );
    expired_absolute.absolute_expires_at = Set(Some((now - Duration::days(1)).into()));
    expired_absolute
        .insert(&db)
        .await
        .expect("create absolute-expired session");

    // Future-created rows are not active, even when their sliding and
    // persisted absolute deadlines are both in the future.
    let future_created_at = now + Duration::minutes(1);
    let mut future_created = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "tok-future-created".to_string(),
        now + Duration::hours(2),
        None,
        None,
    );
    future_created.created_at = Set(future_created_at.into());
    future_created.updated_at = Set(future_created_at.into());
    future_created
        .insert(&db)
        .await
        .expect("create future-dated session");

    // Pre-migration rows had no absolute deadline column; they still
    // expire 90 days after their original creation.
    let created_at = now - Duration::days(sessions::SESSION_ABSOLUTE_LIFETIME_DAYS + 1);
    let mut expired_legacy = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "tok-expired-legacy".to_string(),
        now + Duration::hours(2),
        None,
        None,
    );
    expired_legacy.absolute_expires_at = Set(None);
    expired_legacy.created_at = Set(created_at.into());
    expired_legacy.updated_at = Set(created_at.into());
    expired_legacy
        .insert(&db)
        .await
        .expect("create legacy expired session");

    // The test must exercise the actual service, not duplicate its SQL
    // filters: otherwise newly introduced validity fences go untested.
    let rows = AuthLifecycleService::list_sessions_db(&db, tenant.id, user.id, 50)
        .await
        .expect("list sessions");

    assert_eq!(rows.len(), 1, "only the active session should be returned");
    assert_eq!(rows[0].id, active.id);
}

#[tokio::test]
#[serial]
async fn sqlite_session_reads_compare_offset_instants_before_limiting() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Offset sessions", "offset-sessions")
        .insert(&db)
        .await
        .expect("tenant");
    let user = users::ActiveModel::new(tenant.id, "offset@example.com", "hash")
        .insert(&db)
        .await
        .expect("user");
    let now = Utc::now();
    let east = chrono::FixedOffset::east_opt(14 * 3600).unwrap();
    let west = chrono::FixedOffset::west_opt(12 * 3600).unwrap();
    let mut ids = Vec::new();

    for (digest, birth, expiry, offset) in [
        (
            "offset-older",
            now - Duration::hours(2),
            now + Duration::hours(2),
            east,
        ),
        (
            "offset-newer",
            now - Duration::hours(1),
            now + Duration::hours(2),
            west,
        ),
        (
            "offset-expired",
            now - Duration::minutes(30),
            now - Duration::minutes(10),
            east,
        ),
        (
            "offset-future",
            now + Duration::hours(1),
            now + Duration::hours(2),
            west,
        ),
    ] {
        let mut session = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            hash_refresh_token(digest),
            expiry,
            None,
            None,
        );
        session.created_at = Set(birth.with_timezone(&offset));
        session.updated_at = Set(birth.with_timezone(&offset));
        session.expires_at = Set(expiry.with_timezone(&offset));
        session.absolute_expires_at = Set(Some(
            (birth + Duration::days(sessions::SESSION_ABSOLUTE_LIFETIME_DAYS))
                .with_timezone(&offset),
        ));
        ids.push(session.insert(&db).await.expect("session").id);
    }

    let rows = AuthLifecycleService::list_sessions_db(&db, tenant.id, user.id, 1)
        .await
        .expect("active sessions");
    assert_eq!(
        rows.iter().map(|row| row.id).collect::<Vec<_>>(),
        vec![ids[1]]
    );
    let rows = AuthLifecycleService::list_sessions_db(&db, tenant.id, user.id, 100)
        .await
        .expect("active sessions");
    assert_eq!(
        rows.iter().map(|row| row.id).collect::<Vec<_>>(),
        vec![ids[1], ids[0]]
    );

    let ctx = outbox_test_context(db.clone(), Default::default());
    let authority = rustok_auth::CredentialAuthority::DirectSession {
        session_id: ids[1],
        expires_at: now + Duration::minutes(5),
        recovery_revision: user.recovery_revision,
    };
    let history =
        AuthLifecycleService::login_history_runtime(&ctx, tenant.id, user.id, authority, 4)
            .await
            .expect("retained history");
    assert_eq!(
        history.iter().map(|row| row.id).collect::<Vec<_>>(),
        vec![ids[3], ids[2], ids[1], ids[0]],
    );
}

#[tokio::test]
#[serial]
async fn self_service_session_reads_reject_stale_or_revoked_authority() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Session view", "session-view")
        .insert(&db)
        .await
        .unwrap();
    let user = users::ActiveModel::new(tenant.id, "session-view@example.test", "hash")
        .insert(&db)
        .await
        .unwrap();
    let ctx = outbox_test_context(db.clone(), Default::default());
    let authority = profile_authority(&db, &user).await;
    let rustok_auth::CredentialAuthority::DirectSession {
        session_id,
        expires_at,
        recovery_revision,
    } = authority.clone()
    else {
        panic!("direct session fixture");
    };
    let rows = AuthLifecycleService::list_sessions_runtime(
        &ctx,
        tenant.id,
        user.id,
        authority.clone(),
        50,
        None,
    )
    .await
    .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, session_id);
    for evidence in [
        rustok_auth::CredentialAuthority::TrustedInternal,
        rustok_auth::CredentialAuthority::DirectSession {
            session_id,
            expires_at,
            recovery_revision: recovery_revision + 1,
        },
        rustok_auth::CredentialAuthority::DirectSession {
            session_id,
            expires_at: Utc::now() - Duration::seconds(1),
            recovery_revision,
        },
    ] {
        let rows =
            AuthLifecycleService::login_history_runtime(&ctx, tenant.id, user.id, evidence, 50)
                .await;
        assert!(matches!(
            rows,
            Err(AuthLifecycleError::InvalidCredentials | AuthLifecycleError::SessionExpired)
        ));
    }

    let mut active: sessions::ActiveModel = rows.into_iter().next().unwrap().into();
    active.revoked_at = Set(Some(Utc::now().into()));
    active.update(&db).await.unwrap();
    let list = AuthLifecycleService::list_sessions_runtime(
        &ctx,
        tenant.id,
        user.id,
        authority.clone(),
        50,
        None,
    )
    .await;
    let history =
        AuthLifecycleService::login_history_runtime(&ctx, tenant.id, user.id, authority, 50).await;
    assert!(matches!(list, Err(AuthLifecycleError::SessionExpired)));
    assert!(matches!(history, Err(AuthLifecycleError::SessionExpired)));
}

#[tokio::test]
#[serial]
async fn active_session_limit_reserves_the_first_slot_for_the_proving_session() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Pinned Session", "pinned-session")
        .insert(&db)
        .await
        .unwrap();
    let user = users::ActiveModel::new(tenant.id, "pinned-session@example.test", "hash")
        .insert(&db)
        .await
        .unwrap();
    let now = Utc::now();
    let proving = sessions::ActiveModel {
        created_at: Set((now - Duration::minutes(10)).into()),
        ..sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "proving-hash".to_string(),
            now + Duration::hours(1),
            None,
            None,
        )
    }
    .insert(&db)
    .await
    .unwrap();
    let recent = sessions::ActiveModel {
        id: Set(uuid::Uuid::from_u128(2)),
        created_at: Set((now - Duration::minutes(1)).into()),
        ..sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "recent-hash".to_string(),
            now + Duration::hours(1),
            None,
            None,
        )
    }
    .insert(&db)
    .await
    .unwrap();
    let newest = sessions::ActiveModel {
        id: Set(uuid::Uuid::from_u128(3)),
        created_at: Set((now - Duration::minutes(1)).into()),
        ..sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "newest-hash".to_string(),
            now + Duration::hours(1),
            None,
            None,
        )
    }
    .insert(&db)
    .await
    .unwrap();
    let ctx = outbox_test_context(db, Default::default());
    let authority = rustok_auth::CredentialAuthority::DirectSession {
        session_id: proving.id,
        expires_at: now + Duration::minutes(5),
        recovery_revision: user.recovery_revision,
    };
    for (limit, expected) in [
        (1, vec![proving.id]),
        (2, vec![proving.id, newest.id]),
        (3, vec![proving.id, newest.id, recent.id]),
    ] {
        let rows = AuthLifecycleService::list_sessions_runtime(
            &ctx,
            tenant.id,
            user.id,
            authority.clone(),
            limit,
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            rows.into_iter().map(|row| row.id).collect::<Vec<_>>(),
            expected
        );
    }
    let mut retired: sessions::ActiveModel = newest.clone().into();
    retired.revoked_at = Set(Some(Utc::now().into()));
    retired.update(ctx.db()).await.unwrap();
    let remaining = AuthLifecycleService::list_sessions_runtime(
        &ctx,
        tenant.id,
        user.id,
        authority.clone(),
        2,
        Some(newest.id),
    )
    .await
    .unwrap();
    assert_eq!(
        remaining.into_iter().map(|row| row.id).collect::<Vec<_>>(),
        vec![proving.id, recent.id],
    );
    let last = AuthLifecycleService::list_sessions_runtime(
        &ctx,
        tenant.id,
        user.id,
        authority.clone(),
        2,
        Some(recent.id),
    )
    .await
    .unwrap();
    assert_eq!(
        last.into_iter().map(|row| row.id).collect::<Vec<_>>(),
        vec![proving.id]
    );
    for invalid_cursor in [proving.id, uuid::Uuid::nil(), uuid::Uuid::new_v4()] {
        assert!(matches!(
            AuthLifecycleService::list_sessions_runtime(
                &ctx,
                tenant.id,
                user.id,
                authority.clone(),
                2,
                Some(invalid_cursor),
            )
            .await,
            Err(AuthLifecycleError::Validation(_))
        ));
    }
    let history =
        AuthLifecycleService::login_history_runtime(&ctx, tenant.id, user.id, authority, 1)
            .await
            .unwrap();
    assert_eq!(history[0].id, newest.id);
}

#[tokio::test]
#[serial]
async fn list_sessions_enforces_limit() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Limit Tenant", "list-sessions-limit-tenant")
        .insert(&db)
        .await
        .expect("create tenant");
    let user = users::ActiveModel::new(tenant.id, "limit@example.com", "hash")
        .insert(&db)
        .await
        .expect("create user");
    let now = Utc::now();

    for i in 0..5u32 {
        sessions::ActiveModel::new(
            tenant.id,
            user.id,
            format!("tok-{i}"),
            now + Duration::hours(i as i64 + 1),
            None,
            None,
        )
        .insert(&db)
        .await
        .unwrap_or_else(|_| panic!("create session {i}"));
    }

    let rows = AuthLifecycleService::list_sessions_db(&db, tenant.id, user.id, 3)
        .await
        .expect("list sessions with limit");

    assert_eq!(rows.len(), 3, "limit=3 should return at most 3 rows");
}
