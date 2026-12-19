use super::super::REFRESH_REUSE_GRACE_SECONDS;
use super::fixtures::{age_history_fixture, test_auth_config};
use super::{
    ActiveModelTrait, AuthLifecycleError, AuthLifecycleService, ColumnTrait, ConnectionTrait,
    Duration, EntityTrait, Error, Migrator, PaginatorTrait, ProvingSessionUse, QueryFilter, Set,
    TransactionTrait, UserStatus, Utc, Uuid, hash_password, hash_refresh_token,
    session_refresh_history, sessions, setup_test_db_with_migrations, tenants, users,
};
use crate::auth::decode_access_token;
use crate::services::event_bus::outbox_test_context;

#[test]
fn refresh_recovery_rechecks_the_exclusive_window_at_completion() {
    let rotated_at = Utc::now();
    let evidence = Some(rotated_at.fixed_offset());
    let cutoff = rotated_at + Duration::seconds(REFRESH_REUSE_GRACE_SECONDS);

    for now in [rotated_at, cutoff - Duration::nanoseconds(1)] {
        assert!(AuthLifecycleService::ensure_refresh_recovery_within_grace(evidence, now).is_ok());
    }
    for now in [
        rotated_at - Duration::nanoseconds(1),
        cutoff,
        cutoff + Duration::seconds(1),
    ] {
        assert!(matches!(
            AuthLifecycleService::ensure_refresh_recovery_within_grace(evidence, now),
            Err(AuthLifecycleError::RefreshAlreadyRotated)
        ));
    }
    // A new operation has no recovery window to enforce.
    assert!(AuthLifecycleService::ensure_refresh_recovery_within_grace(None, cutoff).is_ok());
}

