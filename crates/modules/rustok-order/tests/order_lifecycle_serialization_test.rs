use std::{sync::Arc, time::Duration};

use rust_decimal::Decimal;
use rustok_api::{PortActor, PortContext};
use rustok_core::events::TransactionalEventBus;
use rustok_order::dto::{CreateOrderInput, CreateOrderLineItemInput};
use rustok_order::migrations;
use rustok_order::{
    CheckoutOrderCompensationRequest, CreateCheckoutOrderIdentityInput, OrderService,
    in_process_checkout_order_compensation_port,
};
use rustok_test_utils::{MockEventTransport, db::setup_test_db, mock_non_durable_event_bus};
use sea_orm::{ConnectOptions, ConnectionTrait, Database, DbBackend, Statement, TransactionTrait};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

#[path = "order_lifecycle_serialization/sqlite_checkout_identity_upgrade.rs"]
mod sqlite_checkout_identity_upgrade;
mod support;

async fn setup() -> (sea_orm::DatabaseConnection, OrderService) {
    let db = setup_test_db().await;
    support::ensure_order_schema(&db).await;

    apply_order_migrations(&db).await;

    (
        db.clone(),
        OrderService::new(db, mock_non_durable_event_bus()).with_native_runtime(Some(
            rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            ),
        )),
    )
}

async fn apply_order_migrations(db: &sea_orm::DatabaseConnection) {
    let manager = SchemaManager::new(db);
    for name in [
        "m20260713_000115_serialize_order_lifecycle",
        "m20260722_000118_create_order_checkout_identities",
        "m20260722_000119_extend_order_checkout_identity_result",
        "m20261218_000122_normalize_sqlite_checkout_identity_uuids",
    ] {
        order_migration(name).up(&manager).await.unwrap();
    }
}

fn order_migration(name: &str) -> Box<dyn sea_orm_migration::MigrationTrait> {
    migrations::migrations()
        .into_iter()
        .find(|m| m.name() == name)
        .unwrap()
}

fn order_input() -> CreateOrderInput {
    CreateOrderInput {
        customer_id: None,
        currency_code: "USD".to_string(),
        shipping_total: Decimal::ZERO,
        line_items: vec![CreateOrderLineItemInput {
            product_id: None,
            variant_id: None,
            fulfillment_requirement: rustok_order::OrderLineFulfillmentRequirement::Physical,
            shipping_profile_slug: Some("default".to_string()),
            seller_id: None,
            sku: Some("LIFECYCLE-SKU".to_string()),
            title: "Lifecycle item".to_string(),
            quantity: 1,
            unit_price: Decimal::new(2500, 2),
            metadata: serde_json::json!({}),
        }],
        adjustments: Vec::new(),
        tax_lines: Vec::new(),
        metadata: serde_json::json!({"source":"order-lifecycle-test"}),
    }
}

#[tokio::test]
async fn order_lifecycle_rejects_stale_and_reverse_transitions() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();

    let order = service
        .create_order(tenant_id, actor_id, order_input())
        .await
        .expect("pending order should be created");

    let confirmed = service
        .confirm_order(tenant_id, actor_id, order.id)
        .await
        .expect("pending order should confirm");
    assert_eq!(confirmed.status, "confirmed");
    assert!(confirmed.confirmed_at.is_some());

    let stale_confirm = db
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE orders
             SET status = 'confirmed', updated_at = CURRENT_TIMESTAMP
             WHERE id = ?",
            vec![order.id.into()],
        ))
        .await;
    assert!(
        stale_confirm.is_err(),
        "same-state lifecycle writes must fail so stale writers cannot duplicate events"
    );

    let paid = service
        .mark_paid(
            tenant_id,
            actor_id,
            order.id,
            "payment-ref".to_string(),
            "manual".to_string(),
        )
        .await
        .expect("confirmed order should become paid");
    assert_eq!(paid.status, "paid");
    assert!(paid.paid_at.is_some());

    let reverse = db
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE orders
             SET status = 'confirmed', paid_at = NULL, updated_at = CURRENT_TIMESTAMP
             WHERE id = ?",
            vec![order.id.into()],
        ))
        .await;
    assert!(
        reverse.is_err(),
        "paid orders must not transition backwards"
    );

    let shipped = service
        .ship_order(
            tenant_id,
            actor_id,
            order.id,
            "TRACK-1".to_string(),
            "manual".to_string(),
        )
        .await
        .expect("paid order should ship");
    assert_eq!(shipped.status, "shipped");
    assert!(shipped.shipped_at.is_some());

    let delivered = service
        .deliver_order(tenant_id, actor_id, order.id, None)
        .await
        .expect("shipped order should be delivered");
    assert_eq!(delivered.status, "delivered");
    assert!(delivered.delivered_at.is_some());

    let cancel_delivered = service
        .cancel_order(tenant_id, actor_id, order.id, Some("too late".to_string()))
        .await;
    assert!(
        cancel_delivered.is_err(),
        "delivered orders must remain terminal"
    );
}

