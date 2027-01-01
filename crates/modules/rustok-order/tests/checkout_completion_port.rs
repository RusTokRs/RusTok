use std::{path::PathBuf, sync::Arc, time::Duration};

use chrono::Utc;
use rust_decimal::Decimal;
use rustok_api::{PLATFORM_FALLBACK_LOCALE, PortActor, PortContext, PortErrorKind};
use rustok_core::events::TransactionalEventBus;
use rustok_order::{
    CheckoutCompletionPort, CheckoutResultByOperationRequest, CheckoutResultRequest,
    CompleteCheckoutPortRequest,
    entities::{order, order_checkout_identity},
    in_process_checkout_completion_port,
};
use rustok_outbox::OutboxTransport;
use sea_orm::{
    ActiveModelTrait, ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend,
    Schema, Set,
};
use serde_json::json;
use uuid::Uuid;

mod support;

struct TestDatabase {
    db: DatabaseConnection,
    path: PathBuf,
}

impl TestDatabase {
    async fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "rustok-order-checkout-completion-{}.sqlite",
            Uuid::new_v4()
        ));
        let mut options = ConnectOptions::new(format!("sqlite://{}?mode=rwc", path.display()));
        options
            .max_connections(4)
            .min_connections(1)
            .sqlx_logging(false);
        let db = Database::connect(options).await.unwrap();
        db.execute_unprepared("PRAGMA busy_timeout = 5000;")
            .await
            .unwrap();

        support::ensure_order_schema(&db).await;

        let backend = DbBackend::Sqlite;
        let schema = Schema::new(backend);
        let statement = schema
            .create_table_from_entity(order_checkout_identity::Entity)
            .if_not_exists()
            .to_owned();
        db.execute_raw(backend.build(&statement)).await.unwrap();

        db.execute_unprepared(
            "CREATE UNIQUE INDEX IF NOT EXISTS ux_test_completion_identity_order ON order_checkout_identities (tenant_id, order_id);",
        )
        .await
        .unwrap();
        db.execute_unprepared(
            "CREATE UNIQUE INDEX IF NOT EXISTS ux_test_completion_identity_cart ON order_checkout_identities (tenant_id, source_cart_id);",
        )
        .await
        .unwrap();

        Self { db, path }
    }

    async fn seed_completed_identity(&self) -> SeededIdentity {
        let tenant_id = Uuid::new_v4();
        let operation_id = Uuid::new_v4();
        let cart_id = Uuid::new_v4();
        let order_id = Uuid::new_v4();
        let payment_collection_id = Uuid::new_v4();
        let shipping_option_id = Uuid::new_v4();
        let now = Utc::now().fixed_offset();

        order::ActiveModel {
            id: Set(order_id),
            tenant_id: Set(tenant_id),
            channel_id: Set(None),
            channel_slug: Set(None),
            customer_id: Set(None),
            status: Set("confirmed".to_string()),
            currency_code: Set("USD".to_string()),
            shipping_total: Set(Decimal::new(500, 2)),
            total_amount: Set(Decimal::new(2500, 2)),
            tax_total: Set(Decimal::new(200, 2)),
            tax_included: Set(false),
            metadata: Set(json!({})),
            payment_id: Set(None),
            payment_method: Set(None),
            tracking_number: Set(None),
            carrier: Set(None),
            cancellation_reason: Set(None),
            delivered_signature: Set(None),
            created_at: Set(now),
            updated_at: Set(now),
            confirmed_at: Set(Some(now)),
            paid_at: Set(None),
            shipped_at: Set(None),
            delivered_at: Set(None),
            cancelled_at: Set(None),
        }
        .insert(&self.db)
        .await
        .unwrap();

        order_checkout_identity::ActiveModel {
            checkout_operation_id: Set(operation_id),
            tenant_id: Set(tenant_id),
            order_id: Set(order_id),
            source_cart_id: Set(Some(cart_id)),
            payment_collection_id: Set(Some(payment_collection_id)),
            shipping_option_id: Set(Some(shipping_option_id)),
            snapshot_hash: Set(Some("a".repeat(64))),
            request_hash: Set(Some("b".repeat(64))),
            created_at: Set(now),
        }
        .insert(&self.db)
        .await
        .unwrap();

        SeededIdentity {
            tenant_id,
            operation_id,
            cart_id,
            order_id,
            payment_collection_id,
        }
    }
}

impl Drop for TestDatabase {
    fn drop(&mut self) {
        for path in [
            &self.path,
            &self.path.with_extension("sqlite-shm"),
            &self.path.with_extension("sqlite-wal"),
        ] {
            drop(std::fs::remove_file(path));
        }
    }
}