#[tokio::test]
async fn refresh_retry_proof_recovers_both_cookie_outcomes_without_rotating_again() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Retry tenant", "refresh-retry")
        .insert(&db)
        .await
        .expect("tenant");
    let user = users::ActiveModel::new(
        tenant.id,
        "retry@example.com",
        &hash_password("Password123!").expect("hash"),
    )
    .insert(&db)
    .await
    .expect("user");
    let config = test_auth_config("refresh-retry-secret", 600, 3600);
    let (_, first) = AuthLifecycleService::login_with_config(
        &outbox_test_context(db.clone(), Default::default()),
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
    let first_claims = decode_access_token(&config, &first.access_token).unwrap();
    assert!(first_claims.jti.is_none());
    assert!(
        first_claims
            .direct_nonce
            .is_some_and(|nonce| !nonce.is_nil())
    );
    let mut access_tokens = std::collections::HashSet::from([first.access_token.clone()]);
    let mut nonces = std::collections::HashSet::from([first_claims.direct_nonce.unwrap()]);
    let proof_raw = "a1".repeat(32);
    let proof =
        rustok_auth::AuthRefreshRetryKey::from_header_values([proof_raw.as_bytes()].into_iter())
            .unwrap()
            .unwrap();
    let wrong_raw = "b2".repeat(32);
    let wrong =
        rustok_auth::AuthRefreshRetryKey::from_header_values([wrong_raw.as_bytes()].into_iter())
            .unwrap()
            .unwrap();
    let (_, rotated) = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        tenant.id,
        &first.refresh_token,
        false,
        Some(&proof),
        None,
    )
    .await
    .expect("rotate");
    let rotated_claims = decode_access_token(&config, &rotated.access_token).unwrap();
    assert_eq!(rotated_claims.session_id, first_claims.session_id);
    assert!(access_tokens.insert(rotated.access_token.clone()));
    assert!(nonces.insert(rotated_claims.direct_nonce.unwrap()));
    let first_hash = hash_refresh_token(&first.refresh_token);
    let history = session_refresh_history::Entity::find_by_id(first_hash.clone())
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let session_id = history.session_id;
    let before = sessions::Entity::find_by_id(session_id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    for wrong_proof in [None, Some(&wrong)] {
        let result = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            &first.refresh_token,
            false,
            wrong_proof,
            None,
        )
        .await;
        assert!(matches!(
            result,
            Err(AuthLifecycleError::RefreshAlreadyRotated)
        ));
    }
    for presented in [&first.refresh_token, &rotated.refresh_token] {
        let (_, recovered) = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            presented,
            false,
            Some(&proof),
            None,
        )
        .await
        .expect("recover committed rotation");
        assert_eq!(recovered.refresh_token, rotated.refresh_token);
        assert_eq!(recovered.refresh_expires_at(), rotated.refresh_expires_at());
        let claims = decode_access_token(&config, &recovered.access_token).unwrap();
        assert_eq!(claims.session_id, first_claims.session_id);
        assert!(access_tokens.insert(recovered.access_token.clone()));
        assert!(nonces.insert(claims.direct_nonce.unwrap()));
    }
    let after = sessions::Entity::find_by_id(session_id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(before.token_hash, after.token_hash);
    assert_eq!(before.expires_at, after.expires_at);
    assert_eq!(before.last_used_at, history.rotated_at);
    assert_eq!(Some(before.updated_at), history.rotated_at);
    assert_eq!(
        before, after,
        "recovery must not mutate persisted session metadata"
    );
    assert_eq!(
        before.previous_token_revoked_at,
        after.previous_token_revoked_at
    );
    assert_eq!(
        session_refresh_history::Entity::find()
            .filter(session_refresh_history::Column::SessionId.eq(session_id))
            .count(&db)
            .await
            .unwrap(),
        1
    );

    let (_, next) = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        tenant.id,
        &rotated.refresh_token,
        false,
        Some(&wrong),
        None,
    )
    .await
    .expect("new operation");
    let next_claims = decode_access_token(&config, &next.access_token).unwrap();
    assert_eq!(next_claims.session_id, first_claims.session_id);
    assert!(access_tokens.insert(next.access_token.clone()));
    assert!(nonces.insert(next_claims.direct_nonce.unwrap()));
    for (presented, key) in [
        (&next.refresh_token, &proof),
        (&first.refresh_token, &wrong),
    ] {
        let result = AuthLifecycleService::refresh_with_config_db(
            &db,
            &config,
            tenant.id,
            presented,
            false,
            Some(key),
            None,
        )
        .await;
        assert!(matches!(
            result,
            Err(AuthLifecycleError::RefreshAlreadyRotated)
        ));
    }
    let mut aged: session_refresh_history::ActiveModel = history.into();
    aged.rotated_at = Set(Some((Utc::now() - Duration::seconds(60)).into()));
    age_history_fixture(&db, aged).await;
    // The current credential and its used proof must conflict outside
    // grace without revoking the lineage. Age its own history evidence.
    let second_hash = hash_refresh_token(&rotated.refresh_token);
    let mut second_history: session_refresh_history::ActiveModel =
        session_refresh_history::Entity::find_by_id(second_hash)
            .one(&db)
            .await
            .unwrap()
            .unwrap()
            .into();
    second_history.rotated_at = Set(Some((Utc::now() - Duration::seconds(60)).into()));
    age_history_fixture(&db, second_history).await;
    let result = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        tenant.id,
        &next.refresh_token,
        false,
        Some(&wrong),
        None,
    )
    .await;
    assert!(matches!(
        result,
        Err(AuthLifecycleError::RefreshAlreadyRotated)
    ));
    let live = sessions::Entity::find_by_id(session_id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert!(live.is_active());
    let result = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        tenant.id,
        &first.refresh_token,
        false,
        Some(&proof),
        None,
    )
    .await;
    assert!(matches!(
        result,
        Err(AuthLifecycleError::InvalidRefreshToken)
    ));
    let after = sessions::Entity::find_by_id(session_id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert!(!after.is_active());
}

#[tokio::test]
async fn refresh_rejects_unknown_refresh_token() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Unknown refresh tenant", "unknown-refresh-tenant")
        .insert(&db)
        .await
        .expect("failed to create tenant");

    let config = test_auth_config("refresh-secret", 600, 3600);

    let result = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        tenant.id,
        "unknown-refresh-token",
        false,
        None,
        None,
    )
    .await;

    assert!(matches!(
        result,
        Err(AuthLifecycleError::InvalidRefreshToken)
    ));
}

