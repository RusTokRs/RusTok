//! Execute the storage transition and its guards on disposable PostgreSQL/SQLite.
use sea_orm::{ConnectionTrait, Database, DatabaseBackend, DatabaseConnection, Statement};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

const BUYER_MIGRATION: &str = "m20261218_000123_bind_fulfillment_buyer_to_order";

async fn exercise_buyer_migration(db: &DatabaseConnection) {
    let manager = SchemaManager::new(db);
    for migration in rustok_order::migrations::migrations()
        .into_iter()
        .take(1)
        .chain(
            rustok_customer::migrations::migrations()
                .into_iter()
                .take(1),
        )
        .chain(
            rustok_fulfillment::migrations::migrations()
                .into_iter()
                .take(5),
        )
    {
        migration.up(&manager).await.unwrap();
    }
    let transition = rustok_fulfillment::migrations::migrations()
        .into_iter()
        .find(|migration| migration.name() == BUYER_MIGRATION)
        .unwrap();

    let backend = db.get_database_backend();
    let tenant = Uuid::new_v4();
    let other_tenant = Uuid::new_v4();
    let selected_buyer = Uuid::new_v4();
    let old_local_buyer = Uuid::new_v4();
    let order = Uuid::new_v4();
    let guest_order = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        backend,
        "INSERT INTO customers (id, tenant_id, email) VALUES ($1, $2, 'existing@example.test')",
        [old_local_buyer.into(), tenant.into()],
    ))
    .await
    .unwrap();
    for (id, buyer) in [(order, Some(selected_buyer)), (guest_order, None)] {
        db.execute_raw(Statement::from_sql_and_values(
            backend,
            "INSERT INTO orders (id, tenant_id, customer_id, status, currency_code, total_amount)
             VALUES ($1, $2, $3, 'pending', 'USD', 10)",
            [id.into(), tenant.into(), buyer.into()],
        ))
        .await
        .unwrap();
    }

    let insert = |shipment: Uuid, owner: Uuid, order_id: Uuid, buyer: Option<Uuid>| {
        db.execute_raw(Statement::from_sql_and_values(
            backend,
            "INSERT INTO fulfillments (id, tenant_id, order_id, customer_id, status)
             VALUES ($1, $2, $3, $4, 'pending')",
            [shipment.into(), owner.into(), order_id.into(), buyer.into()],
        ))
    };
    let legacy = Uuid::new_v4();
    insert(legacy, tenant, order, Some(old_local_buyer))
        .await
        .unwrap();
    let blocked = transition.up(&manager).await.unwrap_err();
    assert!(blocked.to_string().contains("reconcile it before retrying"));
    // Refusal preserved both the installed predecessor guard and the old row.
    assert!(
        insert(Uuid::new_v4(), tenant, order, Some(selected_buyer))
            .await
            .is_err()
    );
    let deleted = db
        .execute_raw(Statement::from_sql_and_values(
            backend,
            "DELETE FROM fulfillments WHERE id = $1 AND customer_id = $2",
            [legacy.into(), old_local_buyer.into()],
        ))
        .await
        .unwrap();
    assert_eq!(deleted.rows_affected(), 1);
    transition.up(&manager).await.unwrap();
    transition.down(&manager).await.unwrap();
    assert!(
        insert(Uuid::new_v4(), tenant, order, Some(selected_buyer))
            .await
            .is_err()
    );
    transition.up(&manager).await.unwrap();
    let shipment = Uuid::new_v4();
    insert(shipment, tenant, order, Some(selected_buyer))
        .await
        .unwrap();
    let unsafe_downgrade = transition.down(&manager).await.unwrap_err();
    assert!(
        unsafe_downgrade
            .to_string()
            .contains("external-only fulfillment buyers")
    );

    // The new triggers must not resolve against Customer's table at all.
    db.execute_unprepared("DROP TABLE customers").await.unwrap();
    insert(Uuid::new_v4(), tenant, order, Some(selected_buyer))
        .await
        .unwrap();
    insert(Uuid::new_v4(), tenant, guest_order, None)
        .await
        .unwrap();
    for (owner, parent, buyer) in [
        (tenant, order, None),
        (tenant, order, Some(old_local_buyer)),
        (other_tenant, order, Some(selected_buyer)),
        (tenant, guest_order, Some(selected_buyer)),
        (tenant, Uuid::new_v4(), Some(selected_buyer)),
    ] {
        assert!(insert(Uuid::new_v4(), owner, parent, buyer).await.is_err());
    }
    let update = |buyer: Option<Uuid>| {
        db.execute_raw(Statement::from_sql_and_values(
            backend,
            "UPDATE fulfillments SET customer_id = $1 WHERE id = $2",
            [buyer.into(), shipment.into()],
        ))
    };
    assert!(update(Some(old_local_buyer)).await.is_err());
    assert!(update(None).await.is_err());
    assert_eq!(
        update(Some(selected_buyer)).await.unwrap().rows_affected(),
        1
    );
}

#[tokio::test]
async fn sqlite_fulfillment_buyer_migration_preserves_order_identity() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    exercise_buyer_migration(&db).await;
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL via RUSTOK_COMMERCE_TEST_POSTGRES_URL"]
async fn postgres_fulfillment_buyer_migration_preserves_order_identity() {
    let url =
        std::env::var("RUSTOK_COMMERCE_TEST_POSTGRES_URL").expect("disposable PostgreSQL URL");
    let admin = Database::connect(url.clone()).await.unwrap();
    assert_eq!(admin.get_database_backend(), DatabaseBackend::Postgres);
    let schema = format!("fulfillment_buyer_{}", Uuid::new_v4().simple());
    admin
        .execute_unprepared(&format!("CREATE SCHEMA {schema}"))
        .await
        .unwrap();
    let mut options = sea_orm::ConnectOptions::new(url);
    options.set_schema_search_path(&schema);
    let result = tokio::spawn(async move {
        let db = Database::connect(options).await.unwrap();
        exercise_buyer_migration(&db).await;
    })
    .await;
    admin
        .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await
        .unwrap();
    result.unwrap();
}
