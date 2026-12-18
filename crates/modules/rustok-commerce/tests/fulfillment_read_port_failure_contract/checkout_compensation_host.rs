use rustok_commerce::entities::checkout_operation;
use rustok_order::{
    CheckoutOrderCompensationPort, CheckoutOrderCompensationRequest,
    CheckoutOrderCompensationSnapshot, OrderCheckoutIdentityJournal, RecordOrderCheckoutIdentity,
};
use rustok_payment::{
    CheckoutPaymentCompensationPort, CheckoutPaymentCompensationRequest,
    PaymentCollectionStatusSnapshot, PaymentService, dto::CreatePaymentCollectionInput,
};
use sea_orm::{ActiveModelTrait, EntityTrait, Set};

use super::*;

#[derive(Default)]
struct RejectSelectedOrder(Mutex<Vec<(PortContext, CheckoutOrderCompensationRequest)>>);

#[async_trait]
impl CheckoutOrderCompensationPort for RejectSelectedOrder {
    async fn compensate_checkout_order(
        &self,
        context: PortContext,
        request: CheckoutOrderCompensationRequest,
    ) -> Result<Option<CheckoutOrderCompensationSnapshot>, PortError> {
        self.0.lock().unwrap().push((context, request));
        Err(PortError::unavailable(
            "order.database_unavailable",
            OWNER_SENTINEL,
        ))
    }
}

async fn compensate_request(app: Router, path: &str) -> (StatusCode, Value) {
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(path)
                .header("content-type", "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains(OWNER_SENTINEL));
    (status, serde_json::from_slice(&bytes).unwrap())
}

const SWEEP: &str = "/admin/checkout-operations/compensation-sweep";

struct CompensationFixture {
    db: DatabaseConnection,
    host: HostRuntimeContext,
    operation: checkout_operation::Model,
    actor: Uuid,
    single: String,
}

impl CompensationFixture {
    async fn operation(&self) -> checkout_operation::Model {
        checkout_operation::Entity::find_by_id(self.operation.id)
            .one(&self.db)
            .await
            .unwrap()
            .unwrap()
    }

    async fn assert_no_owner_write(&self) {
        let payments = PaymentService::new(self.db.clone());
        assert_eq!(
            payments
                .get_collection(
                    self.operation.tenant_id,
                    self.operation.payment_collection_id.unwrap()
                )
                .await
                .unwrap()
                .status,
            "pending"
        );
        self.assert_order_pending().await;
    }

    async fn assert_order_pending(&self) {
        let orders = OrderService::new(self.db.clone(), mock_transactional_event_bus());
        assert_eq!(
            orders
                .get_order(self.operation.tenant_id, self.operation.order_id.unwrap())
                .await
                .unwrap()
                .status,
            "pending"
        );
    }

    fn router(&self, host: &HostRuntimeContext) -> Router {
        let mut auth = auth_context(self.operation.tenant_id, self.actor);
        auth.permissions.push(Permission::ORDERS_MANAGE);
        rustok_commerce::controllers::axum_router(host)
            .unwrap()
            .layer(Extension(AuthContextExtension(auth)))
            .layer(Extension(TenantContextExtension(tenant_context(
                self.operation.tenant_id,
            ))))
    }
}

async fn fixture() -> CompensationFixture {
    let db = setup_test_db().await;
    support::ensure_commerce_schema_with_outbox(&db).await;
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    seed_tenant(&db, tenant).await;
    let events = support::outbox_event_bus(&db);
    let order_owner = OrderService::new(db.clone(), events.clone());
    let id = Uuid::new_v4();
    let cart = Uuid::new_v4();
    let order = order_owner
        .create_order(
            tenant,
            actor,
            CreateOrderInput {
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
                    title: "Compensation test".into(),
                    quantity: 1,
                    unit_price: Decimal::ONE,
                    metadata: json!({}),
                }],
                adjustments: Vec::new(),
                tax_lines: Vec::new(),
                metadata: json!({}),
            },
        )
        .await
        .unwrap();
    OrderCheckoutIdentityJournal::new(db.clone())
        .record(RecordOrderCheckoutIdentity {
            tenant_id: tenant,
            checkout_operation_id: id,
            order_id: order.id,
            source_cart_id: cart,
            payment_collection_id: None,
            shipping_option_id: None,
            snapshot_hash: "a".repeat(64),
            request_hash: "b".repeat(64),
        })
        .await
        .unwrap();
    let payments = PaymentService::new(db.clone());
    let collection = payments
        .create_collection(
            tenant,
            CreatePaymentCollectionInput {
                cart_id: None,
                order_id: Some(order.id),
                customer_id: None,
                currency_code: "USD".into(),
                amount: Decimal::ONE,
                metadata: json!({ "checkout": { "operation_id": id } }),
            },
        )
        .await
        .unwrap();
    let now = chrono::Utc::now().fixed_offset();
    let operation = checkout_operation::ActiveModel {
        id: Set(id),
        tenant_id: Set(tenant),
        cart_id: Set(cart),
        idempotency_key: Set("checkout-undo".into()),
        request_hash: Set("b".repeat(64)),
        status: Set("compensation_required".into()),
        stage: Set("payment_ready".into()),
        execution_admission: Set("settling".into()),
        admission_epoch: Set(1),
        order_id: Set(Some(order.id)),
        payment_collection_id: Set(Some(collection.id)),
        attempt_count: Set(1),
        created_at: Set(now),
        updated_at: Set(now),
        ..Default::default()
    }
    .insert(&db)
    .await
    .unwrap();
    let host = host_runtime(&db, Arc::new(ScriptedFulfillmentReadPort::recording()))
        .with_shared_value(events.clone())
        .with_shared_value(rustok_inventory::InventoryCheckoutRuntime::in_process(
            db.clone(),
            events,
        ));
    CompensationFixture {
        db,
        host,
        operation,
        actor,
        single: format!("/admin/checkout-operations/{id}/compensate"),
    }
}