#[tokio::test]
async fn refresh_never_issues_token_for_user_from_other_tenant() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant_a = tenants::ActiveModel::new("Refresh Tenant A", "refresh-boundary-a")
        .insert(&db)
        .await
        .expect("create tenant A");
    let tenant_b = tenants::ActiveModel::new("Refresh Tenant B", "refresh-boundary-b")
        .insert(&db)
        .await
        .expect("create tenant B");
    let user_b = users::ActiveModel::new(tenant_b.id, "refresh-boundary@example.com", "hash")
        .insert(&db)
        .await
        .expect("create tenant B user");

    let refresh_token = "cross-tenant-refresh-token";
    assert!(
        sessions::ActiveModel::new(
            tenant_a.id,
            user_b.id,
            hash_refresh_token(refresh_token),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .is_err(),
        "the database must reject a mismatched session"
    );

    let config = test_auth_config("refresh-boundary-secret", 600, 3600);
    let result = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        tenant_a.id,
        refresh_token,
        false,
        None,
        None,
    )
    .await;

    assert!(
        matches!(result, Err(AuthLifecycleError::InvalidRefreshToken)),
        "a refresh session must never authorize a user from another tenant"
    );
}

#[tokio::test]
async fn refresh_rejects_inactive_user() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Refresh inactive tenant", "refresh-inactive-tenant")
        .insert(&db)
        .await
        .expect("failed to create tenant");

    let password_hash = hash_password("Password123!").expect("failed to hash password");
    let mut user =
        users::ActiveModel::new(tenant.id, "refresh-inactive@example.com", &password_hash);
    user.status = Set(UserStatus::Inactive);
    let user = user
        .insert(&db)
        .await
        .expect("failed to create inactive user");

    let refresh_token = "inactive-user-refresh-token";
    sessions::ActiveModel::new(
        tenant.id,
        user.id,
        hash_refresh_token(refresh_token),
        Utc::now() + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("failed to create active session for inactive user");

    let config = test_auth_config("refresh-secret", 600, 3600);

    let result = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        tenant.id,
        refresh_token,
        false,
        None,
        None,
    )
    .await;

    assert!(matches!(result, Err(AuthLifecycleError::UserInactive)));
}