async fn checkout_order(
    service: &OrderService,
    tenant_id: Uuid,
    actor_id: Uuid,
) -> (PortContext, CheckoutOrderCompensationRequest) {
    let operation_id = Uuid::new_v4();
    let cart_id = Uuid::new_v4();
    let order = service
        .create_checkout_order_with_channel(
            tenant_id,
            actor_id,
            order_input(),
            None,
            None,
            CreateCheckoutOrderIdentityInput {
                checkout_operation_id: operation_id,
                source_cart_id: cart_id,
                payment_collection_id: None,
                shipping_option_id: None,
                snapshot_hash: "a".repeat(64),
                request_hash: "b".repeat(64),
            },
        )
        .await
        .unwrap();
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service(actor_id.to_string()),
        "en",
        "checkout-compensation-order-lifecycle",
    )
    .with_causation_id(operation_id.to_string())
    .with_idempotency_key(format!("checkout:{operation_id}:compensate:order"))
    .with_deadline(Duration::from_secs(10));
    (
        context,
        CheckoutOrderCompensationRequest {
            checkout_operation_id: operation_id,
            cart_id,
            expected_order_id: Some(order.id),
            reason: Some("checkout_compensation".into()),
        },
    )
}

#[tokio::test]
async fn checkout_compensation_only_cancels_unpaid_orders_and_replays_once() {
    let (db, _) = setup().await;
    let transport = Arc::new(MockEventTransport::new());
    let events = TransactionalEventBus::new(transport.clone());
    let service = OrderService::new(db.clone(), events.clone()).with_native_runtime(Some(
        rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        ),
    ));
    let port = in_process_checkout_order_compensation_port(
        db.clone(),
        events,
        Some(rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )),
    );
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();
    for confirmed in [false, true] {
        let (context, request) = checkout_order(&service, tenant_id, actor_id).await;
        let order_id = request.expected_order_id.unwrap();
        if confirmed {
            service
                .confirm_order(tenant_id, actor_id, order_id)
                .await
                .unwrap();
        }
        transport.clear();
        let cancelled = port
            .compensate_checkout_order(context.clone(), request.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(cancelled.order_id, order_id);
        assert_eq!(cancelled.status, "cancelled");
        let published = transport.event_count();
        assert!(published > 0);
        let replay = port
            .compensate_checkout_order(context, request)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(replay, cancelled);
        assert_eq!(transport.event_count(), published);
    }

    let (context, request) = checkout_order(&service, tenant_id, actor_id).await;
    let order_id = request.expected_order_id.unwrap();
    service
        .confirm_order(tenant_id, actor_id, order_id)
        .await
        .unwrap();
    service
        .mark_paid(
            tenant_id,
            actor_id,
            order_id,
            "pay-1".into(),
            "manual".into(),
        )
        .await
        .unwrap();
    transport.clear();
    let error = port
        .compensate_checkout_order(context, request)
        .await
        .unwrap_err();
    assert_eq!(
        error.code,
        "order.checkout_compensation_manual_reconciliation"
    );
    assert_eq!(
        service.get_order(tenant_id, order_id).await.unwrap().status,
        "paid"
    );
    assert_eq!(transport.event_count(), 0);

    // Ordinary Order cancellation still accepts a paid order. The stricter admission
    // belongs to failed checkout, not the admin post-order cancellation command.
    assert_eq!(
        service
            .cancel_order(tenant_id, actor_id, order_id, None)
            .await
            .unwrap()
            .status,
        "cancelled"
    );
}

#[derive(Default)]
struct RecordingCompensationEffect {
    calls: std::sync::atomic::AtomicUsize,
    refuse: std::sync::atomic::AtomicBool,
}

