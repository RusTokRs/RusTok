/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! PostgreSQL half of the `m20261126_000013` proof.
//!
//! The SQLite suite (`lifecycle_invariants_sqlite.rs`) covers the parts that exist
//! on both backends. Three invariants are PostgreSQL-only by construction — the
//! `SET NOT NULL` on the denormalized `channel_targets.tenant_id`, the composite
//! `(tenant_id, channel_id)` foreign key and the `down()` symmetry — so they can
//! only be proven against a real PostgreSQL database.
//!
//! Run with a disposable server, as with `index_identity_postgres.rs`:
//!
//! ```text
//! RUSTOK_MIGRATION_SMOKE_ADMIN_URL=postgres://… cargo test -p rustok-channel \
//!   --test lifecycle_invariants_postgres -- --ignored
//! ```

use std::{env, error::Error, time::Duration};

use rustok_channel::{
    BindChannelOauthAppInput, ChannelError, ChannelResolutionOrigin,
    ChannelResolutionRuleDefinition, ChannelResolver, ChannelRuleFieldEdit, ChannelService,
    CreateChannelInput, CreateChannelResolutionPolicySetInput, CreateChannelResolutionRuleInput,
    CreateChannelTargetInput, ReorderChannelResolutionRulesInput, RequestFacts, ResolutionAction,
    ResolutionPredicate, UpdateChannelInput, UpdateChannelResolutionRuleInput,
    UpdateChannelTargetInput,
};
use rustok_channel_ports::{ChannelSelection, ChannelWriteReferenceError};
use rustok_test_utils::{postgres_fixture::with_postgres_database, unique_postgres_database_name};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DbBackend, Statement, TransactionTrait, sea_query::Value,
};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;

const LIFECYCLE_MIGRATION: &str = "m20261126_000013_channel_lifecycle_invariants";

// Unlike a bare JoinHandle, a dropped JoinSet aborts outstanding test work.
// This keeps cancellation and assertion failures from leaving lock contenders
// running while the database supervisor closes the owned pool.
fn spawn_fixture_task<F>(future: F) -> tokio::task::JoinSet<F::Output>
where
    F: std::future::Future + Send + 'static,
    F::Output: Send + 'static,
{
    let mut task = tokio::task::JoinSet::new();
    task.spawn(future);
    task
}

async fn join_fixture_task<T: 'static>(
    mut task: tokio::task::JoinSet<T>,
) -> Result<T, tokio::task::JoinError> {
    task.join_next().await.expect("one registered fixture task")
}

#[tokio::test]
async fn fixture_tasks_abort_when_owner_is_dropped() {
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (held_tx, held_rx) = tokio::sync::oneshot::channel::<()>();
    let task = spawn_fixture_task(async move {
        started_tx.send(()).unwrap();
        std::future::pending::<()>().await;
        held_tx.send(()).unwrap();
    });
    started_rx.await.unwrap();
    drop(task);
    assert!(
        tokio::time::timeout(Duration::from_secs(5), held_rx)
            .await
            .expect("dropped fixture must abort its pending task")
            .is_err()
    );
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database (RUSTOK_MIGRATION_SMOKE_ADMIN_URL)"]
async fn channel_lifecycle_invariants_hold_on_postgres() -> TestResult {
    let admin_url = env::var("RUSTOK_MIGRATION_SMOKE_ADMIN_URL")?;
    let name = unique_postgres_database_name("channel_lifecycle_invariants");
    with_postgres_database(&admin_url, &name, |fixture| async move {
        let db = fixture.connection();
        install_owner_schema(&db).await?;
        verify_initial_channel_provisioning(&db).await?;
        verify_concurrent_reactivation(&db).await?;
        verify_creation_waiting_on_default_deactivation(&db).await?;
        verify_manual_default_order(&db, false).await?;
        verify_manual_default_order(&db, true).await?;
        verify_primary_target_write_order(&db).await?;
        verify_child_write_after_parent_delete(&db, false).await?;
        verify_child_write_after_parent_delete(&db, true).await?;
        verify_tenant_parent_precedes_channel_locks(&db).await?;
        verify_oauth_bind_rechecks_app_after_deactivation(&db).await?;
        verify_channel_delete_rejects_pending_oauth_cascade(&db).await?;
        verify_oauth_unbind_rejects_pending_auth_cascade(&db).await?;
        verify_oauth_binding_tenant_scope(&db).await?;
        verify_consumer_identity_write_fence(&db).await?;
        verify_binding_replay_preserves_generation(&db).await?;
        verify_policy_rule_write_order(&db).await?;
        verify_policy_activation_locks_before_generation(&db, false).await?;
        verify_policy_activation_locks_before_generation(&db, true).await?;
        verify_policy_rename_takes_generation_before_translation_clock(&db).await?;
        verify_resolution_reads_one_committed_snapshot(&db).await?;
        verify_catalog_reads_one_committed_snapshot(&db, false).await?;
        verify_catalog_reads_one_committed_snapshot(&db, true).await?;
        verify_translation_listing_reads_one_committed_snapshot(&db).await?;
        verify_up_invariants(&db).await?;
        verify_default_activity_migration_round_trip(&db).await?;
        verify_target_identity_migration(&db).await?;
        verify_rule_tenant_scope_migration_round_trip(&db).await
    })
    .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database (RUSTOK_MIGRATION_SMOKE_ADMIN_URL)"]
async fn historical_channel_lifecycle_migration_rolls_back_on_its_own_schema() -> TestResult {
    let admin_url = env::var("RUSTOK_MIGRATION_SMOKE_ADMIN_URL")?;
    let name = unique_postgres_database_name("channel_lifecycle_rollback");
    with_postgres_database(&admin_url, &name, |fixture| async move {
        let db = fixture.connection();
        install_owner_schema_through(&db, Some(LIFECYCLE_MIGRATION)).await?;
        verify_down_restores_the_retired_column(&db).await
    })
    .await?;
    Ok(())
}

/// Creates the two tables the channel schema references from outside the module
/// and applies every channel migration, so the test exercises the real DDL.
async fn install_owner_schema(db: &DatabaseConnection) -> TestResult {
    install_owner_schema_through(db, None).await
}

async fn install_owner_schema_through(
    db: &DatabaseConnection,
    last_migration: Option<&str>,
) -> TestResult {
    db.execute_unprepared(
        "CREATE TABLE tenants (
            id uuid PRIMARY KEY,
            name text NOT NULL,
            slug text NOT NULL UNIQUE,
            domain text UNIQUE,
            settings jsonb NOT NULL DEFAULT '{}'::jsonb,
            default_locale text NOT NULL DEFAULT 'en',
            is_active boolean NOT NULL DEFAULT true,
            created_at timestamptz NOT NULL DEFAULT now(),
            updated_at timestamptz NOT NULL DEFAULT now()
        )",
    )
    .await?;
    db.execute_unprepared(
        "CREATE TABLE oauth_apps (
            id uuid PRIMARY KEY,
            tenant_id uuid NOT NULL,
            name text NOT NULL,
            slug text NOT NULL,
            app_type text NOT NULL DEFAULT 'machine',
            is_active boolean NOT NULL DEFAULT true,
            revoked_at timestamptz NULL,
            created_at timestamptz NOT NULL DEFAULT now(),
            updated_at timestamptz NOT NULL DEFAULT now(),
            UNIQUE (tenant_id, id)
        )",
    )
    .await?;

    let manager = SchemaManager::new(db);
    for migration in rustok_channel::migrations::migrations().into_iter() {
        migration.up(&manager).await?;
        if last_migration == Some(migration.name()) {
            return Ok(());
        }
    }
    if last_migration.is_some() {
        return Err("requested historical Channel migration was not found".into());
    }
    Ok(())
}

async fn verify_initial_channel_provisioning(db: &DatabaseConnection) -> TestResult {
    let tenant = Uuid::new_v4();
    seed_tenant(db, tenant, "initial-channel").await?;
    let service = selected_channel_service(db.clone());
    let (left, right) = tokio::join!(
        service.ensure_initial_default_channel(tenant),
        service.ensure_initial_default_channel(tenant),
    );
    left?;
    right?;
    let (channels, count) = service.list_channels(tenant, 1, 10).await?;
    assert_eq!(count, 1);
    assert_eq!(channels[0].slug, "default");
    assert_eq!(channels[0].name, "Default Channel");
    assert!(channels[0].is_active && channels[0].is_default);
    Ok(())
}

async fn verify_concurrent_reactivation(db: &DatabaseConnection) -> TestResult {
    let tenant = Uuid::new_v4();
    seed_tenant(db, tenant, "reactivation").await?;
    let service = selected_channel_service(db.clone());
    let mut ids = Vec::new();
    for slug in ["first", "second"] {
        let channel = service
            .create_channel(CreateChannelInput {
                tenant_id: tenant,
                slug: slug.into(),
                name: slug.into(),
                settings: None,
            })
            .await?;
        ids.push(channel.id);
    }
    service.set_channel_active(tenant, ids[1], false).await?;
    service.set_channel_active(tenant, ids[0], false).await?;
    assert!(service.get_default_channel(tenant).await?.is_none());

    let (left, right) = tokio::join!(
        service.set_channel_active(tenant, ids[0], true),
        service.set_channel_active(tenant, ids[1], true),
    );
    let (left, right) = (left?, right?);
    assert!(left.is_active && right.is_active);
    assert_ne!(left.is_default, right.is_default);
    let default = service
        .get_default_channel(tenant)
        .await?
        .ok_or("default was not restored")?;
    assert_eq!(
        default.channel.id,
        if left.is_default { left.id } else { right.id }
    );
    Ok(())
}