#[tokio::test]
#[ignore = "requires RUSTOK_AUTH_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
async fn postgres_session_and_history_relation_admission_does_not_wait() {
    let db = sea_orm::Database::connect(
        std::env::var("RUSTOK_AUTH_TEST_DATABASE_URL").expect("PostgreSQL test URL"),
    )
    .await
    .expect("connect");
    assert_eq!(
        db.get_database_backend(),
        sea_orm::DatabaseBackend::Postgres
    );
    let schema = format!("auth_refresh_relation_{}", Uuid::new_v4().simple());
    db.execute_unprepared(&format!(
        "CREATE SCHEMA {schema};
         CREATE TABLE {schema}.sessions (
            id UUID PRIMARY KEY, tenant_id UUID NOT NULL, user_id UUID NOT NULL,
            token_hash TEXT NOT NULL, ip_address TEXT, user_agent TEXT,
            last_used_at TIMESTAMPTZ, expires_at TIMESTAMPTZ NOT NULL,
            revoked_at TIMESTAMPTZ, previous_token_hash TEXT,
            previous_token_revoked_at TIMESTAMPTZ, absolute_expires_at TIMESTAMPTZ,
            created_at TIMESTAMPTZ NOT NULL, updated_at TIMESTAMPTZ NOT NULL
         );
         CREATE TABLE {schema}.session_refresh_history (token_hash TEXT PRIMARY KEY)"
    ))
    .await
    .expect("fixture schema");

    let blocker = db.begin().await.expect("blocker");
    blocker
        .execute_unprepared(&format!(
            "SET LOCAL search_path TO {schema}; LOCK TABLE sessions IN SHARE MODE; \
         LOCK TABLE session_refresh_history IN SHARE MODE"
        ))
        .await
        .expect("maintenance relation locks");

    let session_tx = db.begin().await.expect("session transaction");
    session_tx
        .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
        .await
        .expect("search path");
    let denied = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        AuthLifecycleService::find_session_record_for_update_in_tx(
            &session_tx,
            Uuid::new_v4(),
            Uuid::new_v4(),
            true,
        ),
    )
    .await
    .expect("session admission must not wait")
    .unwrap_err();
    let AuthLifecycleError::Internal(Error::Database(error)) = denied else {
        panic!("session relation contention must return a database conflict");
    };
    assert_eq!(
        rustok_core::resilience::retry::PostgresTransactionConflict::classify(
            sea_orm::DatabaseBackend::Postgres,
            &error,
        ),
        Some(rustok_core::resilience::retry::PostgresTransactionConflict::LockUnavailable),
    );
    session_tx
        .rollback()
        .await
        .expect("rollback denied session");

    // A read-only proving session is compatible with SHARE, but password
    // and mailbox replacement must reserve UPDATE's stronger mode before
    // reading time or locking the proving row. This fixture intentionally
    // has no application-clock table: the typed conflict must occur first.
    let proof_read = db.begin().await.expect("proof read");
    proof_read
        .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
        .await
        .expect("search path");
    AuthLifecycleService::reserve_proving_session_relation(
        &proof_read,
        ProvingSessionUse::ReadOnly,
    )
    .await
    .expect("read-only proof is compatible with SHARE");
    proof_read
        .rollback()
        .await
        .expect("release read-only proof");

    let proof_write = db.begin().await.expect("proof write");
    proof_write
        .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
        .await
        .expect("search path");
    let denied = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        AuthLifecycleService::find_current_session_for_password_change_in_tx(
            &proof_write,
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            ProvingSessionUse::RevokeSessions,
        ),
    )
    .await
    .expect("proving session write admission must not wait")
    .unwrap_err();
    let AuthLifecycleError::Internal(Error::Database(error)) = denied else {
        panic!("proving session relation contention must return a database conflict");
    };
    assert_eq!(
        rustok_core::resilience::retry::PostgresTransactionConflict::classify(
            sea_orm::DatabaseBackend::Postgres,
            &error,
        ),
        Some(rustok_core::resilience::retry::PostgresTransactionConflict::LockUnavailable),
    );
    proof_write.rollback().await.expect("rollback denied proof");

    let history_tx = db.begin().await.expect("history transaction");
    history_tx
        .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
        .await
        .expect("search path");
    AuthLifecycleService::reserve_refresh_history_relation(&history_tx, false)
        .await
        .expect("history read is compatible with SHARE");
    let denied = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        AuthLifecycleService::reserve_refresh_history_relation(&history_tx, true),
    )
    .await
    .expect("history write admission must not wait")
    .unwrap_err();
    let AuthLifecycleError::Internal(Error::Database(error)) = denied else {
        panic!("history relation contention must return a database conflict");
    };
    assert_eq!(
        rustok_core::resilience::retry::PostgresTransactionConflict::classify(
            sea_orm::DatabaseBackend::Postgres,
            &error,
        ),
        Some(rustok_core::resilience::retry::PostgresTransactionConflict::LockUnavailable),
    );
    history_tx
        .rollback()
        .await
        .expect("rollback denied history");
    blocker.rollback().await.expect("release maintenance locks");

    let available = db.begin().await.expect("fresh transaction");
    available
        .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
        .await
        .expect("search path");
    assert!(
        AuthLifecycleService::find_session_record_for_update_in_tx(
            &available,
            Uuid::new_v4(),
            Uuid::new_v4(),
            true,
        )
        .await
        .expect("fresh transaction can query sessions")
        .is_none()
    );
    AuthLifecycleService::reserve_refresh_history_relation(&available, true)
        .await
        .expect("fresh transaction can reserve history write");
    available.rollback().await.expect("release");
    db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await
        .expect("cleanup");
}

