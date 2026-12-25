//! Opt in only on a disposable PostgreSQL server; nothing uses a default URL.

use rustok_test_utils::{
    connect_postgres,
    postgres_fixture::{
        FixtureFailure, PostgresFixtureError, PostgresFixtureGroupError, with_postgres_database,
        with_postgres_databases, with_postgres_databases_from_template0,
    },
    unique_postgres_database_name,
};
#[cfg(unix)]
use rustok_test_utils::{drop_postgres_database_if_exists, postgres_fixture::CleanupFailure};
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

        let replica = database.connect_single_session().await?;
        replica
            .execute_unprepared("SET application_name = 'fixture_single_session'")
            .await?;
        let witness = replica
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT current_setting('application_name') AS name, pg_backend_pid() AS pid",
            ))
            .await?
            .unwrap();
        let same = replica
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT current_setting('application_name') AS name, pg_backend_pid() AS pid",
            ))
            .await?
            .unwrap();
        assert_eq!(
            witness.try_get::<String>("", "name")?,
            "fixture_single_session"
        );
        assert_eq!(
            same.try_get::<String>("", "name")?,
            "fixture_single_session"
        );
        assert_eq!(
            witness.try_get::<i32>("", "pid")?,
            same.try_get::<i32>("", "pid")?
        );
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
            let replica = database.connect_single_session().await?;
            #[cfg(unix)]
            let child = database
                .spawn_child(tokio::process::Command::new("sleep").arg("60"))
                .unwrap();
            #[cfg(not(unix))]
            let child = ();
            assert!(
                started.send((child, replica)).is_ok(),
                "caller should be alive"
            );
            std::future::pending::<Result<(), DbErr>>().await
        })
        .await
    });
    let (child, replica) = tokio::time::timeout(Duration::from_secs(15), wait)
        .await
        .unwrap()
        .unwrap();
    assert!(exists(&admin, &name).await);
    #[cfg(unix)]
    let mut observer = Box::pin(child.wait());
    #[cfg(unix)]
    tokio::select! {
        biased;
        _ = &mut observer => panic!("child must still be running before caller cancellation"),
        () = tokio::task::yield_now() => {}
    }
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
        !tokio::time::timeout(Duration::from_secs(1), &mut observer)
            .await
            .unwrap()
            .unwrap()
            .success(),
        "child must have been terminated before fixture removal"
    );
    #[cfg(not(unix))]
    let () = child;
    assert!(
        replica.ping().await.is_err(),
        "retained single-session handle must be closed"
    );
    admin.close().await.unwrap();
}

#[tokio::test]
#[ignore = "requires explicitly disposable PostgreSQL admin target"]
async fn group_partial_acquisition_never_drops_a_foreign_database() {
    let url = disposable_admin_url();
    let sentinel_name = unique_postgres_database_name("rustok_group_sentinel");
    let first_name = unique_postgres_database_name("rustok_group_first");
    let group_admin = url.clone();
    let collision_name = sentinel_name.clone();
    let acquired_name = first_name.clone();

    with_postgres_database(&url, &sentinel_name, move |database| async move {
        let db = database.connection();
        db.execute_unprepared("CREATE TABLE sentinel (id INTEGER PRIMARY KEY)")
            .await?;
        db.execute_unprepared("INSERT INTO sentinel VALUES (42)")
            .await?;
        let group: Result<(), PostgresFixtureGroupError<DbErr>> =
            with_postgres_databases(&group_admin, [&acquired_name, &collision_name], |_| async {
                panic!("partially acquired group must never execute work")
            })
            .await;
        let error = group.unwrap_err();
        assert!(matches!(error.primary, Some(FixtureFailure::Create(_))));
        assert_eq!(error.confirmed_names, [acquired_name.clone()]);
        assert_eq!(
            error.failed_database.as_deref(),
            Some(collision_name.as_str())
        );
        assert!(error.cleanup.is_empty());
        assert!(!exists(&db, &acquired_name).await);
        assert!(exists(&db, &collision_name).await);
        let row = db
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
    assert!(!exists(&admin, &first_name).await);
    assert!(!exists(&admin, &sentinel_name).await);
    admin.close().await.unwrap();
}

#[tokio::test]
#[ignore = "requires explicitly disposable PostgreSQL admin target"]
async fn template0_group_preserves_foreign_sentinel_and_cleans_confirmed_names() {
    let url = disposable_admin_url();
    let first_name = unique_postgres_database_name("rustok_tpl0_first");
    let sentinel_name = unique_postgres_database_name("rustok_tpl0_sentinel");
    let first = first_name.clone();
    let sentinel = sentinel_name.clone();
    let admin_url = url.clone();
    with_postgres_database(&url, &sentinel_name, move |fixture| async move {
        let db = fixture.connection();
        db.execute_unprepared(
            "CREATE TABLE sentinel (id INTEGER PRIMARY KEY); INSERT INTO sentinel VALUES (77)",
        )
        .await?;
        let collision: Result<(), PostgresFixtureGroupError<DbErr>> =
            with_postgres_databases_from_template0(&admin_url, [&first, &sentinel], |_| async {
                panic!("partial acquisition must not execute fixture work")
            })
            .await;
        let failure = collision.unwrap_err();
        assert!(matches!(failure.primary, Some(FixtureFailure::Create(_))));
        assert_eq!(failure.confirmed_names, [first.clone()]);
        assert_eq!(failure.failed_database.as_deref(), Some(sentinel.as_str()));
        assert!(failure.cleanup.is_empty());
        assert!(!exists(&db, &first).await);
        assert!(exists(&db, &sentinel).await);
        let row = db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT id FROM sentinel",
            ))
            .await?
            .unwrap();
        assert_eq!(row.try_get::<i32>("", "id")?, 77);
        Ok::<_, DbErr>(())
    })
    .await
    .unwrap();

    // Both former names can now be acquired from template0. Their contents are
    // independent; the first failed request did not leave a database behind.
    with_postgres_databases_from_template0(
        &url,
        [&first_name, &sentinel_name],
        |[first, second]| async move {
            first
                .connection()
                .execute_unprepared("CREATE TABLE isolated (id INTEGER)")
                .await?;
            let row = second
                .connection()
                .query_one_raw(Statement::from_string(
                    DbBackend::Postgres,
                    "SELECT to_regclass('public.isolated') IS NULL AS absent",
                ))
                .await?
                .unwrap();
            assert!(row.try_get::<bool>("", "absent")?);
            Ok::<_, DbErr>(())
        },
    )
    .await
    .unwrap();
    let admin = connect_postgres(&url).await.unwrap();
    assert!(!exists(&admin, &first_name).await);
    assert!(!exists(&admin, &sentinel_name).await);
    admin.close().await.unwrap();
}

