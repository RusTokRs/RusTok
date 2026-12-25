//! Run serially on an explicitly disposable PostgreSQL superuser target.
//! These tests deliberately hold a shared catalog lock to witness real
//! CREATE DATABASE admission and cancellation. Do not run on a shared server.

use rustok_test_utils::{
    connect_postgres,
    db::wait_for_postgres_blocked_statement,
    postgres_fixture::{FixtureFailure, PostgresFixtureGroupError, with_postgres_databases},
    unique_postgres_database_name,
};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, DbErr, Statement, TransactionTrait};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

fn disposable_admin_url() -> String {
    std::env::var("RUSTOK_TEST_UTILS_POSTGRES_ADMIN_URL")
        .expect("set RUSTOK_TEST_UTILS_POSTGRES_ADMIN_URL to an explicitly disposable server")
}

async fn exists(db: &DatabaseConnection, name: &str) -> bool {
    db.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_database WHERE datname::text = $1) AS present",
        [name.to_owned().into()],
    ))
    .await
    .unwrap()
    .unwrap()
    .try_get("", "present")
    .unwrap()
}

#[tokio::test]
#[ignore = "requires exclusively disposable PostgreSQL superuser and catalog lock"]
async fn blocked_create_timeout_never_claims_the_uncertain_name() {
    let url = disposable_admin_url();
    let observer = connect_postgres(&url).await.unwrap();
    let blocker = connect_postgres(&url).await.unwrap();
    let tx = blocker.begin().await.unwrap();
    let blocker_pid: i32 = tx
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_catalog.pg_backend_pid() AS pid",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "pid")
        .unwrap();
    // SHARE permits catalog reads/connect startup but conflicts with the
    // RowExclusiveLock taken by CREATE DATABASE.
    tx.execute_unprepared("LOCK TABLE pg_catalog.pg_database IN SHARE MODE")
        .await
        .unwrap();

    let name = unique_postgres_database_name("rustok_create_timeout");
    let next = unique_postgres_database_name("rustok_unattempted");
    let worker_name = name.clone();
    let worker_next = next.clone();
    let mut caller = tokio::spawn(async move {
        let result: Result<(), PostgresFixtureGroupError<DbErr>> =
            with_postgres_databases(&url, [&worker_name, &worker_next], |_| async {
                panic!("timed-out acquisition must never invoke work");
            })
            .await;
        result
    });
    wait_for_postgres_blocked_statement(
        &observer,
        blocker_pid,
        &format!("CREATE DATABASE \"{name}\""),
    )
    .await;
    assert!(!exists(&observer, &name).await);
    let outcome = tokio::time::timeout(Duration::from_secs(45), &mut caller).await;
    // Always release the lock before asserting the caller result. If the
    // client abandoned an in-flight CREATE, its server outcome is unknown.
    tx.rollback().await.unwrap();
    let error = outcome
        .expect("supervisor must bound a blocked CREATE")
        .unwrap()
        .unwrap_err();
    assert!(matches!(
        &error.primary,
        Some(FixtureFailure::CreateTimedOut)
    ));
    assert_eq!(error.failed_database.as_deref(), Some(name.as_str()));
    assert!(error.confirmed_names.is_empty());
    assert!(!error.cleanup.iter().any(|failure| matches!(
        failure.failure,
        rustok_test_utils::postgres_fixture::CleanupFailure::DropDatabase(_)
    )));
    assert!(error.to_string().contains("outcome uncertain"));
    assert!(!exists(&observer, &next).await);
    // Never force-drop the uncertain name merely because this test initiated
    // CREATE. The workflow disposes of the entire job-local server.
    blocker.close().await.unwrap();
    observer.close().await.unwrap();
}

#[tokio::test]
#[ignore = "requires exclusively disposable PostgreSQL superuser and catalog lock"]
async fn cancellation_while_create_is_blocked_stops_later_group_admission() {
    let url = disposable_admin_url();
    let observer = connect_postgres(&url).await.unwrap();
    let blocker = connect_postgres(&url).await.unwrap();
    let tx = blocker.begin().await.unwrap();
    let blocker_pid: i32 = tx
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_catalog.pg_backend_pid() AS pid",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "pid")
        .unwrap();
    tx.execute_unprepared("LOCK TABLE pg_catalog.pg_database IN SHARE MODE")
        .await
        .unwrap();

    let name = unique_postgres_database_name("rustok_cancel_create");
    let next = unique_postgres_database_name("rustok_cancel_later");
    let app_name = unique_postgres_database_name("rustok_cancel_session");
    let mut scoped_url = url::Url::parse(&url).unwrap();
    scoped_url
        .query_pairs_mut()
        .append_pair("application_name", &app_name);
    let worker_name = name.clone();
    let worker_next = next.clone();
    let entered = Arc::new(AtomicBool::new(false));
    let callback_entered = entered.clone();
    let caller = tokio::spawn(async move {
        with_postgres_databases(
            scoped_url.as_str(),
            [&worker_name, &worker_next],
            move |_| async move {
                callback_entered.store(true, Ordering::Release);
                Ok::<_, DbErr>(())
            },
        )
        .await
    });
    wait_for_postgres_blocked_statement(
        &observer,
        blocker_pid,
        &format!("CREATE DATABASE \"{name}\""),
    )
    .await;
    caller.abort();
    assert!(caller.await.unwrap_err().is_cancelled());
    // The independent supervisor still holds the outstanding CREATE and
    // must settle it after unlocking, rather than treating the name as
    // owned before acknowledgement or starting the next group member.
    tx.rollback().await.unwrap();

    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let active: bool = observer.query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_stat_activity WHERE application_name = $1) AS active",
                [app_name.clone().into()],
            )).await.unwrap().unwrap().try_get("", "active").unwrap();
            if !active && !exists(&observer, &name).await {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }).await.expect("supervisor must settle the blocked CREATE and close its sessions after cancellation");
    assert!(!exists(&observer, &next).await);
    assert!(!entered.load(Ordering::Acquire));
    blocker.close().await.unwrap();
    observer.close().await.unwrap();
}