async fn verify_creation_waiting_on_default_deactivation(db: &DatabaseConnection) -> TestResult {
    let tenant = Uuid::new_v4();
    seed_tenant(db, tenant, "create-during-deactivation").await?;
    let service = selected_channel_service(db.clone());
    service.ensure_initial_default_channel(tenant).await?;
    let old = service
        .get_default_channel(tenant)
        .await?
        .ok_or("test needs an initial default")?;

    // Hold the final write of deactivating the only active channel open so
    // normal creation starts while the old default is still visible to readers.
    let deactivation = db.begin().await?;
    let pid: i32 = deactivation
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid",
        ))
        .await?
        .ok_or("missing PostgreSQL backend pid")?
        .try_get("", "pid")?;
    deactivation
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE channels SET is_active = FALSE, is_default = FALSE WHERE tenant_id = $1 AND id = $2",
            [tenant.into(), old.channel.id.into()],
        ))
        .await?;

    let commit_when_insert_waits = async move {
        wait_for_blocked_backend(db, pid, None).await?;
        deactivation.commit().await?;
        Ok::<(), Box<dyn Error + Send + Sync>>(())
    };

    let (created, committed) = tokio::join!(
        service.create_channel(CreateChannelInput {
            tenant_id: tenant,
            slug: "replacement".into(),
            name: "Replacement".into(),
            settings: None,
        }),
        commit_when_insert_waits,
    );
    committed?;
    let created = created?;
    assert!(created.is_active && created.is_default);
    let default = service
        .get_default_channel(tenant)
        .await?
        .ok_or("default was lost")?;
    assert_eq!(default.channel.id, created.id);
    Ok(())
}

async fn verify_manual_default_order(db: &DatabaseConnection, delete: bool) -> TestResult {
    let tenant = Uuid::new_v4();
    let slug = if delete {
        "default-delete"
    } else {
        "default-deactivate"
    };
    seed_tenant(db, tenant, slug).await?;
    let service = selected_channel_service(db.clone());
    service.ensure_initial_default_channel(tenant).await?;
    let previous_id = service
        .get_default_channel(tenant)
        .await?
        .ok_or("missing initial default")?
        .channel
        .id;
    let target_id = service
        .create_channel(CreateChannelInput {
            tenant_id: tenant,
            slug: "replacement".into(),
            name: "Replacement".into(),
            settings: None,
        })
        .await?
        .id;

    // Pause explicit promotion after it enters the lifecycle critical section
    // but before it locks its target. The outgoing command must queue without
    // taking the old default's row lock.
    let gate = db.begin().await?;
    let gate_pid: i32 = gate.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT pg_backend_pid() AS pid FROM channels WHERE tenant_id = $1 AND id = $2 FOR UPDATE",
        [tenant.into(), target_id.into()],
    )).await?.ok_or("missing target row")?.try_get("", "pid")?;
    let setter = service.clone();
    let promote = spawn_fixture_task(async move {
        setter
            .set_default_channel_for_tenant(tenant, target_id)
            .await
    });
    let setter_pid = wait_for_blocked_backend(db, gate_pid, None).await?;
    let mutator = service.clone();
    let retire = spawn_fixture_task(async move {
        if delete {
            mutator.delete_channel(tenant, previous_id).await
        } else {
            mutator.set_channel_active(tenant, previous_id, false).await
        }
    });
    wait_for_blocked_backend(db, setter_pid, Some("advisory")).await?;
    gate.commit().await?;
    join_fixture_task(promote).await??;
    join_fixture_task(retire).await??;
    let default = service
        .get_default_channel(tenant)
        .await?
        .ok_or("default was lost")?;
    assert_eq!(default.channel.id, target_id);
    assert!(default.channel.is_active);
    Ok(())
}

async fn verify_primary_target_write_order(db: &DatabaseConnection) -> TestResult {
    let tenant = Uuid::new_v4();
    seed_tenant(db, tenant, "primary-target-order").await?;
    let service = selected_channel_service(db.clone());
    service.ensure_initial_default_channel(tenant).await?;
    let channel_id = service
        .get_default_channel(tenant)
        .await?
        .ok_or("missing default")?
        .channel
        .id;
    let previous = service
        .add_target(channel_id, web_target("old.example.test", true))
        .await?;
    let candidate = service
        .add_target(channel_id, web_target("new.example.test", false))
        .await?;

    // Pause promotion before it acquires the candidate row. An edit of the
    // old primary must queue on admission rather than taking an overlapping row.
    let gate = db.begin().await?;
    let gate_pid: i32 = gate
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid FROM channel_targets WHERE id = $1 FOR UPDATE",
            [candidate.id.into()],
        ))
        .await?
        .ok_or("missing target row")?
        .try_get("", "pid")?;
    let promoter = service.clone();
    let promote = spawn_fixture_task(async move {
        promoter
            .update_target(
                channel_id,
                candidate.id,
                UpdateChannelTargetInput {
                    target_type: "web_domain".into(),
                    value: "new.example.test".into(),
                    is_primary: true,
                    settings: None,
                },
            )
            .await
    });
    let promoter_pid = wait_for_blocked_backend(db, gate_pid, None).await?;
    let editor = service.clone();
    let edit = spawn_fixture_task(async move {
        editor
            .update_target(
                channel_id,
                previous.id,
                UpdateChannelTargetInput {
                    target_type: "web_domain".into(),
                    value: "renamed.example.test".into(),
                    is_primary: false,
                    settings: None,
                },
            )
            .await
    });
    wait_for_blocked_backend(db, promoter_pid, Some("advisory")).await?;
    gate.commit().await?;
    assert!(join_fixture_task(promote).await??.is_primary);
    assert!(!join_fixture_task(edit).await??.is_primary);
    let detail = service.get_channel_detail(channel_id).await?;
    assert_eq!(detail.targets.len(), 2);
    assert!(
        detail
            .targets
            .iter()
            .any(|target| target.id == candidate.id && target.is_primary)
    );
    assert!(detail.targets.iter().any(|target| target.id == previous.id
        && target.value == "renamed.example.test"
        && !target.is_primary));

    // A stale editor of a non-primary target cannot replace the new primary.
    use rustok_channel::{
        TargetEditState, TargetWriteExpectation, read_resolution_invalidation_generation,
    };
    let old = detail
        .targets
        .iter()
        .find(|target| target.id == previous.id)
        .unwrap();
    let expected = TargetWriteExpectation {
        target: Some(TargetEditState {
            id: old.id,
            target_type: old.target_type.clone(),
            value: old.value.clone(),
            is_primary: old.is_primary,
            settings: old.settings.clone(),
        }),
        primary_id: Some(previous.id),
    };
    let generation = read_resolution_invalidation_generation(db).await?;
    assert!(matches!(
        service.update_target_checked(channel_id, old.id, UpdateChannelTargetInput {
            target_type: old.target_type.clone(),
            value: old.value.clone(),
            is_primary: true,
            settings: None,
        }, Some(expected)).await,
        Err(error) if error.is_stale_target_edit()
    ));
    assert!(matches!(
        service.add_target_checked(channel_id, web_target("stale.example.test", true), Some(TargetWriteExpectation {
            target: None, primary_id: Some(previous.id),
        })).await,
        Err(error) if error.is_stale_target_edit()
    ));
    assert!(matches!(
        service.delete_target_checked(channel_id, previous.id, Some(TargetEditState {
            id: previous.id,
            target_type: previous.target_type.clone(),
            value: previous.value.clone(),
            is_primary: previous.is_primary,
            settings: previous.settings.clone(),
        })).await,
        Err(error) if error.is_stale_target_edit()
    ));
    assert_eq!(
        read_resolution_invalidation_generation(db).await?,
        generation
    );
    service
        .delete_target_checked(
            channel_id,
            old.id,
            Some(TargetEditState {
                id: old.id,
                target_type: old.target_type.clone(),
                value: old.value.clone(),
                is_primary: old.is_primary,
                settings: old.settings.clone(),
            }),
        )
        .await?;
    let detail = service.get_channel_detail(channel_id).await?;
    assert_eq!(detail.targets.len(), 1);
    assert_eq!(detail.targets[0].id, candidate.id);
    assert!(detail.targets[0].is_primary);
    Ok(())
}

async fn verify_child_write_after_parent_delete(
    db: &DatabaseConnection,
    bind_oauth: bool,
) -> TestResult {
    let tenant = Uuid::new_v4();
    seed_tenant(
        db,
        tenant,
        if bind_oauth {
            "oauth-after-delete"
        } else {
            "target-after-delete"
        },
    )
    .await?;
    let service = selected_channel_service(db.clone());
    service.ensure_initial_default_channel(tenant).await?;
    let channel_id = service
        .get_default_channel(tenant)
        .await?
        .ok_or("missing default")?
        .channel
        .id;

    let app_id = Uuid::new_v4();
    if bind_oauth {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO oauth_apps (id, tenant_id, name, slug) VALUES ($1, $2, 'App', 'app')",
            [app_id.into(), tenant.into()],
        ))
        .await?;
    }

    let gate = db.begin().await?;
    let gate_pid: i32 = gate
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid FROM channels WHERE id = $1 FOR UPDATE",
            [channel_id.into()],
        ))
        .await?
        .ok_or("missing channel row")?
        .try_get("", "pid")?;
    let deleter = service.clone();
    let delete =
        spawn_fixture_task(async move { deleter.delete_channel(tenant, channel_id).await });
    let deleter_pid = wait_for_blocked_backend(db, gate_pid, None).await?;
    let add = spawn_fixture_task(async move {
        if bind_oauth {
            service
                .bind_oauth_app(
                    channel_id,
                    BindChannelOauthAppInput {
                        oauth_app_id: app_id,
                        role: None,
                    },
                )
                .await
                .map(|_| ())
        } else {
            service
                .add_target(channel_id, web_target("deleted.example.test", true))
                .await
                .map(|_| ())
        }
    });
    wait_for_blocked_backend(db, deleter_pid, Some("advisory")).await?;
    gate.commit().await?;
    join_fixture_task(delete).await??;
    assert!(
        matches!(join_fixture_task(add).await?, Err(ChannelError::NotFound(id)) if id == channel_id)
    );
    Ok(())
}

