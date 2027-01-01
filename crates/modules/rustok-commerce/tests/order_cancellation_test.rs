//! Order cancellation orchestration (`DECISIONS/2026-10-21-order-cancellation-orchestration.md`).
//!
//! Run with `cargo test -p rustok-commerce --test order_cancellation_test`.

use std::time::Duration;

use rust_decimal::Decimal;
use rustok_api::{PortActor, PortContext};
use rustok_commerce::{
    OrderCancellationOrchestrator, graphql_runtime::CommercePaymentCommandRuntime,
};
use rustok_order::CancelOrderRequest;
use rustok_order::dto::{
    CreateOrderInput, CreateOrderLineItemInput, OrderLineFulfillmentRequirement, OrderResponse,
};
use rustok_order::services::OrderService;
use rustok_payment::dto::{
    AuthorizePaymentInput, CapturePaymentInput, CreatePaymentCollectionInput,
    PaymentCollectionResponse,
};
use rustok_payment::services::PaymentService;
use rustok_test_utils::mock_non_durable_event_bus;
use sea_orm::{Database, DatabaseConnection};
use uuid::Uuid;

mod support;

async fn setup() -> (DatabaseConnection, Uuid, Uuid) {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    support::ensure_commerce_schema(&db).await;
    let tenant = Uuid::new_v4();
    rustok_test_host::insert_project(
        &db,
        tenant,
        "Order fixture",
        &format!("order-{tenant}"),
        "en",
        None,
    )
    .await
    .unwrap();
    (db, tenant, Uuid::new_v4())
}

type CancellationOwner = std::sync::Arc<
    dyn rustok_order_ports::OrderCancellationTransactionPort<sea_orm::DatabaseTransaction>,
>;

fn embedded_orchestrator(db: &DatabaseConnection) -> OrderCancellationOrchestrator {
    cancellation_orchestrator(
        db,
        Some(
            rustok_order::in_process_order_cancellation_transaction_port(
                db.clone(),
                mock_non_durable_event_bus(),
                Some(rustok_order::OrderServiceRuntime::new(
                    None,
                    Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
                )),
            ),
        ),
    )
}

fn cancellation_orchestrator(
    db: &DatabaseConnection,
    owner: Option<CancellationOwner>,
) -> OrderCancellationOrchestrator {
    let events = mock_non_durable_event_bus();
    let commands = support::fulfillment_admin_command_runtime(
        db.clone(),
        rustok_fulfillment::providers::FulfillmentProviderRegistry::with_manual_provider(),
        rustok_order::in_process_order_read_port(db.clone(), events.clone()),
        Some(
            rustok_inventory::shipment_stock::in_process_inventory_shipment_port(
                crate::product_reference::transaction(),
                db.clone(),
                events.clone(),
            ),
        ),
    )
    .command_port();
    let payments = embedded_payment_commands(db);
    OrderCancellationOrchestrator::new(
        db.clone(),
        owner,
        rustok_fulfillment::in_process_fulfillment_read_port(db.clone()),
        commands,
        rustok_payment::in_process_payment_admin_read_port(db.clone()),
        payments.collection_command_port(),
        payments.refund_command_port(),
        None,
    )
}

fn embedded_payment_commands(db: &DatabaseConnection) -> CommercePaymentCommandRuntime {
    (|db: sea_orm::DatabaseConnection,
      registry: rustok_payment::providers::PaymentProviderRegistry| {
        rustok_commerce::graphql_runtime::CommercePaymentCommandRuntime::new(
            rustok_payment_ports::PaymentCollectionRuntime::new(
                rustok_payment::in_process_payment_collection_port(db.clone()),
            ),
            rustok_payment_ports::PaymentAdminCollectionCommandRuntime::new(
                rustok_payment::in_process_payment_admin_collection_command_port(
                    db.clone(),
                    registry.clone(),
                    rustok_commerce::checkout_execution_admission_port(db.clone()),
                ),
            ),
            rustok_payment_ports::PaymentAdminRefundCommandRuntime::new(
                rustok_payment::in_process_payment_admin_refund_command_port(db, registry),
            ),
        )
    })(
        db.clone(),
        rustok_payment::providers::PaymentProviderRegistry::with_manual_provider(),
    )
}

