use chrono::{Duration, TimeZone, Utc};
use rustok_blog::{BlogPostStatsSnapshot, load_blog_post_stats_snapshot};
use sea_orm::{
    ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement, TransactionTrait,
};
use uuid::Uuid;

async fn exercise_dashboard_snapshot(db: DatabaseConnection) {
    let txn = db.begin().await.expect("fixture transaction");
    let backend = txn.get_database_backend();
    let date_type = match backend {
        DbBackend::Postgres => "TIMESTAMPTZ",
        DbBackend::Sqlite => "TEXT",
        other => panic!("unsupported fixture backend: {other:?}"),
    };
    for table in ["blog_posts", "nodes"] {
        txn.execute_unprepared(&format!(
            "CREATE TEMP TABLE {table} (tenant_id UUID NOT NULL, created_at {date_type} NOT NULL)"
        ))
        .await
        .expect("create temporary snapshot fixture");
    }

    let tenant = Uuid::new_v4();
    let other_tenant = Uuid::new_v4();
    let current = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();
    let previous = current - Duration::days(30);
    for (table, owner, created_at) in [
        ("blog_posts", tenant, current),
        ("blog_posts", tenant, current - Duration::microseconds(1)),
        ("blog_posts", tenant, previous),
        ("blog_posts", tenant, previous - Duration::microseconds(1)),
        ("blog_posts", other_tenant, current),
        ("nodes", tenant, current),
    ] {
        let params = match backend {
            DbBackend::Postgres => "$1, $2",
            _ => "?1, ?2",
        };
        txn.execute_raw(Statement::from_sql_and_values(
            backend,
            format!("INSERT INTO {table} (tenant_id, created_at) VALUES ({params})"),
            [owner.into(), created_at.fixed_offset().into()],
        ))
        .await
        .expect("insert dated post");
    }

    let snapshot = load_blog_post_stats_snapshot(
        &txn,
        rustok_api::StorageScope::try_from(tenant).unwrap(),
        current,
        previous,
    )
    .await
    .expect("read owner dashboard counts");
    assert_eq!(
        snapshot,
        BlogPostStatsSnapshot {
            total_count: 4,
            current_count: 1,
            previous_count: 2
        }
    );
    assert_eq!(
        load_blog_post_stats_snapshot(
            &txn,
            rustok_api::StorageScope::try_from(Uuid::new_v4()).unwrap(),
            current,
            previous
        )
        .await
        .unwrap(),
        BlogPostStatsSnapshot::default()
    );
    assert!(rustok_api::StorageScope::try_from(Uuid::nil()).is_err());
    assert!(
        load_blog_post_stats_snapshot(
            &txn,
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            previous,
            current
        )
        .await
        .is_err()
    );
    txn.rollback().await.expect("drop fixture");
}

#[tokio::test]
async fn dashboard_post_counts_use_the_blog_owner_on_sqlite() {
    let db = Database::connect("sqlite::memory:").await.expect("SQLite");
    exercise_dashboard_snapshot(db).await;
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL RUSTOK_BLOG_DASHBOARD_TEST_DATABASE_URL"]
async fn dashboard_post_counts_use_the_blog_owner_on_postgres() {
    let url = std::env::var("RUSTOK_BLOG_DASHBOARD_TEST_DATABASE_URL")
        .expect("disposable PostgreSQL URL");
    let db = Database::connect(url).await.expect("PostgreSQL");
    assert_eq!(db.get_database_backend(), DbBackend::Postgres);
    exercise_dashboard_snapshot(db).await;
}
