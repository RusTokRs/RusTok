use rustok_core::{SecurityContext, UserRole};
use rustok_test_utils::{
    assert_valid_postgres_database_name, postgres_database_url, setup_test_db,
    super_admin_context, unique_postgres_database_name, user_context,
};
use sea_orm::ConnectionTrait;
use std::collections::HashSet;
use uuid::Uuid;

#[test]
fn database_names_are_independent_even_for_shared_long_prefixes() {
    let prefix = "a".repeat(63);
    let names: HashSet<_> = (0..1000)
        .map(|_| unique_postgres_database_name(&prefix))
        .collect();
    assert_eq!(names.len(), 1000);
    for name in names {
        assert_valid_postgres_database_name(&name);
        assert_eq!(name.len(), 63);
    }
}

#[test]
fn postgres_url_preserves_connection_parameters() {
    assert_eq!(
        postgres_database_url(
            "postgresql://user:pass@localhost:5432/admin?sslmode=require&x=1",
            "test_db"
        ),
        "postgresql://user:pass@localhost:5432/test_db?sslmode=require&x=1"
    );
}

#[test]
#[should_panic(expected = "may contain only letters, digits, and underscores")]
fn invalid_database_name_is_rejected() {
    unique_postgres_database_name("unsafe-name");
}

#[tokio::test]
async fn independent_sqlite_fixtures_do_not_share_schema() {
    let (first, second) = tokio::join!(setup_test_db(), setup_test_db());
    first
        .execute_unprepared("CREATE TABLE example (id INTEGER)")
        .await
        .unwrap();
    assert!(
        second
            .execute_unprepared("SELECT * FROM example")
            .await
            .is_err()
    );
    first
        .execute_unprepared("SELECT * FROM example")
        .await
        .unwrap();
}

#[tokio::test]
async fn transaction_helper_accepts_an_awaited_borrow() {
    let value = rustok_test_utils::db::with_test_transaction(async |txn| {
        txn.execute_unprepared("CREATE TABLE example (id INTEGER)")
            .await
            .unwrap();
        txn.execute_unprepared("INSERT INTO example VALUES (1)")
            .await
            .unwrap()
            .rows_affected()
    })
    .await;
    assert_eq!(value, 1);
}

#[test]
fn authenticated_admin_is_not_system_authority() {
    let admin = super_admin_context();
    let system = SecurityContext::system();
    let public = SecurityContext::public_read();
    let id = Uuid::new_v4();
    let explicit = user_context(UserRole::SuperAdmin, id);
    assert!(admin.user_id.is_some());
    assert_ne!(admin.actor_kind, system.actor_kind);
    assert_ne!(public.actor_kind, admin.actor_kind);
    assert_eq!(explicit.user_id, Some(id));
    assert_eq!(explicit.actor_kind, admin.actor_kind);
    assert!(system.user_id.is_none());
    assert!(public.user_id.is_none());
}

#[tokio::test(start_paused = true)]
async fn polling_checks_at_the_exact_deadline() {
    use std::time::Duration;
    use tokio::time::Instant;

    let start = Instant::now();
    let timeout = Duration::from_millis(25);
    rustok_test_utils::wait_for(|| start.elapsed() >= timeout, timeout).await;
    assert_eq!(start.elapsed(), timeout);
    rustok_test_utils::wait_for(|| true, Duration::ZERO).await;
}

#[tokio::test(start_paused = true)]
#[should_panic(expected = "Timeout waiting for condition")]
async fn polling_expires_on_tokio_time() {
    rustok_test_utils::wait_for(|| false, std::time::Duration::from_millis(25)).await;
}

#[tokio::test(start_paused = true)]
#[should_panic(expected = "Timeout waiting for condition")]
async fn zero_timeout_does_not_sleep() {
    rustok_test_utils::wait_for(|| false, std::time::Duration::ZERO).await;
}

#[tokio::test(start_paused = true)]
async fn polling_cancellation_stops_observing_condition() {
    use std::cell::Cell;
    use std::time::Duration;

    let attempts = Cell::new(0);
    {
        let poll = rustok_test_utils::wait_for(
            || {
                attempts.set(attempts.get() + 1);
                false
            },
            Duration::from_secs(1),
        );
        tokio::select! {
            biased;
            () = poll => panic!("condition should never succeed"),
            () = tokio::time::sleep(Duration::from_millis(15)) => {}
        }
    }
    let count = attempts.get();
    assert!(count > 0);
    tokio::time::advance(Duration::from_secs(2)).await;
    assert_eq!(attempts.get(), count);
}