#[async_trait::async_trait]
impl rustok_order_ports::LocalCheckoutOrderCompensationEffect<sea_orm::DatabaseTransaction>
    for RecordingCompensationEffect
{
    async fn apply(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        context: &PortContext,
        request: &CheckoutOrderCompensationRequest,
        scope: &rustok_order_ports::OrderCancellationScope,
    ) -> Result<(), rustok_api::PortError> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(scope.tenant_id.to_string(), context.tenant_id);
        assert_eq!(scope.actor_id.to_string(), context.actor.id);
        assert_eq!(Some(scope.order_id), request.expected_order_id);
        assert_eq!(scope.lines.len(), 1);
        assert_eq!(scope.lines[0].quantity, 1);
        txn.execute_raw(Statement::from_sql_and_values(
            txn.get_database_backend(),
            if txn.get_database_backend() == DbBackend::Postgres {
                "INSERT INTO checkout_effect_probe (operation_id) VALUES ($1)"
            } else {
                "INSERT INTO checkout_effect_probe (operation_id) VALUES (?)"
            },
            [request.checkout_operation_id.to_string().into()],
        ))
        .await
        .map_err(|_| rustok_api::PortError::unavailable("effect.storage", "effect write failed"))?;
        if self.refuse.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(rustok_api::PortError::conflict(
                "effect.refused",
                "effect refused",
            ));
        }
        Ok(())
    }
}

