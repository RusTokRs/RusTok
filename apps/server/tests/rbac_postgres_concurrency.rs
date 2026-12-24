use std::collections::HashSet;
use std::future::Future;
use std::sync::Arc;

use chrono::Utc;
use rustok_cache::CacheService;
use rustok_core::{UserRole, UserStatus};
use rustok_migrations::Migrator;
use rustok_rbac::RbacRoleAssignmentDbWriter;
use rustok_server::models::_entities::{roles, user_roles};
use rustok_server::models::{tenants, users};
use rustok_server::services::rbac_service::RbacService;
use rustok_test_utils::{
    assert_postgres_url, postgres_fixture::with_postgres_database, unique_postgres_database_name,
};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait, QueryFilter, Set,
    Statement, TransactionTrait,
};
use sea_orm_migration::MigratorTrait;
use tokio::sync::Barrier;
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const RBAC_POSTGRES_ADMIN_URL_ENV: &str = "RUSTOK_MIGRATION_SMOKE_ADMIN_URL";

#[tokio::test]
#[ignore = "requires explicit RUSTOK_MIGRATION_SMOKE_ADMIN_URL and disposable PostgreSQL admin access"]
async fn role_grant_retirement_serializes_with_shared_oauth_admission() -> TestResult<()> {
    use rustok_auth::tenant_admission::{
        lock_active_auth_tenant, lock_active_auth_tenant_for_delegation_revocation,
    };
    use rustok_core::resilience::retry::PostgresTransactionConflict;

    with_rbac_postgres_database("rustok_rbac_oauth_fence", |db_a, db_b| async move {
        let tenant_id = insert_tenant(&db_a, "oauth-admission").await?;
        let other_tenant = insert_tenant(&db_a, "independent-oauth-admission").await?;

        // Test actual PostgreSQL lock conflicts instead of timing a Rust
        // future: an unscheduled waiter could otherwise look like a DB lock.
        let issuance = db_a.begin().await?;
        assert!(lock_active_auth_tenant(&issuance, tenant_id).await?);
        let replacement = db_b.begin().await?;
        replacement
            .execute_unprepared("SET LOCAL lock_timeout = '250ms'")
            .await?;
        let err = lock_active_auth_tenant_for_delegation_revocation(&replacement, tenant_id)
            .await
            .expect_err("grant replacement must wait for shared admission to end");
        assert_eq!(
            PostgresTransactionConflict::classify(DbBackend::Postgres, &err),
            Some(PostgresTransactionConflict::LockUnavailable)
        );
        replacement.rollback().await?;
        issuance.commit().await?;

        let replacement = db_b.begin().await?;
        assert!(lock_active_auth_tenant_for_delegation_revocation(&replacement, tenant_id).await?);
        let issuance = db_a.begin().await?;
        issuance
            .execute_unprepared("SET LOCAL lock_timeout = '250ms'")
            .await?;
        assert!(lock_active_auth_tenant(&issuance, other_tenant).await?);
        let err = lock_active_auth_tenant(&issuance, tenant_id)
            .await
            .expect_err("new shared admission must wait for grant replacement to end");
        assert_eq!(
            PostgresTransactionConflict::classify(DbBackend::Postgres, &err),
            Some(PostgresTransactionConflict::LockUnavailable)
        );
        issuance.rollback().await?;
        replacement.commit().await?;

        let issuance = db_a.begin().await?;
        issuance
            .execute_unprepared("SET LOCAL lock_timeout = '250ms'")
            .await?;
        assert!(lock_active_auth_tenant(&issuance, tenant_id).await?);
        issuance.commit().await?;
        Ok(())
    })
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires explicit RUSTOK_MIGRATION_SMOKE_ADMIN_URL and disposable PostgreSQL admin access"]
async fn concurrent_role_replacement_serializes_one_target_and_advances_two_generations() {
    with_rbac_postgres_database("rustok_rbac_role_replace", |db_a, db_b| async move {
        let tenant_id = insert_tenant(&db_a, "role-replacement").await?;
        let target_user_id = insert_user(&db_a, tenant_id, "role-target@example.com").await?;
        RbacRoleAssignmentDbWriter::new(db_a.clone())
            .assign_role_permissions(tenant_id, target_user_id, UserRole::Customer)
            .await?;

        let generation_before = rustok_rbac::read_permission_invalidation_generation(&db_a).await?;
        let assertion_db = db_a.clone();
        let task_db_a = db_a.clone();
        let task_db_b = db_b.clone();
        let cache_service = CacheService::from_url(None);
        let task_cache_a = cache_service.clone();
        let task_cache_b = cache_service.clone();
        let barrier = Arc::new(Barrier::new(2));
        let barrier_a = Arc::clone(&barrier);
        let barrier_b = Arc::clone(&barrier);
        let task_a = async move {
            barrier_a.wait().await;
            RbacService::replace_user_role_committed(
                &task_db_a,
                &task_cache_a,
                &target_user_id,
                &tenant_id,
                UserRole::Admin,
            )
            .await
        };
        let task_b = async move {
            barrier_b.wait().await;
            RbacService::replace_user_role_committed(
                &task_db_b,
                &task_cache_b,
                &target_user_id,
                &tenant_id,
                UserRole::Manager,
            )
            .await
        };

        let (result_a, result_b) = tokio::join!(task_a, task_b);
        result_a?;
        result_b?;

        let assignments = user_roles::Entity::find()
            .filter(user_roles::Column::UserId.eq(target_user_id))
            .all(&assertion_db)
            .await?;
        if assignments.len() != 1 {
            return Err(format!(
                "concurrent replacement left {} role assignments, expected exactly one",
                assignments.len()
            )
            .into());
        }

        let final_role = roles::Entity::find_by_id(assignments[0].role_id)
            .filter(roles::Column::TenantId.eq(tenant_id))
            .one(&assertion_db)
            .await?
            .ok_or("final role assignment points to a missing tenant role")?;
        let accepted_roles =
            HashSet::from([UserRole::Admin.to_string(), UserRole::Manager.to_string()]);
        if !accepted_roles.contains(&final_role.slug) {
            return Err(format!(
                "concurrent replacement produced unexpected role {}",
                final_role.slug
            )
            .into());
        }

        let generation_after =
            rustok_rbac::read_permission_invalidation_generation(&assertion_db).await?;
        if generation_after < generation_before + 4 {
            return Err(format!(
                "two serialized role changes advanced generation from {generation_before} to \
                 {generation_after}, expected at least {}",
                generation_before + 4
            )
            .into());
        }
        Ok(())
    })
    .await
    .unwrap_or_else(|error| panic!("RBAC concurrent role replacement evidence failed: {error}"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires explicit RUSTOK_MIGRATION_SMOKE_ADMIN_URL and disposable PostgreSQL admin access"]
async fn concurrent_super_admin_demotions_preserve_one_active_super_admin() {
    with_rbac_postgres_database("rustok_rbac_super_admin", |db_a, db_b| async move {
        let tenant_id = insert_tenant(&db_a, "super-admin-continuity").await?;
        let first_user_id = insert_user(&db_a, tenant_id, "super-a@example.com").await?;
        let second_user_id = insert_user(&db_a, tenant_id, "super-b@example.com").await?;
        let writer = RbacRoleAssignmentDbWriter::new(db_a.clone());
        writer
            .assign_role_permissions(tenant_id, first_user_id, UserRole::SuperAdmin)
            .await?;
        writer
            .assign_role_permissions(tenant_id, second_user_id, UserRole::SuperAdmin)
            .await?;

        let generation_before = rustok_rbac::read_permission_invalidation_generation(&db_a).await?;
        let assertion_db = db_a.clone();
        let task_db_a = db_a.clone();
        let task_db_b = db_b.clone();
        let cache_service = CacheService::from_url(None);
        let task_cache_a = cache_service.clone();
        let task_cache_b = cache_service.clone();
        let barrier = Arc::new(Barrier::new(2));
        let barrier_a = Arc::clone(&barrier);
        let barrier_b = Arc::clone(&barrier);
        let first = async move {
            barrier_a.wait().await;
            RbacService::replace_user_role_committed(
                &task_db_a,
                &task_cache_a,
                &first_user_id,
                &tenant_id,
                UserRole::Admin,
            )
            .await
        };
        let second = async move {
            barrier_b.wait().await;
            RbacService::replace_user_role_committed(
                &task_db_b,
                &task_cache_b,
                &second_user_id,
                &tenant_id,
                UserRole::Admin,
            )
            .await
        };

        let (first, second) = tokio::join!(first, second);
        let outcomes = [first, second];
        let success_count = outcomes.iter().filter(|outcome| outcome.is_ok()).count();
        if success_count != 1 {
            return Err(format!(
                "concurrent super-admin demotions produced {success_count} successes, expected one"
            )
            .into());
        }
        let rejection = outcomes
            .iter()
            .find_map(|outcome| outcome.as_ref().err())
            .ok_or("one concurrent super-admin demotion must be rejected")?;
        let rejection_text = rejection.to_string();
        if !rejection_text
            .contains("cannot remove, demote, or deactivate the last active super administrator")
            && !rejection_text.contains("cannot demote the last active super administrator")
        {
            return Err(format!("unexpected continuity rejection: {rejection}").into());
        }

        let super_admin_role = roles::Entity::find()
            .filter(roles::Column::TenantId.eq(tenant_id))
            .filter(roles::Column::Slug.eq(UserRole::SuperAdmin.to_string()))
            .one(&assertion_db)
            .await?
            .ok_or("canonical super-admin role is missing")?;
        let remaining_super_admins = user_roles::Entity::find()
            .filter(user_roles::Column::RoleId.eq(super_admin_role.id))
            .all(&assertion_db)
            .await?;
        if remaining_super_admins.len() != 1 {
            return Err(format!(
                "continuity guard retained {} super-admin assignments, expected one",
                remaining_super_admins.len()
            )
            .into());
        }

        let generation_after =
            rustok_rbac::read_permission_invalidation_generation(&assertion_db).await?;
        if generation_after < generation_before + 2 {
            return Err(format!(
                "one committed demotion advanced generation from {generation_before} to \
                 {generation_after}, expected at least {}",
                generation_before + 2
            )
            .into());
        }
        Ok(())
    })
    .await
    .unwrap_or_else(|error| panic!("RBAC super-admin serialization evidence failed: {error}"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires explicit RUSTOK_MIGRATION_SMOKE_ADMIN_URL and disposable PostgreSQL admin access"]
async fn stale_repeatable_read_cannot_remove_the_last_active_super_admin() {
    with_rbac_postgres_database("rustok_rbac_continuity_snapshot", |db_a, db_b| async move {
        let tenant = insert_tenant(&db_a, "continuity-snapshot").await?;
        let first = insert_user(&db_a, tenant, "snapshot-first@example.com").await?;
        let second = insert_user(&db_a, tenant, "snapshot-second@example.com").await?;
        let writer = RbacRoleAssignmentDbWriter::new(db_a.clone());
        writer.assign_role_permissions(tenant, first, UserRole::SuperAdmin).await?;
        writer.assign_role_permissions(tenant, second, UserRole::SuperAdmin).await?;

        // Establish a snapshot before the other owner removes its user.
        let stale = db_b.begin().await?;
        stale.execute_unprepared("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ").await?;
        let count = stale.query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            format!("SELECT COUNT(*) AS count FROM users WHERE tenant_id = '{tenant}' AND status = 'active'"),
        )).await?.ok_or("missing snapshot count")?.try_get::<i64>("", "count")?;
        assert_eq!(count, 2);

        let change = rustok_rbac::RbacUserAuthorityChange {
            status: Some(UserStatus::Inactive),
            ..Default::default()
        };
        let current = db_a.begin().await?;
        rustok_rbac::ensure_user_authority_continuity_on(&current, tenant, first, &change).await?;
        current.execute_unprepared(&format!("UPDATE users SET status = 'inactive' WHERE id = '{first}'")).await?;
        current.commit().await?;

        let error = rustok_rbac::ensure_user_authority_continuity_on(&stale, tenant, second, &change)
            .await.expect_err("stale snapshot must not admit removal");
        assert!(error.to_string().contains("could not serialize access"), "unexpected error: {error}");
        stale.rollback().await?;

        let retry = db_b.begin().await?;
        let error = rustok_rbac::ensure_user_authority_continuity_on(&retry, tenant, second, &change)
            .await.expect_err("fresh retry must see the last active administrator");
        assert!(error.to_string().contains("last active super administrator"), "unexpected error: {error}");
        retry.rollback().await?;
        Ok(())
    }).await.unwrap_or_else(|error| panic!("RBAC snapshot continuity regression failed: {error}"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires explicit RUSTOK_MIGRATION_SMOKE_ADMIN_URL and disposable PostgreSQL admin access"]
async fn concurrent_generation_reservations_are_unique_contiguous_and_committed() {
    with_rbac_postgres_database("rustok_rbac_generation", |db_a, db_b| async move {
        let generation_before = rustok_rbac::read_permission_invalidation_generation(&db_a).await?;
        let barrier = Arc::new(Barrier::new(8));
        let mut tasks = Vec::new();
        for index in 0..8 {
            let db = if index % 2 == 0 {
                db_a.clone()
            } else {
                db_b.clone()
            };
            let barrier = Arc::clone(&barrier);
            tasks.push(async move {
                barrier.wait().await;
                let transaction = db.begin().await?;
                use rustok_core::resilience::retry::PostgresTransactionConflict;
                use rustok_rbac::RbacInvalidationGenerationError;
                match rustok_rbac::reserve_permission_invalidation_generation(&transaction).await {
                    Ok(generation) => {
                        transaction.commit().await?;
                        Ok::<Option<u64>, Box<dyn std::error::Error + Send + Sync>>(Some(
                            generation,
                        ))
                    }
                    Err(RbacInvalidationGenerationError::Database(error))
                        if PostgresTransactionConflict::classify(DbBackend::Postgres, &error)
                            == Some(PostgresTransactionConflict::LockUnavailable) =>
                    {
                        transaction.rollback().await?;
                        Ok(None)
                    }
                    Err(error) => {
                        transaction.rollback().await?;
                        Err(error.into())
                    }
                }
            });
        }

        let mut generations = Vec::with_capacity(tasks.len());
        let mut rejected = 0;
        for outcome in futures_util::future::join_all(tasks).await {
            match outcome? {
                Some(generation) => generations.push(generation),
                None => rejected += 1,
            }
        }
        assert!(
            !generations.is_empty(),
            "at least one concurrent reservation must commit"
        );
        assert_eq!(
            rustok_rbac::read_permission_invalidation_generation(&db_a).await?,
            generation_before + generations.len() as u64,
            "rejected transactions must not consume generations"
        );
        // The concurrent wave has settled. Give each rejected operation one
        // fresh SQL-only transaction without contention; never retry a commit.
        for _ in 0..rejected {
            let transaction = db_a.begin().await?;
            let generation =
                rustok_rbac::reserve_permission_invalidation_generation(&transaction).await?;
            transaction.commit().await?;
            generations.push(generation);
        }
        generations.sort_unstable();
        let expected = (generation_before + 1..=generation_before + 8).collect::<Vec<_>>();
        if generations != expected {
            return Err(format!(
                "concurrent generation reservations returned {generations:?}, expected {expected:?}"
            )
            .into());
        }

        let generation_after = rustok_rbac::read_permission_invalidation_generation(&db_a).await?;
        if generation_after != generation_before + 8 {
            return Err(format!(
                "committed generation ended at {generation_after}, expected {}",
                generation_before + 8
            )
            .into());
        }
        Ok(())
    })
    .await
    .unwrap_or_else(|error| panic!("RBAC generation allocation evidence failed: {error}"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires explicit RUSTOK_MIGRATION_SMOKE_ADMIN_URL and disposable PostgreSQL admin access"]
async fn explicit_generation_reservation_rejects_active_rls_even_with_permissive_policy() {
    with_rbac_postgres_database("rustok_rbac_generation_rls", |db_a, _db_b| async move {
        let baseline = rustok_rbac::read_permission_invalidation_generation(&db_a).await?;
        let tx = db_a.begin().await?;
        // A transactional, non-owner role with a fully permissive policy.
        // The admin connection itself could bypass even FORCE RLS.
        let role = format!("rbac_generation_reader_{}", Uuid::new_v4().simple());
        tx.execute_unprepared(&format!(
            "CREATE ROLE {role} NOLOGIN;
             GRANT USAGE ON SCHEMA public TO {role};
             GRANT SELECT, UPDATE ON rbac_invalidation_state TO {role};
             ALTER TABLE rbac_invalidation_state ENABLE ROW LEVEL SECURITY;
             CREATE POLICY rbac_test_generation_visibility ON rbac_invalidation_state
                 FOR ALL TO {role} USING (true) WITH CHECK (true);
             SET LOCAL ROLE {role}"
        ))
        .await?;
        let visible = rustok_rbac::read_permission_invalidation_generation(&tx).await?;
        assert_eq!(visible, baseline);
        let result = rustok_rbac::reserve_permission_invalidation_generation(&tx).await;
        assert!(
            matches!(
                result,
                Err(rustok_rbac::RbacInvalidationGenerationError::CommitVisibility)
            ),
            "active RLS must reject reservation: {result:?}"
        );
        assert_eq!(
            rustok_rbac::read_permission_invalidation_generation(&tx).await?,
            baseline
        );
        tx.rollback().await?;

        // Rollback removes the test policy and role as well as any writes.
        let retry = db_a.begin().await?;
        assert_eq!(
            rustok_rbac::reserve_permission_invalidation_generation(&retry).await?,
            baseline + 1
        );
        retry.commit().await?;
        assert_eq!(
            rustok_rbac::read_permission_invalidation_generation(&db_a).await?,
            baseline + 1
        );
        Ok(())
    })
    .await
    .unwrap_or_else(|error| panic!("RBAC generation visibility evidence failed: {error}"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires explicit RUSTOK_MIGRATION_SMOKE_ADMIN_URL and disposable PostgreSQL admin access"]
async fn standalone_replacement_locks_continuity_and_destination_in_uuid_order() {
    use std::time::Duration;

    with_rbac_postgres_database("rustok_rbac_role_order", |db_a, db_b| async move {
        for slug_writer in [false, true] {
            let tenant = insert_tenant(&db_a, "ordered-role-set").await?;
            let target = insert_user(
                &db_a,
                tenant,
                &format!("ordered-target-{slug_writer}@example.com"),
            )
            .await?;
            let survivor = insert_user(
                &db_a,
                tenant,
                &format!("ordered-survivor-{slug_writer}@example.com"),
            )
            .await?;
            let mut ids = [Uuid::new_v4(), Uuid::new_v4()];
            ids.sort_unstable();
            let [low, high] = ids;
            let (super_role, admin_role) = if slug_writer {
                (low, high)
            } else {
                (high, low)
            };
            db_a.execute_unprepared(&format!(
                "INSERT INTO roles (id, tenant_id, name, slug, is_system) VALUES
                 ('{super_role}', '{tenant}', 'super_admin', 'super_admin', TRUE),
                 ('{admin_role}', '{tenant}', 'admin', 'admin', TRUE);
                 INSERT INTO user_roles (id,user_id,role_id) VALUES
                 ('{}','{target}','{super_role}'), ('{}','{survivor}','{super_role}')",
                Uuid::new_v4(),
                Uuid::new_v4(),
            ))
            .await?;
            let holder = db_a.begin().await?;
            holder
                .execute_unprepared(&format!(
                    "SELECT id FROM roles WHERE id = '{low}' FOR UPDATE"
                ))
                .await?;
            let writer = db_b.begin().await?;
            writer
                .execute_unprepared("SET LOCAL lock_timeout = '8s'")
                .await?;
            let pid: i32 = writer
                .query_one_raw(Statement::from_string(
                    DbBackend::Postgres,
                    "SELECT pg_backend_pid() AS pid".to_string(),
                ))
                .await?
                .ok_or("writer backend missing")?
                .try_get("", "pid")?;
            let writer_work = async move {
                let changed = if slug_writer {
                    rustok_rbac::replace_persisted_user_role_by_slug_on(
                        &writer, tenant, target, "admin",
                    )
                    .await?
                } else {
                    rustok_rbac::replace_persisted_user_role_on(
                        &writer,
                        tenant,
                        target,
                        UserRole::Admin,
                    )
                    .await?
                };
                writer.commit().await?;
                Ok::<bool, Box<dyn std::error::Error + Send + Sync>>(changed)
            };
            tokio::pin!(writer_work);
            let (observation, early_result) = {
                let observation = tokio::time::timeout(Duration::from_secs(4), async {
                    loop {
                        let blocked: bool = holder
                            .query_one_raw(Statement::from_string(
                                DbBackend::Postgres,
                                format!(
                                    "SELECT cardinality(pg_blocking_pids({pid})) > 0 AS blocked"
                                ),
                            ))
                            .await?
                            .ok_or("writer wait observation missing")?
                            .try_get("", "blocked")?;
                        if blocked {
                            break;
                        }
                        tokio::task::yield_now().await;
                    }
                    // Waiting for the lower UUID must not retain the higher UUID.
                    holder
                        .execute_unprepared(&format!(
                            "SELECT id FROM roles WHERE id = '{high}' FOR UPDATE NOWAIT"
                        ))
                        .await?;
                    Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
                });
                tokio::pin!(observation);
                tokio::select! {
                    result = &mut writer_work => (
                        Ok(Err("writer completed without waiting for the lower role".into())),
                        Some(result),
                    ),
                    result = &mut observation => (result, None),
                }
            };
            holder.rollback().await?;
            let changed = match early_result {
                Some(result) => result,
                None => writer_work.await,
            };
            observation.map_err(|_| "writer did not reach the lower role fence")??;
            if !changed? {
                return Err("expected a non-noop demotion".into());
            }
        }
        Ok(())
    })
    .await
    .unwrap_or_else(|error| panic!("RBAC ordered role union evidence failed: {error}"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires explicit RUSTOK_MIGRATION_SMOKE_ADMIN_URL and disposable PostgreSQL admin access"]
async fn role_mutation_write_mode_rejects_late_table_upgrade() {
    use std::time::Duration;

    with_rbac_postgres_database("rustok_rbac_role_write_mode", |db_a, db_b| async move {
        let tenant = insert_tenant(&db_a, "role-write-mode").await?;
        let first = insert_user(&db_a, tenant, "mode-first@example.com").await?;
        let second = insert_user(&db_a, tenant, "mode-second@example.com").await?;
        let assignment = RbacRoleAssignmentDbWriter::new(db_a.clone());
        assignment.assign_role_permissions(tenant, first, UserRole::SuperAdmin).await?;
        assignment.assign_role_permissions(tenant, second, UserRole::SuperAdmin).await?;
        let role = roles::Entity::find()
            .filter(roles::Column::TenantId.eq(tenant))
            .filter(roles::Column::Slug.eq(UserRole::SuperAdmin.to_string()))
            .one(&db_a).await?.ok_or("missing continuity role")?;
        let generation = rustok_rbac::read_permission_invalidation_generation(&db_a).await?;

        // SHARE permits the row-locking SELECT's ROW SHARE relation mode, but
        // conflicts with the later UPDATE's ROW EXCLUSIVE mode.
        let holder = db_a.begin().await?;
        holder.execute_unprepared("LOCK TABLE roles IN SHARE MODE").await?;
        for definition in [false, true] {
            let tx = db_b.begin().await?;
            tx.execute_unprepared("SET LOCAL lock_timeout = '8s'").await?;
            let result = tokio::time::timeout(Duration::from_secs(2), async {
                if definition {
                    rustok_rbac::lock_role_definition_authority_on(&tx, tenant, first, Some(role.id)).await
                } else {
                    rustok_rbac::lock_user_admin_role_grants_on(
                        &tx, tenant, first, Some(second), Some("super_admin"),
                    ).await.map(|id| id.is_some())
                }
            }).await;
            tx.rollback().await?;
            let error = result.map_err(|_| "role mutation waited for a table-mode upgrade")?
                .expect_err("conflicting write mode must reject admission");
            assert!(error.to_string().contains("could not obtain lock on relation"), "{error}");
        }
        holder.rollback().await?;

        // The ordered role union also reads user_roles. Neither this read
        // nor the read-only actor/invite role query may wait on conflicting
        // relation locks after the caller has acquired earlier user fences.
        for relation in ["roles", "user_roles"] {
            let holder = db_a.begin().await?;
            holder
                .execute_unprepared(&format!("LOCK TABLE {relation} IN ACCESS EXCLUSIVE MODE"))
                .await?;
            for entrypoint in 0..4 {
                let tx = db_b.begin().await?;
                tx.execute_unprepared("SET LOCAL lock_timeout = '8s'").await?;
                tx.execute_unprepared(&format!(
                    "SELECT id FROM users WHERE id IN ('{first}', '{second}') ORDER BY id FOR UPDATE"
                )).await?;
                let result = tokio::time::timeout(Duration::from_secs(2), async {
                    match entrypoint {
                        0 => rustok_rbac::lock_actor_role_grants_on(&tx, tenant, first).await,
                        1 => rustok_rbac::lock_invite_role_grant_binding_on(
                            &tx, tenant, first, "super_admin",
                        ).await.map(|_| ()),
                        2 => rustok_rbac::lock_role_definition_authority_on(
                            &tx, tenant, first, Some(role.id),
                        ).await.map(|_| ()),
                        _ => rustok_rbac::lock_user_admin_role_grants_on(
                            &tx, tenant, first, Some(second), Some("super_admin"),
                        ).await.map(|_| ()),
                    }
                }).await;
                tx.rollback().await?;
                let error = result.map_err(|_| "role union waited for a relation lock")?
                    .expect_err("conflicting relation mode must reject admission");
                assert!(error.to_string().contains("could not obtain lock on relation"), "{error}");
            }
            holder.rollback().await?;
        }

        // All four entrypoints remain usable once contention is gone.
        let tx = db_b.begin().await?;
        tx.execute_unprepared(&format!(
            "SELECT id FROM users WHERE id IN ('{first}', '{second}') ORDER BY id FOR UPDATE"
        )).await?;
        rustok_rbac::lock_actor_role_grants_on(&tx, tenant, first).await?;
        let binding = rustok_rbac::lock_invite_role_grant_binding_on(
            &tx, tenant, first, "super_admin",
        ).await?.expect("present invitation destination");
        assert_eq!(binding.target_role_id(), role.id);
        assert!(binding.ledger_value().starts_with(&format!("v1:{};", role.id)));
        assert!(rustok_rbac::lock_role_definition_authority_on(
            &tx, tenant, first, Some(role.id),
        ).await?);
        assert_eq!(rustok_rbac::lock_user_admin_role_grants_on(
            &tx, tenant, first, Some(second), Some("super_admin"),
        ).await?, Some(role.id));
        tx.rollback().await?;

        // Even a direct continuity caller that already owns the role row
        // must reject an incompatible relation lock without waiting.
        let tx = db_b.begin().await?;
        tx.execute_unprepared("SET LOCAL lock_timeout = '8s'").await?;
        tx.execute_unprepared(&format!("SELECT id FROM roles WHERE id = '{}' FOR UPDATE", role.id)).await?;
        let holder = db_a.begin().await?;
        holder.execute_unprepared("LOCK TABLE roles IN SHARE MODE").await?;
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            rustok_rbac::count_remaining_active_super_admins_on(&tx, tenant, first),
        ).await;
        tx.rollback().await?;
        holder.rollback().await?;
        let error = result.map_err(|_| "continuity coordinator waited for a table-mode upgrade")?
            .expect_err("late continuity write mode must reject contention");
        assert!(matches!(error, rustok_rbac::RbacRolePersistenceError::Database(ref error)
            if error.to_string().contains("could not obtain lock on relation")), "{error}");

        // Standalone continuity reads must also reject late table locks,
        // even when the exact coordinator row is already owned.
        for relation in ["users", "user_roles"] {
            let tx = db_b.begin().await?;
            tx.execute_unprepared("SET LOCAL lock_timeout = '8s'").await?;
            tx.execute_unprepared(&format!("SELECT id FROM roles WHERE id = '{}' FOR UPDATE", role.id)).await?;
            let holder = db_a.begin().await?;
            holder.execute_unprepared(&format!("LOCK TABLE {relation} IN ACCESS EXCLUSIVE MODE")).await?;
            let result = tokio::time::timeout(
                Duration::from_secs(2),
                rustok_rbac::count_remaining_active_super_admins_on(&tx, tenant, first),
            ).await;
            tx.rollback().await?;
            holder.rollback().await?;
            let error = result.map_err(|_| "continuity waited for a read relation")?
                .expect_err("late continuity read mode must reject contention");
            assert!(matches!(error, rustok_rbac::RbacRolePersistenceError::Database(ref error)
                if rustok_core::resilience::retry::PostgresTransactionConflict::classify(DbBackend::Postgres, error)
                    == Some(rustok_core::resilience::retry::PostgresTransactionConflict::LockUnavailable)), "{error}");
        }

        // A standalone late row lock must fail rather than block.
        let holder = db_a.begin().await?;
        holder.execute_unprepared(&format!("SELECT id FROM roles WHERE id = '{}' FOR UPDATE", role.id)).await?;
        let tx = db_b.begin().await?;
        tx.execute_unprepared("SET LOCAL lock_timeout = '8s'").await?;
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            rustok_rbac::count_remaining_active_super_admins_on(&tx, tenant, first),
        ).await;
        tx.rollback().await?;
        holder.rollback().await?;
        let error = result.map_err(|_| "continuity waited for the coordinator row")?
            .expect_err("late coordinator row must reject contention");
        assert!(matches!(error, rustok_rbac::RbacRolePersistenceError::Database(ref error)
            if rustok_core::resilience::retry::PostgresTransactionConflict::classify(DbBackend::Postgres, error)
                == Some(rustok_core::resilience::retry::PostgresTransactionConflict::LockUnavailable)), "{error}");

        // Delegation checks read grants after locking the destination role.
        // Protect against table locks as well as late row contention.
        let grants: Vec<_> = rustok_core::Rbac::permissions_for_role(&UserRole::SuperAdmin)
            .iter().copied().collect();
        for relation in ["roles", "role_permissions", "permissions"] {
            let holder = db_a.begin().await?;
            holder.execute_unprepared(&format!("LOCK TABLE {relation} IN ACCESS EXCLUSIVE MODE")).await?;
            let tx = db_b.begin().await?;
            tx.execute_unprepared("SET LOCAL lock_timeout = '8s'").await?;
            let result = tokio::time::timeout(
                Duration::from_secs(2),
                rustok_rbac::validate_persisted_role_grant_on(&tx, tenant, &grants, "super_admin"),
            ).await;
            tx.rollback().await?;
            holder.rollback().await?;
            let error = result.map_err(|_| "delegation waited for a relation lock")?
                .expect_err("late delegation read mode must reject contention");
            assert!(matches!(error, rustok_rbac::RbacRolePersistenceError::Database(ref error)
                if rustok_core::resilience::retry::PostgresTransactionConflict::classify(DbBackend::Postgres, error)
                    == Some(rustok_core::resilience::retry::PostgresTransactionConflict::LockUnavailable)), "{error}");
        }
        let holder = db_a.begin().await?;
        holder.execute_unprepared(&format!("SELECT id FROM roles WHERE id = '{}' FOR UPDATE", role.id)).await?;
        let tx = db_b.begin().await?;
        tx.execute_unprepared("SET LOCAL lock_timeout = '8s'").await?;
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            rustok_rbac::validate_persisted_role_grant_on(&tx, tenant, &grants, "super_admin"),
        ).await;
        tx.rollback().await?;
        holder.rollback().await?;
        let error = result.map_err(|_| "delegation waited for the destination row")?
            .expect_err("late destination row must reject contention");
        assert!(matches!(error, rustok_rbac::RbacRolePersistenceError::Database(ref error)
            if rustok_core::resilience::retry::PostgresTransactionConflict::classify(DbBackend::Postgres, error)
                == Some(rustok_core::resilience::retry::PostgresTransactionConflict::LockUnavailable)), "{error}");

        // A fresh transaction after contention can still use the existing
        // coordinator write fence; a logical no-op does not advance grants.
        let tx = db_b.begin().await?;
        assert_eq!(rustok_rbac::count_remaining_active_super_admins_on(&tx, tenant, first).await?, 1);
        assert_eq!(rustok_rbac::validate_persisted_role_grant_on(&tx, tenant, &grants, "super_admin").await?, "super_admin");
        tx.commit().await?;
        assert_eq!(rustok_rbac::read_permission_invalidation_generation(&db_a).await?, generation);
        Ok(())
    }).await.unwrap_or_else(|error| panic!("RBAC role write-mode evidence failed: {error}"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires explicit RUSTOK_MIGRATION_SMOKE_ADMIN_URL and disposable PostgreSQL admin access"]
async fn lifecycle_cursor_observation_is_read_only_and_detects_committed_aba() {
    use rustok_modules::SeaOrmModulePolicyRevisionConsumer;
    use std::time::Duration;

    with_rbac_postgres_database("rustok_rbac_policy_cursor", |db_a, db_b| async move {
        let tenant = insert_tenant(&db_a, "policy-cursor").await?;
        let other_tenant = insert_tenant(&db_a, "policy-cursor-other").await?;
        let writer = SeaOrmModulePolicyRevisionConsumer::new(db_a.clone());
        let reader = SeaOrmModulePolicyRevisionConsumer::new(db_b.clone());
        let a = format!("sha256:{}", "a".repeat(64));
        let b = format!("sha256:{}", "b".repeat(64));

        assert!(reader.observe_lifecycle_cursor(tenant).await?.is_none());
        assert!(reader.observe_lifecycle_cursor(tenant).await?.is_none());
        let initial = writer.cursor_state(tenant, "module.lifecycle").await?;
        let admitted = writer
            .resync_if_current(tenant, "module.lifecycle", &initial, &a)
            .await?;
        let transaction = db_a.begin().await?;
        let uncommitted = writer
            .resync_if_current_in_transaction(
                &transaction,
                tenant,
                "module.lifecycle",
                &admitted,
                &b,
            )
            .await?;
        assert!(uncommitted.current_sequence > admitted.current_sequence);

        // The authorization observation must not wait for a writer's row lock
        // or see its uncommitted successor. Release the fence even on timeout.
        let observation = tokio::time::timeout(
            Duration::from_secs(4),
            reader.observe_lifecycle_cursor(tenant),
        )
        .await;
        transaction.rollback().await?;
        assert_eq!(
            observation.map_err(|_| "cursor observation waited for writer fence")??,
            Some(admitted.clone()),
        );
        assert_eq!(
            reader.observe_lifecycle_cursor(tenant).await?,
            Some(admitted.clone())
        );
        let disabled = writer
            .resync_if_current(tenant, "module.lifecycle", &admitted, &b)
            .await?;
        let restored = writer
            .resync_if_current(tenant, "module.lifecycle", &disabled, &a)
            .await?;
        assert_eq!(restored.current_revision, admitted.current_revision);
        assert!(restored.current_sequence > admitted.current_sequence);
        assert_eq!(
            reader.observe_lifecycle_cursor(tenant).await?,
            Some(restored)
        );
        assert!(
            reader
                .observe_lifecycle_cursor(other_tenant)
                .await?
                .is_none()
        );
        Ok(())
    })
    .await
    .unwrap_or_else(|error| panic!("RBAC lifecycle cursor observation evidence failed: {error}"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires explicit RUSTOK_MIGRATION_SMOKE_ADMIN_URL and disposable PostgreSQL admin access"]
async fn static_intent_generation_observes_committed_sql_aba_and_rejects_history_reset() {
    use rustok_modules::SeaOrmModulePolicyRevisionConsumer;
    use std::time::Duration;

    with_rbac_postgres_database("rustok_rbac_static_intent", |db_a, db_b| async move {
        let tenant = insert_tenant(&db_a, "intent-authority").await?;
        let other = insert_tenant(&db_a, "intent-authority-other").await?;
        let id = Uuid::new_v4();
        let reader = SeaOrmModulePolicyRevisionConsumer::new(db_b.clone());
        assert_eq!(reader.observe_static_intent_generation(tenant).await?, 0);
        db_a.execute_unprepared(&format!(
            "INSERT INTO tenant_modules (id, tenant_id, module_slug, enabled) VALUES ('{id}', '{tenant}', 'blog', TRUE)"
        )).await?;
        let initial = reader.observe_static_intent_generation(tenant).await?;
        assert!(initial > 0);
        db_a.execute_unprepared(&format!(
            "UPDATE tenant_modules SET settings = '{{\"test\":true}}'::jsonb WHERE id = '{id}'"
        )).await?;
        assert_eq!(reader.observe_static_intent_generation(tenant).await?, initial);

        let transaction = db_a.begin().await?;
        transaction.execute_unprepared(&format!(
            "UPDATE tenant_modules SET enabled = FALSE WHERE id = '{id}'"
        )).await?;
        let observation = tokio::time::timeout(
            Duration::from_secs(4),
            reader.observe_static_intent_generation(tenant),
        ).await;
        transaction.rollback().await?;
        assert_eq!(observation.map_err(|_| "intent reader waited for uncommitted witness")??, initial);
        assert_eq!(reader.observe_static_intent_generation(tenant).await?, initial);

        let transaction = db_a.begin().await?;
        transaction.execute_unprepared(&format!(
            "UPDATE tenant_modules SET enabled = FALSE WHERE id = '{id}'; UPDATE tenant_modules SET enabled = TRUE WHERE id = '{id}'"
        )).await?;
        transaction.commit().await?;
        let restored = reader.observe_static_intent_generation(tenant).await?;
        assert_eq!(restored, initial + 2);
        assert_eq!(reader.observe_static_intent_generation(other).await?, 0);

        for sql in [
            format!("DELETE FROM module_static_intent_generations WHERE tenant_id = '{tenant}'"),
            format!("UPDATE module_static_intent_generations SET generation = 0 WHERE tenant_id = '{tenant}'"),
            format!("UPDATE module_static_intent_generations SET generation = generation + 2 WHERE tenant_id = '{tenant}'"),
            format!("UPDATE tenant_modules SET tenant_id = '{other}' WHERE id = '{id}'"),
            "TRUNCATE module_static_intent_generations".to_string(),
            "TRUNCATE tenant_modules".to_string(),
        ] {
            assert!(db_a.execute_unprepared(&sql).await.is_err(), "{sql}");
            assert_eq!(reader.observe_static_intent_generation(tenant).await?, restored);
        }
        db_a.execute_unprepared(&format!("DELETE FROM tenant_modules WHERE id = '{id}'")).await?;
        assert_eq!(reader.observe_static_intent_generation(tenant).await?, restored + 1);
        assert_eq!(reader.observe_static_intent_generation(other).await?, 0);
        Ok(())
    })
    .await
    .unwrap_or_else(|error| panic!("RBAC static intent generation evidence failed: {error}"));
}

async fn with_rbac_postgres_database<T, F, Fut>(prefix: &str, test: F) -> TestResult<T>
where
    F: FnOnce(DatabaseConnection, DatabaseConnection) -> Fut + Send + 'static,
    Fut: Future<Output = TestResult<T>> + Send + 'static,
    T: Send + 'static,
{
    let admin_url = std::env::var(RBAC_POSTGRES_ADMIN_URL_ENV).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "set {RBAC_POSTGRES_ADMIN_URL_ENV} explicitly to a disposable PostgreSQL admin URL"
            ),
        )
    })?;
    assert_postgres_url(&admin_url);
    let database_name = unique_postgres_database_name(prefix);
    Ok(
        with_postgres_database(&admin_url, &database_name, move |database| async move {
            let db_a = database.connection();
            Migrator::up(&db_a, None).await?;
            let db_b = database.connect().await?;
            test(db_a, db_b).await
        })
        .await?,
    )
}

async fn insert_tenant(db: &DatabaseConnection, suffix: &str) -> TestResult<Uuid> {
    let tenant_id = Uuid::new_v4();
    tenants::Entity::insert(tenants::ActiveModel {
        id: Set(tenant_id),
        name: Set(format!("RBAC PostgreSQL {suffix}")),
        slug: Set(format!("rbac-pg-{tenant_id}")),
        domain: Set(None),
        settings: Set(serde_json::json!({})),
        default_locale: Set("en".to_string()),
        is_active: Set(true),
        created_at: Set(Utc::now().into()),
        updated_at: Set(Utc::now().into()),
    })
    .exec(db)
    .await?;
    Ok(tenant_id)
}

async fn insert_user(db: &DatabaseConnection, tenant_id: Uuid, email: &str) -> TestResult<Uuid> {
    let user_id = Uuid::new_v4();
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
    .await?;
    Ok(user_id)
}