async fn create_order(db: &DatabaseConnection, tenant_id: Uuid, actor_id: Uuid) -> OrderResponse {
    OrderService::new(db.clone(), mock_non_durable_event_bus())
        .with_native_runtime(Some(rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )))
        .create_order(
            tenant_id,
            actor_id,
            CreateOrderInput {
                customer_id: Some(Uuid::new_v4()),
                currency_code: "usd".to_string(),
                shipping_total: Decimal::ZERO,
                line_items: vec![CreateOrderLineItemInput {
                    product_id: None,
                    variant_id: None,
                    fulfillment_requirement: OrderLineFulfillmentRequirement::Physical,
                    shipping_profile_slug: Some("default".to_string()),
                    seller_id: None,
                    sku: Some("CANCEL-1".to_string()),
                    title: "Cancellable".to_string(),
                    quantity: 2,
                    unit_price: Decimal::new(2500, 2),
                    metadata: serde_json::json!({}),
                }],
                adjustments: Vec::new(),
                tax_lines: Vec::new(),
                metadata: serde_json::json!({"source":"order-cancellation-test"}),
            },
        )
        .await
        .unwrap()
}

async fn create_collection(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    order: &OrderResponse,
    capture: bool,
) -> PaymentCollectionResponse {
    let payments = PaymentService::new(db.clone());
    let collection = payments
        .create_collection(
            tenant_id,
            CreatePaymentCollectionInput {
                cart_id: None,
                order_id: Some(order.id),
                customer_id: order.customer_id,
                currency_code: "usd".to_string(),
                amount: order.total_amount,
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap();
    payments
        .authorize_collection(
            tenant_id,
            collection.id,
            AuthorizePaymentInput {
                provider_id: Some("manual".to_string()),
                provider_payment_id: Some(format!("cancel-test-{}", collection.id)),
                amount: Some(order.total_amount),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap();
    if capture {
        payments
            .capture_collection(
                tenant_id,
                collection.id,
                CapturePaymentInput {
                    amount: Some(order.total_amount),
                    metadata: serde_json::json!({}),
                },
            )
            .await
            .unwrap();
    }
    payments
        .get_collection(tenant_id, collection.id)
        .await
        .unwrap()
}

fn context(tenant_id: Uuid, actor_id: Uuid, key: &str) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::user(actor_id.to_string()),
        "en",
        "order-cancellation-test",
    )
    .with_idempotency_key(key)
    .with_deadline(Duration::from_secs(30))
}

fn request(order_id: Uuid) -> CancelOrderRequest {
    CancelOrderRequest {
        order_id,
        reason: Some("customer asked".to_string()),
    }
}

#[tokio::test]
async fn cancelling_a_plain_order_is_idempotent() {
    let (db, tenant_id, actor_id) = setup().await;
    let order = create_order(&db, tenant_id, actor_id).await;
    let orchestrator = embedded_orchestrator(&db);

    let first = orchestrator
        .cancel(context(tenant_id, actor_id, "cancel-1"), request(order.id))
        .await
        .unwrap();
    assert_eq!(first.status, "cancelled");

    let replay = orchestrator
        .cancel(context(tenant_id, actor_id, "cancel-2"), request(order.id))
        .await
        .unwrap();
    assert_eq!(replay.status, "cancelled");
}

struct SubstitutingCancellationOwner(OrderResponse);

#[async_trait::async_trait]
impl rustok_order_ports::OrderCancellationTransactionPort<sea_orm::DatabaseTransaction>
    for SubstitutingCancellationOwner
{
    async fn read_for_cancellation(
        &self,
        _: PortContext,
        _: Uuid,
    ) -> Result<OrderResponse, rustok_api::PortError> {
        Ok(self.0.clone())
    }

    async fn cancel(
        &self,
        _: PortContext,
        _: CancelOrderRequest,
        _: Option<
            &dyn rustok_order_ports::LocalOrderCancellationEffect<sea_orm::DatabaseTransaction>,
        >,
    ) -> Result<OrderResponse, rustok_api::PortError> {
        panic!("an unverified admission must not execute the final cancellation")
    }
}

#[tokio::test]
async fn withheld_or_substituted_order_cancellation_has_no_peer_effects() {
    let (db, tenant_id, actor_id) = setup().await;
    let order = create_order(&db, tenant_id, actor_id).await;
    let collection = create_collection(&db, tenant_id, &order, false).await;
    let mut foreign = order.clone();
    foreign.tenant_id = Uuid::new_v4();
    let mut wrong_order = order.clone();
    wrong_order.id = Uuid::new_v4();
    for (owner, expected) in [
        (None, "order_cancellation.embedded_order_required"),
        (
            Some(std::sync::Arc::new(SubstitutingCancellationOwner(foreign)) as CancellationOwner),
            "order.cancellation_response_invalid",
        ),
        (
            Some(
                std::sync::Arc::new(SubstitutingCancellationOwner(wrong_order))
                    as CancellationOwner,
            ),
            "order.cancellation_response_invalid",
        ),
    ] {
        let error = cancellation_orchestrator(&db, owner)
            .cancel(
                context(tenant_id, actor_id, "refused-owner"),
                request(order.id),
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, expected);
        assert_eq!(
            OrderService::new(db.clone(), mock_non_durable_event_bus())
                .with_native_runtime(Some(rustok_order::OrderServiceRuntime::new(
                    None,
                    Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy())
                )))
                .get_order(tenant_id, order.id)
                .await
                .unwrap()
                .status,
            order.status
        );
        assert_eq!(
            PaymentService::new(db.clone())
                .get_collection(tenant_id, collection.id)
                .await
                .unwrap()
                .status,
            "authorized"
        );
    }
}

#[tokio::test]
async fn custom_order_runtime_cannot_enter_the_embedded_cancellation_saga() {
    let (db, tenant_id, actor_id) = setup().await;
    let order = create_order(&db, tenant_id, actor_id).await;
    let collection = create_collection(&db, tenant_id, &order, false).await;
    let events = mock_non_durable_event_bus();
    // Even a port that can act on this local Order is not a trusted embedded
    // transaction binding when it was selected as an opaque host port.
    let order_commands = rustok_order_ports::OrderAdminCommandRuntime::new(
        rustok_order::in_process_order_admin_command_port_with_runtime(
            db.clone(),
            events.clone(),
            Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            )),
        ),
    );
    let projector = |commands: &rustok_order_ports::OrderAdminCommandRuntime| {
        rustok_commerce::OrderShipmentProjector::new(
            rustok_order::in_process_order_read_port(db.clone(), mock_non_durable_event_bus()),
            commands.command_port(),
            rustok_fulfillment::in_process_fulfillment_read_port(db.clone()),
        )
    };
    let runtime = rustok_commerce::orchestrated_order_admin_command_runtime(
        order_commands.clone(),
        cancellation_orchestrator(&db, None),
        projector(&order_commands),
    );

    let error = runtime
        .command_port()
        .cancel(
            context(tenant_id, actor_id, "custom-order"),
            request(order.id),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, "order_cancellation.embedded_order_required");
    assert_eq!(
        OrderService::new(db.clone(), events)
            .with_native_runtime(Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy())
            )))
            .get_order(tenant_id, order.id)
            .await
            .unwrap()
            .status,
        order.status
    );
    assert_eq!(
        PaymentService::new(db.clone())
            .get_collection(tenant_id, collection.id)
            .await
            .unwrap()
            .status,
        "authorized"
    );

    // Withdrawing the admin capability must also refuse execution even when a
    // transaction participant is explicitly present.
    let withdrawn = rustok_order_ports::OrderAdminCommandRuntime::unavailable();
    let runtime = rustok_commerce::orchestrated_order_admin_command_runtime(
        withdrawn.clone(),
        embedded_orchestrator(&db),
        projector(&withdrawn),
    );
    let error = runtime
        .command_port()
        .cancel(
            context(tenant_id, actor_id, "withdrawn-order"),
            request(order.id),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, "order.admin_command_unavailable");
    assert_eq!(
        PaymentService::new(db.clone())
            .get_collection(tenant_id, collection.id)
            .await
            .unwrap()
            .status,
        "authorized"
    );

    let embedded = rustok_order_ports::OrderAdminCommandRuntime::new(
        rustok_order::in_process_order_admin_command_port_with_runtime(
            db.clone(),
            mock_non_durable_event_bus(),
            Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            )),
        ),
    );
    let embedded = rustok_commerce::orchestrated_order_admin_command_runtime(
        embedded.clone(),
        embedded_orchestrator(&db),
        projector(&embedded),
    );
    let cancelled = embedded
        .command_port()
        .cancel(
            context(tenant_id, actor_id, "embedded-order"),
            request(order.id),
        )
        .await
        .unwrap();
    assert_eq!(cancelled.status, "cancelled");
    assert_eq!(
        PaymentService::new(db)
            .get_collection(tenant_id, collection.id)
            .await
            .unwrap()
            .status,
        "cancelled"
    );
}

