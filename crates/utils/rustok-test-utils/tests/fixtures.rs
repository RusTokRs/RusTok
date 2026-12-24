use rustok_core::{SecurityContext, UserRole};
use rustok_test_utils::{
    assert_valid_postgres_database_name, postgres_database_url, setup_test_db, super_admin_context,
    unique_postgres_database_name, user_context,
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

struct Script(&'static str);

impl sea_orm_migration::MigrationName for Script {
    fn name(&self) -> &str {
        "m01_fixture"
    }
}

#[async_trait::async_trait]
impl sea_orm_migration::MigrationTrait for Script {
    async fn up(&self, manager: &sea_orm_migration::SchemaManager) -> Result<(), sea_orm::DbErr> {
        manager.get_connection().execute_unprepared(self.0).await?;
        Ok(())
    }
}

struct FixtureMigrator;

#[async_trait::async_trait]
impl sea_orm_migration::MigratorTrait for FixtureMigrator {
    fn migrations() -> Vec<Box<dyn sea_orm_migration::MigrationTrait>> {
        vec![Box::new(Script("CREATE TABLE fixture (id INTEGER)"))]
    }
}

struct FailingMigrator;

#[async_trait::async_trait]
impl sea_orm_migration::MigratorTrait for FailingMigrator {
    fn migrations() -> Vec<Box<dyn sea_orm_migration::MigrationTrait>> {
        vec![Box::new(Script("CREATE INVALID SQL"))]
    }
}

#[tokio::test]
async fn migrated_fixtures_have_independent_schema_and_rollback() {
    use rustok_test_utils::db::{setup_test_db_with_migrations, with_rollback};

    let (first, second, plain) = tokio::join!(
        setup_test_db_with_migrations::<FixtureMigrator>(),
        setup_test_db_with_migrations::<FixtureMigrator>(),
        setup_test_db()
    );
    first
        .execute_unprepared("INSERT INTO fixture VALUES (1)")
        .await
        .unwrap();
    with_rollback(&first, async |txn| {
        txn.execute_unprepared("INSERT INTO fixture VALUES (2)")
            .await
            .unwrap();
        let row = txn
            .query_one_raw(sea_orm::Statement::from_string(
                sea_orm::DbBackend::Sqlite,
                "SELECT COUNT(*) AS total FROM fixture",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<i64>("", "total").unwrap(), 2);
    })
    .await;
    for (db, expected) in [(first, 1), (second, 0)] {
        let row = db
            .query_one_raw(sea_orm::Statement::from_string(
                sea_orm::DbBackend::Sqlite,
                "SELECT COUNT(*) AS total FROM fixture",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<i64>("", "total").unwrap(), expected);
    }
    assert!(
        plain
            .execute_unprepared("SELECT * FROM fixture")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn failing_migration_does_not_prevent_an_independent_fixture() {
    use rustok_test_utils::db::setup_test_db_with_migrations;
    let result = tokio::spawn(setup_test_db_with_migrations::<FailingMigrator>()).await;
    assert!(matches!(result, Err(error) if error.is_panic()));
    let good = setup_test_db_with_migrations::<FixtureMigrator>().await;
    good.execute_unprepared("SELECT * FROM fixture")
        .await
        .unwrap();
}

#[test]
fn builders_construct_explicit_values_without_domain_validation() {
    use rustok_test_utils::fixtures::{
        NodeFixture, NodeTranslationFixture, ProductFixture, TenantFixture, UserFixture,
    };
    let customer = UserFixture::customer().build();
    let tenant = TenantFixture::new().build();
    let node = NodeFixture::post()
        .with_author(customer.id)
        .with_category(tenant.id)
        .with_translation(
            NodeTranslationFixture::new()
                .with_locale("fr")
                .with_title("Traduction"),
        )
        .build();
    assert_eq!(node.author_id, Some(customer.id));
    assert_eq!(node.category_id, Some(tenant.id));
    assert_eq!(node.translations[1].locale, "fr");
    assert_eq!(customer.security_context().user_id, Some(customer.id));
    let invalid = ProductFixture::new()
        .with_id(Uuid::nil())
        .with_price(-1.0)
        .with_inventory(-1)
        .build();
    assert!(invalid.id.is_nil());
    assert_eq!(invalid.price, -1.0);
    assert_eq!(invalid.inventory_quantity, -1);
    let invalid = UserFixture::new()
        .with_email("")
        .with_id(Uuid::nil())
        .build();
    assert!(invalid.email.is_empty());
    assert!(invalid.id.is_nil());
}

#[test]
fn actor_permissions_are_request_snapshots_not_ambient_grants() {
    use rustok_api::Permission;
    use rustok_core::SecurityActorKind;
    let id = Uuid::new_v4();
    let permission = Permission::DIGITAL_KEYS_CREATE;
    let service = SecurityContext::service(UserRole::Customer, [permission]);
    let granted = SecurityContext::from_permissions(UserRole::Customer, Some(id), [permission]);
    let revoked = SecurityContext::from_permissions(UserRole::Customer, Some(id), []);
    assert_eq!(service.actor_kind, SecurityActorKind::Service);
    assert!(service.user_id.is_none());
    assert!(service.permissions().contains(&permission));
    assert_eq!(granted.user_id, revoked.user_id);
    assert!(granted.permissions().contains(&permission));
    assert!(!revoked.permissions().contains(&permission));
    assert!(
        !SecurityContext::public_read()
            .permissions()
            .contains(&permission)
    );
}