async fn assert_owner_missing(
    fixture: &CompensationFixture,
    host: &HostRuntimeContext,
    code: &str,
) {
    for endpoint in [fixture.single.as_str(), SWEEP] {
        let (status, body) = compensate_request(fixture.router(host), endpoint).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
        assert_eq!(body["code"], code, "{body}");
    }
    assert_eq!(fixture.operation().await, fixture.operation);
    fixture.assert_no_owner_write().await;
}

#[tokio::test]
async fn mounted_checkout_compensation_rejects_missing_order_before_payment_and_never_falls_back() {
    let fixture = fixture().await;
    let host = fixture.host.clone().with_shared_value(
        rustok_payment::in_process_checkout_payment_compensation_port(fixture.db.clone()),
    );
    assert_owner_missing(&fixture, &host, "checkout_order_compensation_unavailable").await;

    let selected = Arc::new(RejectSelectedOrder::default());
    let host = host.with_shared_value::<Arc<dyn CheckoutOrderCompensationPort>>(selected.clone());
    let (status, body) = compensate_request(fixture.router(&host), &fixture.single).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "checkout_compensation_pending", "{body}");
    let (status, body) = compensate_request(fixture.router(&host), SWEEP).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["retryable"], 1, "{body}");
    fixture.assert_order_pending().await;
    assert_eq!(fixture.operation().await.status, "compensation_required");
    let calls = selected.0.lock().unwrap();
    assert_eq!(calls.len(), 2);
    for (context, request) in &*calls {
        assert_eq!(context.tenant_id, fixture.operation.tenant_id.to_string());
        assert_eq!(context.actor.id, fixture.actor.to_string());
        assert_eq!(context.causation_id, Some(fixture.operation.id.to_string()));
        assert_eq!(request.checkout_operation_id, fixture.operation.id);
        assert_eq!(request.cart_id, fixture.operation.cart_id);
        assert_eq!(request.expected_order_id, fixture.operation.order_id);
    }
}

