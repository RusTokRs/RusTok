use rustok_commerce::entities::checkout_operation;
use rustok_order::{
    CheckoutOrderCompensationPort, CheckoutOrderCompensationRequest,
    CheckoutOrderCompensationSnapshot, OrderCheckoutIdentityJournal, RecordOrderCheckoutIdentity,
};
use rustok_payment::providers::{
    PaymentProvider, PaymentProviderCapabilities, PaymentProviderDescriptor,
    PaymentProviderOperationRequest, PaymentProviderOperationResult, PaymentProviderWebhookRequest,
    PaymentProviderWebhookResult,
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
    guest_token: Option<String>,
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
    build_fixture(CartFixture::Absent).await
}

#[derive(Clone, Copy)]
enum CartFixture {
    Absent,
    Customer,
    Guest,
}

async fn build_fixture(cart_fixture: CartFixture) -> CompensationFixture {
    let db = setup_test_db().await;
    support::ensure_commerce_schema_with_outbox(&db).await;
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    seed_tenant(&db, tenant).await;
    let events = support::outbox_event_bus(&db);
    let order_owner = OrderService::new(db.clone(), events.clone());
    let id = Uuid::new_v4();
    let customer_id = if matches!(cart_fixture, CartFixture::Customer) {
        let customer = rustok_customer::CustomerService::new(db.clone())
            .create_customer(
                tenant,
                rustok_customer::dto::CreateCustomerInput {
                    user_id: Some(actor),
                    email: format!("{actor}@example.test"),
                    first_name: None,
                    last_name: None,
                    phone: None,
                    locale: None,
                    metadata: json!({}),
                },
            )
            .await
            .unwrap();
        Some(customer.id)
    } else {
        None
    };
    let (cart, guest_token) = if !matches!(cart_fixture, CartFixture::Absent) {
        let (metadata, token) = rustok_cart::prepare_guest_cart_metadata(customer_id, json!({}));
        let carts = rustok_cart::services::CartService::new(db.clone());
        let cart = carts
            .create_cart(
                tenant,
                rustok_cart::dto::CreateCartInput {
                    customer_id,
                    email: None,
                    region_id: None,
                    country_code: None,
                    locale_code: None,
                    selected_shipping_option_id: None,
                    currency_code: "USD".into(),
                    metadata,
                },
            )
            .await
            .unwrap();
        assert_eq!(
            carts.begin_checkout(tenant, cart.id).await.unwrap().status,
            "checking_out"
        );
        (cart.id, token)
    } else {
        (Uuid::new_v4(), None)
    };
    let order = order_owner
        .create_order(
            tenant,
            actor,
            CreateOrderInput {
                customer_id,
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
                cart_id: Some(cart),
                order_id: Some(order.id),
                customer_id,
                currency_code: "USD".into(),
                amount: Decimal::ONE,
                metadata: json!({ "checkout": { "operation_id": id, "order_plan_hash": "saved-plan-hash" } }),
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
        guest_token,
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

fn payment_scope(tenant: Uuid, checkout: Uuid) -> PortContext {
    PortContext::new(
        tenant.to_string(),
        rustok_api::PortActor::service("payment-compensation-identity-test"),
        "en",
        "payment-compensation-identity-test",
    )
    .with_causation_id(checkout.to_string())
    .with_idempotency_key(format!("checkout:{checkout}:compensate:payment"))
    .with_deadline(std::time::Duration::from_secs(5))
}

fn payment_request(fixture: &CompensationFixture) -> CheckoutPaymentCompensationRequest {
    CheckoutPaymentCompensationRequest {
        checkout_operation_id: fixture.operation.id,
        cart_id: fixture.operation.cart_id,
        collection_id: fixture.operation.payment_collection_id,
        reason: Some("checkout_compensation".into()),
        metadata: json!({"checkout": {"compensated": true}}),
    }
}

#[tokio::test]
async fn mounted_checkout_reconciliation_does_not_choose_between_payment_collections() {
    let fixture = build_fixture(CartFixture::Guest).await;
    let payment = rustok_payment::in_process_checkout_payment_compensation_port(fixture.db.clone());
    let request = payment_request(&fixture);
    let tenant = fixture.operation.tenant_id;
    let checkout = fixture.operation.id;
    let scope = payment_scope(tenant, checkout);
    let original = payment
        .compensate_checkout_payment(scope.clone(), request.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(original.status, "cancelled");

    let payments = PaymentService::new(fixture.db.clone());
    let duplicate = payments
        .create_collection(
            tenant,
            CreatePaymentCollectionInput {
                cart_id: Some(request.cart_id),
                order_id: None,
                customer_id: None,
                currency_code: "USD".into(),
                amount: Decimal::ONE,
                metadata: json!({"checkout": {"operation_id": checkout}}),
            },
        )
        .await
        .unwrap();

    let unbound = CheckoutPaymentCompensationRequest {
        collection_id: None,
        ..request.clone()
    };
    // Two matches for this checkout must still be zero for another checkout or tenant.
    let other_checkout = Uuid::new_v4();
    assert_eq!(
        payment
            .compensate_checkout_payment(
                payment_scope(tenant, other_checkout),
                CheckoutPaymentCompensationRequest {
                    checkout_operation_id: other_checkout,
                    ..unbound.clone()
                },
            )
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        payment
            .compensate_checkout_payment(payment_scope(Uuid::new_v4(), checkout), unbound.clone())
            .await
            .unwrap(),
        None
    );
    let error = payment
        .compensate_checkout_payment(scope.clone(), unbound)
        .await
        .unwrap_err();
    assert_eq!(error.kind, PortErrorKind::Conflict);
    assert_eq!(
        error.code,
        "payment.checkout_compensation_manual_reconciliation"
    );
    assert!(!error.retryable);

    let mut operation: checkout_operation::ActiveModel = fixture.operation.clone().into();
    operation.payment_collection_id = Set(None);
    operation.update(&fixture.db).await.unwrap();
    let order = Arc::new(RejectSelectedOrder::default());
    let host = fixture
        .host
        .clone()
        .with_shared_value(payment.clone())
        .with_shared_value::<Arc<dyn CheckoutOrderCompensationPort>>(order.clone());
    let (status, body) = compensate_request(fixture.router(&host), &fixture.single).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "checkout_reconciliation_required", "{body}");
    let operation = fixture.operation().await;
    assert_eq!(operation.status, "reconciliation_required");
    assert!(operation.payment_collection_id.is_none());
    assert!(order.0.lock().unwrap().is_empty());
    fixture.assert_order_pending().await;
    assert_eq!(
        rustok_cart::services::CartService::new(fixture.db.clone())
            .get_cart(tenant, request.cart_id)
            .await
            .unwrap()
            .status,
        "checking_out"
    );
    assert_eq!(
        payment
            .compensate_checkout_payment(scope, request)
            .await
            .unwrap(),
        Some(original)
    );
    let saved = payments.get_collection(tenant, duplicate.id).await.unwrap();
    assert_eq!(saved.status, "pending");
    assert_eq!(saved.updated_at, duplicate.updated_at);
    assert_eq!(saved.metadata, duplicate.metadata);
}

#[tokio::test]
async fn payment_checkout_identity_rejects_unrelated_targets_and_preserves_exact_replay() {
    let fixture = fixture().await;
    let payment = rustok_payment::in_process_checkout_payment_compensation_port(fixture.db.clone());
    let request = payment_request(&fixture);
    let tenant = fixture.operation.tenant_id;
    let checkout = fixture.operation.id;
    let scope = payment_scope(tenant, checkout);
    let other = PaymentService::new(fixture.db.clone())
        .create_collection(
            tenant,
            CreatePaymentCollectionInput {
                cart_id: Some(Uuid::new_v4()),
                order_id: None,
                customer_id: None,
                currency_code: "USD".into(),
                amount: Decimal::ONE,
                metadata: json!({"checkout": {"operation_id": checkout}}),
            },
        )
        .await
        .unwrap();
    for (context, request) in [
        (
            scope.clone(),
            CheckoutPaymentCompensationRequest {
                collection_id: Some(other.id),
                ..request.clone()
            },
        ),
        (
            scope.clone(),
            CheckoutPaymentCompensationRequest {
                cart_id: Uuid::new_v4(),
                ..request.clone()
            },
        ),
    ] {
        let error = payment
            .compensate_checkout_payment(context, request)
            .await
            .unwrap_err();
        assert_eq!(
            error.code,
            "payment.checkout_compensation_manual_reconciliation"
        );
    }
    let other_checkout = Uuid::new_v4();
    let wrong_operation = payment
        .compensate_checkout_payment(
            payment_scope(tenant, other_checkout),
            CheckoutPaymentCompensationRequest {
                checkout_operation_id: other_checkout,
                ..request.clone()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        wrong_operation.code,
        "payment.checkout_compensation_manual_reconciliation"
    );
    let foreign = payment
        .compensate_checkout_payment(payment_scope(Uuid::new_v4(), checkout), request.clone())
        .await
        .unwrap_err();
    assert_eq!(foreign.kind, PortErrorKind::NotFound);

    let rebind = payment
        .compensate_checkout_payment(
            scope.clone(),
            CheckoutPaymentCompensationRequest {
                metadata: json!({"checkout": {"operation_id": other_checkout}}),
                ..request.clone()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(rebind.kind, PortErrorKind::Validation);
    fixture.assert_no_owner_write().await;
    let payments = PaymentService::new(fixture.db.clone());
    assert_eq!(
        payments
            .get_collection(tenant, other.id)
            .await
            .unwrap()
            .status,
        "pending"
    );

    let cancelled = payment
        .compensate_checkout_payment(scope.clone(), request.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cancelled.status, "cancelled");
    assert_eq!(Some(cancelled.collection_id), request.collection_id);
    assert_eq!(
        payment
            .compensate_checkout_payment(
                scope,
                CheckoutPaymentCompensationRequest {
                    collection_id: None,
                    ..request
                }
            )
            .await
            .unwrap(),
        Some(cancelled.clone()),
    );
    let saved = payments
        .get_collection(tenant, cancelled.collection_id)
        .await
        .unwrap();
    assert_eq!(saved.metadata["checkout"]["operation_id"], json!(checkout));
    assert_eq!(saved.metadata["checkout"]["compensated"], true);
    assert_eq!(
        saved.metadata["checkout"]["order_plan_hash"],
        "saved-plan-hash"
    );
}

#[derive(Default)]
struct RecordingCheckoutPaymentProvider(Mutex<Vec<PaymentProviderOperationRequest>>);

#[async_trait]
impl PaymentProvider for RecordingCheckoutPaymentProvider {
    fn descriptor(&self) -> PaymentProviderDescriptor {
        PaymentProviderDescriptor {
            provider_id: "fixture-gateway".into(),
            display_name: "Fixture gateway".into(),
            capabilities: PaymentProviderCapabilities {
                authorize: false,
                capture: false,
                refund: false,
                cancel: true,
                webhook_ingress: false,
            },
            default_for_new_collections: false,
        }
    }

    async fn authorize(
        &self,
        _: PaymentProviderOperationRequest,
    ) -> rustok_payment::PaymentResult<PaymentProviderOperationResult> {
        panic!("compensation must not authorize")
    }

    async fn capture(
        &self,
        _: PaymentProviderOperationRequest,
    ) -> rustok_payment::PaymentResult<PaymentProviderOperationResult> {
        panic!("compensation must not capture")
    }

    async fn cancel(
        &self,
        request: PaymentProviderOperationRequest,
    ) -> rustok_payment::PaymentResult<PaymentProviderOperationResult> {
        self.0.lock().unwrap().push(request);
        Ok(PaymentProviderOperationResult {
            provider_id: "fixture-gateway".into(),
            external_reference: Some("fixture-cancelled".into()),
            authorized_amount: Decimal::ZERO,
            captured_amount: Decimal::ZERO,
            metadata: json!({}),
        })
    }

    async fn refund(
        &self,
        _: PaymentProviderOperationRequest,
    ) -> rustok_payment::PaymentResult<PaymentProviderOperationResult> {
        panic!("compensation must not refund")
    }

    async fn handle_webhook(
        &self,
        _: PaymentProviderWebhookRequest,
    ) -> rustok_payment::PaymentResult<PaymentProviderWebhookResult> {
        panic!("compensation must not handle a webhook")
    }
}

async fn seed_committed_provider_authorization(fixture: &CompensationFixture) {
    use rustok_payment::{dto::AuthorizePaymentInput, entities::provider_operation};

    let tenant = fixture.operation.tenant_id;
    let collection = fixture.operation.payment_collection_id.unwrap();
    let payments = PaymentService::new(fixture.db.clone());
    payments
        .authorize_collection(
            tenant,
            collection,
            AuthorizePaymentInput {
                provider_id: Some("fixture-gateway".into()),
                provider_payment_id: Some("fixture-authorized-reference".into()),
                amount: None,
                metadata: json!({}),
            },
        )
        .await
        .unwrap();
    // The only target for this isolated fixture is the already committed authorization.
    let now = chrono::Utc::now().fixed_offset();
    provider_operation::ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(tenant),
        payment_collection_id: Set(collection),
        operation: Set("authorize".into()),
        provider_id: Set("fixture-gateway".into()),
        idempotency_key: Set(format!("payment_collection:{collection}:authorize")),
        status: Set("committed".into()),
        request_payload: Set(json!({})),
        provider_reference: Set(Some("fixture-authorized-reference".into())),
        provider_result: Set(None),
        created_at: Set(now),
        updated_at: Set(now),
        provider_completed_at: Set(Some(now)),
        committed_at: Set(Some(now)),
        admission_epoch: Set(1),
        ..Default::default()
    }
    .insert(&fixture.db)
    .await
    .unwrap();
}

#[tokio::test]
async fn payment_checkout_identity_uses_only_committed_provider_target_and_keeps_replay() {
    use rustok_payment::{
        InProcessCheckoutPaymentCompensationPort, PaymentProviderOperationJournal,
    };

    let fixture = fixture().await;
    seed_committed_provider_authorization(&fixture).await;
    let tenant = fixture.operation.tenant_id;
    let checkout = fixture.operation.id;
    let collection = fixture.operation.payment_collection_id.unwrap();
    let payments = PaymentService::new(fixture.db.clone());
    let provider = Arc::new(RecordingCheckoutPaymentProvider::default());
    let mut registry = PaymentProviderRegistry::new();
    registry.register_builtin(provider.clone());
    let compensation = InProcessCheckoutPaymentCompensationPort::with_provider_registry(
        fixture.db.clone(),
        registry,
    );
    let context = payment_scope(tenant, checkout);
    let request = payment_request(&fixture);
    let journal = PaymentProviderOperationJournal::new(fixture.db.clone());
    let wrong_reference = compensation
        .compensate_checkout_payment(
            context.clone(),
            CheckoutPaymentCompensationRequest {
                metadata: json!({"provider_payment_id": "fixture-unrelated-reference"}),
                ..request.clone()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        wrong_reference.code,
        "payment.checkout_compensation_provider_identity_conflict"
    );
    assert!(provider.0.lock().unwrap().is_empty());
    assert_eq!(
        journal
            .list_by_collection(tenant, collection)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        payments
            .get_collection(tenant, collection)
            .await
            .unwrap()
            .status,
        "authorized"
    );

    let original = compensation
        .compensate_checkout_payment(context.clone(), request.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(original.status, "cancelled");
    assert_eq!(
        compensation
            .compensate_checkout_payment(context, request)
            .await
            .unwrap(),
        Some(original)
    );
    let calls = provider.0.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].collection_id, collection);
    assert_eq!(
        calls[0].metadata["provider_payment_id"],
        "fixture-authorized-reference"
    );
}

#[derive(Default)]
struct PauseBeforeOrder(tokio::sync::Notify);

#[async_trait]
impl CheckoutOrderCompensationPort for PauseBeforeOrder {
    async fn compensate_checkout_order(
        &self,
        _: PortContext,
        _: CheckoutOrderCompensationRequest,
    ) -> Result<Option<CheckoutOrderCompensationSnapshot>, PortError> {
        self.0.notify_one();
        std::future::pending().await
    }
}

#[tokio::test]
async fn mounted_checkout_compensation_recovers_customer_cart_after_interruption() {
    assert_interrupted_compensation(CartFixture::Customer).await;
}

#[tokio::test]
async fn mounted_checkout_compensation_recovers_guest_cart_through_sweep_after_interruption() {
    assert_interrupted_compensation(CartFixture::Guest).await;
}

async fn assert_guest_token_still_required(fixture: &CompensationFixture) {
    let Some(token) = &fixture.guest_token else {
        return;
    };
    let cart_id = fixture.operation.cart_id;
    let port = rustok_cart::in_process_cart_checkout_port(fixture.db.clone());
    let context = PortContext::new(
        fixture.operation.tenant_id.to_string(),
        rustok_api::PortActor::service("rustok-commerce.checkout-compensation"),
        "en",
        "guest-cart-guard-regression",
    )
    .with_causation_id(fixture.operation.id.to_string())
    .with_deadline(std::time::Duration::from_secs(3));
    let snapshot = rustok_cart::CartCheckoutSnapshotRequest {
        cart_id,
        locale: None,
    };
    let err = port
        .read_cart_checkout_snapshot(context.clone(), snapshot.clone())
        .await
        .unwrap_err();
    assert_eq!(err.code, "cart.guest_access_denied");
    let err = port
        .release_cart_checkout(
            context
                .clone()
                .with_idempotency_key("not-a-settlement-capability"),
            rustok_cart::CartCheckoutLifecycleRequest { cart_id },
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "cart.guest_access_denied");
    let allowed = port
        .read_cart_checkout_snapshot(
            context.with_claim(rustok_cart::guest_cart_claim(token).unwrap()),
            snapshot,
        )
        .await
        .unwrap();
    assert_eq!(allowed.id, cart_id);
    assert_eq!(allowed.metadata, json!({}));
}

async fn assert_interrupted_compensation(cart_fixture: CartFixture) {
    use rustok_cart::entities::cart;
    use rustok_payment::{
        InProcessCheckoutPaymentCompensationPort, PaymentProviderOperationJournal,
    };

    let fixture = build_fixture(cart_fixture).await;
    assert_guest_token_still_required(&fixture).await;
    seed_committed_provider_authorization(&fixture).await;
    let tenant = fixture.operation.tenant_id;
    let collection = fixture.operation.payment_collection_id.unwrap();
    let order_id = fixture.operation.order_id.unwrap();
    let cart_id = fixture.operation.cart_id;
    let provider = Arc::new(RecordingCheckoutPaymentProvider::default());
    let new_payment = || -> Arc<dyn CheckoutPaymentCompensationPort> {
        let mut registry = PaymentProviderRegistry::new();
        registry.register_builtin(provider.clone());
        Arc::new(
            InProcessCheckoutPaymentCompensationPort::with_provider_registry(
                fixture.db.clone(),
                registry,
            ),
        )
    };

    let pause = Arc::new(PauseBeforeOrder::default());
    let initial_host = fixture
        .host
        .clone()
        .with_shared_value(new_payment())
        .with_shared_value::<Arc<dyn CheckoutOrderCompensationPort>>(pause.clone());
    let app = fixture.router(&initial_host);
    let path = fixture.single.clone();
    let request = tokio::spawn(async move { compensate_request(app, &path).await });
    tokio::time::timeout(std::time::Duration::from_secs(5), pause.0.notified())
        .await
        .expect("first request must reach Order after Payment");
    request.abort();
    assert!(request.await.unwrap_err().is_cancelled());
    drop(initial_host);

    let journal = PaymentProviderOperationJournal::new(fixture.db.clone());
    let operations = journal
        .list_by_collection(tenant, collection)
        .await
        .unwrap();
    assert_eq!(operations.len(), 2, "authorization and cancellation only");
    assert!(operations.iter().any(|row| {
        row.operation == "cancel" && row.status == "committed" && row.committed_at.is_some()
    }));
    assert_eq!(provider.0.lock().unwrap().len(), 1);
    fixture.assert_order_pending().await;
    let read_cart = || async {
        cart::Entity::find_by_id(cart_id)
            .one(&fixture.db)
            .await
            .unwrap()
            .unwrap()
    };
    assert_eq!(read_cart().await.status, "checking_out");
    let claimed = fixture.operation().await;
    assert_eq!(claimed.status, "compensating");
    assert!(claimed.lease_owner.is_some());

    let events = support::outbox_event_bus(&fixture.db);
    let recovered_host = fixture
        .host
        .clone()
        .with_shared_value(new_payment())
        .with_shared_value(rustok_order::in_process_checkout_order_compensation_port(
            fixture.db.clone(),
            events.clone(),
        ));

    let (status, body) = compensate_request(fixture.router(&recovered_host), &fixture.single).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "checkout_compensation_conflict");
    assert_eq!(fixture.operation().await, claimed);
    fixture.assert_order_pending().await;

    // Advance the persisted lease deadline without making the test sleep.
    checkout_operation::ActiveModel {
        id: Set(claimed.id),
        lease_expires_at: Set(Some(
            (chrono::Utc::now() - chrono::Duration::seconds(1)).fixed_offset(),
        )),
        ..Default::default()
    }
    .update(&fixture.db)
    .await
    .unwrap();
    let attempts_before_success = if fixture.guest_token.is_some() {
        fixture
            .db
            .execute_unprepared(
                "CREATE TRIGGER fail_guest_cart_settlement AFTER UPDATE OF status ON carts
             WHEN OLD.status = 'checking_out' AND NEW.status = 'active'
             BEGIN SELECT RAISE(ABORT, 'simulated Cart settlement failure'); END;",
            )
            .await
            .unwrap();
        let (status, body) =
            compensate_request(fixture.router(&recovered_host), &fixture.single).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], "checkout_compensation_pending");
        let retained = fixture.operation().await;
        assert_eq!(retained.status, "compensation_required");
        assert!(retained.completed_at.is_none());
        assert_eq!(read_cart().await.status, "checking_out");
        // Payment was already committed, whereas Cart and Commerce settlement
        // rolled back together. The sweep can now finish the same operation.
        assert_eq!(provider.0.lock().unwrap().len(), 1);
        fixture
            .db
            .execute_unprepared("DROP TRIGGER fail_guest_cart_settlement")
            .await
            .unwrap();
        retained.attempt_count
    } else {
        claimed.attempt_count
    };
    let recovery_path = if fixture.guest_token.is_some() {
        SWEEP
    } else {
        &fixture.single
    };
    let (status, body) = compensate_request(fixture.router(&recovered_host), recovery_path).await;
    let completed = fixture.operation().await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{body}: {:?}",
        completed.last_error_message
    );
    if fixture.guest_token.is_some() {
        assert_eq!(body["compensated"], 1, "{body}");
    } else {
        assert_eq!(body["status"], "compensated");
    }
    assert_eq!(completed.status, "compensated");
    assert_eq!(completed.attempt_count, attempts_before_success + 1);
    assert!(completed.lease_owner.is_none());

    let orders = OrderService::new(fixture.db.clone(), events);
    let order = orders.get_order(tenant, order_id).await.unwrap();
    assert_eq!(order.status, "cancelled");
    let released_cart = read_cart().await;
    assert_eq!(released_cart.status, "active");
    assert_guest_token_still_required(&fixture).await;

    let (status, body) = compensate_request(fixture.router(&recovered_host), &fixture.single).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "compensated");
    assert_eq!(fixture.operation().await, completed);
    assert_eq!(read_cart().await, released_cart);
    let replayed_order = orders.get_order(tenant, order_id).await.unwrap();
    assert_eq!(replayed_order.updated_at, order.updated_at);
    assert_eq!(
        journal
            .list_by_collection(tenant, collection)
            .await
            .unwrap(),
        operations,
    );
    assert_eq!(provider.0.lock().unwrap().len(), 1);
}