#[tokio::test]
#[ignore = "requires explicitly disposable PostgreSQL admin target"]
async fn group_cancellation_reaps_both_databases_children_before_cleanup() {
    let url = disposable_admin_url();
    let admin = connect_postgres(&url).await.unwrap();
    let first_name = unique_postgres_database_name("rustok_group_cancel_a");
    let second_name = unique_postgres_database_name("rustok_group_cancel_b");
    let (started, ready) = tokio::sync::oneshot::channel();
    let mut caller = Box::pin(with_postgres_databases(
        &url,
        [&first_name, &second_name],
        move |[first, second]| async move {
            let first_replica = first.connect().await?;
            let second_replica = second.connect().await?;
            first_replica
                .execute_unprepared("CREATE TABLE group_first (id INTEGER)")
                .await?;
            second_replica
                .execute_unprepared("CREATE TABLE group_second (id INTEGER)")
                .await?;
            #[cfg(unix)]
            let children = [
                first
                    .spawn_child(tokio::process::Command::new("sleep").arg("60"))
                    .unwrap(),
                second
                    .spawn_child(tokio::process::Command::new("sleep").arg("60"))
                    .unwrap(),
            ];
            #[cfg(not(unix))]
            let children = ();
            assert!(started.send(children).is_ok());
            std::future::pending::<Result<(), DbErr>>().await
        },
    ));
    let children = tokio::time::timeout(Duration::from_secs(30), async {
        tokio::select! {
            result = &mut caller => panic!("fixture returned before cancellation: {result:?}"),
            result = ready => result.unwrap(),
        }
    })
    .await
    .unwrap();
    assert!(exists(&admin, &first_name).await);
    assert!(exists(&admin, &second_name).await);
    drop(caller);
    tokio::time::timeout(Duration::from_secs(30), async {
        while exists(&admin, &first_name).await || exists(&admin, &second_name).await {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("group supervisor did not remove both owned databases");
    #[cfg(unix)]
    for child in children {
        assert!(
            !tokio::time::timeout(Duration::from_secs(1), child.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
    }
    #[cfg(not(unix))]
    let () = children;
    admin.close().await.unwrap();
}

#[tokio::test]
#[ignore = "requires explicitly disposable PostgreSQL admin target"]
async fn group_success_preserves_handle_order_and_drops_all_owned_databases() {
    let url = disposable_admin_url();
    let first_name = unique_postgres_database_name("rustok_group_success_a");
    let second_name = unique_postgres_database_name("rustok_group_success_b");
    let names = with_postgres_databases(
        &url,
        [&first_name, &second_name],
        |[first, second]| async move {
            async fn name_on(db: &DatabaseConnection) -> Result<String, DbErr> {
                db.query_one_raw(Statement::from_string(
                    DbBackend::Postgres,
                    "SELECT current_database() AS name",
                ))
                .await?
                .unwrap()
                .try_get("", "name")
            }
            let first_name = name_on(&first.connection()).await?;
            let second_name = name_on(&second.connect().await?).await?;
            Ok::<_, DbErr>([first_name, second_name])
        },
    )
    .await
    .unwrap();
    assert_eq!(names, [first_name.clone(), second_name.clone()]);
    let admin = connect_postgres(&url).await.unwrap();
    assert!(!exists(&admin, &first_name).await);
    assert!(!exists(&admin, &second_name).await);
    admin.close().await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
#[ignore = "requires explicitly disposable PostgreSQL admin target"]
async fn missing_descendant_completion_retains_every_owned_database() {
    let url = disposable_admin_url();
    let owner = unique_postgres_database_name("fixture_tree_owner");
    let target = unique_postgres_database_name("fixture_tree_target");
    let result = with_postgres_databases(&url, [&owner, &target], |[owner, _target]| async move {
        let child = owner
            .spawn_child_with_completion_contract(
                tokio::process::Command::new("sh").args(["-c", "exit 0"]),
            )
            .unwrap();
        assert!(child.wait().await.unwrap().success());
        // Intentionally omit both completion witnesses. The synthetic process
        // has no descendants and the opaque work is a test double.
        let unfinished = owner.require_external_completion();
        drop(unfinished);
        Ok::<(), DbErr>(())
    })
    .await;
    let error = result.unwrap_err();
    let admin = connect_postgres(&url).await.unwrap();
    let expected = vec![owner.clone(), target.clone()];
    // Only this test's exact, confirmed acquisitions may be cleaned up after
    // proving the retention outcome. The synthetic child has no descendants.
    assert_eq!(error.confirmed_names, expected);
    assert!(error.cleanup.iter().any(|entry| matches!(
        &entry.failure,
        CleanupFailure::UnconfirmedDescendantCompletion
    )));
    assert!(error.cleanup.iter().any(|entry| matches!(
        &entry.failure,
        CleanupFailure::UnconfirmedExternalCompletion
    )));
    let retained = [exists(&admin, &owner).await, exists(&admin, &target).await];
    assert_eq!(retained, [true, true]);
    // The retention error and existence checks confirm the supervisor did not
    // release ownership; never drop a name if the expected retention failed.
    for name in &expected {
        drop_postgres_database_if_exists(&admin, name)
            .await
            .unwrap();
    }
    admin.close().await.unwrap();
    assert!(error.primary.is_none());
}

#[tokio::test]
#[ignore = "requires explicitly disposable PostgreSQL admin target"]
async fn database_path_override_cannot_redirect_fixture_connections() {
    let url = disposable_admin_url();
    let admin = connect_postgres(&url).await.unwrap();
    let admin_name = admin
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_catalog.current_database()::text AS name",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get::<String>("", "name")
        .unwrap();
    let mut ambiguous = url::Url::parse(&url).unwrap();
    ambiguous
        .query_pairs_mut()
        .append_pair("dbname", &admin_name);
    let name = unique_postgres_database_name("rustok_url_override");
    let expected = name.clone();
    with_postgres_database(ambiguous.as_str(), &name, move |database| async move {
        for db in [
            database.connection(),
            database.connect().await?,
            database.connect_single_session().await?,
        ] {
            let row = db
                .query_one_raw(Statement::from_string(
                    DbBackend::Postgres,
                    "SELECT pg_catalog.current_database()::text AS name",
                ))
                .await?
                .unwrap();
            assert_eq!(row.try_get::<String>("", "name")?, expected);
        }
        Ok::<_, DbErr>(())
    })
    .await
    .unwrap();
    assert!(!exists(&admin, &name).await);
    assert!(exists(&admin, &admin_name).await);
    admin.close().await.unwrap();
}

#[tokio::test]
#[ignore = "requires explicitly disposable PostgreSQL admin target"]
async fn escaped_database_handle_cannot_attach_to_a_recreated_name() {
    let url = disposable_admin_url();
    let name = unique_postgres_database_name("rustok_stale_pool");
    let stale = with_postgres_database(
        &url,
        &name,
        |database| async move { Ok::<_, DbErr>(database) },
    )
    .await
    .unwrap();
    assert!(stale.connection().ping().await.is_err());
    with_postgres_database(&url, &name, move |fresh| async move {
        let db = fresh.connection();
        db.execute_unprepared("CREATE TABLE sentinel (id INTEGER PRIMARY KEY)").await?;
        db.execute_unprepared("INSERT INTO sentinel VALUES (42)").await?;
        assert!(matches!(stale.try_require_external_completion(),
            Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe));
        #[cfg(unix)]
        match stale.spawn_child(tokio::process::Command::new("sh").args(["-c", "exit 0"])) {
            Err(error) => assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe),
            Ok(child) => {
                child.terminate().await.unwrap();
                panic!("stale fixture admitted a new child");
            }
        }
        for result in [stale.connect().await, stale.connect_single_session().await] {
            assert!(matches!(result, Err(DbErr::Custom(message)) if message == "PostgreSQL fixture pool admission is closed"));
        }
        let row = fresh.connect_single_session().await?.query_one_raw(
            Statement::from_string(DbBackend::Postgres, "SELECT id FROM sentinel")
        ).await?.unwrap();
        assert_eq!(row.try_get::<i32>("", "id")?, 42);
        Ok::<_, DbErr>(())
    }).await.unwrap();
    let admin = connect_postgres(&url).await.unwrap();
    assert!(!exists(&admin, &name).await);
    admin.close().await.unwrap();
}

#[tokio::test]
#[ignore = "requires explicitly disposable PostgreSQL superuser target"]
async fn absence_requires_exact_catalog_identity_even_for_restricted_observer() {
    use rustok_test_utils::{assert_postgres_column_missing, assert_postgres_table_missing};
    let url = disposable_admin_url();
    let name = unique_postgres_database_name("rustok_catalog_identity");
    with_postgres_database(&url, &name, |database| async move {
        let owner = database.connection();
        // Reject empty fragments and invalid blockers before observing SQL.
        // Catch the panic inside the supervised test so no false-success result
        // and no unbounded poll can masquerade as a valid lock witness.
        use futures_util::FutureExt;
        use std::panic::AssertUnwindSafe;
        for (blocker, fragment) in [(1, " "), (0, "SELECT")] {
            let result = tokio::time::timeout(Duration::from_secs(1), AssertUnwindSafe(
                rustok_test_utils::db::wait_for_postgres_blocked_statement(&owner, blocker, fragment)
            ).catch_unwind()).await.expect("invalid witness must reject immediately");
            assert!(result.is_err());
        }
        owner.execute_unprepared(r#"
            CREATE TABLE public."MixedCase" ("PrivateValue" INTEGER, retained INTEGER);
            CREATE TABLE public."with.dot" (id INTEGER);
            CREATE SCHEMA elsewhere;
            CREATE TABLE elsewhere."MixedCase" ("PrivateValue" INTEGER)
        "#).await?;

        for table in ["MixedCase", "with.dot"] {
            let result = assert_postgres_table_missing(&owner, table).await;
            assert!(matches!(result, Err(DbErr::Custom(message)) if message == format!("expected table {table} to be removed")));
        }
        assert_postgres_table_missing(&owner, "mixedcase").await?;
        assert_postgres_column_missing(&owner, "MixedCase", "privatevalue").await?;

        // A built-in monitoring role has no SELECT on the private fixture
        // table, so information_schema.columns omits an existing column.
        // SET ROLE is restricted to this registered one-session pool.
        let observer = database.connect_single_session().await?;
        observer.execute_unprepared("SET ROLE pg_read_all_settings").await?;
        let witness = observer.query_one_raw(Statement::from_string(
            DbBackend::Postgres, r#"SELECT EXISTS (
                SELECT 1 FROM information_schema.columns
                WHERE table_schema = 'public' AND table_name = 'MixedCase'
                  AND column_name = 'PrivateValue') AS visible"#
        )).await?.unwrap();
        assert!(!witness.try_get::<bool>("", "visible")?);
        assert!(matches!(assert_postgres_column_missing(&observer, "MixedCase", "PrivateValue").await,
            Err(DbErr::Custom(message)) if message == "expected column MixedCase.PrivateValue to be removed"));
        assert!(matches!(assert_postgres_table_missing(&observer, "MixedCase").await,
            Err(DbErr::Custom(message)) if message == "expected table MixedCase to be removed"));

        owner.execute_unprepared(r#"ALTER TABLE public."MixedCase" DROP COLUMN "PrivateValue""#).await?;
        assert_postgres_column_missing(&observer, "MixedCase", "PrivateValue").await?;
        assert!(matches!(assert_postgres_column_missing(&observer, "MixedCase", "retained").await,
            Err(DbErr::Custom(message)) if message == "expected column MixedCase.retained to be removed"));
        owner.execute_unprepared(r#"DROP TABLE public."MixedCase", public."with.dot""#).await?;
        assert_postgres_table_missing(&observer, "MixedCase").await?;
        assert_postgres_table_missing(&observer, "with.dot").await?;
        observer.execute_unprepared("RESET ROLE").await?;
        Ok::<_, DbErr>(())
    }).await.unwrap();
    let admin = connect_postgres(&url).await.unwrap();
    assert!(!exists(&admin, &name).await);
    admin.close().await.unwrap();
}