#[tokio::test]
async fn cancelling_voids_an_authorized_collection() {
    let (db, tenant_id, actor_id) = setup().await;
    let order = create_order(&db, tenant_id, actor_id).await;
    let collection = create_collection(&db, tenant_id, &order, false).await;
    let orchestrator = embedded_orchestrator(&db);

    let cancelled = orchestrator
        .cancel(
            context(tenant_id, actor_id, "cancel-void"),
            request(order.id),
        )
        .await
        .unwrap();
    assert_eq!(cancelled.status, "cancelled");

    let after = PaymentService::new(db.clone())
        .get_collection(tenant_id, collection.id)
        .await
        .unwrap();
    assert_eq!(after.status, "cancelled");
}

#[tokio::test]
async fn cancelling_refunds_a_captured_collection_in_full_once() {
    let (db, tenant_id, actor_id) = setup().await;
    let order = create_order(&db, tenant_id, actor_id).await;
    let collection = create_collection(&db, tenant_id, &order, true).await;
    let orchestrator = embedded_orchestrator(&db);

    orchestrator
        .cancel(
            context(tenant_id, actor_id, "cancel-refund-1"),
            request(order.id),
        )
        .await
        .unwrap();
    // A repeated command (even with a new idempotency key) must not create a second refund.
    orchestrator
        .cancel(
            context(tenant_id, actor_id, "cancel-refund-2"),
            request(order.id),
        )
        .await
        .unwrap();

    let after = PaymentService::new(db.clone())
        .get_collection(tenant_id, collection.id)
        .await
        .unwrap();
    assert_eq!(after.refunds.len(), 1);
    assert_eq!(after.refunds[0].amount, collection.captured_amount);
}