#[tokio::test]
async fn embedded_checkout_effect_rolls_back_with_order_and_never_runs_on_replay_or_paid_order() {
    use rustok_order::{CheckoutOrderCompensationPort, InProcessCheckoutOrderCompensationPort};
    use std::sync::atomic::Ordering;

    let (db, _) = setup().await;
    let transport = Arc::new(MockEventTransport::new());
    let events = TransactionalEventBus::new(transport.clone());
    let service = OrderService::new(db.clone(), events.clone()).with_native_runtime(Some(
        rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        ),
    ));
    let effect = Arc::new(RecordingCompensationEffect::default());
    let port = InProcessCheckoutOrderCompensationPort::with_local_effect_and_runtime(
        db.clone(),
        events,
        effect.clone(),
        Some(rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )),
    );
    db.execute_unprepared("CREATE TABLE checkout_effect_probe (operation_id TEXT PRIMARY KEY)")
        .await
        .unwrap();
    let marker_count = || async {
        db.query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS count FROM checkout_effect_probe",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get::<i64>("", "count")
        .unwrap()
    };
    let tenant = Uuid::new_v4();
    support::seed_project(&db, tenant).await;
    let actor = Uuid::new_v4();
    let (context, request) = checkout_order(&service, tenant, actor).await;
    let id = request.expected_order_id.unwrap();

    let mut foreign_cart = request.clone();
    foreign_cart.cart_id = Uuid::new_v4();
    assert_eq!(
        port.compensate_checkout_order(context.clone(), foreign_cart)
            .await
            .unwrap_err()
            .code,
        "order.checkout_compensation_identity_conflict"
    );
    assert_eq!(effect.calls.load(Ordering::SeqCst), 0);

    transport.clear();
    effect.refuse.store(true, Ordering::SeqCst);
    assert_eq!(
        port.compensate_checkout_order(context.clone(), request.clone())
            .await
            .unwrap_err()
            .code,
        "effect.refused"
    );
    assert_eq!(effect.calls.load(Ordering::SeqCst), 1);
    assert_eq!(marker_count().await, 0);
    assert_eq!(transport.event_count(), 0);
    assert_eq!(
        service.get_order(tenant, id).await.unwrap().status,
        "pending"
    );
    effect.refuse.store(false, Ordering::SeqCst);

    db.execute_unprepared(
        "CREATE TRIGGER reject_checkout_effect_order AFTER UPDATE OF status ON orders
         WHEN NEW.status = 'cancelled'
         BEGIN SELECT RAISE(ABORT, 'simulated order failure'); END;",
    )
    .await
    .unwrap();
    transport.clear();
    assert_eq!(
        port.compensate_checkout_order(context.clone(), request.clone())
            .await
            .unwrap_err()
            .code,
        "order.database_unavailable"
    );
    assert_eq!(effect.calls.load(Ordering::SeqCst), 2);
    assert_eq!(marker_count().await, 0);
    assert_eq!(transport.event_count(), 0);
    assert_eq!(
        service.get_order(tenant, id).await.unwrap().status,
        "pending"
    );

    db.execute_unprepared("DROP TRIGGER reject_checkout_effect_order")
        .await
        .unwrap();
    let cancelled = port
        .compensate_checkout_order(context.clone(), request.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cancelled.status, "cancelled");
    assert_eq!(marker_count().await, 1);
    let published = transport.event_count();
    assert!(published > 0);
    assert_eq!(
        port.compensate_checkout_order(context, request)
            .await
            .unwrap(),
        Some(cancelled)
    );
    assert_eq!(effect.calls.load(Ordering::SeqCst), 3);
    assert_eq!(transport.event_count(), published);

    let (context, request) = checkout_order(&service, tenant, actor).await;
    let id = request.expected_order_id.unwrap();
    service.confirm_order(tenant, actor, id).await.unwrap();
    service
        .mark_paid(tenant, actor, id, "pay-effect".into(), "manual".into())
        .await
        .unwrap();
    assert_eq!(
        port.compensate_checkout_order(context, request)
            .await
            .unwrap_err()
            .code,
        "order.checkout_compensation_manual_reconciliation"
    );
    assert_eq!(effect.calls.load(Ordering::SeqCst), 3);
    assert_eq!(marker_count().await, 1);
    assert_eq!(service.get_order(tenant, id).await.unwrap().status, "paid");
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database"]
async fn postgres_checkout_compensation_cannot_cancel_after_payment_commits_under_order_lock() {
    let url = std::env::var("RUSTOK_ORDER_TEST_POSTGRES_URL").unwrap();
    let schema = format!("order_compensation_{}", Uuid::new_v4().simple());
    let admin = Database::connect(url.clone()).await.unwrap();
    admin
        .execute_unprepared(&format!("CREATE SCHEMA {schema}"))
        .await
        .unwrap();

    let mut options = ConnectOptions::new(url);
    options.max_connections(4).set_schema_search_path(&schema);
    let db = Database::connect(options).await.unwrap();
    assert_eq!(db.get_database_backend(), DbBackend::Postgres);
    support::ensure_order_schema(&db).await;
    apply_order_migrations(&db).await;

    let transport = Arc::new(MockEventTransport::new());
    let events = TransactionalEventBus::new(transport.clone());
    let service = OrderService::new(db.clone(), events.clone()).with_native_runtime(Some(
        rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        ),
    ));
    use rustok_order::{CheckoutOrderCompensationPort, InProcessCheckoutOrderCompensationPort};
    let effect = Arc::new(RecordingCompensationEffect::default());
    let port = Arc::new(
        InProcessCheckoutOrderCompensationPort::with_local_effect_and_runtime(
            db.clone(),
            events,
            effect.clone(),
            Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            )),
        ),
    );
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();
    let (context, request) = checkout_order(&service, tenant_id, actor_id).await;
    let order_id = request.expected_order_id.unwrap();
    service
        .confirm_order(tenant_id, actor_id, order_id)
        .await
        .unwrap();

    // Advance the real lifecycle inside a payment-side transaction, but leave it
    // uncommitted so compensation's normal read still observes the confirmed order.
    let payment = db.begin().await.unwrap();
    payment
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE orders SET status = 'paid', paid_at = CURRENT_TIMESTAMP,
            payment_id = 'concurrent-pay', payment_method = 'manual'
         WHERE id = $1 AND tenant_id = $2",
            [order_id.into(), tenant_id.into()],
        ))
        .await
        .unwrap();
    assert_eq!(
        service.get_order(tenant_id, order_id).await.unwrap().status,
        "confirmed"
    );
    let payment_pid: i32 = payment
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "pid")
        .unwrap();
    transport.clear();

    let racing_port = port.clone();
    let pending = tokio::spawn(async move {
        racing_port
            .compensate_checkout_order(context, request)
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let blocked: bool = db
                .query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT EXISTS (SELECT 1 FROM pg_stat_activity
                 WHERE $1 = ANY(pg_blocking_pids(pid)) AND query ILIKE '%FOR UPDATE%') AS blocked",
                    [payment_pid.into()],
                ))
                .await
                .unwrap()
                .unwrap()
                .try_get("", "blocked")
                .unwrap();
            if blocked {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("compensation must wait on the Order lock held by payment");
    payment.commit().await.unwrap();

    let refused = tokio::time::timeout(Duration::from_secs(5), pending)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert_eq!(
        refused.code,
        "order.checkout_compensation_manual_reconciliation"
    );
    let order = service.get_order(tenant_id, order_id).await.unwrap();
    assert_eq!(order.status, "paid");
    assert_eq!(order.payment_id.as_deref(), Some("concurrent-pay"));
    assert!(order.cancelled_at.is_none());
    assert_eq!(transport.event_count(), 0);
    assert_eq!(effect.calls.load(std::sync::atomic::Ordering::SeqCst), 0);

    db.execute_unprepared("CREATE TABLE checkout_effect_probe (operation_id TEXT PRIMARY KEY)")
        .await
        .unwrap();
    let (context, request) = checkout_order(&service, tenant_id, actor_id).await;
    let cancelled = port
        .compensate_checkout_order(context.clone(), request.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cancelled.status, "cancelled");
    assert_eq!(
        port.compensate_checkout_order(context, request.clone())
            .await
            .unwrap(),
        Some(cancelled)
    );
    assert_eq!(effect.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    let marker = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT operation_id FROM checkout_effect_probe",
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        marker.try_get::<String>("", "operation_id").unwrap(),
        request.checkout_operation_id.to_string()
    );

    db.close().await.unwrap();
    admin
        .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await
        .unwrap();
}
