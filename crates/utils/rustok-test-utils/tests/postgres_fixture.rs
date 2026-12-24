//! Opt in only on a disposable PostgreSQL server; nothing uses a default URL.

use rustok_test_utils::{
    connect_postgres,
    postgres_fixture::{FixtureFailure, PostgresFixtureError, with_postgres_database},
    unique_postgres_database_name,
};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, DbErr, Statement};
use std::time::Duration;

fn disposable_admin_url() -> String {
    std::env::var("RUSTOK_TEST_UTILS_POSTGRES_ADMIN_URL")
        .expect("set RUSTOK_TEST_UTILS_POSTGRES_ADMIN_URL to an explicitly disposable server")
}

async fn exists(admin: &DatabaseConnection, name: &str) -> bool {
    admin
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT EXISTS (SELECT 1 FROM pg_database WHERE datname = $1) AS present",
            [name.to_owned().into()],
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "present")
        .unwrap()
}

#[tokio::test]
#[ignore = "requires explicitly disposable PostgreSQL admin target"]
async fn exclusive_create_never_drops_preexisting_sentinel() {
    let url = disposable_admin_url();
    let name = unique_postgres_database_name("rustok_fixture_collision");
    let collision_url = url.clone();
    let collision_name = name.clone();

    with_postgres_database(&url, &name, move |database| async move {
        let db = database.connection();
        db.execute_unprepared("CREATE TABLE sentinel (id INTEGER PRIMARY KEY)")
            .await?;
        db.execute_unprepared("INSERT INTO sentinel VALUES (42)")
            .await?;

        let duplicate: Result<(), PostgresFixtureError<DbErr>> =
            with_postgres_database(&collision_url, &collision_name, |_| async {
                panic!("a colliding fixture must never execute work");
            })
            .await;
        let failure = duplicate.unwrap_err();
        assert!(matches!(failure.primary, Some(FixtureFailure::Create(_))));
        assert!(failure.cleanup.is_empty());

        let replica = database.connect().await?;
        let row = replica
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT id FROM sentinel",
            ))
            .await?
            .unwrap();
        assert_eq!(row.try_get::<i32>("", "id")?, 42);
        Ok::<_, DbErr>(())
    })
    .await
    .unwrap();

    let admin = connect_postgres(&url).await.unwrap();
    assert!(!exists(&admin, &name).await);
    admin.close().await.unwrap();
}

#[tokio::test]
#[ignore = "requires explicitly disposable PostgreSQL admin target"]
async fn operation_failure_and_panic_still_remove_owned_database() {
    let url = disposable_admin_url();
    let admin = connect_postgres(&url).await.unwrap();
    let failed_name = unique_postgres_database_name("rustok_fixture_error");
    let failure = with_postgres_database(&url, &failed_name, |database| async move {
        let replica = database.connect().await?;
        replica.execute_unprepared("CREATE INVALID SQL").await?;
        Ok::<_, DbErr>(())
    })
    .await
    .unwrap_err();
    assert!(matches!(failure.primary, Some(FixtureFailure::Work(_))));
    assert!(failure.cleanup.is_empty());
    assert!(!exists(&admin, &failed_name).await);

    let panic_name = unique_postgres_database_name("rustok_fixture_panic");
    let result: Result<(), PostgresFixtureError<DbErr>> =
        with_postgres_database(&url, &panic_name, |database| async move {
            let _replica = database.connect().await?;
            panic!("synthetic failure");
        })
        .await;
    let failure = result.unwrap_err();
    assert!(matches!(failure.primary, Some(FixtureFailure::Worker(error)) if error.is_panic()));
    assert!(failure.cleanup.is_empty());
    assert!(!exists(&admin, &panic_name).await);
    admin.close().await.unwrap();
}

#[tokio::test]
#[ignore = "requires explicitly disposable PostgreSQL admin target"]
async fn dropping_caller_cancels_work_and_supervisor_cleans_up() {
    let url = disposable_admin_url();
    let admin = connect_postgres(&url).await.unwrap();
    let name = unique_postgres_database_name("rustok_fixture_cancel");
    let worker_name = name.clone();
    let (started, wait) = tokio::sync::oneshot::channel();
    let caller = tokio::spawn(async move {
        with_postgres_database(&url, &worker_name, move |database| async move {
            let _replica = database.connect().await?;
            #[cfg(unix)]
            let child = database
                .spawn_child(tokio::process::Command::new("sleep").arg("60"))
                .unwrap();
            #[cfg(not(unix))]
            let child = ();
            assert!(started.send(child).is_ok(), "caller should be alive");
            std::future::pending::<Result<(), DbErr>>().await
        })
        .await
    });
    let child = tokio::time::timeout(Duration::from_secs(15), wait)
        .await
        .unwrap()
        .unwrap();
    assert!(exists(&admin, &name).await);
    caller.abort();
    assert!(matches!(caller.await, Err(error) if error.is_cancelled()));
    tokio::time::timeout(Duration::from_secs(15), async {
        while exists(&admin, &name).await {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("supervisor did not remove the exclusively created fixture");
    #[cfg(unix)]
    assert!(
        !tokio::time::timeout(Duration::from_secs(1), child.wait())
            .await
            .unwrap()
            .unwrap()
            .success(),
        "child must have been terminated before fixture removal"
    );
    #[cfg(not(unix))]
    let () = child;
    admin.close().await.unwrap();
}