struct SeededIdentity {
    tenant_id: Uuid,
    operation_id: Uuid,
    cart_id: Uuid,
    order_id: Uuid,
    payment_collection_id: Uuid,
}

fn read_context(tenant_id: Uuid, correlation: &str) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::service("checkout-completion-test"),
        PLATFORM_FALLBACK_LOCALE,
        correlation,
    )
    .with_deadline(Duration::from_secs(3))
}

fn write_context(tenant_id: Uuid, operation_id: Uuid) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::user(Uuid::new_v4().to_string()),
        PLATFORM_FALLBACK_LOCALE,
        format!("checkout-completion-test:{operation_id}"),
    )
    .with_causation_id(operation_id.to_string())
    .with_idempotency_key(format!("checkout:{operation_id}"))
    .with_deadline(Duration::from_secs(3))
}

fn port(database: &TestDatabase) -> Arc<dyn CheckoutCompletionPort> {
    in_process_checkout_completion_port(
        database.db.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(database.db.clone()))),
        Some(rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )),
    )
}

#[tokio::test]
async fn reads_checkout_result_by_cart_and_operation() {
    let database = TestDatabase::new().await;
    let seeded = database.seed_completed_identity().await;
    let port = port(&database);

    let by_cart = port
        .read_checkout_result(
            read_context(seeded.tenant_id, "checkout-result-by-cart"),
            CheckoutResultRequest {
                cart_id: seeded.cart_id,
            },
        )
        .await
        .unwrap();
    let by_operation = port
        .read_checkout_result_by_operation(
            read_context(seeded.tenant_id, "checkout-result-by-operation"),
            CheckoutResultByOperationRequest {
                checkout_operation_id: seeded.operation_id,
            },
        )
        .await
        .unwrap();

    assert_eq!(by_cart, by_operation);
    assert_eq!(by_cart.order_id, seeded.order_id);
    assert_eq!(
        by_cart.payment_collection_id,
        Some(seeded.payment_collection_id)
    );
    assert_eq!(by_cart.status, "confirmed");
}

#[tokio::test]
async fn conflicting_completion_replay_returns_typed_conflict() {
    let database = TestDatabase::new().await;
    let seeded = database.seed_completed_identity().await;
    let port = port(&database);

    let error = port
        .complete_checkout(
            write_context(seeded.tenant_id, seeded.operation_id),
            CompleteCheckoutPortRequest {
                cart_id: seeded.cart_id,
                customer_id: None,
                payment_collection_id: Some(seeded.payment_collection_id),
                shipping_option_id: None,
                channel_id: None,
                channel_slug: None,
                locale: None,
                fallback_locale: None,
                currency_code: "USD".to_string(),
                shipping_total: Decimal::ZERO,
                line_items: Vec::new(),
                adjustments: Vec::new(),
                tax_lines: Vec::new(),
                metadata: json!({}),
            },
        )
        .await
        .unwrap_err();

    assert_eq!(error.kind, PortErrorKind::Conflict);
    assert_eq!(error.code, "order.checkout_request_conflict");
}

#[tokio::test]
async fn checkout_projection_requires_exact_stored_cart_and_order() {
    use rustok_order::in_process_checkout_order_projection_read_port;
    use rustok_order_ports::ReadCheckoutOrderProjectionRequest;
    let database = TestDatabase::new().await;
    let seeded = database.seed_completed_identity().await;
    let projection = in_process_checkout_order_projection_read_port(
        database.db.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(database.db.clone()))),
        Some(rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )),
    );
    let request = ReadCheckoutOrderProjectionRequest {
        checkout_operation_id: seeded.operation_id,
        expected_order_id: seeded.order_id,
        expected_cart_id: seeded.cart_id,
        locale: None,
        fallback_locale: None,
    };
    let context = read_context(seeded.tenant_id, "checkout-projection")
        .with_causation_id(seeded.operation_id.to_string());
    let result = projection
        .read_checkout_order(context.clone(), request.clone())
        .await
        .unwrap();
    assert_eq!(result.id, seeded.order_id);
    assert_eq!(result.tenant_id, seeded.tenant_id);
    assert_eq!(result.status, "confirmed");
    for forged in [
        ReadCheckoutOrderProjectionRequest {
            expected_order_id: Uuid::new_v4(),
            ..request.clone()
        },
        ReadCheckoutOrderProjectionRequest {
            expected_cart_id: Uuid::new_v4(),
            ..request.clone()
        },
    ] {
        let refused = projection
            .read_checkout_order(context.clone(), forged)
            .await
            .unwrap_err();
        assert_eq!(refused.kind, PortErrorKind::Conflict);
        assert_eq!(refused.code, "order.checkout_order_identity_conflict");
    }
    let foreign = projection
        .read_checkout_order(
            read_context(Uuid::new_v4(), "foreign-projection"),
            request.clone(),
        )
        .await
        .unwrap_err();
    assert_eq!(foreign.kind, PortErrorKind::NotFound);
    assert_eq!(
        projection
            .read_checkout_order(context, request)
            .await
            .unwrap()
            .status,
        "confirmed"
    );
}