async fn verify_tenant_parent_precedes_channel_locks(db: &DatabaseConnection) -> TestResult {
    let tenant = Uuid::new_v4();
    seed_tenant(db, tenant, "tenant-parent-channel-admission").await?;
    let service = selected_channel_service(db.clone());
    service.ensure_initial_default_channel(tenant).await?;
    let channel_id = service
        .get_default_channel(tenant)
        .await?
        .ok_or("missing default")?
        .channel
        .id;

    // Hold the outer tenant row as a parent deletion would. Both the ordinary
    // update and a lifecycle command must wait before owning any lower lock.
    for lifecycle in [false, true] {
        let gate = db.begin().await?;
        let gate_pid: i32 = gate
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT pg_backend_pid() AS pid FROM tenants WHERE id = $1 FOR UPDATE",
                [tenant.into()],
            ))
            .await?
            .ok_or("missing tenant row")?
            .try_get("", "pid")?;
        let writer = service.clone();
        let pending = spawn_fixture_task(async move {
            if lifecycle {
                writer.set_channel_active(tenant, channel_id, false).await
            } else {
                writer
                    .update_channel(
                        tenant,
                        channel_id,
                        UpdateChannelInput {
                            name: Some("Renamed".into()),
                            settings: None,
                        },
                    )
                    .await
            }
        });
        wait_for_blocked_backend(db, gate_pid, None).await?;
        gate.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT id FROM channels WHERE id = $1 FOR UPDATE NOWAIT",
            [channel_id.into()],
        ))
        .await?
        .ok_or("missing channel row")?;
        let advisory: bool = gate.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT pg_try_advisory_xact_lock(hashtextextended('rustok:channel:lifecycle:' || $1::uuid::text, 0)) AS acquired",
            [tenant.into()],
        ))
        .await?
        .ok_or("missing advisory result")?
        .try_get("", "acquired")?;
        assert!(advisory, "waiting writer must not own the lifecycle lock");
        gate.commit().await?;
        join_fixture_task(pending).await??;
    }
    Ok(())
}

async fn verify_oauth_bind_rechecks_app_after_deactivation(db: &DatabaseConnection) -> TestResult {
    let tenant = Uuid::new_v4();
    seed_tenant(db, tenant, "oauth-after-deactivation").await?;
    let service = selected_channel_service(db.clone());
    service.ensure_initial_default_channel(tenant).await?;
    let channel_id = service
        .get_default_channel(tenant)
        .await?
        .ok_or("missing default")?
        .channel
        .id;
    let app_id = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO oauth_apps (id, tenant_id, name, slug) VALUES ($1, $2, 'App', 'app')",
        [app_id.into(), tenant.into()],
    ))
    .await?;

    let gate = db.begin().await?;
    gate.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE oauth_apps SET is_active = FALSE WHERE id = $1",
        [app_id.into()],
    ))
    .await?;
    let baseline = rustok_channel::read_resolution_invalidation_generation(db).await?;
    let input = || BindChannelOauthAppInput {
        oauth_app_id: app_id,
        role: None,
    };
    let refused = tokio::time::timeout(
        Duration::from_secs(3),
        service.bind_oauth_app(channel_id, input()),
    )
    .await?;
    assert!(matches!(refused, Err(ChannelError::Conflict(_))));
    assert_eq!(
        rustok_channel::read_resolution_invalidation_generation(db).await?,
        baseline
    );

    // The losing Channel transaction must release its parent and lifecycle locks.
    gate.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT id FROM channels WHERE id = $1 FOR UPDATE NOWAIT",
        [channel_id.into()],
    ))
    .await?
    .ok_or("missing channel row")?;
    gate.commit().await?;
    assert!(matches!(
        service.bind_oauth_app(channel_id, input()).await,
        Err(ChannelError::NotFound(id)) if id == app_id
    ));
    assert!(
        service
            .get_channel_detail(channel_id)
            .await?
            .oauth_apps
            .is_empty()
    );
    Ok(())
}

async fn verify_channel_delete_rejects_pending_oauth_cascade(
    db: &DatabaseConnection,
) -> TestResult {
    let tenant = Uuid::new_v4();
    seed_tenant(db, tenant, "channel-delete-oauth-cascade").await?;
    let service = selected_channel_service(db.clone());
    service.ensure_initial_default_channel(tenant).await?;
    let channel_id = service
        .get_default_channel(tenant)
        .await?
        .ok_or("missing default")?
        .channel
        .id;
    let successor_id = service
        .create_channel(CreateChannelInput {
            tenant_id: tenant,
            slug: "successor".into(),
            name: "Successor".into(),
            settings: None,
        })
        .await?
        .id;
    let app_id = Uuid::new_v4();
    execute(
        db,
        "INSERT INTO oauth_apps (id, tenant_id, name, slug) VALUES ($1, $2, 'App', 'app')",
        vec![app_id.into(), tenant.into()],
    )
    .await?;
    service
        .bind_oauth_app(
            channel_id,
            BindChannelOauthAppInput {
                oauth_app_id: app_id,
                role: None,
            },
        )
        .await?;

    let baseline = rustok_channel::read_resolution_invalidation_generation(db).await?;
    let gate = db.begin().await?;
    // Auth owns the parent and the cascaded binding until commit. The Channel
    // command must not wait on either while holding its own parent row.
    gate.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "DELETE FROM oauth_apps WHERE id = $1",
        [app_id.into()],
    ))
    .await?;
    let refused = tokio::time::timeout(
        Duration::from_secs(3),
        service.delete_channel(tenant, channel_id),
    )
    .await?;
    assert!(matches!(refused, Err(ChannelError::Conflict(_))));
    assert_eq!(
        rustok_channel::read_resolution_invalidation_generation(db).await?,
        baseline
    );
    assert_eq!(
        service
            .get_default_channel(tenant)
            .await?
            .ok_or("missing default after conflict")?
            .channel
            .id,
        channel_id
    );
    assert_eq!(
        service
            .get_channel_detail(channel_id)
            .await?
            .oauth_apps
            .len(),
        1
    );
    // A rejected command must release its locks before the Auth writer commits.
    gate.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT id FROM channels WHERE id = $1 FOR UPDATE NOWAIT",
        [channel_id.into()],
    ))
    .await?
    .ok_or("missing channel after conflict")?;
    gate.commit().await?;

    assert!(
        service
            .get_channel_detail(channel_id)
            .await?
            .oauth_apps
            .is_empty()
    );
    service.delete_channel(tenant, channel_id).await?;
    assert!(matches!(
        service.get_channel_for_tenant(tenant, channel_id).await,
        Err(ChannelError::NotFound(id)) if id == channel_id
    ));
    assert_eq!(
        service
            .get_default_channel(tenant)
            .await?
            .ok_or("missing promoted default")?
            .channel
            .id,
        successor_id
    );
    Ok(())
}

async fn verify_oauth_unbind_rejects_pending_auth_cascade(db: &DatabaseConnection) -> TestResult {
    let tenant = Uuid::new_v4();
    seed_tenant(db, tenant, "oauth-unbind-cascade").await?;
    let service = selected_channel_service(db.clone());
    let channel_id = service
        .create_channel(CreateChannelInput {
            tenant_id: tenant,
            slug: "unbind".into(),
            name: "Unbind".into(),
            settings: None,
        })
        .await?
        .id;
    let app_id = Uuid::new_v4();
    let other_app_id = Uuid::new_v4();
    for (id, slug) in [(app_id, "app"), (other_app_id, "other-app")] {
        execute(
            db,
            "INSERT INTO oauth_apps (id, tenant_id, name, slug) VALUES ($1, $2, 'App', $3)",
            vec![id.into(), tenant.into(), slug.into()],
        )
        .await?;
    }
    let binding = service
        .bind_oauth_app(
            channel_id,
            BindChannelOauthAppInput {
                oauth_app_id: app_id,
                role: None,
            },
        )
        .await?;
    let other_binding = service
        .bind_oauth_app(
            channel_id,
            BindChannelOauthAppInput {
                oauth_app_id: other_app_id,
                role: None,
            },
        )
        .await?;

    // A selected provider returning a different, valid parent in the same
    // namespace is not evidence for this binding. Neither that response nor
    // a missing provider may change the association or generation.
    use rustok_auth_ports::{OAuthApplicationReference, OAuthApplicationReferencePort};
    struct SubstitutedParent(Uuid);
    #[async_trait::async_trait]
    impl OAuthApplicationReferencePort for SubstitutedParent {
        type Transaction = sea_orm::DatabaseTransaction;
        type StorageError = sea_orm::DbErr;
        async fn lock_active_oauth_application(
            &self,
            _txn: &Self::Transaction,
            _ns: Uuid,
            _id: Uuid,
        ) -> Result<Option<OAuthApplicationReference>, Self::StorageError> {
            Ok(None)
        }
        async fn pin_oauth_application_references(
            &self,
            _txn: &Self::Transaction,
            ns: Uuid,
            _ids: &[Uuid],
        ) -> Result<Option<Vec<OAuthApplicationReference>>, Self::StorageError> {
            Ok(Some(vec![OAuthApplicationReference {
                namespace_id: ns,
                app_id: self.0,
            }]))
        }
    }
    let baseline = rustok_channel::read_resolution_invalidation_generation(db).await?;
    let missing = ChannelService::new(db.clone());
    assert!(matches!(
        missing
            .revoke_oauth_app_binding(channel_id, binding.id)
            .await,
        Err(ChannelError::OAuthReferenceUnavailable)
    ));
    let forged = service
        .clone()
        .with_oauth_reference(Some(std::sync::Arc::new(SubstitutedParent(other_app_id))));
    assert!(matches!(
        forged
            .revoke_oauth_app_binding(channel_id, binding.id)
            .await,
        Err(ChannelError::OAuthReferenceInvalid)
    ));
    assert_eq!(
        service
            .get_channel_detail(channel_id)
            .await?
            .oauth_apps
            .len(),
        2
    );
    assert_eq!(
        rustok_channel::read_resolution_invalidation_generation(db).await?,
        baseline
    );

    // Auth can own the app before its cascade reaches the binding. The owner
    // must reject before touching the binding or the global generation row.
    let gate = db.begin().await?;
    gate.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT id FROM oauth_apps WHERE id = $1 FOR UPDATE",
        [app_id.into()],
    ))
    .await?
    .ok_or("missing app")?;
    let baseline = rustok_channel::read_resolution_invalidation_generation(db).await?;
    let refused = tokio::time::timeout(
        Duration::from_secs(3),
        service.revoke_oauth_app_binding(channel_id, binding.id),
    )
    .await?;
    assert!(matches!(refused, Err(ChannelError::Conflict(_))));
    assert_eq!(
        rustok_channel::read_resolution_invalidation_generation(db).await?,
        baseline
    );
    assert_eq!(
        service
            .get_channel_detail(channel_id)
            .await?
            .oauth_apps
            .len(),
        2
    );
    // An unrelated binding on the same channel must not be blocked by this app.
    let removed = tokio::time::timeout(
        Duration::from_secs(3),
        service.revoke_oauth_app_binding(channel_id, other_binding.id),
    )
    .await??;
    assert_eq!(removed.id, other_binding.id);

    gate.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE oauth_apps SET is_active = FALSE WHERE id = $1",
        [app_id.into()],
    ))
    .await?;
    gate.commit().await?;
    // Revocation does not require an active app; only new binding writes do.
    let removed = service
        .revoke_oauth_app_binding(channel_id, binding.id)
        .await?;
    assert_eq!(removed.id, binding.id);
    assert!(
        service
            .get_channel_detail(channel_id)
            .await?
            .oauth_apps
            .is_empty()
    );
    assert!(matches!(
        service.revoke_oauth_app_binding(channel_id, binding.id).await,
        Err(ChannelError::NotFound(id)) if id == binding.id
    ));
    assert!(
        db.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT id FROM oauth_apps WHERE id = $1",
            [app_id.into()],
        ))
        .await?
        .is_some()
    );
    Ok(())
}

