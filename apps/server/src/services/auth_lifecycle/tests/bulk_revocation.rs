use super::fixtures::revocation_authority;
use super::{
    ActiveModelTrait, AuthLifecycleError, AuthLifecycleService, ColumnTrait, ConnectionTrait,
    Duration, EntityTrait, Error, Migrator, PaginatorTrait, QueryFilter, Set, TransactionTrait,
    Utc, Uuid, hash_password, serial, sessions, setup_test_db_with_migrations, tenants, users,
};
use crate::services::event_bus::outbox_test_context;

#[tokio::test]
async fn revoked_current_session_cannot_revoke_remaining_sessions() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Stale tenant", "stale-bulk-revoke")
        .insert(&db)
        .await
        .expect("tenant");
    let user = users::ActiveModel::new(tenant.id, "stale@example.com", "hash")
        .insert(&db)
        .await
        .expect("user");
    let mut stale = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "stale-token".to_string(),
        Utc::now() + Duration::hours(1),
        None,
        None,
    );
    stale.revoked_at = Set(Some(Utc::now().into()));
    let stale = stale.insert(&db).await.expect("revoked session");
    let other = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "other-token".to_string(),
        Utc::now() + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("active session");

    let result = AuthLifecycleService::revoke_admitted_sessions_db(
        &db,
        tenant.id,
        user.id,
        revocation_authority(&user, stale.id),
        None,
    )
    .await;
    assert!(matches!(result, Err(AuthLifecycleError::SessionExpired)));
    let persisted = sessions::Entity::find_by_id(other.id)
        .one(&db)
        .await
        .expect("read")
        .expect("session");
    assert!(persisted.is_active());
}