#[tokio::test]
async fn cancel_requires_write_semantics() {
    let (db, tenant_id, actor_id) = setup().await;
    let order = create_order(&db, tenant_id, actor_id).await;
    let orchestrator = embedded_orchestrator(&db);

    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::user(actor_id.to_string()),
        "en",
        "order-cancellation-test",
    );
    assert!(
        orchestrator
            .cancel(context, request(order.id))
            .await
            .is_err()
    );
}

#[derive(Default)]
struct RejectPendingCancellation(
    std::sync::Mutex<
        Vec<(
            PortContext,
            rustok_fulfillment::CancelAdminFulfillmentRequest,
        )>,
    >,
);

#[async_trait::async_trait]
impl rustok_fulfillment::FulfillmentAdminCommandPort for RejectPendingCancellation {
    async fn ship_fulfillment(
        &self,
        _: PortContext,
        _: rustok_fulfillment::ShipAdminFulfillmentRequest,
    ) -> Result<rustok_fulfillment::FulfillmentResponse, rustok_api::PortError> {
        panic!("order cancellation must not ship")
    }

    async fn deliver_fulfillment(
        &self,
        _: PortContext,
        _: rustok_fulfillment::DeliverAdminFulfillmentRequest,
    ) -> Result<rustok_fulfillment::FulfillmentResponse, rustok_api::PortError> {
        panic!("order cancellation must not deliver")
    }

    async fn reopen_fulfillment(
        &self,
        _: PortContext,
        _: rustok_fulfillment::ReopenAdminFulfillmentRequest,
    ) -> Result<rustok_fulfillment::FulfillmentResponse, rustok_api::PortError> {
        panic!("order cancellation must not reopen")
    }

    async fn reship_fulfillment(
        &self,
        _: PortContext,
        _: rustok_fulfillment::ReshipAdminFulfillmentRequest,
    ) -> Result<rustok_fulfillment::FulfillmentResponse, rustok_api::PortError> {
        panic!("order cancellation must not reship")
    }