async fn verify_oauth_binding_tenant_scope(db: &DatabaseConnection) -> TestResult {
    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    seed_tenant(db, tenant, "oauth-scope").await?;
    seed_tenant(db, other, "oauth-scope-other").await?;
    let service = selected_channel_service(db.clone());
    let channel = service
        .create_channel(CreateChannelInput {
            tenant_id: tenant,
            slug: "oauth".into(),
            name: "OAuth".into(),
            settings: None,
        })
        .await?;
    let app = Uuid::new_v4();
    let foreign_app = Uuid::new_v4();
    for (id, tenant_id) in [(app, tenant), (foreign_app, other)] {
        execute(
            db,
            "INSERT INTO oauth_apps (id, tenant_id, name, slug) VALUES ($1, $2, 'App', 'app')",
            vec![id.into(), tenant_id.into()],
        )
        .await?;
    }
    let binding = service
        .bind_oauth_app(
            channel.id,
            BindChannelOauthAppInput {
                oauth_app_id: app,
                role: None,
            },
        )
        .await?;
    let baseline = rustok_channel::read_resolution_invalidation_generation(db).await?;
    for (sql, values) in [
        (
            "INSERT INTO channel_oauth_apps (id, channel_id, oauth_app_id) VALUES ($1, $2, $3)",
            vec![Uuid::new_v4().into(), channel.id.into(), foreign_app.into()],
        ),
        (
            "UPDATE channel_oauth_apps SET oauth_app_id = $1 WHERE id = $2",
            vec![foreign_app.into(), binding.id.into()],
        ),
        (
            "UPDATE oauth_apps SET tenant_id = $1 WHERE id = $2",
            vec![other.into(), app.into()],
        ),
    ] {
        let error = expect_rejected(db, sql, values).await;
        assert!(
            error.contains("fk_channel_oauth_apps_tenant_app"),
            "{error}"
        );
    }
    assert_eq!(
        rustok_channel::read_resolution_invalidation_generation(db).await?,
        baseline
    );

    let manager = SchemaManager::new(db);
    let migration = rustok_channel::migrations::migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20261213_000021_enforce_oauth_binding_tenant_scope")
        .ok_or("missing OAuth binding scope migration")?;
    migration.down(&manager).await?;
    let update = "UPDATE channel_oauth_apps SET oauth_app_id = $1 WHERE id = $2";
    execute(db, update, vec![foreign_app.into(), binding.id.into()]).await?;
    assert!(migration.up(&manager).await.is_err());
    execute(db, update, vec![app.into(), binding.id.into()]).await?;
    migration.up(&manager).await?;
    assert_eq!(
        service
            .get_channel_detail(channel.id)
            .await?
            .oauth_apps
            .len(),
        1
    );
    execute(db, "DELETE FROM oauth_apps WHERE id = $1", vec![app.into()]).await?;
    assert!(
        service
            .get_channel_detail(channel.id)
            .await?
            .oauth_apps
            .is_empty()
    );
    assert!(
        db.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT id FROM oauth_apps WHERE id = $1",
            [foreign_app.into()],
        ))
        .await?
        .is_some()
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database (RUSTOK_MIGRATION_SMOKE_ADMIN_URL)"]
async fn channel_write_reference_port_pins_identity_until_consumer_commit() -> TestResult {
    let admin_url = env::var("RUSTOK_MIGRATION_SMOKE_ADMIN_URL")?;
    let name = unique_postgres_database_name("channel_write_reference");
    with_postgres_database(&admin_url, &name, |fixture| async move {
        let db = fixture.connection();
        install_owner_schema(&db).await?;
        verify_consumer_identity_write_fence(&db).await
    })
    .await?;
    Ok(())
}

async fn verify_consumer_identity_write_fence(db: &DatabaseConnection) -> TestResult {
    let tenant = Uuid::new_v4();
    seed_tenant(db, tenant, "consumer-identity-fence").await?;
    let service = selected_channel_service(db.clone());
    let channel_id = service
        .create_channel(CreateChannelInput {
            tenant_id: tenant,
            slug: "consumer".into(),
            name: "Consumer".into(),
            settings: None,
        })
        .await?
        .id;

    let reference = rustok_channel::ports::in_process_channel_write_reference_port();
    let inactive = service
        .create_channel(CreateChannelInput {
            tenant_id: tenant,
            slug: "retired".into(),
            name: "Retired".into(),
            settings: None,
        })
        .await?
        .id;
    service.set_channel_active(tenant, inactive, false).await?;
    let retiring_write = db.begin().await?;
    let retired = reference
        .lock_channel_reference(&retiring_write, tenant, ChannelSelection::Id(inactive))
        .await?;
    assert_eq!(retired.slug, "retired");
    retiring_write.rollback().await?;
    let consumer = db.begin().await?;
    let identity = reference
        .lock_channel_reference(&consumer, tenant, ChannelSelection::Slug("consumer".into()))
        .await?;
    assert_eq!(identity.id, channel_id);
    assert_eq!(identity.slug, "consumer");

    // The consumer retains the referenced key through its own commit.
    let competing = db.begin().await?;
    let lock = competing
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT id FROM channels WHERE id = $1 FOR UPDATE NOWAIT",
            [channel_id.into()],
        ))
        .await;
    assert!(lock.is_err());
    competing.rollback().await?;
    consumer.commit().await?;

    let deleting = db.begin().await?;
    deleting
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "DELETE FROM channels WHERE id = $1",
            [channel_id.into()],
        ))
        .await?;
    let consumer = db.begin().await?;
    let refused = tokio::time::timeout(
        Duration::from_secs(3),
        reference.lock_channel_reference(
            &consumer,
            tenant,
            ChannelSelection::IdAndSlug {
                id: channel_id,
                slug: "consumer".into(),
            },
        ),
    )
    .await?;
    assert!(matches!(
        refused,
        Err(ChannelWriteReferenceError::RetryTransaction(_))
    ));
    consumer.rollback().await?;
    deleting.commit().await?;

    let retry = db.begin().await?;
    assert!(matches!(
        reference
            .lock_channel_reference(&retry, tenant, ChannelSelection::Id(channel_id),)
            .await,
        Err(ChannelWriteReferenceError::InvalidReference(_))
    ));
    retry.rollback().await?;
    Ok(())
}

async fn verify_binding_replay_preserves_generation(db: &DatabaseConnection) -> TestResult {
    use rustok_channel::read_resolution_invalidation_generation;

    let tenant = Uuid::new_v4();
    seed_tenant(db, tenant, "binding-replay").await?;
    let service = selected_channel_service(db.clone());
    service.ensure_initial_default_channel(tenant).await?;
    let channel_id = service
        .get_default_channel(tenant)
        .await?
        .ok_or("missing default")?
        .channel
        .id;
    let app_id = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO oauth_apps (id, tenant_id, name, slug) VALUES ($1, $2, 'App', 'app')",
        [app_id.into(), tenant.into()],
    ))
    .await?;
    let oauth_input = |role: Option<&str>| BindChannelOauthAppInput {
        oauth_app_id: app_id,
        role: role.map(str::to_owned),
    };
    let oauth = service
        .bind_oauth_app(channel_id, oauth_input(Some("reader")))
        .await?;
    let generation = read_resolution_invalidation_generation(db).await?;

    assert_eq!(
        service
            .bind_oauth_app(channel_id, oauth_input(Some("reader")))
            .await?,
        oauth
    );
    assert_eq!(
        read_resolution_invalidation_generation(db).await?,
        generation
    );

    use rustok_channel::BindingExpectation;
    let oauth_expected = || BindingExpectation::Existing {
        id: oauth.id,
        value: oauth.role.clone(),
    };
    let generation = read_resolution_invalidation_generation(db).await?;
    assert!(matches!(
        service
            .bind_oauth_app_checked(
                channel_id,
                oauth_input(None),
                Some(BindingExpectation::Missing)
            )
            .await,
        Err(ChannelError::Conflict(_))
    ));
    assert_eq!(
        read_resolution_invalidation_generation(db).await?,
        generation
    );
    let before_change = generation;
    let changed = service
        .bind_oauth_app_checked(channel_id, oauth_input(None), Some(oauth_expected()))
        .await?;
    assert_eq!(changed.id, oauth.id);
    assert!(changed.role.is_none());
    let generation = read_resolution_invalidation_generation(db).await?;
    assert!(generation > before_change);
    assert!(matches!(
        service
            .bind_oauth_app_checked(
                channel_id,
                oauth_input(Some("reader")),
                Some(oauth_expected())
            )
            .await,
        Err(ChannelError::Conflict(_))
    ));
    assert_eq!(
        read_resolution_invalidation_generation(db).await?,
        generation
    );
    assert!(matches!(
        service.revoke_oauth_app_binding_checked(channel_id, oauth.id, Some(oauth_expected())).await,
        Err(error) if error.is_stale_binding_edit()
    ));
    assert_eq!(
        read_resolution_invalidation_generation(db).await?,
        generation
    );
    service
        .revoke_oauth_app_binding_checked(
            channel_id,
            oauth.id,
            Some(BindingExpectation::Existing {
                id: oauth.id,
                value: None,
            }),
        )
        .await?;
    let new_oauth = service
        .bind_oauth_app_checked(
            channel_id,
            oauth_input(Some("reader")),
            Some(BindingExpectation::Missing),
        )
        .await?;
    assert_ne!(new_oauth.id, oauth.id);
    let generation = read_resolution_invalidation_generation(db).await?;
    assert!(matches!(
        service
            .bind_oauth_app_checked(channel_id, oauth_input(None), Some(oauth_expected()))
            .await,
        Err(ChannelError::Conflict(_))
    ));
    assert_eq!(
        read_resolution_invalidation_generation(db).await?,
        generation
    );

    Ok(())
}

