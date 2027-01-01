//! Upgrade evidence for the real, previously deployed SQLite checkout identity schema.

use rustok_order::{OrderCheckoutIdentityJournal, RecordOrderCheckoutIdentity};
use sea_orm::{DatabaseConnection, Value};

use super::*;

const NORMALIZE: &str = "m20261218_000122_normalize_sqlite_checkout_identity_uuids";
const SNAPSHOT: &str = "a3";
const REQUEST: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

async fn setup_legacy() -> (DatabaseConnection, OrderService) {
    let db = setup_test_db().await;
    support::ensure_order_schema(&db).await;
    let orders = OrderService::new(db.clone(), mock_non_durable_event_bus()).with_native_runtime(
        Some(rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )),
    );
    (db, orders)
}

async fn apply_legacy_identity_migrations(db: &DatabaseConnection) {
    let manager = SchemaManager::new(db);
    for name in [
        "m20260722_000118_create_order_checkout_identities",
        "m20260722_000119_extend_order_checkout_identity_result",
    ] {
        order_migration(name).up(&manager).await.unwrap();
    }
}

async fn sqlite_exec(
    db: &DatabaseConnection,
    sql: &str,
    values: impl IntoIterator<Item = Value>,
) -> Result<sea_orm::ExecResult, sea_orm::DbErr> {
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        sql,
        values,
    ))
    .await
}