#[tokio::test]
#[ignore = "requires RUSTOK_AUTH_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
async fn postgres_bulk_session_revocation_rejects_busy_rows_and_tables() {
    use sea_orm::{Database, DatabaseBackend};
    use std::time::Duration as StdDuration;

    let db = Database::connect(std::env::var("RUSTOK_AUTH_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    assert_eq!(db.get_database_backend(), DatabaseBackend::Postgres);
    let schema = format!("auth_session_bulk_{}", Uuid::new_v4().simple());
    let tenant = Uuid::new_v4();
    let user = Uuid::new_v4();
    let other_user = Uuid::new_v4();
    let target = Uuid::new_v4();
    let excluded = Uuid::new_v4();
    let unrelated = Uuid::new_v4();
    let transition_at = chrono::DateTime::<Utc>::from_timestamp(1_800_000_000, 0).unwrap();
    db.execute_unprepared(&format!(
        "CREATE SCHEMA {schema};
         CREATE TABLE {schema}.sessions (
             id UUID PRIMARY KEY, tenant_id UUID NOT NULL, user_id UUID NOT NULL,
             revoked_at TIMESTAMPTZ, updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
             token_hash TEXT NOT NULL DEFAULT 'fixture', ip_address TEXT, user_agent TEXT,
             last_used_at TIMESTAMPTZ, expires_at TIMESTAMPTZ NOT NULL DEFAULT now(),
             previous_token_hash TEXT, previous_token_revoked_at TIMESTAMPTZ,
             absolute_expires_at TIMESTAMPTZ, created_at TIMESTAMPTZ NOT NULL DEFAULT now());
         INSERT INTO {schema}.sessions (id, tenant_id, user_id, revoked_at) VALUES
             ('{target}', '{tenant}', '{user}', NULL),
             ('{excluded}', '{tenant}', '{user}', NULL),
             ('{unrelated}', '{tenant}', '{other_user}', NULL)"
    ))
    .await
    .unwrap();

    db.execute_unprepared(&format!(
        "ALTER TABLE {schema}.sessions ENABLE ROW LEVEL SECURITY;
         ALTER TABLE {schema}.sessions FORCE ROW LEVEL SECURITY;
         CREATE POLICY hidden_session ON {schema}.sessions USING (id <> '{target}')"
    ))
    .await
    .unwrap();
    let active = db
        .query_one_raw(sea_orm::Statement::from_string(
            DatabaseBackend::Postgres,
            format!("SELECT row_security_active('{schema}.sessions'::regclass) AS active"),
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get::<bool>("", "active")
        .unwrap();
    if active {
        let writer = db.begin().await.unwrap();
        writer
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        assert!(
            AuthLifecycleService::revoke_user_sessions_db_with_connection(
                &writer,
                tenant,
                user,
                Some(excluded),
                transition_at,
            )
            .await
            .is_err()
        );
        writer.rollback().await.unwrap();
    }
    db.execute_unprepared(&format!(
        "ALTER TABLE {schema}.sessions DISABLE ROW LEVEL SECURITY;
         DROP POLICY hidden_session ON {schema}.sessions"
    ))
    .await
    .unwrap();

    for lock in [
        format!("SELECT id FROM {schema}.sessions WHERE id = '{target}' FOR UPDATE"),
        format!("LOCK TABLE {schema}.sessions IN SHARE MODE"),
    ] {
        let holder = db.begin().await.unwrap();
        holder.execute_unprepared(&lock).await.unwrap();
        let writer = db.begin().await.unwrap();
        writer
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        let error = tokio::time::timeout(
            StdDuration::from_secs(3),
            AuthLifecycleService::revoke_user_sessions_db_with_connection(
                &writer,
                tenant,
                user,
                Some(excluded),
                transition_at,
            ),
        )
        .await
        .expect("late session fence must not wait")
        .unwrap_err();
        let AuthLifecycleError::Internal(Error::Database(error)) = error else {
            panic!("expected typed database contention");
        };
        assert_eq!(
            rustok_core::resilience::retry::PostgresTransactionConflict::classify(
                DatabaseBackend::Postgres,
                &error,
            ),
            Some(rustok_core::resilience::retry::PostgresTransactionConflict::LockUnavailable),
        );
        writer.rollback().await.unwrap();
        holder.rollback().await.unwrap();
    }

    let holder = db.begin().await.unwrap();
    holder
        .execute_unprepared(&format!(
            "SELECT id FROM {schema}.sessions WHERE id IN ('{excluded}', '{unrelated}') FOR UPDATE"
        ))
        .await
        .unwrap();
    let writer = db.begin().await.unwrap();
    writer
        .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
        .await
        .unwrap();
    assert_eq!(
        AuthLifecycleService::revoke_user_sessions_db_with_connection(
            &writer,
            tenant,
            user,
            Some(excluded),
            transition_at,
        )
        .await
        .unwrap()
        .count(),
        1
    );
    writer.commit().await.unwrap();
    holder.rollback().await.unwrap();

    let retry = db.begin().await.unwrap();
    retry
        .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
        .await
        .unwrap();
    assert_eq!(
        AuthLifecycleService::revoke_user_sessions_db_with_connection(
            &retry,
            tenant,
            user,
            Some(excluded),
            transition_at,
        )
        .await
        .unwrap()
        .count(),
        0
    );
    retry.rollback().await.unwrap();
    let row = db
        .query_one_raw(sea_orm::Statement::from_string(
            DatabaseBackend::Postgres,
            format!("SELECT COUNT(*) AS remaining FROM {schema}.sessions WHERE revoked_at IS NULL"),
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.try_get::<i64>("", "remaining").unwrap(), 2);
    let persisted = db
        .query_one_raw(sea_orm::Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            format!("SELECT revoked_at, updated_at FROM {schema}.sessions WHERE id = $1"),
            [target.into()],
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        persisted
            .try_get::<chrono::DateTime<Utc>>("", "revoked_at")
            .unwrap(),
        transition_at
    );
    assert_eq!(
        persisted
            .try_get::<chrono::DateTime<Utc>>("", "updated_at")
            .unwrap(),
        transition_at
    );
    db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await
        .unwrap();
}

#[tokio::test]
async fn revoke_user_sessions_repeat_call_is_idempotent() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Tenant Revoke", "tenant-revoke-repeat")
        .insert(&db)
        .await
        .expect("failed to create tenant");

    let user = users::ActiveModel::new(tenant.id, "revoke-repeat@example.com", "hash")
        .insert(&db)
        .await
        .expect("failed to create user");

    let now = Utc::now();
    sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "revoke-repeat-token-1".to_string(),
        now + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("failed to create first session");
    sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "revoke-repeat-token-2".to_string(),
        now + Duration::hours(2),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("failed to create second session");

    db.execute_unprepared(
        "CREATE TRIGGER suppress_bulk_revocation BEFORE UPDATE OF revoked_at ON sessions
         BEGIN SELECT RAISE(IGNORE); END",
    )
    .await
    .unwrap();
    let tx = db.begin().await.unwrap();
    assert!(
        AuthLifecycleService::revoke_user_sessions_db_with_connection(
            &tx, tenant.id, user.id, None, now,
        )
        .await
        .is_err()
    );
    tx.rollback().await.unwrap();
    db.execute_unprepared("DROP TRIGGER suppress_bulk_revocation")
        .await
        .unwrap();
    let first = AuthLifecycleService::revoke_user_sessions_db(&db, tenant.id, user.id)
        .await
        .expect("first revoke should succeed");
    let read_sessions = || {
        use sea_orm::QueryOrder;

        sessions::Entity::find()
            .filter(sessions::Column::TenantId.eq(tenant.id))
            .filter(sessions::Column::UserId.eq(user.id))
            .order_by_asc(sessions::Column::Id)
    };
    let revoked = read_sessions().all(&db).await.expect("revoked sessions");
    assert_eq!(revoked.len(), 2);
    for session in &revoked {
        assert_eq!(session.revoked_at, Some(session.updated_at));
    }
    let second = AuthLifecycleService::revoke_user_sessions_db(&db, tenant.id, user.id)
        .await
        .expect("second revoke should succeed");

    assert_eq!(first, 2);
    assert_eq!(second, 0);
    assert_eq!(
        read_sessions().all(&db).await.expect("unchanged sessions"),
        revoked
    );
}

#[tokio::test]
#[serial]
async fn revoke_user_sessions_is_strictly_scoped_by_tenant_and_user() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant_a = tenants::ActiveModel::new("Tenant A", "tenant-a-revoke")
        .insert(&db)
        .await
        .expect("failed to create tenant A");
    let tenant_b = tenants::ActiveModel::new("Tenant B", "tenant-b-revoke")
        .insert(&db)
        .await
        .expect("failed to create tenant B");

    let user_a = users::ActiveModel::new(tenant_a.id, "user-a@example.com", "hash-a")
        .insert(&db)
        .await
        .expect("failed to create user A");
    let user_b = users::ActiveModel::new(tenant_b.id, "user-b@example.com", "hash-b")
        .insert(&db)
        .await
        .expect("failed to create user B");

    let now = Utc::now();
    sessions::ActiveModel::new(
        tenant_a.id,
        user_a.id,
        "tenant-a-token".to_string(),
        now + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("failed to create tenant A session");
    sessions::ActiveModel::new(
        tenant_b.id,
        user_b.id,
        "tenant-b-token".to_string(),
        now + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("failed to create tenant B session");

    let revoked_for_a = AuthLifecycleService::revoke_user_sessions_db(&db, tenant_a.id, user_a.id)
        .await
        .expect("revoke for tenant A should succeed");

    assert_eq!(revoked_for_a, 1);

    let tenant_a_active_sessions = sessions::Entity::find()
        .filter(sessions::Column::TenantId.eq(tenant_a.id))
        .filter(sessions::Column::UserId.eq(user_a.id))
        .filter(sessions::Column::RevokedAt.is_null())
        .count(&db)
        .await
        .expect("failed to query tenant A active sessions");
    assert_eq!(tenant_a_active_sessions, 0);

    let tenant_b_active_sessions = sessions::Entity::find()
        .filter(sessions::Column::TenantId.eq(tenant_b.id))
        .filter(sessions::Column::UserId.eq(user_b.id))
        .filter(sessions::Column::RevokedAt.is_null())
        .count(&db)
        .await
        .expect("failed to query tenant B active sessions");
    assert_eq!(tenant_b_active_sessions, 1);
}

#[tokio::test]
async fn bulk_revocation_rejects_changed_targets_and_preserved_session() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Bulk settlement", "bulk-settlement")
        .insert(&db)
        .await
        .unwrap();
    let user = users::ActiveModel::new(tenant.id, "bulk-settlement@example.com", "hash")
        .insert(&db)
        .await
        .unwrap();
    let keep = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "bulk-keep".into(),
        Utc::now() + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .unwrap();
    let target = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "bulk-target".into(),
        Utc::now() + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .unwrap();
    for effect in [
        "UPDATE sessions SET user_agent = 'unexpected' WHERE token_hash = 'bulk-target'",
        "UPDATE sessions SET user_agent = 'unexpected' WHERE token_hash = 'bulk-keep'",
        "DELETE FROM sessions WHERE token_hash = 'bulk-target'",
    ] {
        db.execute_unprepared(&format!(
            "CREATE TRIGGER bulk_settlement_fault AFTER UPDATE OF revoked_at ON sessions
             WHEN OLD.token_hash = 'bulk-target' AND NEW.revoked_at IS NOT NULL
             BEGIN {effect}; END;"
        ))
        .await
        .unwrap();
        let result = AuthLifecycleService::revoke_admitted_sessions_db(
            &db,
            tenant.id,
            user.id,
            revocation_authority(&user, keep.id),
            None,
        )
        .await;
        assert!(matches!(result, Err(AuthLifecycleError::Internal(_))));
        db.execute_unprepared("DROP TRIGGER bulk_settlement_fault")
            .await
            .unwrap();
        for row in [&keep, &target] {
            assert_eq!(
                sessions::Entity::find_by_id(row.id)
                    .one(&db)
                    .await
                    .unwrap()
                    .as_ref(),
                Some(row),
            );
        }
    }
    let count = AuthLifecycleService::revoke_admitted_sessions_db(
        &db,
        tenant.id,
        user.id,
        revocation_authority(&user, keep.id),
        None,
    )
    .await
    .unwrap();
    assert_eq!(count, 1);
    assert_eq!(
        sessions::Entity::find_by_id(keep.id)
            .one(&db)
            .await
            .unwrap(),
        Some(keep)
    );
    assert!(
        sessions::Entity::find_by_id(target.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap()
            .revoked_at
            .is_some()
    );
}

#[tokio::test]
async fn password_change_rolls_back_if_event_changes_preserved_session() {
    use rustok_outbox::entity as sys_events;
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Password settlement", "password-settlement")
        .insert(&db)
        .await
        .unwrap();
    let hash = hash_password("Password123!").unwrap();
    let user = users::ActiveModel::new(tenant.id, "password-settlement@example.com", &hash)
        .insert(&db)
        .await
        .unwrap();
    let keep = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "password-keep".into(),
        Utc::now() + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .unwrap();
    let target = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "password-target".into(),
        Utc::now() + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .unwrap();
    let ctx = outbox_test_context(db.clone(), Default::default());
    let before = sys_events::Entity::find()
        .filter(sys_events::Column::TenantId.eq(tenant.id))
        .count(&db)
        .await
        .unwrap();
    db.execute_unprepared(
        "CREATE TRIGGER password_settlement_fault AFTER INSERT ON sys_events
         BEGIN UPDATE sessions SET user_agent = 'unexpected'
               WHERE token_hash = 'password-keep'; END;",
    )
    .await
    .unwrap();
    let result = AuthLifecycleService::change_password_db(
        &ctx,
        tenant.id,
        user.id,
        revocation_authority(&user, keep.id),
        "Password123!",
        "NewPassword456!",
        rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
    )
    .await;
    assert!(matches!(result, Err(AuthLifecycleError::Internal(_))));
    let retained = users::Entity::find_by_id(user.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(retained.password_hash, user.password_hash);
    assert_eq!(retained.recovery_revision, user.recovery_revision);
    for row in [&keep, &target] {
        assert_eq!(
            sessions::Entity::find_by_id(row.id)
                .one(&db)
                .await
                .unwrap()
                .as_ref(),
            Some(row)
        );
    }
    assert_eq!(
        sys_events::Entity::find()
            .filter(sys_events::Column::TenantId.eq(tenant.id))
            .count(&db)
            .await
            .unwrap(),
        before
    );
    db.execute_unprepared("DROP TRIGGER password_settlement_fault")
        .await
        .unwrap();
    AuthLifecycleService::change_password_db(
        &ctx,
        tenant.id,
        user.id,
        revocation_authority(&user, keep.id),
        "Password123!",
        "NewPassword456!",
        rustok_auth::MIN_PASSWORD_LENGTH_FLOOR_CHARS,
    )
    .await
    .expect("password change after fault remediation");
    assert_eq!(
        sessions::Entity::find_by_id(keep.id)
            .one(&db)
            .await
            .unwrap(),
        Some(keep)
    );
    assert!(
        sessions::Entity::find_by_id(target.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap()
            .revoked_at
            .is_some()
    );
}

#[tokio::test]
async fn revoke_user_sessions_with_except_session_id_keeps_only_requested_session_active() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant = tenants::ActiveModel::new("Except Session Tenant", "except-session-tenant")
        .insert(&db)
        .await
        .expect("failed to create tenant");

    let user = users::ActiveModel::new(tenant.id, "user@example.com", "hash")
        .insert(&db)
        .await
        .expect("failed to create user");

    let now = Utc::now();
    let keep_session = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "keep-token".to_string(),
        now + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("failed to create keep session");

    sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "revoke-token".to_string(),
        now + Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .expect("failed to create revoke session");

    let mut sliding_expired = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "sliding-expired-token".to_string(),
        now - Duration::hours(1),
        None,
        None,
    );
    sliding_expired.created_at = Set((now - Duration::hours(2)).into());
    sliding_expired.updated_at = sliding_expired.created_at.clone();
    let sliding_expired = sliding_expired
        .insert(&db)
        .await
        .expect("idle-expired session");

    // A legacy row can have a future sliding expiry while its original
    // absolute lifetime has already elapsed.
    let mut absolute_expired = sessions::ActiveModel::new(
        tenant.id,
        user.id,
        "absolute-expired-token".to_string(),
        now + Duration::hours(1),
        None,
        None,
    );
    absolute_expired.created_at = Set((now - Duration::days(91)).into());
    absolute_expired.updated_at = absolute_expired.created_at.clone();
    absolute_expired.absolute_expires_at = Set(None);
    let absolute_expired = absolute_expired
        .insert(&db)
        .await
        .expect("absolute-expired session");

    assert!(!sliding_expired.is_active_at(now));
    assert!(!absolute_expired.is_active_at(now));
    assert!(absolute_expired.expires_at.with_timezone(&Utc) > now);

    let revoked = AuthLifecycleService::revoke_admitted_sessions_db(
        &db,
        tenant.id,
        user.id,
        revocation_authority(&user, keep_session.id),
        None,
    )
    .await
    .expect("revoke_user_sessions should succeed");

    assert_eq!(
        revoked, 1,
        "only the live other session contributes to the count"
    );
    for expired in [sliding_expired, absolute_expired] {
        assert!(
            sessions::Entity::find_by_id(expired.id)
                .one(&db)
                .await
                .expect("read retired session")
                .expect("retained session row")
                .revoked_at
                .is_some(),
            "expired credentials must still be retired"
        );
    }

    let active_sessions = sessions::Entity::find()
        .filter(sessions::Column::TenantId.eq(tenant.id))
        .filter(sessions::Column::UserId.eq(user.id))
        .filter(sessions::Column::RevokedAt.is_null())
        .all(&db)
        .await
        .expect("failed to query active sessions");

    assert_eq!(active_sessions.len(), 1);
    assert_eq!(active_sessions[0].id, keep_session.id);
}