fn web_target(host: &str, is_primary: bool) -> CreateChannelTargetInput {
    CreateChannelTargetInput {
        target_type: "web_domain".into(),
        value: host.into(),
        is_primary,
        settings: None,
    }
}

async fn verify_policy_rule_write_order(db: &DatabaseConnection) -> TestResult {
    let tenant_id = Uuid::new_v4();
    seed_tenant(db, tenant_id, "rule-write-order").await?;
    let service = selected_channel_service(db.clone());
    service.ensure_initial_default_channel(tenant_id).await?;
    let retained = service
        .get_default_channel(tenant_id)
        .await?
        .ok_or("missing default")?
        .channel
        .id;
    let retired = service
        .create_channel(CreateChannelInput {
            tenant_id,
            slug: "retired".into(),
            name: "Retired".into(),
            settings: None,
        })
        .await?
        .id;
    let set_id = service
        .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
            tenant_id,
            slug: "routes".into(),
            name: "Routes".into(),
            is_active: true,
        })
        .await?
        .id;

    let create_rule = |channel_id, host: &str, priority| CreateChannelResolutionRuleInput {
        priority,
        is_active: true,
        definition: ChannelResolutionRuleDefinition {
            predicates: vec![ResolutionPredicate::HostEquals(host.into())],
            action: ResolutionAction::ResolveToChannel { channel_id },
        },
    };
    let kept_rule = service
        .create_resolution_rule(set_id, create_rule(retained, "initial.example.test", 70))
        .await?
        .id;
    let dropped_rule = service
        .create_resolution_rule(set_id, create_rule(retired, "retired.example.test", 80))
        .await?
        .id;

    let gate = db.begin().await?;
    let gate_pid: i32 = gate.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT pg_backend_pid() AS pid FROM channel_resolution_policy_rules WHERE id = $1 FOR UPDATE",
        [kept_rule.into()],
    )).await?.ok_or("missing policy rule")?.try_get("", "pid")?;
    let host_editor = service.clone();
    let host_patch = spawn_fixture_task(async move {
        host_editor
            .update_resolution_rule(
                set_id,
                kept_rule,
                patch_rule(Some("renamed.example.test"), None),
            )
            .await
    });
    let host_pid = wait_for_blocked_backend(db, gate_pid, None).await?;
    let locale_editor = service.clone();
    let locale_patch = spawn_fixture_task(async move {
        locale_editor
            .update_resolution_rule(set_id, kept_rule, patch_rule(None, Some("fr")))
            .await
    });
    wait_for_blocked_backend(db, host_pid, Some("advisory")).await?;
    gate.commit().await?;
    join_fixture_task(host_patch).await??;
    assert_eq!(
        join_fixture_task(locale_patch)
            .await??
            .definition
            .predicates,
        vec![
            ResolutionPredicate::HostEquals("renamed.example.test".into()),
            ResolutionPredicate::LocaleEquals("fr".into()),
        ],
    );

    let stale = service
        .update_resolution_rule(
            set_id,
            kept_rule,
            patch_rule(Some("stale.example.test"), None),
        )
        .await
        .unwrap_err();
    assert!(stale.is_stale_rule_field());
    assert!(stale.to_string().contains("host_equals"));

    // A channel deletion cascades to its rules. Reorder must validate its
    // submitted permutation after that deletion, without updating survivors.
    let gate = db.begin().await?;
    let gate_pid: i32 = gate
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid FROM channels WHERE id = $1 FOR UPDATE",
            [retired.into()],
        ))
        .await?
        .ok_or("missing retiring channel")?
        .try_get("", "pid")?;
    let deleter = service.clone();
    let delete =
        spawn_fixture_task(async move { deleter.delete_channel(tenant_id, retired).await });
    let deleter_pid = wait_for_blocked_backend(db, gate_pid, None).await?;
    let reorderer = service.clone();
    let reorder = spawn_fixture_task(async move {
        reorderer
            .reorder_resolution_rules(
                set_id,
                ReorderChannelResolutionRulesInput {
                    expected_rule_ids: vec![kept_rule, dropped_rule],
                    rule_ids: vec![dropped_rule, kept_rule],
                },
            )
            .await
    });
    wait_for_blocked_backend(db, deleter_pid, Some("advisory")).await?;
    gate.commit().await?;
    join_fixture_task(delete).await??;
    assert!(
        join_fixture_task(reorder)
            .await?
            .unwrap_err()
            .is_stale_rule_order()
    );
    let rules = service.list_active_resolution_rules(tenant_id).await?;
    assert_eq!(rules.len(), 1);
    assert_eq!((rules[0].id, rules[0].priority), (kept_rule, 70));
    Ok(())
}

fn patch_rule(host: Option<&str>, locale: Option<&str>) -> UpdateChannelResolutionRuleInput {
    UpdateChannelResolutionRuleInput {
        priority: None,
        is_active: None,
        action_channel_id: None,
        host_equals: host
            .map(|value| ChannelRuleFieldEdit::new("initial.example.test".into(), value.into())),
        host_suffix: None,
        oauth_app_id: None,
        surface: None,
        locale: locale.map(|value| ChannelRuleFieldEdit::new(String::new(), value.into())),
    }
}

async fn verify_policy_activation_locks_before_generation(
    db: &DatabaseConnection,
    create: bool,
) -> TestResult {
    let tenant_id = Uuid::new_v4();
    seed_tenant(
        db,
        tenant_id,
        if create {
            "policy-create-order"
        } else {
            "policy-activation-order"
        },
    )
    .await?;
    let service = selected_channel_service(db.clone());
    let previous = service
        .create_resolution_policy_set(policy_set(tenant_id, "previous", true))
        .await?;
    let target = service
        .create_resolution_policy_set(policy_set(tenant_id, "target", false))
        .await?;

    // A rename holds a policy row before it can advance the resolution
    // generation. Pause activation on that row and verify it has not already
    // taken the generation lock in the opposite order.
    let gate = db.begin().await?;
    let blocked_id = if create { previous.id } else { target.id };
    let gate_pid: i32 = gate.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT pg_backend_pid() AS pid FROM channel_resolution_policy_sets WHERE id = $1 FOR UPDATE",
        [blocked_id.into()],
    )).await?.ok_or("missing policy set")?.try_get("", "pid")?;
    let activator = service.clone();
    let activation = spawn_fixture_task(async move {
        if create {
            activator
                .create_resolution_policy_set(policy_set(tenant_id, "new", true))
                .await
        } else {
            activator.set_active_resolution_policy_set(target.id).await
        }
    });
    wait_for_blocked_backend(db, gate_pid, None).await?;
    let generation = gate.query_one_raw(Statement::from_string(
        DbBackend::Postgres,
        "SELECT generation FROM channel_resolution_invalidation_state WHERE scope = 'resolution' FOR UPDATE NOWAIT",
    )).await?;
    assert!(generation.is_some());
    gate.commit().await?;

    let activated = join_fixture_task(activation).await??;
    assert!(activated.is_active);
    assert_eq!(activated.slug, if create { "new" } else { "target" });
    assert!(
        !service
            .get_resolution_policy_set(previous.id)
            .await?
            .is_active
    );
    Ok(())
}

async fn verify_policy_rename_takes_generation_before_translation_clock(
    db: &DatabaseConnection,
) -> TestResult {
    let tenant_id = Uuid::new_v4();
    seed_tenant(db, tenant_id, "policy-rename-order").await?;
    let service = selected_channel_service(db.clone());
    let set = service
        .create_resolution_policy_set(policy_set(tenant_id, "routes", true))
        .await?;

    // Creation locks the generation before writing the localized name. A
    // concurrent rename waiting on the generation must not own the clock.
    let gate = db.begin().await?;
    let gate_pid: i32 = gate.query_one_raw(Statement::from_string(
        DbBackend::Postgres,
        "SELECT pg_backend_pid() AS pid FROM channel_resolution_invalidation_state WHERE scope = 'resolution' FOR UPDATE",
    )).await?.ok_or("missing resolution generation")?.try_get("", "pid")?;
    let rename = spawn_fixture_task(async move {
        service
            .rename_resolution_policy_set(tenant_id, set.id, "Renamed")
            .await
    });
    wait_for_blocked_backend(db, gate_pid, None).await?;
    let clock = gate
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT position FROM channel_translation_clock WHERE tenant_id = $1 FOR UPDATE NOWAIT",
            [tenant_id.into()],
        ))
        .await?;
    assert!(clock.is_some());
    gate.commit().await?;
    assert_eq!(join_fixture_task(rename).await??.name, "Renamed");
    Ok(())
}

fn policy_set(
    tenant_id: Uuid,
    slug: &str,
    is_active: bool,
) -> CreateChannelResolutionPolicySetInput {
    CreateChannelResolutionPolicySetInput {
        tenant_id,
        slug: slug.into(),
        name: slug.into(),
        is_active,
    }
}