    async fn cancel_fulfillment(
        &self,
        _: PortContext,
        _: rustok_fulfillment::CancelAdminFulfillmentRequest,
    ) -> Result<rustok_fulfillment::FulfillmentResponse, rustok_api::PortError> {
        panic!("full cancellation must never substitute for pending-only cancellation")
    }

    async fn cancel_pending_fulfillment(
        &self,
        context: PortContext,
        request: rustok_fulfillment::CancelAdminFulfillmentRequest,
    ) -> Result<rustok_fulfillment::FulfillmentResponse, rustok_api::PortError> {
        self.0.lock().unwrap().push((context, request));
        Err(rustok_api::PortError::conflict(
            "fixture.fulfillment_no_longer_pending",
            "the selected fulfillment owner refused cancellation",
        ))
    }
}

#[tokio::test]
async fn selected_pending_cancellation_refusal_leaves_order_fulfillment_and_payment_unchanged() {
    use rustok_fulfillment::{
        FulfillmentService,
        dto::{CreateFulfillmentInput, CreateFulfillmentItemInput},
    };

    let (db, tenant, actor) = setup().await;
    let order = create_order(&db, tenant, actor).await;
    let collection = create_collection(&db, tenant, &order, false).await;
    let fulfillments = FulfillmentService::new(db.clone());
    let fulfillment = fulfillments
        .create_fulfillment(
            tenant,
            CreateFulfillmentInput {
                order_id: order.id,
                shipping_option_id: None,
                customer_id: order.customer_id,
                carrier: None,
                tracking_number: None,
                items: Some(vec![CreateFulfillmentItemInput {
                    order_line_item_id: order.line_items[0].id,
                    quantity: 1,
                    metadata: serde_json::json!({}),
                }]),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap();
    let selected = std::sync::Arc::new(RejectPendingCancellation::default());
    let payments = embedded_payment_commands(&db);
    let orchestrator = OrderCancellationOrchestrator::new(
        db.clone(),
        Some(
            rustok_order::in_process_order_cancellation_transaction_port(
                db.clone(),
                mock_non_durable_event_bus(),
                Some(rustok_order::OrderServiceRuntime::new(
                    None,
                    Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
                )),
            ),
        ),
        rustok_fulfillment::in_process_fulfillment_read_port(db.clone()),
        selected.clone(),
        rustok_payment::in_process_payment_admin_read_port(db.clone()),
        payments.collection_command_port(),
        payments.refund_command_port(),
        None,
    );
    let intent = context(tenant, actor, "user-cancel");
    let refusal = orchestrator
        .cancel(intent.clone(), request(order.id))
        .await
        .unwrap_err();
    assert_eq!(refusal.code, "fixture.fulfillment_no_longer_pending");
    {
        let calls = selected.0.lock().unwrap();
        let [(actual, request)] = calls.as_slice() else {
            panic!("expected exactly one pending-only command");
        };
        assert_eq!(request.fulfillment_id, fulfillment.id);
        assert_eq!(
            *actual,
            intent.with_idempotency_key(format!(
                "order-cancellation:{}:fulfillment:{}:cancel",
                order.id, fulfillment.id
            ))
        );
    }
    assert_eq!(
        OrderService::new(db.clone(), mock_non_durable_event_bus())
            .with_native_runtime(Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy())
            )))
            .get_order(tenant, order.id)
            .await
            .unwrap()
            .status,
        order.status
    );
    assert_eq!(
        fulfillments
            .get_fulfillment(tenant, fulfillment.id)
            .await
            .unwrap()
            .status,
        "pending"
    );
    assert_eq!(
        PaymentService::new(db)
            .get_collection(tenant, collection.id)
            .await
            .unwrap()
            .status,
        collection.status
    );
}

struct SelectedPayment {
    page: rustok_payment::PaymentCollectionProjectionPage,
    reads: std::sync::Mutex<Vec<rustok_payment::ListPaymentCollectionProjectionsRequest>>,
    commands: std::sync::Mutex<
        Vec<(
            PortContext,
            rustok_payment::CancelAdminPaymentCollectionRequest,
        )>,
    >,
}