struct SelectedPayment {
    outcome: Result<Option<PaymentCollectionStatusSnapshot>, PortError>,
    calls: Mutex<Vec<(PortContext, CheckoutPaymentCompensationRequest)>>,
}

#[async_trait]
impl CheckoutPaymentCompensationPort for SelectedPayment {
    async fn compensate_checkout_payment(
        &self,
        context: PortContext,
        request: CheckoutPaymentCompensationRequest,
    ) -> Result<Option<PaymentCollectionStatusSnapshot>, PortError> {
        self.calls.lock().unwrap().push((context, request));
        self.outcome.clone()
    }
}

#[tokio::test]
async fn mounted_checkout_compensation_uses_selected_payment_and_never_retries_locally() {
    let fixture = fixture().await;
    let order = Arc::new(RejectSelectedOrder::default());
    let host = fixture
        .host
        .clone()
        .with_shared_value::<Arc<dyn CheckoutOrderCompensationPort>>(order.clone());
    assert_owner_missing(&fixture, &host, "checkout_payment_compensation_unavailable").await;
    assert!(order.0.lock().unwrap().is_empty());

    let payment = Arc::new(SelectedPayment {
        outcome: Err(PortError::unavailable(
            "payment.database_unavailable",
            OWNER_SENTINEL,
        )),
        calls: Mutex::new(Vec::new()),
    });
    let host = host.with_shared_value::<Arc<dyn CheckoutPaymentCompensationPort>>(payment.clone());
    let (status, body) = compensate_request(fixture.router(&host), &fixture.single).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "checkout_compensation_pending", "{body}");
    let (status, body) = compensate_request(fixture.router(&host), SWEEP).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["retryable"], 1, "{body}");
    assert!(order.0.lock().unwrap().is_empty());
    fixture.assert_no_owner_write().await;
    let requests = payment.calls.lock().unwrap();
    assert_eq!(requests.len(), 2);
    for (context, request) in &*requests {
        assert_eq!(context.tenant_id, fixture.operation.tenant_id.to_string());
        assert_eq!(context.actor.id, fixture.actor.to_string());
        assert_eq!(context.causation_id, Some(fixture.operation.id.to_string()));
        assert_eq!(request.checkout_operation_id, fixture.operation.id);
        assert_eq!(request.cart_id, fixture.operation.cart_id);
        assert_eq!(
            request.collection_id,
            fixture.operation.payment_collection_id
        );
    }
}

#[tokio::test]
async fn mounted_checkout_compensation_stops_if_payment_reports_a_cancelled_collection_with_captured_funds()
 {
    let fixture = fixture().await;
    let order = Arc::new(RejectSelectedOrder::default());
    let payment = Arc::new(SelectedPayment {
        outcome: Ok(Some(PaymentCollectionStatusSnapshot {
            collection_id: fixture.operation.payment_collection_id.unwrap(),
            status: "cancelled".into(),
            currency_code: "USD".into(),
            amount: Decimal::ONE,
            authorized_amount: Decimal::ONE,
            captured_amount: Decimal::ONE,
            provider_id: None,
        })),
        calls: Mutex::new(Vec::new()),
    });
    let host = fixture
        .host
        .clone()
        .with_shared_value::<Arc<dyn CheckoutOrderCompensationPort>>(order.clone())
        .with_shared_value::<Arc<dyn CheckoutPaymentCompensationPort>>(payment.clone());
    let (status, body) = compensate_request(fixture.router(&host), &fixture.single).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "checkout_reconciliation_required", "{body}");
    assert_eq!(fixture.operation().await.status, "reconciliation_required");
    assert!(order.0.lock().unwrap().is_empty());
    fixture.assert_no_owner_write().await;
    assert_eq!(payment.calls.lock().unwrap().len(), 1);
}