async fn verify_resolution_reads_one_committed_snapshot(db: &DatabaseConnection) -> TestResult {
    let tenant = Uuid::new_v4();
    seed_tenant(db, tenant, "resolution-snapshot").await?;
    let service = selected_channel_service(db.clone());
    service.ensure_initial_default_channel(tenant).await?;
    let default = service
        .get_default_channel(tenant)
        .await?
        .ok_or("missing default channel")?
        .channel
        .id;
    let target = service
        .add_target(default, web_target("snapshot.example.test", true))
        .await?;

    // Pause hydration on the targets table after selection has read the
    // old active default. Publish both changes together while it is paused.
    let gate = db.begin().await?;
    gate.execute_unprepared("LOCK TABLE channel_targets IN ACCESS EXCLUSIVE MODE")
        .await?;
    let gate_pid: i32 = gate
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid",
        ))
        .await?
        .ok_or("missing gate backend")?
        .try_get("", "pid")?;
    let resolver = ChannelResolver::new(db.clone());
    let facts = RequestFacts {
        tenant_id: tenant,
        ..Default::default()
    };
    let reader = resolver.clone();
    let pending_facts = facts.clone();
    let read = spawn_fixture_task(async move { reader.resolve(&pending_facts).await });
    wait_for_blocked_backend(db, gate_pid, None).await?;

    gate.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE channels SET is_active = FALSE, is_default = FALSE WHERE id = $1",
        [default.into()],
    ))
    .await?;
    gate.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE channel_targets SET value = 'changed.example.test' WHERE id = $1",
        [target.id.into()],
    ))
    .await?;
    gate.commit().await?;

    let old = join_fixture_task(read).await??;
    assert_eq!(old.source, Some(ChannelResolutionOrigin::Default));
    let detail = old.detail.ok_or("in-flight decision lost its snapshot")?;
    assert_eq!(detail.channel.id, default);
    assert!(detail.channel.is_active);
    assert_eq!(detail.targets.len(), 1);
    assert_eq!(detail.targets[0].value, "snapshot.example.test");
    assert!(resolver.resolve(&facts).await?.detail.is_none());
    Ok(())
}

async fn verify_catalog_reads_one_committed_snapshot(
    db: &DatabaseConnection,
    admin_catalog: bool,
) -> TestResult {
    let tenant = Uuid::new_v4();
    let slug = if admin_catalog {
        "admin-snapshot"
    } else {
        "page-snapshot"
    };
    seed_tenant(db, tenant, slug).await?;
    let service = selected_channel_service(db.clone());
    service.ensure_initial_default_channel(tenant).await?;
    let channel_id = service
        .get_default_channel(tenant)
        .await?
        .ok_or("missing default channel")?
        .channel
        .id;
    let target = service
        .add_target(channel_id, web_target("snapshot.example.test", true))
        .await?;

    let gate = db.begin().await?;
    gate.execute_unprepared("LOCK TABLE channel_targets IN ACCESS EXCLUSIVE MODE")
        .await?;
    let gate_pid: i32 = gate
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid",
        ))
        .await?
        .ok_or("missing gate backend")?
        .try_get("", "pid")?;

    let reader = service.clone();
    let read = spawn_fixture_task(async move {
        if admin_catalog {
            let catalog = reader
                .read_admin_catalog(tenant, rustok_channel::ChannelBootstrapRequest::default())
                .await?;
            Ok::<_, ChannelError>((catalog.channels, catalog.channel_page.total))
        } else {
            reader.list_channel_details_page(tenant, 1, 20, false).await
        }
    });
    wait_for_blocked_backend(db, gate_pid, None).await?;

    gate.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE channels SET is_active = FALSE, is_default = FALSE WHERE id = $1",
        [channel_id.into()],
    ))
    .await?;
    gate.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE channel_targets SET value = 'changed.example.test' WHERE id = $1",
        [target.id.into()],
    ))
    .await?;
    gate.commit().await?;

    let (old, total) = join_fixture_task(read).await??;
    assert_eq!(total, 1);
    assert_eq!(old.len(), 1);
    assert_eq!(old[0].channel.id, channel_id);
    assert!(old[0].channel.is_active);
    assert_eq!(old[0].targets.len(), 1);
    assert_eq!(old[0].targets[0].value, "snapshot.example.test");

    if admin_catalog {
        let fresh = service
            .read_admin_catalog(tenant, rustok_channel::ChannelBootstrapRequest::default())
            .await?;
        assert_eq!(fresh.channel_page.total, 1);
        assert_eq!(fresh.channels.len(), 1);
        assert!(!fresh.channels[0].channel.is_active);
        assert_eq!(fresh.channels[0].targets[0].value, "changed.example.test");
    } else {
        let (fresh, total) = service
            .list_channel_details_page(tenant, 1, 20, false)
            .await?;
        assert_eq!(total, 0);
        assert!(fresh.is_empty());
    }
    Ok(())
}

async fn verify_translation_listing_reads_one_committed_snapshot(
    db: &DatabaseConnection,
) -> TestResult {
    use rustok_api::{PortActor, PortContext, TenantLocale};
    use rustok_channel::translation_target::register_channel_translation_target_provider;
    use rustok_core::ModuleRuntimeExtensions;
    use rustok_translation_targets::{
        ListTranslationResourcesRequest, OwnerSlug, ResourceKind, translation_target_registry,
    };

    let tenant = Uuid::new_v4();
    seed_tenant(db, tenant, "translation-list-snapshot").await?;
    let service =
        selected_channel_service(db.clone()).with_effective_locale(TenantLocale::new("en")?.into());
    let channel = service
        .create_channel(CreateChannelInput {
            tenant_id: tenant,
            slug: "shop".into(),
            name: "Old name".into(),
            settings: None,
        })
        .await?;
    let policy = service
        .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
            tenant_id: tenant,
            slug: "policy".into(),
            name: "Policy".into(),
            is_active: false,
        })
        .await?;
    let mut extensions = ModuleRuntimeExtensions::default();
    register_channel_translation_target_provider(&mut extensions, service.clone())?;
    let provider = translation_target_registry(&extensions)
        .expect("translation target registry")
        .get(
            &OwnerSlug::new("channel")?,
            &ResourceKind::new("control_plane_copy")?,
        )
        .expect("Channel translation provider");
    let context = || {
        PortContext::new(
            tenant.to_string(),
            PortActor::system(),
            "en",
            "list-snapshot",
        )
        .with_deadline(Duration::from_secs(30))
    };
    let request = ListTranslationResourcesRequest {
        source_locale: TenantLocale::new("en")?,
        target_locale: TenantLocale::new("fr")?,
        cursor: None,
        limit: 2,
    };

    // Pause the second owner-kind lookup, after the channel query has
    // established the snapshot but before it hydrates the channel name.
    let gate = db.begin().await?;
    gate.execute_unprepared("LOCK TABLE channel_resolution_policy_sets IN ACCESS EXCLUSIVE MODE")
        .await?;
    let gate_pid: i32 = gate
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid",
        ))
        .await?
        .ok_or("missing gate backend")?
        .try_get("", "pid")?;
    let reader = provider.clone();
    let read_context = context();
    let read_request = request.clone();
    let read =
        spawn_fixture_task(async move { reader.list_resources(read_context, read_request).await });
    wait_for_blocked_backend(db, gate_pid, None).await?;
    tokio::time::timeout(
        Duration::from_secs(10),
        service.update_channel(
            tenant,
            channel.id,
            UpdateChannelInput {
                name: Some("New name".into()),
                settings: None,
            },
        ),
    )
    .await??;
    gate.commit().await?;

    let old = join_fixture_task(read).await??;
    assert_eq!(old.resources.len(), 2);
    assert_eq!(old.resources[0].display_label, "Old name");
    assert!(old.next_cursor.is_none());
    let fresh = provider.list_resources(context(), request.clone()).await?;
    assert_eq!(fresh.resources[0].display_label, "New name");
    assert_ne!(
        old.resources[0].resource_revision,
        fresh.resources[0].resource_revision
    );

    // Inventory also spans the two owner tables. A deletion committed during
    // the second lookup must not create a mixed-snapshot baseline page.
    let gate = db.begin().await?;
    gate.execute_unprepared("LOCK TABLE channel_resolution_policy_sets IN ACCESS EXCLUSIVE MODE")
        .await?;
    let gate_pid: i32 = gate
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid",
        ))
        .await?
        .ok_or("missing gate backend")?
        .try_get("", "pid")?;
    let reader = provider.clone();
    let read_context = context();
    let read_request = request.clone();
    let read = spawn_fixture_task(async move {
        reader
            .list_inventory_resources(read_context, read_request)
            .await
    });
    wait_for_blocked_backend(db, gate_pid, None).await?;
    gate.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "DELETE FROM channel_resolution_policy_sets WHERE tenant_id = $1 AND id = $2",
        [tenant.into(), policy.id.into()],
    ))
    .await?;
    gate.commit().await?;

    let old = join_fixture_task(read).await??;
    assert_eq!(old.changes.len(), 2);
    assert!(old.next_cursor.is_none());
    let fresh = provider
        .list_inventory_resources(context(), request)
        .await?;
    assert_eq!(fresh.changes.len(), 1);
    assert_eq!(fresh.changes[0].identity, old.changes[0].identity);
    Ok(())
}

async fn wait_for_blocked_backend(
    db: &DatabaseConnection,
    blocker_pid: i32,
    wait_event: Option<&str>,
) -> TestResult<i32> {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let waiting = db
                .query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT pid FROM pg_stat_activity WHERE datname = current_database() \
                 AND CAST($1 AS INTEGER) = ANY(pg_blocking_pids(pid)) \
                 AND ($2::text IS NULL OR wait_event = $2) LIMIT 1",
                    [blocker_pid.into(), wait_event.map(str::to_string).into()],
                ))
                .await?;
            if let Some(waiting) = waiting {
                return Ok(waiting.try_get("", "pid")?);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .map_err(|_| "expected PostgreSQL lock wait did not occur")?
}

async fn seed_tenant(db: &DatabaseConnection, tenant_id: Uuid, slug: &str) -> TestResult {
    execute(
        db,
        "INSERT INTO tenants (id, name, slug) VALUES ($1, $2, $3)",
        vec![
            tenant_id.into(),
            format!("{slug} tenant").into(),
            slug.to_string().into(),
        ],
    )
    .await
}

async fn execute(db: &DatabaseConnection, sql: &str, values: Vec<Value>) -> TestResult {
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        sql,
        values,
    ))
    .await?;
    Ok(())
}

/// Runs a statement the schema is expected to reject and returns the driver
/// message, so a test can assert which constraint did the rejecting.
async fn expect_rejected(db: &DatabaseConnection, sql: &str, values: Vec<Value>) -> String {
    match db
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            sql,
            values,
        ))
        .await
    {
        Ok(_) => panic!("statement should have been rejected by the schema: {sql}"),
        Err(error) => error.to_string(),
    }
}