#[async_trait::async_trait]
impl rustok_payment::PaymentAdminReadPort for SelectedPayment {
    async fn list_payment_collection_projections(
        &self,
        _: PortContext,
        request: rustok_payment::ListPaymentCollectionProjectionsRequest,
    ) -> Result<rustok_payment::PaymentCollectionProjectionPage, rustok_api::PortError> {
        self.reads.lock().unwrap().push(request);
        Ok(self.page.clone())
    }

    async fn read_payment_collection_projection(
        &self,
        _: PortContext,
        _: rustok_payment::ReadPaymentCollectionProjectionRequest,
    ) -> Result<PaymentCollectionResponse, rustok_api::PortError> {
        panic!("cancellation must use the selected list projection")
    }

    async fn list_refund_projections(
        &self,
        _: PortContext,
        _: rustok_payment::ListRefundProjectionsRequest,
    ) -> Result<rustok_payment::RefundProjectionPage, rustok_api::PortError> {
        panic!("refunds are part of the collection projection")
    }

    async fn read_refund_projection(
        &self,
        _: PortContext,
        _: rustok_payment::ReadRefundProjectionRequest,
    ) -> Result<rustok_payment::RefundResponse, rustok_api::PortError> {
        panic!("refunds are part of the collection projection")
    }
}

#[async_trait::async_trait]
impl rustok_payment::PaymentAdminCollectionCommandPort for SelectedPayment {
    async fn authorize_payment_collection(
        &self,
        _: PortContext,
        _: rustok_payment::AuthorizeAdminPaymentCollectionRequest,
    ) -> Result<PaymentCollectionResponse, rustok_api::PortError> {
        panic!("cancel must not authorize")
    }

    async fn capture_payment_collection(
        &self,
        _: PortContext,
        _: rustok_payment::CaptureAdminPaymentCollectionRequest,
    ) -> Result<PaymentCollectionResponse, rustok_api::PortError> {
        panic!("cancel must not capture")
    }

    async fn cancel_payment_collection(
        &self,
        context: PortContext,
        request: rustok_payment::CancelAdminPaymentCollectionRequest,
    ) -> Result<PaymentCollectionResponse, rustok_api::PortError> {
        self.commands.lock().unwrap().push((context, request));
        Err(rustok_api::PortError::conflict(
            "fixture.payment_refused",
            "selected payment owner refused void",
        ))
    }
}

#[tokio::test]
async fn selected_payment_scope_and_void_refusal_do_not_fall_back_to_native_payment() {
    use rustok_payment::PaymentCollectionProjectionPage;

    let (db, tenant, actor) = setup().await;
    let order = create_order(&db, tenant, actor).await;
    let collection = create_collection(&db, tenant, &order, false).await;
    let mut foreign = collection.clone();
    foreign.tenant_id = Uuid::new_v4();
    let mut other_order = collection.clone();
    other_order.order_id = Some(Uuid::new_v4());

    for (page, expected_error, command_count) in [
        (
            PaymentCollectionProjectionPage {
                items: vec![collection.clone()],
                total: 101,
            },
            "order_cancellation.payment_scope_unverified",
            0,
        ),
        (
            PaymentCollectionProjectionPage {
                items: vec![foreign],
                total: 1,
            },
            "order_cancellation.payment_scope_unverified",
            0,
        ),
        (
            PaymentCollectionProjectionPage {
                items: vec![other_order],
                total: 1,
            },
            "order_cancellation.payment_scope_unverified",
            0,
        ),
        (
            PaymentCollectionProjectionPage {
                items: vec![collection.clone()],
                total: 1,
            },
            "fixture.payment_refused",
            1,
        ),
    ] {
        let selected = std::sync::Arc::new(SelectedPayment {
            page,
            reads: Default::default(),
            commands: Default::default(),
        });
        let events = mock_non_durable_event_bus();
        let fulfillment_commands = support::fulfillment_admin_command_runtime(
            db.clone(),
            rustok_fulfillment::providers::FulfillmentProviderRegistry::with_manual_provider(),
            rustok_order::in_process_order_read_port(db.clone(), events.clone()),
            Some(
                rustok_inventory::shipment_stock::in_process_inventory_shipment_port(
                    crate::product_reference::transaction(),
                    db.clone(),
                    events.clone(),
                ),
            ),
        );
        let orchestrator = OrderCancellationOrchestrator::new(
            db.clone(),
            Some(
                rustok_order::in_process_order_cancellation_transaction_port(
                    db.clone(),
                    events,
                    Some(rustok_order::OrderServiceRuntime::new(
                        None,
                        Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
                    )),
                ),
            ),
            rustok_fulfillment::in_process_fulfillment_read_port(db.clone()),
            fulfillment_commands.command_port(),
            selected.clone(),
            selected.clone(),
            embedded_payment_commands(&db).refund_command_port(),
            None,
        );
        let intent = context(tenant, actor, "cancel-with-selected-payment");
        let error = orchestrator
            .cancel(intent.clone(), request(order.id))
            .await
            .unwrap_err();
        assert_eq!(error.code, expected_error);
        {
            let reads = selected.reads.lock().unwrap();
            assert_eq!(reads.len(), 1);
            assert_eq!(reads[0].order_id, Some(order.id));
            let commands = selected.commands.lock().unwrap();
            assert_eq!(commands.len(), command_count);
            if let Some((seen, request)) = commands.first() {
                assert_eq!(request.collection_id, collection.id);
                assert_eq!(
                    *seen,
                    intent.with_idempotency_key(format!(
                        "payment_collection:{}:cancel",
                        collection.id
                    ))
                );
            }
        }
        assert_eq!(
            PaymentService::new(db.clone())
                .get_collection(tenant, collection.id)
                .await
                .unwrap()
                .status,
            collection.status
        );
        assert_eq!(
            OrderService::new(db.clone(), mock_non_durable_event_bus())
                .with_native_runtime(Some(rustok_order::OrderServiceRuntime::new(
                    None,
                    Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy())
                )))
                .get_order(tenant, order.id)
                .await
                .unwrap()
                .status,
            order.status
        );
    }
}