#[tokio::test]
async fn checkout_identity_migration_preserves_legacy_binding_and_accepts_seaorm_enrichment() {
    let (db, orders) = setup_legacy().await;
    let tenant = Uuid::new_v4();
    support::seed_project(&db, tenant).await;
    let actor = Uuid::new_v4();
    let operation_id = Uuid::new_v4();
    let cart = Uuid::new_v4();
    let payment = Uuid::new_v4();
    let shipping = Uuid::new_v4();
    let mut input = order_input();
    input.metadata = serde_json::json!({
        "checkout": {
            "operation_id": operation_id.to_string().to_uppercase(),
            "snapshot_hash": SNAPSHOT,
            "order_request_hash": REQUEST
        }
    });
    let order = orders.create_order(tenant, actor, input).await.unwrap();
    apply_legacy_identity_migrations(&db).await;

    // The predecessor backfills the operation key as TEXT from Order JSON.
    // Accepted legacy result/cart values may also have been written as TEXT.
    sqlite_exec(
        &db,
        "UPDATE order_checkout_identities SET source_cart_id = ?1, payment_collection_id = ?2
         WHERE checkout_operation_id = ?3",
        [
            cart.to_string().into(),
            payment.to_string().into(),
            operation_id.to_string().into(),
        ],
    )
    .await
    .unwrap();
    let journal = OrderCheckoutIdentityJournal::new(db.clone());
    assert!(
        journal
            .get_by_operation(tenant, operation_id)
            .await
            .unwrap()
            .is_none()
    );
    let prior = db.query_one_raw(Statement::from_string(
        DbBackend::Sqlite,
        "SELECT typeof(checkout_operation_id) AS encoding, created_at FROM order_checkout_identities",
    )).await.unwrap().unwrap();
    assert_eq!(prior.try_get::<String>("", "encoding").unwrap(), "text");
    let created_at = prior
        .try_get::<chrono::DateTime<chrono::FixedOffset>>("", "created_at")
        .unwrap();

    order_migration(NORMALIZE)
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    let upgraded = journal
        .get_by_operation(tenant, operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(upgraded.order_id, order.id);
    assert_eq!(upgraded.created_at, created_at);
    assert_eq!(upgraded.snapshot_hash.as_deref(), Some(SNAPSHOT));
    assert_eq!(upgraded.request_hash.as_deref(), Some(REQUEST));
    assert_eq!(upgraded.payment_collection_id, Some(payment));
    assert_eq!(
        journal.get_by_cart(tenant, cart).await.unwrap(),
        Some(upgraded)
    );
    assert!(
        journal
            .get_by_operation(Uuid::new_v4(), operation_id)
            .await
            .unwrap()
            .is_none()
    );

    let forged_nil = sqlite_exec(
        &db,
        "UPDATE order_checkout_identities SET shipping_option_id = ?1 WHERE checkout_operation_id = ?2",
        [Uuid::nil().into(), operation_id.into()],
    ).await;
    assert!(
        forged_nil
            .unwrap_err()
            .to_string()
            .contains("invalid Order checkout UUID")
    );

    let exact = RecordOrderCheckoutIdentity {
        tenant_id: tenant,
        checkout_operation_id: operation_id,
        order_id: order.id,
        source_cart_id: cart,
        payment_collection_id: Some(payment),
        shipping_option_id: Some(shipping),
        snapshot_hash: SNAPSHOT.into(),
        request_hash: REQUEST.into(),
    };
    let enriched = journal.record(exact.clone()).await.unwrap();
    assert_eq!(enriched.shipping_option_id, Some(shipping));
    assert_eq!(journal.record(exact).await.unwrap(), enriched);
    assert!(sqlite_exec(
        &db,
        "UPDATE order_checkout_identities SET source_cart_id = ?1 WHERE checkout_operation_id = ?2",
        [Uuid::new_v4().into(), operation_id.into()],
    ).await.unwrap_err().to_string().contains("immutable once recorded"));

    let foreign_binding = sqlite_exec(
        &db,
        "INSERT INTO order_checkout_identities (checkout_operation_id, tenant_id, order_id)
         VALUES (?1, ?2, ?3)",
        [
            Uuid::new_v4().into(),
            Uuid::new_v4().into(),
            order.id.into(),
        ],
    )
    .await;
    assert!(
        foreign_binding
            .unwrap_err()
            .to_string()
            .contains("invalid Order checkout UUID")
    );
}

#[tokio::test]
async fn checkout_identity_migration_rolls_back_for_duplicates_and_invalid_legacy_results() {
    for duplicate in [false, true] {
        let (db, orders) = setup_legacy().await;
        let tenant = Uuid::new_v4();
        support::seed_project(&db, tenant).await;
        let actor = Uuid::new_v4();
        let first = orders
            .create_order(tenant, actor, order_input())
            .await
            .unwrap();
        let second = orders
            .create_order(tenant, actor, order_input())
            .await
            .unwrap();
        apply_legacy_identity_migrations(&db).await;

        let key = "aaaaaaaa-1111-4111-8111-aaaaaaaaaaaa";
        sqlite_exec(
            &db,
            "INSERT INTO order_checkout_identities
                (checkout_operation_id, tenant_id, order_id, shipping_option_id)
             VALUES (?1, ?2, ?3, ?4)",
            [
                key.into(),
                tenant.into(),
                first.id.into(),
                (!duplicate).then_some("invalid-id-preexisting").into(),
            ],
        )
        .await
        .unwrap();
        if duplicate {
            sqlite_exec(
                &db,
                "INSERT INTO order_checkout_identities (checkout_operation_id, tenant_id, order_id)
                 VALUES (?1, ?2, ?3)",
                [key.to_uppercase().into(), tenant.into(), second.id.into()],
            )
            .await
            .unwrap();
        }

        let error = order_migration(NORMALIZE)
            .up(&SchemaManager::new(&db))
            .await
            .unwrap_err();
        assert!(error.to_string().contains(if duplicate {
            "UNIQUE constraint failed"
        } else {
            "refused malformed or unbound"
        }));
        let counts = db.query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS total, SUM(typeof(checkout_operation_id) = 'text') AS text_rows,
              MAX(shipping_option_id) AS shipping FROM order_checkout_identities",
        )).await.unwrap().unwrap();
        let expected_count = if duplicate { 2i64 } else { 1i64 };
        assert_eq!(counts.try_get::<i64>("", "total").unwrap(), expected_count);
        assert_eq!(
            counts.try_get::<i64>("", "text_rows").unwrap(),
            expected_count
        );
        assert_eq!(
            counts.try_get::<Option<String>>("", "shipping").unwrap(),
            (!duplicate).then(|| "invalid-id-preexisting".to_owned())
        );

        let guards = db
            .query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT COUNT(*) AS total FROM sqlite_master WHERE type = 'trigger' AND name IN (
               'order_checkout_identity_guard_insert', 'order_checkout_identity_guard_update',
               'order_checkout_identity_result_guard_insert')",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(guards.try_get::<i64>("", "total").unwrap(), 3);
    }
}