async fn count_rows(db: &DatabaseConnection, sql: &str, values: Vec<Value>) -> TestResult<i64> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            sql,
            values,
        ))
        .await?
        .ok_or("count query returned no row")?;
    Ok(row.try_get::<i64>("", "count")?)
}

async fn verify_up_invariants(db: &DatabaseConnection) -> TestResult {
    let tenant = Uuid::new_v4();
    let other_tenant = Uuid::new_v4();
    seed_tenant(db, tenant, "tenant").await?;
    seed_tenant(db, other_tenant, "other").await?;

    let service = selected_channel_service(db.clone());
    let first = service
        .create_channel(rustok_channel::CreateChannelInput {
            tenant_id: tenant,
            slug: "first".to_string(),
            name: "First".to_string(),
            settings: None,
        })
        .await?;
    let second = service
        .create_channel(rustok_channel::CreateChannelInput {
            tenant_id: tenant,
            slug: "second".to_string(),
            name: "Second".to_string(),
            settings: None,
        })
        .await?;
    let foreign = service
        .create_channel(rustok_channel::CreateChannelInput {
            tenant_id: other_tenant,
            slug: "foreign".to_string(),
            name: "Foreign".to_string(),
            settings: None,
        })
        .await?;

    // 1. One default channel per tenant, enforced by the partial unique index.
    let message = expect_rejected(
        db,
        "UPDATE channels SET is_default = true WHERE id = $1",
        vec![second.id.into()],
    )
    .await;
    assert!(
        message.contains("uq_channels_tenant_default"),
        "a second default channel must be rejected by uq_channels_tenant_default, got: {message}"
    );

    let message = expect_rejected(
        db,
        "UPDATE channels SET is_active = false WHERE id = $1",
        vec![first.id.into()],
    )
    .await;
    assert!(message.contains("ck_channels_default_active"));
    let message = expect_rejected(
        db,
        "INSERT INTO channels (id, tenant_id, slug, is_active, is_default)
         VALUES ($1, $2, 'invalid-default', false, true)",
        vec![Uuid::new_v4().into(), tenant.into()],
    )
    .await;
    assert!(message.contains("ck_channels_default_active"));

    // 2. A target must carry a tenant (the denormalized column is NOT NULL).
    let message = expect_rejected(
        db,
        "INSERT INTO channel_targets (id, channel_id, target_type, value)
         VALUES ($1, $2, 'web_domain', 'untenanted.example.test')",
        vec![Uuid::new_v4().into(), first.id.into()],
    )
    .await;
    assert!(
        message.contains("tenant_id"),
        "channel_targets.tenant_id must be NOT NULL, got: {message}"
    );

    // 3. A target can only point at a channel of its own tenant (composite FK).
    let message = expect_rejected(
        db,
        "INSERT INTO channel_targets (id, channel_id, tenant_id, target_type, value)
         VALUES ($1, $2, $3, 'web_domain', 'cross-tenant.example.test')",
        vec![Uuid::new_v4().into(), first.id.into(), other_tenant.into()],
    )
    .await;
    assert!(
        message.contains("fk_channel_targets_tenant_channel"),
        "the composite (tenant_id, channel_id) FK must reject a foreign channel, got: {message}"
    );

    // 4. One web host per tenant, and the same host stays available to other tenants.
    execute(
        db,
        "INSERT INTO channel_targets (id, channel_id, tenant_id, target_type, value, is_primary)
         VALUES ($1, $2, $3, 'web_domain', 'shop.example.test', true)",
        vec![Uuid::new_v4().into(), first.id.into(), tenant.into()],
    )
    .await?;
    let message = expect_rejected(
        db,
        "INSERT INTO channel_targets (id, channel_id, tenant_id, target_type, value, is_primary)
         VALUES ($1, $2, $3, 'web_domain', 'shop.example.test', false)",
        vec![Uuid::new_v4().into(), second.id.into(), tenant.into()],
    )
    .await;
    assert!(
        message.contains("uq_channel_targets_tenant_host"),
        "a host claimed twice in one tenant must be rejected by uq_channel_targets_tenant_host, got: {message}"
    );
    execute(
        db,
        "INSERT INTO channel_targets (id, channel_id, tenant_id, target_type, value)
         VALUES ($1, $2, $3, 'web_domain', 'shop.example.test')",
        vec![
            Uuid::new_v4().into(),
            foreign.id.into(),
            other_tenant.into(),
        ],
    )
    .await?;

    // 5. One primary target per channel, independent of the write that sets it.
    let message = expect_rejected(
        db,
        "INSERT INTO channel_targets (id, channel_id, tenant_id, target_type, value, is_primary)
         VALUES ($1, $2, $3, 'mobile_app', 'com.example.app', true)",
        vec![Uuid::new_v4().into(), first.id.into(), tenant.into()],
    )
    .await;
    assert!(
        message.contains("uq_channel_targets_channel_primary"),
        "a second primary target must be rejected by uq_channel_targets_channel_primary, got: {message}"
    );

    // 6. Deleting a channel cascades to its targets (same statement the owner uses).
    execute(
        db,
        "DELETE FROM channels WHERE id = $1",
        vec![first.id.into()],
    )
    .await?;
    let remaining = count_rows(
        db,
        "SELECT count(*) AS count FROM channel_targets WHERE channel_id = $1",
        vec![first.id.into()],
    )
    .await?;
    assert_eq!(
        remaining, 0,
        "the composite FK and the channel FK must cascade target rows away with the channel"
    );

    Ok(())
}

async fn verify_target_identity_migration(db: &DatabaseConnection) -> TestResult {
    let tenant = Uuid::new_v4();
    seed_tenant(db, tenant, "target-identity-migration").await?;
    let service = selected_channel_service(db.clone());
    let first = service
        .create_channel(CreateChannelInput {
            tenant_id: tenant,
            slug: "first".into(),
            name: "First".into(),
            settings: None,
        })
        .await?;
    let second = service
        .create_channel(CreateChannelInput {
            tenant_id: tenant,
            slug: "second".into(),
            name: "Second".into(),
            settings: None,
        })
        .await?;
    let input = || CreateChannelTargetInput {
        target_type: "mobile_app".into(),
        value: "App.Example".into(),
        is_primary: false,
        settings: None,
    };
    let original = service.add_target(first.id, input()).await?;
    service.add_target(second.id, input()).await?;
    assert!(matches!(
        service.add_target(first.id, input()).await,
        Err(ChannelError::TargetAlreadyExists(_, _))
    ));
    let duplicate_id = Uuid::new_v4();
    let insert = || {
        Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO channel_targets (id, channel_id, tenant_id, target_type, value, is_primary)
         VALUES ($1, $2, $3, 'mobile_app', 'App.Example', FALSE)",
        [duplicate_id.into(), first.id.into(), tenant.into()],
    )
    };
    assert!(db.execute_raw(insert()).await.is_err());
    let manager = SchemaManager::new(db);
    let migration = rustok_channel::migrations::migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20261213_000018_unique_channel_target_identity")
        .expect("target identity migration exists");
    migration.down(&manager).await?;
    db.execute_raw(insert()).await?;
    assert!(migration.up(&manager).await.is_err());
    assert_eq!(service.get_channel_detail(first.id).await?.targets.len(), 2);
    service.delete_target(first.id, duplicate_id).await?;
    migration.up(&manager).await?;
    assert!(db.execute_raw(insert()).await.is_err());
    assert_eq!(
        service.get_channel_detail(first.id).await?.targets[0].id,
        original.id
    );
    Ok(())
}

async fn verify_rule_tenant_scope_migration_round_trip(db: &DatabaseConnection) -> TestResult {
    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    seed_tenant(db, tenant, "rule-scope").await?;
    seed_tenant(db, other, "rule-scope-other").await?;
    let service = selected_channel_service(db.clone());
    let mut channels = Vec::new();
    for (tenant_id, slug) in [
        (tenant, "default"),
        (tenant, "target"),
        (other, "foreign-default"),
        (other, "foreign-target"),
    ] {
        channels.push(
            service
                .create_channel(CreateChannelInput {
                    tenant_id,
                    slug: slug.into(),
                    name: slug.into(),
                    settings: None,
                })
                .await?,
        );
    }
    let target = channels[1].id;
    let foreign = channels[3].id;
    let policy = service
        .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
            tenant_id: tenant,
            slug: "policy".into(),
            name: "Policy".into(),
            is_active: false,
        })
        .await?;
    let foreign_policy = service
        .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
            tenant_id: other,
            slug: "foreign-policy".into(),
            name: "Policy".into(),
            is_active: false,
        })
        .await?;
    let rule = service
        .create_resolution_rule(
            policy.id,
            CreateChannelResolutionRuleInput {
                priority: 10,
                is_active: true,
                definition: ChannelResolutionRuleDefinition {
                    predicates: vec![ResolutionPredicate::HostEquals("rule.example.test".into())],
                    action: ResolutionAction::ResolveToChannel { channel_id: target },
                },
            },
        )
        .await?;
    for (sql, value, id) in [
        (
            "UPDATE channel_resolution_policy_rules SET action_channel_id = $1 WHERE id = $2",
            foreign,
            rule.id,
        ),
        (
            "UPDATE channel_resolution_policy_rules SET policy_set_id = $1 WHERE id = $2",
            foreign_policy.id,
            rule.id,
        ),
        (
            "UPDATE channel_resolution_policy_rules SET tenant_id = $1 WHERE id = $2",
            other,
            rule.id,
        ),
        (
            "UPDATE channels SET tenant_id = $1 WHERE id = $2",
            other,
            target,
        ),
        (
            "UPDATE channel_resolution_policy_sets SET tenant_id = $1 WHERE id = $2",
            other,
            policy.id,
        ),
    ] {
        let error = expect_rejected(db, sql, vec![value.into(), id.into()]).await;
        assert!(error.contains("fk_channel_rules_tenant_"), "{error}");
    }
    // A direct INSERT cannot bypass the shared scope either.
    let error = expect_rejected(
        db,
        "INSERT INTO channel_resolution_policy_rules
         (id, policy_set_id, tenant_id, priority, action_channel_id, definition)
         SELECT $1, policy_set_id, tenant_id, priority, $2, definition
         FROM channel_resolution_policy_rules WHERE id = $3",
        vec![Uuid::new_v4().into(), foreign.into(), rule.id.into()],
    )
    .await;
    assert!(error.contains("fk_channel_rules_tenant_action"), "{error}");

    let manager = SchemaManager::new(db);
    let migration = rustok_channel::migrations::migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20261213_000017_enforce_channel_rule_tenant_scope")
        .expect("rule scope migration exists");
    migration.down(&manager).await?;
    // The former schema accepts a cross-tenant reference. Up must reject it
    // transactionally, without deleting the rule or partially installing DDL.
    let update = |channel_id: Uuid| {
        Statement::from_sql_and_values(
            db.get_database_backend(),
            "UPDATE channel_resolution_policy_rules SET action_channel_id = $1 WHERE id = $2",
            [channel_id.into(), rule.id.into()],
        )
    };
    db.execute_raw(update(foreign)).await?;
    assert!(migration.up(&manager).await.is_err());
    db.execute_raw(update(target)).await?;
    migration.up(&manager).await?;
    let error = expect_rejected(
        db,
        "UPDATE channel_resolution_policy_rules SET action_channel_id = $1 WHERE id = $2",
        vec![foreign.into(), rule.id.into()],
    )
    .await;
    assert!(error.contains("fk_channel_rules_tenant_action"), "{error}");

    service.delete_channel(tenant, target).await?;
    assert!(
        db.query_one_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "SELECT 1 FROM channel_resolution_policy_rules WHERE id = $1",
            [rule.id.into()],
        ))
        .await?
        .is_none()
    );
    Ok(())
}