#[tokio::test]
async fn cancellation_adopts_existing_selected_owner_refund_receipt() {
    let (db, tenant, actor) = setup().await;
    let order = create_order(&db, tenant, actor).await;
    let collection = create_collection(&db, tenant, &order, true).await;
    // The selected Payment owner completed its provider call before Order closed.
    let creation_key = format!("order_cancellation:{}:refund", collection.id);
    let earlier = embedded_payment_commands(&db)
        .refund_command_port()
        .create_refund(
            context(tenant, actor, &creation_key),
            rustok_payment_ports::CreateAdminRefundRequest {
                collection_id: collection.id,
                creation_key,
                input: rustok_payment_ports::CreateRefundInput {
                    amount: collection.captured_amount,
                    reason: Some("customer asked".into()),
                    metadata: serde_json::json!({"order_cancellation": {"order_id": order.id}}),
                },
            },
        )
        .await
        .unwrap();
    let provider_key = format!("payment_refund:{}", earlier.id);
    let provider_journal = rustok_payment::PaymentProviderOperationJournal::new(db.clone());
    let original_receipt = provider_journal
        .find_by_key(tenant, "manual", &provider_key)
        .await
        .unwrap()
        .expect("the selected Payment owner committed its provider receipt");
    assert_eq!(
        original_receipt.status,
        rustok_payment::PROVIDER_OPERATION_COMMITTED
    );
    assert!(original_receipt.provider_completed_at.is_some());
    let cancelled = embedded_orchestrator(&db)
        .cancel(
            context(tenant, actor, "retry-existing-refund"),
            request(order.id),
        )
        .await
        .unwrap();
    assert_eq!(cancelled.status, "cancelled");
    let after = PaymentService::new(db.clone())
        .get_collection(tenant, collection.id)
        .await
        .unwrap();
    assert_eq!(after.refunds.len(), 1);
    assert_eq!(after.refunds[0].id, earlier.id);
    let saved = provider_journal
        .find_by_key(tenant, "manual", &provider_key)
        .await
        .unwrap()
        .expect("same provider journal identity");
    assert_eq!(saved.idempotency_key, provider_key);
    assert_eq!(saved.id, original_receipt.id);
    assert_eq!(saved.provider_result, original_receipt.provider_result);
    assert_eq!(
        saved.provider_completed_at,
        original_receipt.provider_completed_at
    );
}

#[path = "support/product_reference.rs"]
pub mod product_reference;