#[tokio::test]
async fn refresh_rotation_rejects_changed_row_and_rolls_back_history() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Rotation settlement", "rotation-settlement")
        .insert(&db)
        .await
        .unwrap();
    let user = users::ActiveModel::new(tenant.id, "rotation-settlement@example.com", "hash")
        .insert(&db)
        .await
        .unwrap();
    let raw_token = "rotation-settlement-token";
    let digest = hash_refresh_token(raw_token);
    let original = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        digest.clone(),
        Utc::now() + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .unwrap();
    let config = test_auth_config("rotation-settlement-secret", 600, 3600);
    let key = "a3".repeat(32);
    let proof = rustok_auth::AuthRefreshRetryKey::from_header_values([key.as_bytes()].into_iter())
        .unwrap()
        .unwrap();

    // The trigger leaves a structurally valid but unexpected row.
    // Checking only UPDATE RETURNING or the response deadline misses it.
    db.execute_unprepared(
        "CREATE TRIGGER rotation_settlement_fault AFTER UPDATE ON sessions
         WHEN NEW.token_hash IS NOT OLD.token_hash
         BEGIN UPDATE sessions SET user_agent = 'unexpected mutation'
               WHERE id = NEW.id; END;",
    )
    .await
    .unwrap();
    let failed = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        tenant.id,
        raw_token,
        false,
        Some(&proof),
        Some(original.id),
    )
    .await;
    assert!(matches!(failed, Err(AuthLifecycleError::Internal(_))));
    db.execute_unprepared("DROP TRIGGER rotation_settlement_fault")
        .await
        .unwrap();
    assert_eq!(
        sessions::Entity::find_by_id(original.id)
            .one(&db)
            .await
            .unwrap(),
        Some(original.clone()),
    );
    assert!(
        session_refresh_history::Entity::find_by_id(digest.clone())
            .one(&db)
            .await
            .unwrap()
            .is_none()
    );

    // Reusing the same proof after a rollback must not collide with
    // a digest witness or history row left by the failed transaction.
    let (_, tokens) = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        tenant.id,
        raw_token,
        false,
        Some(&proof),
        Some(original.id),
    )
    .await
    .expect("rotate after rollback");
    let persisted = sessions::Entity::find_by_id(original.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let history = session_refresh_history::Entity::find_by_id(digest)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        persisted.token_hash,
        hash_refresh_token(&tokens.refresh_token)
    );
    assert_eq!(persisted.previous_token_revoked_at, history.rotated_at);
    assert_eq!(persisted.absolute_expires_at, original.absolute_expires_at);
    assert_eq!(persisted.user_agent, original.user_agent);
    let (_, recovered) = AuthLifecycleService::refresh_with_config_db(
        &db,
        &config,
        tenant.id,
        raw_token,
        false,
        Some(&proof),
        Some(original.id),
    )
    .await
    .expect("recover committed successor");
    assert_eq!(recovered.refresh_token, tokens.refresh_token);
    assert_eq!(
        sessions::Entity::find_by_id(original.id)
            .one(&db)
            .await
            .unwrap(),
        Some(persisted),
    );
}

#[tokio::test]
async fn refresh_acquires_user_fence_before_session_rotation() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Fence tenant", "refresh-user-fence")
        .insert(&db)
        .await
        .expect("tenant");
    let user = users::ActiveModel::new(tenant.id, "fence@example.com", "hash")
        .insert(&db)
        .await
        .expect("user");
    let raw_token = "refresh-user-fence-token";
    let digest = hash_refresh_token(raw_token);
    let session = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        digest.clone(),
        Utc::now() + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("session");

    db.execute_unprepared("CREATE TABLE refresh_fence_probe (seen INTEGER NOT NULL)")
        .await
        .expect("create probe");
    db.execute_unprepared(
        "CREATE TRIGGER record_refresh_user_fence AFTER UPDATE ON users \
         BEGIN INSERT INTO refresh_fence_probe VALUES (1); END;",
    )
    .await
    .expect("record user fence");
    db.execute_unprepared(
        "CREATE TRIGGER require_refresh_user_fence BEFORE UPDATE ON sessions \
         WHEN NOT EXISTS (SELECT 1 FROM refresh_fence_probe) \
         BEGIN SELECT RAISE(ABORT, 'session locked before user'); END;",
    )
    .await
    .expect("require user fence");
    let config = test_auth_config("refresh-user-fence", 600, 3600);
    let (_, tokens) = AuthLifecycleService::refresh_with_config_db(
        &db, &config, tenant.id, raw_token, false, None, None,
    )
    .await
    .expect("user fence precedes session lock");
    let persisted = sessions::Entity::find_by_id(session.id)
        .one(&db)
        .await
        .expect("read")
        .expect("session");
    assert_eq!(
        persisted.token_hash,
        hash_refresh_token(&tokens.refresh_token)
    );
    assert_eq!(persisted.previous_token_hash, Some(digest));
}