/// Verify the additive default-activity migration on the current schema,
/// including refusal to install on inconsistent existing data.
async fn verify_default_activity_migration_round_trip(db: &DatabaseConnection) -> TestResult {
    let tenant = Uuid::new_v4();
    seed_tenant(db, tenant, "default-activity-round-trip").await?;
    let channel = selected_channel_service(db.clone())
        .create_channel(CreateChannelInput {
            tenant_id: tenant,
            slug: "default".into(),
            name: "Default".into(),
            settings: None,
        })
        .await?;
    let manager = SchemaManager::new(db);
    let migration = rustok_channel::migrations::migrations()
        .into_iter()
        .find(|migration| {
            migration.name() == "m20261213_000016_enforce_channel_default_and_target_scope"
        })
        .ok_or("missing Channel default activity migration")?;
    migration.down(&manager).await?;
    execute(
        db,
        "UPDATE channels SET is_active = false WHERE id = $1",
        vec![channel.id.into()],
    )
    .await?;
    assert!(
        migration.up(&manager).await.is_err(),
        "inconsistent existing data must stop migration"
    );
    execute(
        db,
        "UPDATE channels SET is_active = true WHERE id = $1",
        vec![channel.id.into()],
    )
    .await?;
    migration.up(&manager).await?;
    let message = expect_rejected(
        db,
        "UPDATE channels SET is_active = false WHERE id = $1",
        vec![channel.id.into()],
    )
    .await;
    assert!(message.contains("ck_channels_default_active"));
    Ok(())
}

/// The historical rollback must be exercised against the schema at revision
/// 13, not the latest schema whose translation FKs depend on its index.
/// Raw DDL fixtures also avoid using the present-day localized service
/// against a historical table that still owns the name column.
async fn verify_down_restores_the_retired_column(db: &DatabaseConnection) -> TestResult {
    let tenant = Uuid::new_v4();
    seed_tenant(db, tenant, "down").await?;
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    for (id, slug, is_default) in [(first, "first", true), (second, "second", false)] {
        execute(
            db,
            "INSERT INTO channels (id, tenant_id, slug, name, is_active, is_default)
             VALUES ($1, $2, $3, $3, true, $4)",
            vec![id.into(), tenant.into(), slug.into(), is_default.into()],
        )
        .await?;
    }

    let manager = SchemaManager::new(db);
    let migration = rustok_channel::migrations::migrations()
        .into_iter()
        .find(|migration| migration.name() == LIFECYCLE_MIGRATION)
        .ok_or("missing channel lifecycle migration")?;
    migration.down(&manager).await?;

    db.query_one_raw(Statement::from_string(
        DbBackend::Postgres,
        "SELECT status FROM channels LIMIT 1",
    ))
    .await?;

    // The partial unique index is gone, so a second default is accepted again.
    execute(
        db,
        "UPDATE channels SET is_default = true WHERE id = $1",
        vec![second.into()],
    )
    .await?;
    // The denormalized tenant column and its composite FK are gone.
    execute(
        db,
        "INSERT INTO channel_targets (id, channel_id, target_type, value)
         VALUES ($1, $2, 'web_domain', 'after-rollback.example.test')",
        vec![Uuid::new_v4().into(), first.into()],
    )
    .await?;

    Ok(())
}

#[path = "support/translation.rs"]
mod translation;

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database (RUSTOK_MIGRATION_SMOKE_ADMIN_URL)"]
async fn channel_translation_provider_round_trip_on_postgres() -> TestResult {
    let admin_url = env::var("RUSTOK_MIGRATION_SMOKE_ADMIN_URL")?;
    let name = unique_postgres_database_name("channel_translation_provider");
    with_postgres_database(&admin_url, &name, |fixture| async move {
        let db = fixture.connection();
        install_owner_schema(&db).await?;
        let tenant = Uuid::new_v4();
        let other = Uuid::new_v4();
        seed_tenant(&db, tenant, "translation-owner").await?;
        seed_tenant(&db, other, "translation-other").await?;
        translation::round_trip(&db, tenant, other).await
    })
    .await?;
    Ok(())
}

fn selected_channel_service(db: sea_orm::DatabaseConnection) -> ChannelService {
    ChannelService::new(db).with_oauth_reference(Some(
        rustok_auth::in_process_oauth_application_reference_port(),
    ))
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database (RUSTOK_MIGRATION_SMOKE_ADMIN_URL)"]
async fn channel_authoring_admission_pins_exact_row_and_active_parent_on_postgres() -> TestResult {
    use rustok_api::{PortActor, PortContext, RuntimeLocale};
    use rustok_channel_ports::{
        CHANNEL_LOCALE_POLICY_READ_CLAIM, CHANNEL_LOCALE_POLICY_WRITE_CLAIM, ChannelLocalePolicy,
        ReplaceChannelLocalePolicy,
    };
    let admin_url = env::var("RUSTOK_MIGRATION_SMOKE_ADMIN_URL")?;
    let name = unique_postgres_database_name("channel_authoring_fence");
    with_postgres_database(&admin_url, &name, |fixture| async move {
        let db = fixture.connection();
        install_owner_schema(&db).await?;
        let tenant = Uuid::new_v4();
        seed_tenant(&db, tenant, "authoring-fence").await?;
        let service = ChannelService::new(db.clone());
        let first = service
            .create_channel(CreateChannelInput {
                tenant_id: tenant,
                slug: "first".into(),
                name: "First".into(),
                settings: None,
            })
            .await?;
        let second = service
            .create_channel(CreateChannelInput {
                tenant_id: tenant,
                slug: "second".into(),
                name: "Second".into(),
                settings: None,
            })
            .await?;
        let reader =
            rustok_channel::locale_policy::in_process_channel_locale_policy_transaction_port();
        let context = || {
            PortContext::new(
                tenant.to_string(),
                PortActor::service("test"),
                "en",
                "authoring",
            )
            .with_deadline(Duration::from_secs(3))
            .with_claim(CHANNEL_LOCALE_POLICY_READ_CLAIM)
        };
        let tx = db.begin().await?;
        let proof = reader
            .read_for_authoring_in(&tx, context(), first.id, Some("first"))
            .await?;
        assert_eq!(proof.configuration.revision, 0);

        // Concurrent authors can share the same admission.
        let peer = db.begin().await?;
        assert_eq!(
            reader
                .read_for_authoring_in(&peer, context(), first.id, Some("first"))
                .await?,
            proof
        );
        peer.rollback().await?;

        // A conflicting row lock cannot enter before the author's commit.
        for (sql, id) in [
            (
                "SELECT id FROM channels WHERE id = $1 FOR UPDATE NOWAIT",
                first.id,
            ),
            (
                "SELECT id FROM tenants WHERE id = $1 FOR NO KEY UPDATE NOWAIT",
                tenant,
            ),
        ] {
            let contender = db.begin().await?;
            assert!(
                contender
                    .query_one_raw(Statement::from_sql_and_values(
                        DbBackend::Postgres,
                        sql,
                        [id.into()],
                    ))
                    .await
                    .is_err()
            );
            contender.rollback().await?;
        }
        // No broad channel write lock: the distinct owner row remains writable.
        let unrelated = db.begin().await?;
        assert!(
            unrelated
                .query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT id FROM channels WHERE id = $1 FOR UPDATE NOWAIT",
                    [second.id.into()],
                ))
                .await?
                .is_some()
        );
        unrelated.rollback().await?;
        tx.commit().await?;

        let writer =
            rustok_channel::locale_policy::in_process_channel_locale_policy_port(db.clone(), None);
        let write = PortContext::new(
            tenant.to_string(),
            PortActor::user(Uuid::new_v4().to_string()),
            "en",
            "change",
        )
        .with_deadline(Duration::from_secs(3))
        .with_claim(CHANNEL_LOCALE_POLICY_WRITE_CLAIM);
        let updated = writer
            .replace_publication_locale_policy(
                write,
                first.id,
                ReplaceChannelLocalePolicy {
                    expected_revision: 0,
                    policy: ChannelLocalePolicy::single(RuntimeLocale::new("ru")?),
                },
            )
            .await?;
        assert_eq!(updated.configuration.revision, 1);
        let tx = db.begin().await?;
        let latest = reader
            .read_for_authoring_in(&tx, context(), first.id, Some("first"))
            .await?;
        assert_eq!(latest, updated);
        assert!(
            latest
                .authoring_locale_for(
                    tenant,
                    first.id,
                    Some("first"),
                    Some(&RuntimeLocale::new("en")?)
                )
                .is_err()
        );
        tx.commit().await?;
        Ok::<(), Box<dyn Error + Send + Sync>>(())
    })
    .await?;
    Ok(())
}