#[tokio::test]
async fn selected_checkout_lifecycle_creates_once_and_confirms_exact_identity() {
    use rustok_order_ports::{
        ConfirmCheckoutOrderRequest, CreateOrderInput, CreateOrderLineItemInput,
        CreatePendingCheckoutOrderRequest, OrderLineFulfillmentRequirement,
        ReadCheckoutOrderProjectionRequest, checkout_order_request_hash,
    };
    let database = TestDatabase::new().await;
    let tenant_id = Uuid::new_v4();
    support::seed_project(&database.db, tenant_id).await;
    let operation = Uuid::new_v4();
    let cart = Uuid::new_v4();
    let channel_id = Uuid::new_v4();
    let snapshot_hash = "a".repeat(64);
    let binding = rustok_order::in_process_checkout_order_lifecycle_binding(
        database.db.clone(),
        rustok_test_utils::mock_non_durable_event_bus(),
        Some(rustok_order::OrderServiceRuntime::new(
            None, None, // The admitted checkout must not require a live language provider.
        )),
    );
    let mut input = CreateOrderInput {
        customer_id: None,
        currency_code: "USD".into(),
        shipping_total: Decimal::ZERO,
        line_items: vec![CreateOrderLineItemInput {
            product_id: None,
            variant_id: None,
            fulfillment_requirement: OrderLineFulfillmentRequirement::Digital,
            shipping_profile_slug: None,
            seller_id: None,
            sku: None,
            title: "Checkout test".into(),
            quantity: 1,
            unit_price: Decimal::ONE,
            metadata: json!({}),
        }],
        adjustments: vec![],
        tax_lines: vec![],
        metadata: json!({"cart_context": {"locale": "sr-Latn-RS"}, "checkout": {"operation_id": operation.to_string(), "snapshot_hash": snapshot_hash}}),
    };
    let hash = checkout_order_request_hash(&input, Some(channel_id), Some("shop")).unwrap();
    input.metadata["checkout"]["order_request_hash"] = json!(hash);
    let request = CreatePendingCheckoutOrderRequest {
        checkout_operation_id: operation,
        cart_id: cart,
        snapshot_hash,
        request_hash: hash,
        channel_id: Some(channel_id),
        channel_slug: Some("shop".into()),
        input,
    };
    let context = write_context(tenant_id, operation);
    let mut changed = request.clone();
    changed.input.line_items[0].quantity = 2; // digest no longer proves the supplied content
    assert_eq!(
        binding
            .commands()
            .create_pending_checkout_order(context.clone(), changed)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Validation
    );
    let mut missing_locale = request.clone();
    missing_locale
        .input
        .metadata
        .as_object_mut()
        .unwrap()
        .remove("cart_context");
    missing_locale.request_hash =
        checkout_order_request_hash(&missing_locale.input, Some(channel_id), Some("shop")).unwrap();
    missing_locale.input.metadata["checkout"]["order_request_hash"] =
        json!(missing_locale.request_hash);
    assert_eq!(
        binding
            .commands()
            .create_pending_checkout_order(context.clone(), missing_locale)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Validation
    );
    let created = binding
        .commands()
        .create_pending_checkout_order(context.clone(), request.clone())
        .await
        .unwrap();
    let mut substituted_locale = created.clone();
    substituted_locale.order.metadata["locale"] = json!("en");
    assert_eq!(
        rustok_order_ports::validate_checkout_order_creation_response(
            tenant_id,
            &request,
            &substituted_locale
        )
        .unwrap_err()
        .code,
        "order.checkout_creation_locale_invalid"
    );
    let mut substituted = created.clone();
    substituted.order.total_amount += Decimal::ONE;
    assert_eq!(
        rustok_order_ports::validate_checkout_order_creation_response(
            tenant_id,
            &request,
            &substituted
        )
        .unwrap_err()
        .code,
        "order.checkout_creation_economics_invalid"
    );
    let mut substituted = created.clone();
    substituted.identity.source_cart_id = Some(Uuid::new_v4());
    assert_eq!(
        rustok_order_ports::validate_checkout_order_creation_response(
            tenant_id,
            &request,
            &substituted
        )
        .unwrap_err()
        .code,
        "order.checkout_creation_response_invalid"
    );
    assert_eq!(created.order.status, "pending");
    assert_eq!(created.order.metadata["locale"], "sr-Latn-RS");
    assert_eq!(created.identity.source_cart_id, Some(cart));
    let replay = binding
        .commands()
        .create_pending_checkout_order(context.clone(), request.clone())
        .await
        .unwrap();
    assert_eq!(replay.order.id, created.order.id);
    assert_eq!(replay.order.metadata["locale"], "sr-Latn-RS");
    let mut other_cart = request;
    other_cart.cart_id = Uuid::new_v4();
    assert_eq!(
        binding
            .commands()
            .create_pending_checkout_order(context.clone(), other_cart)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    let confirmation = ConfirmCheckoutOrderRequest {
        projection: ReadCheckoutOrderProjectionRequest {
            checkout_operation_id: operation,
            expected_cart_id: cart,
            expected_order_id: created.order.id,
            locale: None,
            fallback_locale: None,
        },
    };
    let mut forged = confirmation.clone();
    forged.projection.expected_cart_id = Uuid::new_v4();
    assert_eq!(
        binding
            .commands()
            .confirm_checkout_order(context.clone(), forged)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    let confirmed = binding
        .commands()
        .confirm_checkout_order(context.clone(), confirmation.clone())
        .await
        .unwrap();
    assert_eq!(confirmed.status, "confirmed");
    let replay = binding
        .commands()
        .confirm_checkout_order(context, confirmation)
        .await
        .unwrap();
    assert_eq!(replay.id, confirmed.id);
    assert_eq!(replay.confirmed_at, confirmed.confirmed_at);
}

#[tokio::test]
async fn completion_port_preserves_prepared_channel_locale_without_live_authority() {
    use rustok_order_ports::{CreateOrderLineItemInput, OrderLineFulfillmentRequirement};
    use sea_orm::{EntityTrait, PaginatorTrait};
    let database = TestDatabase::new().await;
    let tenant = Uuid::new_v4();
    support::seed_project(&database.db, tenant).await;
    let operation = Uuid::new_v4();
    let port = in_process_checkout_completion_port(
        database.db.clone(),
        rustok_test_utils::mock_non_durable_event_bus(),
        Some(rustok_order::OrderServiceRuntime::new(None, None)),
    );
    let context = write_context(tenant, operation);
    let request = CompleteCheckoutPortRequest {
        cart_id: Uuid::new_v4(),
        customer_id: None,
        payment_collection_id: None,
        shipping_option_id: None,
        channel_id: Some(Uuid::new_v4()),
        channel_slug: Some("shop".into()),
        locale: Some("en".into()), // display, never the frozen Cart locale
        fallback_locale: None,
        currency_code: "USD".into(),
        shipping_total: Decimal::ZERO,
        line_items: vec![CreateOrderLineItemInput {
            product_id: None,
            variant_id: None,
            fulfillment_requirement: OrderLineFulfillmentRequirement::Digital,
            shipping_profile_slug: None,
            seller_id: None,
            sku: None,
            title: "Saved title".into(),
            quantity: 1,
            unit_price: Decimal::ONE,
            metadata: json!({}),
        }],
        adjustments: vec![],
        tax_lines: vec![],
        metadata: json!({"cart_context": {"locale": "sr-Latn-RS"}}),
    };
    let mut invalid = request.clone();
    invalid.metadata = json!({});
    assert_eq!(
        port.complete_checkout(context.clone(), invalid)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Validation
    );
    assert_eq!(order::Entity::find().count(&database.db).await.unwrap(), 0);
    let completed = port
        .complete_checkout(context.clone(), request.clone())
        .await
        .unwrap();
    let replay = port.complete_checkout(context, request).await.unwrap();
    assert_eq!(completed, replay);
    let row = order::Entity::find_by_id(completed.order_id)
        .one(&database.db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.metadata["locale"], "sr-Latn-RS");
    let titles = rustok_order::entities::order_line_item_translation::Entity::find()
        .all(&database.db)
        .await
        .unwrap();
    assert_eq!(titles.len(), 1);
    assert_eq!(titles[0].locale, "sr-Latn-RS");
    assert_eq!(order::Entity::find().count(&database.db).await.unwrap(), 1);
}
