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

const STOCK_EXECUTOR_LEASE: &str = "stock-fixture-executor";

use super::*;

#[path = "checkout_compensation_stock.rs"]
mod stock;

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
    stock: Option<stock::StockRecoveryProof>,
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
        let orders = OrderService::new(self.db.clone(), mock_non_durable_event_bus())
            .with_native_runtime(Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            )));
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
        self.router_as(host, self.actor, true)
    }

    fn router_as(&self, host: &HostRuntimeContext, actor: Uuid, orders_manage: bool) -> Router {
        let mut auth = auth_context(self.operation.tenant_id, actor);
        auth.permissions
            .retain(|permission| *permission != Permission::ORDERS_MANAGE);
        if orders_manage {
            auth.permissions.push(Permission::ORDERS_MANAGE);
        }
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
    GuestWithStock(stock::StockPhase),
}

async fn build_fixture(cart_fixture: CartFixture) -> CompensationFixture {
    let db = setup_test_db().await;
    support::ensure_commerce_schema_with_outbox(&db).await;
    build_fixture_on_db(db, cart_fixture).await
}

async fn build_fixture_on_db(
    db: DatabaseConnection,
    cart_fixture: CartFixture,
) -> CompensationFixture {
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    if db.get_database_backend() == DatabaseBackend::Postgres {
        rustok_test_host::insert_project(
            &db,
            tenant,
            "Checkout recovery",
            &format!("checkout-recovery-{tenant}"),
            "ru-RU",
            None,
        )
        .await
        .unwrap();
        rustok_test_host::enable_module(&db, tenant, "commerce", json!({}))
            .await
            .unwrap();
    } else {
        seed_tenant(&db, tenant).await;
    }
    let events = support::outbox_event_bus(&db);
    let order_owner = OrderService::new(db.clone(), events.clone()).with_native_runtime(Some(
        rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        ),
    ));
    let id = Uuid::new_v4();
    let stock_phase = match cart_fixture {
        CartFixture::GuestWithStock(phase) => Some(phase),
        _ => None,
    };
    let stock = if stock_phase.is_some() {
        Some(stock::StockFixture::seed(&db, tenant).await)
    } else {
        None
    };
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
    let (cart, guest_token, stock_line) = if !matches!(cart_fixture, CartFixture::Absent) {
        let (metadata, token) = rustok_cart::prepare_guest_cart_metadata(customer_id, json!({}));
        let carts =
            crate::support::native_cart_shipping_runtime(db.clone()).cart_service(db.clone());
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
        let stock_line = if let Some(stock) = &stock {
            let added = carts
                .add_line_item(
                    tenant,
                    cart.id,
                    rustok_cart::dto::AddCartLineItemInput {
                        product_id: Some(stock.product),
                        variant_id: Some(stock.variant),
                        fulfillment_requirement:
                            rustok_cart::CartLineFulfillmentRequirement::Physical,
                        shipping_profile_slug: Some("default".into()),
                        sku: None,
                        title: "Stock compensation test".into(),
                        quantity: stock::CHECKOUT_QUANTITY,
                        unit_price: Decimal::ONE,
                        metadata: json!({}),
                    },
                )
                .await
                .unwrap();
            Some(added.line_items[0].id)
        } else {
            None
        };
        assert_eq!(
            carts.begin_checkout(tenant, cart.id).await.unwrap().status,
            "checking_out"
        );
        (cart.id, token, stock_line)
    } else {
        (Uuid::new_v4(), None, None)
    };
    let (order_id, payment_collection_id) = if stock_phase
        .is_some_and(|phase| !phase.creates_order())
    {
        (None, None)
    } else {
        let order = order_owner
            .create_order(
                tenant,
                actor,
                CreateOrderInput {
                    customer_id,
                    currency_code: "USD".into(),
                    shipping_total: Decimal::ZERO,
                    line_items: vec![CreateOrderLineItemInput {
                        product_id: stock.as_ref().map(|stock| stock.product),
                        variant_id: stock.as_ref().map(|stock| stock.variant),
                        fulfillment_requirement: if stock.is_some() {
                            OrderLineFulfillmentRequirement::Physical
                        } else {
                            OrderLineFulfillmentRequirement::Digital
                        },
                        shipping_profile_slug: stock.as_ref().map(|_| "default".into()),
                        seller_id: None,
                        sku: None,
                        title: "Compensation test".into(),
                        quantity: if stock.is_some() {
                            stock::CHECKOUT_QUANTITY
                        } else {
                            1
                        },
                        unit_price: Decimal::ONE,
                        metadata: if stock_phase == Some(stock::StockPhase::ConfirmedForAdoption) {
                            json!({"checkout": {"cart_line_item_id": stock_line.unwrap()}})
                        } else {
                            json!({})
                        },
                    }],
                    adjustments: Vec::new(),
                    tax_lines: Vec::new(),
                    metadata: if stock_phase == Some(stock::StockPhase::ConfirmedForAdoption) {
                        json!({"checkout": {"operation_id": id}})
                    } else {
                        json!({})
                    },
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
                amount: Decimal::from(if stock.is_some() { stock::CHECKOUT_QUANTITY } else { 1 }),
                metadata: json!({ "checkout": { "operation_id": id, "order_plan_hash": "saved-plan-hash" } }),
            },
        )
        .await
        .unwrap();
        (Some(order.id), Some(collection.id))
    };
    let now = chrono::Utc::now().fixed_offset();
    let operation = checkout_operation::ActiveModel {
        id: Set(id),
        tenant_id: Set(tenant),
        cart_id: Set(cart),
        idempotency_key: Set("checkout-undo".into()),
        request_hash: Set("b".repeat(64)),
        status: Set(if stock.is_some() {
            "executing"
        } else {
            "compensation_required"
        }
        .into()),
        stage: Set(if stock.is_some() {
            "cart_locked"
        } else {
            "payment_ready"
        }
        .into()),
        execution_admission: Set(if stock.is_some() { "open" } else { "settling" }.into()),
        admission_epoch: Set(if stock.is_some() { 0 } else { 1 }),
        lease_owner: Set(stock.as_ref().map(|_| STOCK_EXECUTOR_LEASE.to_owned())),
        lease_expires_at: Set(stock.as_ref().map(|_| now + chrono::Duration::minutes(5))),
        order_id: Set(order_id),
        payment_collection_id: Set(payment_collection_id),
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
        .with_shared_value(rustok_inventory::in_process_inventory_checkout_ports(
            crate::product_reference::availability(&db.clone()),
            db.clone(),
            events,
        ));
    let mut fixture = CompensationFixture {
        db,
        host,
        operation,
        actor,
        single: format!("/admin/checkout-operations/{id}/compensate"),
        guest_token,
        stock: None,
    };
    if let (Some(seed), Some(line), Some(phase)) = (stock, stock_line, stock_phase) {
        if phase == stock::StockPhase::BeforePlanning {
            return fixture;
        }
        fixture.stock = Some(seed.reserve(&fixture, line, phase).await);
        if phase.creates_order() {
            fixture.operation = checkout_operation::ActiveModel {
                id: Set(id),
                stage: Set("payment_ready".into()),
                ..Default::default()
            }
            .update(&fixture.db)
            .await
            .unwrap();
        }
        fixture.operation = rustok_commerce::services::CheckoutOperationJournal::new(
            fixture.db.clone(),
            support::outbox_event_bus(&fixture.db),
        )
        .with_payment_admission_fence(Some(
            rustok_payment::in_process_checkout_payment_admission_fence_port(),
        ))
        .mark_compensation_required(
            tenant,
            id,
            STOCK_EXECUTOR_LEASE,
            "fixture.interruption",
            "test checkout interruption",
        )
        .await
        .unwrap();
    }
    fixture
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
    let no_cart = host
        .clone()
        .with_shared_value(None::<rustok_commerce::CheckoutCartTransaction>);
    let (status, body) = compensate_request(fixture.router(&no_cart), SWEEP).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "checkout_cart_settlement_unavailable");
    let (status, body) = compensate_request(fixture.router(&no_cart), &fixture.single).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "checkout_cart_settlement_unavailable");
    assert!(payment.calls.lock().unwrap().is_empty());
    assert!(order.0.lock().unwrap().is_empty());
    assert_eq!(fixture.operation().await, fixture.operation);
    let no_fence = host
        .clone()
        .with_shared_value(None::<rustok_commerce::CheckoutPaymentAdmissionFence>);
    let (status, body) = compensate_request(fixture.router(&no_fence), &fixture.single).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "checkout_payment_admission_fence_unverified");
    assert!(payment.calls.lock().unwrap().is_empty());
    assert!(order.0.lock().unwrap().is_empty());
    assert_eq!(fixture.operation().await.status, fixture.operation.status);
    let withheld = host
        .clone()
        .with_shared_value(None::<Arc<dyn CheckoutPaymentCompensationPort>>);
    assert_owner_missing(
        &fixture,
        &withheld,
        "checkout_payment_compensation_unavailable",
    )
    .await;
    assert!(payment.calls.lock().unwrap().is_empty());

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
        crate::support::native_cart_shipping_runtime(fixture.db.clone())
            .cart_service(fixture.db.clone())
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

#[derive(Default)]
struct HoldSweepOrder {
    entered: tokio::sync::Notify,
    resume: tokio::sync::Notify,
    inner: Option<Arc<dyn CheckoutOrderCompensationPort>>,
}

#[async_trait]
impl CheckoutOrderCompensationPort for HoldSweepOrder {
    async fn compensate_checkout_order(
        &self,
        context: PortContext,
        request: CheckoutOrderCompensationRequest,
    ) -> Result<Option<CheckoutOrderCompensationSnapshot>, PortError> {
        self.entered.notify_one();
        self.resume.notified().await;
        match &self.inner {
            Some(port) => port.compensate_checkout_order(context, request).await,
            None => Err(PortError::conflict(
                "order.checkout_compensation_manual_reconciliation",
                "earlier Order outcome requires reconciliation",
            )),
        }
    }
}

#[tokio::test]
async fn sqlite_sweep_reclaim_by_same_admin_keeps_new_claim() {
    assert_sweep_reclaim_by_same_admin(build_fixture(CartFixture::Guest).await).await;
}

async fn assert_sweep_reclaim_by_same_admin(fixture: CompensationFixture) {
    let db = &fixture.db;
    let stale = Arc::new(HoldSweepOrder::default());
    let current = Arc::new(HoldSweepOrder {
        inner: Some({
            let cancellation_events = support::outbox_event_bus(db);
            let cancellation =
                rustok_inventory::reservation_cancellation::in_process_checkout_cancellation_port(
                    crate::product_reference::transaction(),
                    cancellation_events.clone(),
                );
            rustok_order::in_process_checkout_order_compensation_with_effect(db.clone(), cancellation_events, rustok_commerce::services::checkout_inventory_order_cancellation::checkout_inventory_compensation_effect(Some(cancellation)), Some(rustok_order::OrderServiceRuntime::new(None, Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()))))
        }),
        ..Default::default()
    });
    let host = fixture.host.clone().with_shared_value(
        rustok_payment::in_process_checkout_payment_compensation_port(db.clone()),
    );
    let sweep = |port: Arc<dyn CheckoutOrderCompensationPort>| {
        let app = fixture.router(&host.clone().with_shared_value(port));
        tokio::spawn(async move { compensate_request(app, SWEEP).await })
    };
    let first = sweep(stale.clone());
    tokio::time::timeout(std::time::Duration::from_secs(5), stale.entered.notified())
        .await
        .expect("first sweep reached Order");
    let old = fixture.operation().await;
    assert_eq!(old.status, "compensating");
    checkout_operation::ActiveModel {
        id: Set(old.id),
        lease_expires_at: Set(Some(
            (chrono::Utc::now() - chrono::Duration::seconds(1)).fixed_offset(),
        )),
        ..Default::default()
    }
    .update(db)
    .await
    .unwrap();
    let second = sweep(current.clone());
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        current.entered.notified(),
    )
    .await
    .expect("same administrator reclaimed the expired operation");

    let replacement = fixture.operation().await;
    assert_eq!(replacement.attempt_count, old.attempt_count + 1);
    stale.resume.notify_one();
    let (status, body) = first.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["retryable"], 1, "{body}");
    assert_eq!(body["manual_reconciliation"], 0, "{body}");
    assert_eq!(fixture.operation().await, replacement);
    assert_ne!(replacement.lease_owner, old.lease_owner);
    fixture.assert_order_pending().await;
    assert_eq!(closed_admission_count(&fixture).await, 0);

    current.resume.notify_one();
    let (status, body) = second.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["compensated"], 1, "{body}");
    let finished = fixture.operation().await;
    assert_eq!(finished.status, "compensated");
    assert_eq!(finished.attempt_count, replacement.attempt_count);
    assert!(finished.lease_owner.is_none());
    assert_eq!(closed_admission_count(&fixture).await, 1);
    assert_eq!(
        crate::support::native_cart_shipping_runtime(db.clone())
            .cart_service(db.clone())
            .get_cart(finished.tenant_id, finished.cart_id)
            .await
            .unwrap()
            .status,
        "active"
    );
}

#[tokio::test]
async fn sqlite_operator_retry_allows_one_claim_after_sweep_exhaustion() {
    assert_operator_retry_after_exhaustion(build_fixture(CartFixture::Guest).await).await;
}

async fn assert_operator_retry_after_exhaustion(fixture: CompensationFixture) {
    use rustok_commerce::services::{
        CheckoutOperationError, CheckoutOperationJournal, MAX_CHECKOUT_COMPENSATION_ATTEMPTS,
    };
    use sea_orm_migration::SchemaManager;

    let db = &fixture.db;
    let tenant = fixture.operation.tenant_id;
    let id = fixture.operation.id;
    rustok_commerce::migrations::migrations()
        .into_iter()
        .find(|migration| {
            migration.name() == "m20261007_000011_create_checkout_reconciliation_actions"
        })
        .unwrap()
        .up(&SchemaManager::new(db))
        .await
        .unwrap();
    let events = support::outbox_event_bus(db);
    let journal = CheckoutOperationJournal::new(db.clone(), events.clone())
        .with_payment_admission_fence(Some(
            rustok_payment::in_process_checkout_payment_admission_fence_port(),
        ));
    let host = fixture
        .host
        .clone()
        .with_shared_value(rustok_payment::in_process_checkout_payment_compensation_port(db.clone()))
        .with_shared_value(
            {
                let cancellation_events = events;
                let cancellation = rustok_inventory::reservation_cancellation::in_process_checkout_cancellation_port(
                    crate::product_reference::transaction(),
                    cancellation_events.clone()
                );
                rustok_order::in_process_checkout_order_compensation_with_effect(db.clone(), cancellation_events, rustok_commerce::services::checkout_inventory_order_cancellation::checkout_inventory_compensation_effect(Some(cancellation)), Some(rustok_order::OrderServiceRuntime::new(None, Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()))))
            },
        );
    let operator_retry = |key: &'static str| {
        let app = fixture.router(&host);
        async move {
            let (status, body) =
                operator_retry_request(app, id, key, "Owner binding rechecked", None).await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
            body
        }
    };
    assert!(matches!(
        journal
            .park_exhausted_compensation(tenant, id, "obsolete sweep snapshot")
            .await,
        Err(CheckoutOperationError::Conflict(_))
    ));
    checkout_operation::ActiveModel {
        id: Set(id),
        attempt_count: Set(MAX_CHECKOUT_COMPENSATION_ATTEMPTS),
        ..Default::default()
    }
    .update(db)
    .await
    .unwrap();
    let (status, body) = compensate_request(fixture.router(&host), &fixture.single).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (status, body) = compensate_request(fixture.router(&host), SWEEP).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["exhausted"], 1, "{body}");

    let decision = operator_retry("rearm-exhausted-1").await;
    assert_eq!(decision["result_status"], "compensation_required");
    assert_eq!(
        fixture.operation().await.attempt_count,
        MAX_CHECKOUT_COMPENSATION_ATTEMPTS
    );
    assert!(matches!(
        journal
            .park_exhausted_compensation(tenant, id, "obsolete sweep snapshot")
            .await,
        Err(CheckoutOperationError::Conflict(_))
    ));
    let gate = Arc::new(PauseBeforeOrder::default());
    let paused = fixture.router(
        &host
            .clone()
            .with_shared_value::<Arc<dyn CheckoutOrderCompensationPort>>(gate.clone()),
    );
    let interrupted = tokio::spawn(async move { compensate_request(paused, SWEEP).await });
    tokio::time::timeout(std::time::Duration::from_secs(5), gate.0.notified())
        .await
        .expect("sweep must use the authorized extra claim");
    assert_eq!(
        fixture.operation().await.attempt_count,
        MAX_CHECKOUT_COMPENSATION_ATTEMPTS + 1
    );
    interrupted.abort();
    assert!(interrupted.await.unwrap_err().is_cancelled());
    checkout_operation::ActiveModel {
        id: Set(id),
        lease_expires_at: Set(Some(
            (chrono::Utc::now() - chrono::Duration::seconds(1)).fixed_offset(),
        )),
        ..Default::default()
    }
    .update(db)
    .await
    .unwrap();
    let (status, body) = compensate_request(fixture.router(&host), SWEEP).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["exhausted"], 1, "{body}");
    let parked = fixture.operation().await;
    assert_eq!(parked.status, "reconciliation_required");
    assert_eq!(
        operator_retry("rearm-exhausted-1").await["id"],
        decision["id"]
    );
    assert_eq!(fixture.operation().await, parked);
    assert_eq!(closed_admission_count(&fixture).await, 0);

    let second_decision = operator_retry("rearm-exhausted-2").await;
    assert_ne!(second_decision["id"], decision["id"]);
    let (status, body) = compensate_request(fixture.router(&host), SWEEP).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["compensated"], 1, "{body}");
    let finished = fixture.operation().await;
    assert_eq!(finished.status, "compensated");
    assert_eq!(
        finished.attempt_count,
        MAX_CHECKOUT_COMPENSATION_ATTEMPTS + 2
    );
    assert_eq!(closed_admission_count(&fixture).await, 1);
    assert_eq!(
        crate::support::native_cart_shipping_runtime(db.clone())
            .cart_service(db.clone())
            .get_cart(tenant, finished.cart_id)
            .await
            .unwrap()
            .status,
        "active"
    );
}

async fn operator_retry_request(
    app: Router,
    id: Uuid,
    key: &str,
    reason: &str,
    evidence_ref: Option<&str>,
) -> (StatusCode, Value) {
    operator_action_request(
        app,
        id,
        key,
        json!({
            "action": "retry_compensation",
            "reason": reason,
            "evidence_ref": evidence_ref,
        }),
    )
    .await
}

async fn operator_action_request(
    app: Router,
    id: Uuid,
    key: &str,
    input: Value,
) -> (StatusCode, Value) {
    let response = app
        .layer(Extension(ResolvedRequestLocale {
            requested_locale: Some("ru-RU".into()),
            effective_locale: "ru-RU".into(),
        }))
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/admin/checkout-operations/{id}/actions"))
                .header("content-type", "application/json")
                .header("Idempotency-Key", key)
                .body(Body::from(input.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

async fn assert_concurrent_operator_retry_replays(fixture: CompensationFixture) {
    use rustok_commerce::entities::checkout_reconciliation_action as action;
    use rustok_commerce::services::{CheckoutOperationJournal, MAX_CHECKOUT_COMPENSATION_ATTEMPTS};
    use sea_orm::{ColumnTrait, PaginatorTrait, QueryFilter};

    let db = &fixture.db;
    let id = fixture.operation.id;
    let tenant = fixture.operation.tenant_id;
    checkout_operation::ActiveModel {
        id: Set(id),
        attempt_count: Set(MAX_CHECKOUT_COMPENSATION_ATTEMPTS),
        ..Default::default()
    }
    .update(db)
    .await
    .unwrap();
    CheckoutOperationJournal::new(db.clone(), support::outbox_event_bus(db))
        .with_payment_admission_fence(Some(
            rustok_payment::in_process_checkout_payment_admission_fence_port(),
        ))
        .park_exhausted_compensation(tenant, id, "provider unavailable")
        .await
        .unwrap();

    let (gate, gate_pid) = lock_checkout_for_operator_test(db, id).await;
    let start_retry = || {
        let app = fixture.router(&fixture.host);
        tokio::spawn(async move {
            operator_retry_request(
                app,
                id,
                "concurrent-retry",
                "Operator checked the owner",
                None,
            )
            .await
        })
    };
    let first = start_retry();
    let second = start_retry();
    wait_for_checkout_operator_writes(db, gate_pid, 2).await;
    gate.commit().await.unwrap();

    let (first_status, first_body) = first.await.unwrap();
    let (second_status, second_body) = second.await.unwrap();
    assert_eq!(first_status, StatusCode::CREATED, "{first_body}");
    assert_eq!(second_status, StatusCode::CREATED, "{second_body}");
    assert_eq!(first_body, second_body);
    let (status, body) = operator_retry_request(
        fixture.router(&fixture.host),
        id,
        "concurrent-retry",
        // The original reason followed by the legacy marker `none` hashes
        // to the same bytes as this different split of reason and evidence.
        "Operator checked the ow",
        Some("nernone"),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "checkout_reconciliation_idempotency_conflict");
    let operation = fixture.operation().await;
    assert_eq!(operation.status, "compensation_required");
    assert_eq!(operation.attempt_count, MAX_CHECKOUT_COMPENSATION_ATTEMPTS);
    assert_eq!(
        action::Entity::find()
            .filter(action::Column::TenantId.eq(tenant))
            .filter(action::Column::CheckoutOperationId.eq(id))
            .count(db)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        rustok_outbox::SysEvents::find()
            .filter(rustok_outbox::entity::Column::TenantId.eq(tenant))
            .filter(rustok_outbox::entity::Column::EventType.eq("checkout.operation.reconciled"))
            .count(db)
            .await
            .unwrap(),
        1
    );
    fixture.assert_order_pending().await;
    assert_eq!(closed_admission_count(&fixture).await, 0);
}

async fn lock_checkout_for_operator_test(
    db: &DatabaseConnection,
    id: Uuid,
) -> (sea_orm::DatabaseTransaction, i32) {
    use sea_orm::TransactionTrait;
    let gate = db.begin().await.unwrap();
    let gate_pid: i32 = gate
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT pg_backend_pid() AS pid FROM checkout_operations WHERE id = $1 FOR UPDATE",
            [id.into()],
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "pid")
        .unwrap();
    (gate, gate_pid)
}

async fn wait_for_checkout_operator_writes(
    db: &DatabaseConnection,
    gate_pid: i32,
    request_count: i64,
) {
    let blocked = Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        r#"WITH RECURSIVE waiters(pid) AS (
            SELECT $1::int
            UNION
            SELECT a.pid FROM pg_stat_activity a JOIN waiters w
                ON w.pid = ANY(pg_blocking_pids(a.pid))
            WHERE a.wait_event_type = 'Lock' AND a.query LIKE 'UPDATE "checkout_operations"%'
        )
        SELECT count(*) AS count FROM waiters WHERE pid <> $1"#,
        [gate_pid.into()],
    );
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let count: i64 = db
                .query_one_raw(blocked.clone())
                .await
                .unwrap()
                .unwrap()
                .try_get("", "count")
                .unwrap();
            if count == request_count {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("HTTP requests reached the checkout write");
}

async fn assert_operator_retry_rejects_a_newer_park(fixture: CompensationFixture) {
    use rustok_commerce::entities::checkout_reconciliation_action as action;
    use rustok_commerce::services::{CheckoutOperationJournal, MAX_CHECKOUT_COMPENSATION_ATTEMPTS};
    use sea_orm::{ColumnTrait, PaginatorTrait, QueryFilter};

    let db = &fixture.db;
    let id = fixture.operation.id;
    let tenant = fixture.operation.tenant_id;
    checkout_operation::ActiveModel {
        id: Set(id),
        attempt_count: Set(MAX_CHECKOUT_COMPENSATION_ATTEMPTS),
        ..Default::default()
    }
    .update(db)
    .await
    .unwrap();
    let journal = CheckoutOperationJournal::new(db.clone(), support::outbox_event_bus(db))
        .with_payment_admission_fence(Some(
            rustok_payment::in_process_checkout_payment_admission_fence_port(),
        ));
    let old = journal
        .park_exhausted_compensation(tenant, id, "previous failure")
        .await
        .unwrap();
    let (gate, gate_pid) = lock_checkout_for_operator_test(db, id).await;
    let app = fixture.router(&fixture.host);
    let stale = tokio::spawn(async move {
        operator_retry_request(app, id, "old-park-retry", "Reviewed previous failure", None).await
    });
    wait_for_checkout_operator_writes(db, gate_pid, 1).await;

    // Model a replacement attempt that also parked while the old command
    // waited. The visible status is identical, but this is a new disposition.
    checkout_operation::ActiveModel {
        id: Set(id),
        attempt_count: Set(old.attempt_count + 1),
        completed_at: Set(Some(
            old.completed_at.unwrap() + chrono::Duration::seconds(1),
        )),
        last_error_code: Set(Some("checkout.compensation_manual_reconciliation".into())),
        last_error_message: Set(Some("The replacement attempt requires review".into())),
        ..Default::default()
    }
    .update(&gate)
    .await
    .unwrap();
    gate.commit().await.unwrap();

    let (status, body) = stale.await.unwrap();
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let current = fixture.operation().await;
    assert_eq!(current.status, "reconciliation_required");
    assert_eq!(current.attempt_count, old.attempt_count + 1);
    assert_eq!(
        current.last_error_message.as_deref(),
        Some("The replacement attempt requires review")
    );
    assert_eq!(
        action::Entity::find()
            .filter(action::Column::TenantId.eq(tenant))
            .filter(action::Column::CheckoutOperationId.eq(id))
            .count(db)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        rustok_outbox::SysEvents::find()
            .filter(rustok_outbox::entity::Column::TenantId.eq(tenant))
            .filter(rustok_outbox::entity::Column::EventType.eq("checkout.operation.reconciled"))
            .count(db)
            .await
            .unwrap(),
        0
    );

    let (status, body) = operator_retry_request(
        fixture.router(&fixture.host),
        id,
        "new-park-retry",
        "Reviewed replacement failure",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(fixture.operation().await.status, "compensation_required");
    fixture.assert_order_pending().await;
    assert_eq!(closed_admission_count(&fixture).await, 0);
}

async fn assert_local_closure_uses_current_park(
    fixture: CompensationFixture,
    input: Value,
    outcome: &str,
) {
    use rustok_commerce::entities::checkout_reconciliation_action as action;
    use rustok_commerce::services::{CheckoutOperationJournal, MAX_CHECKOUT_COMPENSATION_ATTEMPTS};
    use sea_orm::{ColumnTrait, PaginatorTrait, QueryFilter};

    let db = &fixture.db;
    let id = fixture.operation.id;
    let tenant = fixture.operation.tenant_id;
    let decision_count = || async {
        action::Entity::find()
            .filter(action::Column::TenantId.eq(tenant))
            .filter(action::Column::CheckoutOperationId.eq(id))
            .count(db)
            .await
            .unwrap()
    };
    let reconciled_event_count = || async {
        rustok_outbox::SysEvents::find()
            .filter(rustok_outbox::entity::Column::TenantId.eq(tenant))
            .filter(rustok_outbox::entity::Column::EventType.eq("checkout.operation.reconciled"))
            .count(db)
            .await
            .unwrap()
    };
    checkout_operation::ActiveModel {
        id: Set(id),
        attempt_count: Set(MAX_CHECKOUT_COMPENSATION_ATTEMPTS),
        ..Default::default()
    }
    .update(db)
    .await
    .unwrap();
    let old = CheckoutOperationJournal::new(db.clone(), support::outbox_event_bus(db))
        .with_payment_admission_fence(Some(
            rustok_payment::in_process_checkout_payment_admission_fence_port(),
        ))
        .park_exhausted_compensation(tenant, id, "previous failure")
        .await
        .unwrap();

    let request = |key: &'static str| {
        let app = fixture.router(&fixture.host);
        let body = input.clone();
        tokio::spawn(async move { operator_action_request(app, id, key, body).await })
    };
    let (gate, gate_pid) = lock_checkout_for_operator_test(db, id).await;
    let stale = request("stale-local-close");
    wait_for_checkout_operator_writes(db, gate_pid, 1).await;
    checkout_operation::ActiveModel {
        id: Set(id),
        attempt_count: Set(old.attempt_count + 1),
        completed_at: Set(Some(
            old.completed_at.unwrap() + chrono::Duration::seconds(1),
        )),
        ..Default::default()
    }
    .update(&gate)
    .await
    .unwrap();
    gate.commit().await.unwrap();
    let (status, body) = stale.await.unwrap();
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(fixture.operation().await.status, "reconciliation_required");
    assert_eq!(decision_count().await, 0);
    assert_eq!(reconciled_event_count().await, 0);
    assert_eq!(closed_admission_count(&fixture).await, 0);

    let (gate, gate_pid) = lock_checkout_for_operator_test(db, id).await;
    let first = request("current-local-close");
    let duplicate = request("current-local-close");
    wait_for_checkout_operator_writes(db, gate_pid, 2).await;
    gate.commit().await.unwrap();
    let (status, body) = first.await.unwrap();
    let (replay_status, replay_body) = duplicate.await.unwrap();
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(replay_status, status, "{replay_body}");
    assert_eq!(replay_body, body);
    assert_eq!(body["result_status"], outcome);
    assert_eq!(fixture.operation().await.status, outcome);
    assert_eq!(decision_count().await, 1);
    assert_eq!(reconciled_event_count().await, 1);
    assert_eq!(closed_admission_count(&fixture).await, 1);
    fixture.assert_order_pending().await;
}

#[tokio::test]
async fn sqlite_write_off_requires_current_independent_approval() {
    let fixture = build_fixture(CartFixture::Guest).await;
    rustok_commerce::migrations::migrations()
        .into_iter()
        .find(|migration| {
            migration.name() == "m20261007_000011_create_checkout_reconciliation_actions"
        })
        .unwrap()
        .up(&sea_orm_migration::SchemaManager::new(&fixture.db))
        .await
        .unwrap();
    assert_unverified_write_off_is_refused(fixture).await;
}

async fn checkout_approval_actionable(app: Router, id: Uuid, receipt_id: &Value) -> bool {
    let response = app
        .oneshot(
            Request::builder()
                .uri(format!("/admin/checkout-operations/{id}/actions"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let records: Vec<Value> = serde_json::from_slice(&body).unwrap();
    let record = records
        .iter()
        .find(|record| &record["id"] == receipt_id)
        .unwrap();
    record["write_off_actionable"]
        .as_bool()
        .expect("listed approval has a readiness flag")
}

pub(super) struct ReconciliationModulePolicy(pub(super) bool);

#[async_trait]
impl rustok_api::module_policy::ModuleEffectivePolicyReader for ReconciliationModulePolicy {
    async fn resolve(
        &self,
        _: Uuid,
    ) -> Result<
        rustok_api::ModuleEffectivePolicyView,
        rustok_api::module_policy::ModuleEffectivePolicyReaderError,
    > {
        Ok(rustok_api::ModuleEffectivePolicyView {
            policy_revision: "test".into(),
            decisions: vec![rustok_api::ModuleEffectivePolicyDecisionView {
                module_slug: "commerce".into(),
                enabled: self.0,
                selection_source: rustok_api::ModuleEffectivePolicySelectionSource::TenantOverride,
                denial_reasons: Vec::new(),
                policy_revision: "test".into(),
            }],
        })
    }
}

async fn read_reconciliation_graphql(
    fixture: &CompensationFixture,
    tenant_id: Uuid,
    auth: Option<AuthContext>,
    enabled: bool,
    id: Uuid,
    limit: Option<i32>,
) -> async_graphql::Response {
    let limit = limit.map_or_else(|| "null".to_owned(), |limit| limit.to_string());
    let query = format!(
        r#"{{ adminCheckoutReconciliationActions(checkoutOperationId: "{id}", limit: {limit}) {{
            id checkoutOperationId action resultStatus operatorId approverId reason evidenceRef writeOffActionable
        }} }}"#
    );
    execute_reconciliation_graphql(fixture, tenant_id, auth, enabled, query).await
}

async fn execute_reconciliation_graphql(
    fixture: &CompensationFixture,
    tenant_id: Uuid,
    auth: Option<AuthContext>,
    enabled: bool,
    query: impl Into<String>,
) -> async_graphql::Response {
    use rustok_api::module_policy::SharedModuleEffectivePolicyReader;
    let schema = Schema::build(
        CommerceQuery,
        CommerceMutation::default(),
        EmptySubscription,
    )
    .data(fixture.db.clone())
    .data(GraphqlRuntimeInputs::new(
        fixture
            .host
            .clone()
            .with_shared_value(SharedModuleEffectivePolicyReader(Arc::new(
                ReconciliationModulePolicy(enabled),
            ))),
    ))
    .data(tenant_context(tenant_id))
    .finish();
    let mut request = GraphqlRequest::new(query);
    if let Some(auth) = auth {
        request = request.data(auth);
    }
    schema.execute(request).await
}

const CHECKOUT_QUEUE_QUERY: &str = "{ adminCheckoutReconciliationQueue { id orderId updatedAt } }";

async fn queue_for(fixture: &CompensationFixture, tenant: Uuid) -> Vec<Value> {
    let response = execute_reconciliation_graphql(
        fixture,
        tenant,
        Some(auth_context(tenant, fixture.actor)),
        true,
        CHECKOUT_QUEUE_QUERY,
    )
    .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    response_json(&response)["data"]["adminCheckoutReconciliationQueue"]
        .as_array()
        .unwrap()
        .clone()
}

async fn assert_reconciliation_queue(
    fixture: &CompensationFixture,
    parked: &checkout_operation::Model,
) {
    let tenant = parked.tenant_id;
    let rows = queue_for(fixture, tenant).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"], json!(parked.id));
    assert_eq!(rows[0]["orderId"], json!(parked.order_id));
    assert!(queue_for(fixture, Uuid::new_v4()).await.is_empty());

    let mut no_read = auth_context(tenant, fixture.actor);
    no_read.permissions.clear();
    for (auth, enabled, code) in [
        (None, true, "UNAUTHENTICATED"),
        (Some(no_read), true, "PERMISSION_DENIED"),
        (
            Some(auth_context(tenant, fixture.actor)),
            false,
            "MODULE_NOT_ENABLED",
        ),
    ] {
        let response =
            execute_reconciliation_graphql(fixture, tenant, auth, enabled, CHECKOUT_QUEUE_QUERY)
                .await;
        let body = response_json(&response);
        assert_eq!(body["data"], Value::Null);
        assert_eq!(body["errors"][0]["extensions"]["code"], code);
    }

    let rest = fixture
        .router(&fixture.host)
        .oneshot(
            Request::builder()
                .uri("/admin/checkout-operations?status=reconciliation_required")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rest.status(), StatusCode::OK);
    let bytes = to_bytes(rest.into_body(), usize::MAX).await.unwrap();
    let records: Vec<Value> = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["id"], rows[0]["id"]);
    assert_eq!(records[0]["order_id"], rows[0]["orderId"]);
}

async fn assert_unverified_write_off_is_refused(fixture: CompensationFixture) {
    use rustok_commerce::entities::checkout_reconciliation_action as action;
    use rustok_commerce::services::{CheckoutOperationJournal, MAX_CHECKOUT_COMPENSATION_ATTEMPTS};
    use sea_orm::{ColumnTrait, PaginatorTrait, QueryFilter};

    let db = &fixture.db;
    let id = fixture.operation.id;
    let tenant = fixture.operation.tenant_id;
    checkout_operation::ActiveModel {
        id: Set(id),
        attempt_count: Set(MAX_CHECKOUT_COMPENSATION_ATTEMPTS),
        ..Default::default()
    }
    .update(db)
    .await
    .unwrap();
    assert!(queue_for(&fixture, tenant).await.is_empty());
    let parked = CheckoutOperationJournal::new(db.clone(), support::outbox_event_bus(db))
        .with_payment_admission_fence(Some(
            rustok_payment::in_process_checkout_payment_admission_fence_port(),
        ))
        .park_exhausted_compensation(tenant, id, "provider unavailable")
        .await
        .unwrap();
    assert_reconciliation_queue(&fixture, &parked).await;
    for (key, approver) in [
        ("claimed-approver", Some(Uuid::new_v4())),
        ("self-approval", Some(fixture.actor)),
        ("no-approval", None),
    ] {
        let (status, body) = operator_action_request(
            fixture.router(&fixture.host),
            id,
            key,
            json!({
                "action": "write_off",
                "reason": "Reviewed issue",
                "second_approver_id": approver,
            }),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], "checkout_write_off_approval_required");
    }
    assert_eq!(fixture.operation().await, parked);
    assert_eq!(
        action::Entity::find()
            .filter(action::Column::TenantId.eq(tenant))
            .filter(action::Column::CheckoutOperationId.eq(id))
            .count(db)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        rustok_outbox::SysEvents::find()
            .filter(rustok_outbox::entity::Column::TenantId.eq(tenant))
            .filter(rustok_outbox::entity::Column::EventType.eq("checkout.operation.reconciled"))
            .count(db)
            .await
            .unwrap(),
        0
    );
    assert_eq!(closed_admission_count(&fixture).await, 0);
    fixture.assert_order_pending().await;

    let approver = Uuid::new_v4();
    let approval = json!({
        "action": "approve_write_off",
        "write_off_operator_id": fixture.actor,
        "reason": "Reviewed issue",
        "evidence_ref": "ticket:independent-approval",
    });
    let (status, body) = operator_action_request(
        fixture.router(&fixture.host),
        id,
        "self-approval",
        approval.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let approval_router = |allowed| fixture.router_as(&fixture.host, approver, allowed);
    let (status, body) = operator_action_request(
        approval_router(false),
        id,
        "no-permission",
        approval.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    let (status, receipt) =
        operator_action_request(approval_router(true), id, "approved-park", approval.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{receipt}");
    assert_eq!(receipt["approver_id"], json!(approver));
    assert_eq!(receipt["operator_id"], json!(fixture.actor));
    let (status, replay) =
        operator_action_request(approval_router(true), id, "approved-park", approval.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{replay}");
    assert_eq!(replay, receipt);
    assert!(checkout_approval_actionable(fixture.router(&fixture.host), id, &receipt["id"]).await);
    assert!(!checkout_approval_actionable(approval_router(true), id, &receipt["id"]).await);
    assert!(
        !checkout_approval_actionable(
            fixture.router_as(&fixture.host, fixture.actor, false),
            id,
            &receipt["id"]
        )
        .await
    );
    let mut manager = auth_context(tenant, fixture.actor);
    manager.permissions.push(Permission::ORDERS_MANAGE);
    for (actor, actionable) in [
        (manager.clone(), true),
        (auth_context(tenant, fixture.actor), false),
        (
            {
                let mut another = auth_context(tenant, approver);
                another.permissions.push(Permission::ORDERS_MANAGE);
                another
            },
            false,
        ),
    ] {
        let response =
            read_reconciliation_graphql(&fixture, tenant, Some(actor), true, id, None).await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        assert_eq!(
            response_json(&response)["data"]["adminCheckoutReconciliationActions"],
            json!([{
                "id": receipt["id"],
                "checkoutOperationId": id,
                "action": receipt["action"],
                "resultStatus": receipt["result_status"],
                "operatorId": fixture.actor,
                "approverId": approver,
                "reason": receipt["reason"],
                "evidenceRef": receipt["evidence_ref"],
                "writeOffActionable": actionable,
            }])
        );
    }
    let foreign = Uuid::new_v4();
    let response = read_reconciliation_graphql(
        &fixture,
        foreign,
        Some(auth_context(foreign, fixture.actor)),
        true,
        id,
        None,
    )
    .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    assert_eq!(
        response_json(&response)["data"]["adminCheckoutReconciliationActions"],
        json!([])
    );

    let mut no_read = manager.clone();
    no_read.permissions.clear();
    for (scope, actor, enabled, operation, code) in [
        (tenant, None, true, id, "UNAUTHENTICATED"),
        (tenant, Some(no_read), true, id, "PERMISSION_DENIED"),
        (
            foreign,
            Some(manager.clone()),
            true,
            id,
            "PERMISSION_DENIED",
        ),
        (
            tenant,
            Some(manager.clone()),
            false,
            id,
            "MODULE_NOT_ENABLED",
        ),
        (
            tenant,
            Some(manager.clone()),
            true,
            Uuid::nil(),
            "BAD_USER_INPUT",
        ),
    ] {
        let response =
            read_reconciliation_graphql(&fixture, scope, actor, enabled, operation, None).await;
        assert_eq!(response.errors.len(), 1, "{response:?}");
        let body = response_json(&response);
        assert_eq!(body["errors"][0]["extensions"]["code"], code);
        assert_eq!(body["data"], Value::Null);
    }
    assert_eq!(fixture.operation().await, parked);
    assert_eq!(closed_admission_count(&fixture).await, 0);

    let write_off = |receipt_id: Value, reason: &str| {
        json!({
            "action": "write_off",
            "write_off_approval_id": receipt_id,
            "reason": reason,
            "evidence_ref": "ticket:independent-approval",
        })
    };
    for (router, key, reason) in [
        (
            approval_router(true),
            "approver-cannot-execute",
            "Reviewed issue",
        ),
        (
            fixture.router(&fixture.host),
            "different-reason",
            "Different issue",
        ),
    ] {
        let (status, body) =
            operator_action_request(router, id, key, write_off(receipt["id"].clone(), reason))
                .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], "checkout_write_off_approval_required");
    }
    checkout_operation::ActiveModel {
        id: Set(id),
        attempt_count: Set(parked.attempt_count + 1),
        completed_at: Set(Some(
            parked.completed_at.unwrap() + chrono::Duration::seconds(1),
        )),
        ..Default::default()
    }
    .update(db)
    .await
    .unwrap();
    assert!(!checkout_approval_actionable(fixture.router(&fixture.host), id, &receipt["id"]).await);
    let (status, body) = operator_action_request(
        fixture.router(&fixture.host),
        id,
        "old-approval",
        write_off(receipt["id"].clone(), "Reviewed issue"),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "checkout_write_off_approval_required");
    let response =
        read_reconciliation_graphql(&fixture, tenant, Some(manager.clone()), true, id, None).await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    let data = response_json(&response);
    assert_eq!(
        data["data"]["adminCheckoutReconciliationActions"][0]["writeOffActionable"],
        false
    );
    let (status, current_receipt) =
        operator_action_request(approval_router(true), id, "approved-new-park", approval).await;
    assert_eq!(status, StatusCode::CREATED, "{current_receipt}");
    assert_ne!(current_receipt["id"], receipt["id"]);
    assert!(
        checkout_approval_actionable(fixture.router(&fixture.host), id, &current_receipt["id"])
            .await
    );
    let authorized = write_off(current_receipt["id"].clone(), "Reviewed issue");
    let (status, closed) = operator_action_request(
        fixture.router(&fixture.host),
        id,
        "approved-write-off",
        authorized.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{closed}");
    assert_eq!(closed["approver_id"], json!(approver));
    assert_eq!(closed["result_status"], "failed");
    let (status, duplicate) = operator_action_request(
        fixture.router(&fixture.host),
        id,
        "approved-write-off",
        authorized,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{duplicate}");
    assert_eq!(duplicate, closed);
    assert_eq!(fixture.operation().await.status, "failed");
    assert!(queue_for(&fixture, tenant).await.is_empty());
    assert!(
        !checkout_approval_actionable(fixture.router(&fixture.host), id, &current_receipt["id"])
            .await
    );
    let response =
        read_reconciliation_graphql(&fixture, tenant, Some(manager), true, id, Some(2)).await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    let data = response_json(&response);
    let rows = data["data"]["adminCheckoutReconciliationActions"]
        .as_array()
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["action"], "write_off");
    assert_eq!(rows[0]["writeOffActionable"], Value::Null);
    assert_eq!(rows[1]["id"], current_receipt["id"]);
    assert_eq!(rows[1]["writeOffActionable"], false);
    assert_eq!(closed_admission_count(&fixture).await, 1);
    assert_eq!(
        action::Entity::find()
            .filter(action::Column::TenantId.eq(tenant))
            .filter(action::Column::CheckoutOperationId.eq(id))
            .count(db)
            .await
            .unwrap(),
        3, // Two approvals for different park dispositions, one write-off.
    );
    fixture.assert_no_owner_write().await;
}

#[tokio::test]
async fn mounted_checkout_compensation_recovers_customer_cart_after_interruption() {
    assert_interrupted_compensation(build_fixture(CartFixture::Customer).await).await;
}

#[tokio::test]
async fn mounted_checkout_compensation_recovers_guest_cart_through_sweep_after_interruption() {
    assert_interrupted_compensation(build_fixture(CartFixture::Guest).await).await;
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL via RUSTOK_COMMERCE_TEST_POSTGRES_URL"]
async fn postgres_mounted_checkout_compensation_rolls_back_and_retries_guest_cart_settlement() {
    use sea_orm::{ConnectOptions, Database, Schema};
    use sea_orm_migration::{MigrationTrait, SchemaManager};

    let url = std::env::var("RUSTOK_COMMERCE_TEST_POSTGRES_URL").expect("PostgreSQL test URL");
    let admin = Database::connect(url.clone()).await.unwrap();
    assert_eq!(admin.get_database_backend(), DatabaseBackend::Postgres);
    let schema_name = format!("guest_checkout_compensation_{}", Uuid::new_v4().simple());
    admin
        .execute_unprepared(&format!("CREATE SCHEMA {schema_name}"))
        .await
        .unwrap();

    let mut options = ConnectOptions::new(url);
    options
        .max_connections(4)
        .set_schema_search_path(&schema_name);
    let result = tokio::spawn(async move {
        let db = Database::connect(options).await.unwrap();
        let manager = SchemaManager::new(&db);
        let schema = Schema::new(DatabaseBackend::Postgres);
        rustok_outbox::SysEventsMigration
            .up(&manager)
            .await
            .unwrap();
        for migration in rustok_cart::migrations::migrations()
            .into_iter()
            .chain(rustok_order::migrations::migrations())
            .chain(rustok_payment::migrations::migrations())
            .chain(
                rustok_commerce::migrations::migrations()
                    .into_iter()
                    .filter(|migration| {
                        migration.name() == "m20260316_000005_create_order_field_definitions"
                    }),
            )
        {
            migration
                .up(&manager)
                .await
                .unwrap_or_else(|error| panic!("{}: {error}", migration.name()));
        }
        flex::cache_generation::create_field_definition_cache_generation_table(&manager)
            .await
            .unwrap();
        flex::cache_generation::create_field_definition_cache_generation_trigger(
            &manager,
            "order_field_definitions",
            "flex_order_fixture_generation",
        )
        .await
        .unwrap();
        // Install the mounted route's tenant fixtures and three journal tables
        // from their owner entities, like the SQLite host fixture. Run the
        // Cart-bound cases before installing the actual Order lifecycle triggers.
        for table in [
            rustok_test_host::project_table(&schema),
            rustok_test_host::module_table(&schema),
            schema.create_table_from_entity(checkout_operation::Entity),
            schema.create_table_from_entity(rustok_commerce::entities::checkout_order_plan::Entity),
            schema.create_table_from_entity(
                rustok_commerce::entities::checkout_inventory_reservation::Entity,
            ),
        ] {
            manager.create_table(table).await.unwrap();
        }
        stock::prepare_schema(&manager).await;
        // The fixture starts from the entity shape. Reinstall the real adoption
        // guard on PostgreSQL before recovering any missing journal binding.
        db.execute_unprepared(
            "ALTER TABLE checkout_inventory_reservations DROP COLUMN order_line_item_id",
        )
        .await
        .unwrap();
        rustok_commerce::migrations::migrations()
            .into_iter()
            .find(|migration| {
                migration.name() == "m20260713_000012_adopt_checkout_inventory_into_order_lines"
            })
            .unwrap()
            .up(&manager)
            .await
            .unwrap();
        apply_checkout_retirement_migration(&db).await;
        stock::prove_retirement_arbitration(&db).await;
        assert_late_planner_cannot_race_compensation(db.clone()).await;
        let fixture = build_fixture_on_db(
            db.clone(),
            CartFixture::GuestWithStock(stock::StockPhase::Confirmed),
        )
        .await;
        assert_interrupted_compensation(fixture).await;
        assert_early_guest_stock_compensation(
            db.clone(),
            stock::StockPhase::CommitWithoutCheckpoint,
        )
        .await;
        assert_early_guest_stock_compensation(db.clone(), stock::StockPhase::NeverStarted).await;
        assert_early_guest_stock_compensation(db.clone(), stock::StockPhase::MismatchedVariant)
            .await;
        assert_early_guest_stock_compensation(
            db.clone(),
            stock::StockPhase::MismatchedConfirmedVariant,
        )
        .await;
        for phase in [
            stock::StockPhase::MismatchedQuantity,
            stock::StockPhase::MismatchedConfirmedLocation,
        ] {
            assert_early_guest_stock_compensation(db.clone(), phase).await;
        }
        for checkpoint in [true, false] {
            assert_adopted_stock_requires_order_disposition(db.clone(), checkpoint).await;
        }
        install_checkout_cancellation_fence(&db).await;
        assert_order_cancellation_releases_adopted_stock(db.clone(), false, true).await;
        assert_order_cancellation_releases_adopted_stock(db.clone(), true, true).await;
        assert_order_cancellation_releases_adopted_stock(db.clone(), true, false).await;
        assert_typed_cancellation_refuses_conflicting_adoption(db.clone()).await;
        assert_typed_order_cancellation_closes_cart_bound_stock(db.clone()).await;
        assert_superseded_attempt_cannot_cancel_order(db.clone(), false).await;
        assert_superseded_attempt_cannot_cancel_order(db.clone(), true).await;
        assert_sweep_reclaim_by_same_admin(
            build_fixture_on_db(db.clone(), CartFixture::Guest).await,
        )
        .await;
        assert_operator_retry_after_exhaustion(
            build_fixture_on_db(db.clone(), CartFixture::Guest).await,
        )
        .await;
        assert_concurrent_operator_retry_replays(
            build_fixture_on_db(db.clone(), CartFixture::Guest).await,
        )
        .await;
        assert_operator_retry_rejects_a_newer_park(
            build_fixture_on_db(db.clone(), CartFixture::Guest).await,
        )
        .await;
        assert_local_closure_uses_current_park(
            build_fixture_on_db(db.clone(), CartFixture::Guest).await,
            json!({
                "action": "attest_external",
                "reason": "Reviewed recorded external outcome",
                "evidence_ref": "ticket:checkout-external",
                "outcome": "compensated",
            }),
            "compensated",
        )
        .await;
        assert_unverified_write_off_is_refused(build_fixture_on_db(db, CartFixture::Guest).await)
            .await;
    })
    .await;
    admin
        .execute_unprepared(&format!("DROP SCHEMA {schema_name} CASCADE"))
        .await
        .unwrap();
    result.unwrap();
}

struct CancellationWithoutInventoryDisposition;

#[async_trait]
impl CheckoutOrderCompensationPort for CancellationWithoutInventoryDisposition {
    async fn compensate_checkout_order(
        &self,
        _context: PortContext,
        request: CheckoutOrderCompensationRequest,
    ) -> Result<Option<CheckoutOrderCompensationSnapshot>, PortError> {
        Ok(Some(CheckoutOrderCompensationSnapshot {
            order_id: request.expected_order_id.expect("fixture knows the Order"),
            status: "cancelled".into(),
        }))
    }
}

async fn assert_adopted_stock_requires_order_disposition(db: DatabaseConnection, checkpoint: bool) {
    let fixture = build_fixture_on_db(
        db,
        CartFixture::GuestWithStock(stock::StockPhase::ConfirmedForAdoption),
    )
    .await;
    let stock = fixture.stock.as_ref().unwrap();
    let order_line_item_id = stock.adopt(&fixture, checkpoint).await;
    let host = fixture
        .host
        .clone()
        .with_shared_value(
            rustok_payment::in_process_checkout_payment_compensation_port(fixture.db.clone()),
        )
        .with_shared_value::<Arc<dyn CheckoutOrderCompensationPort>>(Arc::new(
            CancellationWithoutInventoryDisposition,
        ));
    let (status, body) = compensate_request(fixture.router(&host), &fixture.single).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "checkout_reconciliation_required", "{body}");
    let operation = fixture.operation().await;
    assert_eq!(operation.status, "reconciliation_required");
    assert_eq!(closed_admission_count(&fixture).await, 0);
    assert_eq!(
        crate::support::native_cart_shipping_runtime(fixture.db.clone())
            .cart_service(fixture.db.clone())
            .get_cart(operation.tenant_id, operation.cart_id)
            .await
            .unwrap()
            .status,
        "checking_out"
    );
    fixture.assert_order_pending().await;
    stock
        .assert_adopted_stock_untouched(&fixture, order_line_item_id, checkpoint)
        .await;
}

async fn install_checkout_cancellation_fence(db: &DatabaseConnection) {
    use sea_orm_migration::SchemaManager;

    // Install the actual migration chain, not a test implementation of release.
    let manager = SchemaManager::new(db);
    if db.get_database_backend() == DatabaseBackend::Postgres {
        for migration in rustok_fulfillment::migrations::migrations()
            .into_iter()
            .filter(|migration| {
                matches!(
                    migration.name(),
                    "m20260325_000105_create_fulfillment_tables"
                        | "m20260409_000106_add_fulfillment_items"
                        | "m20260409_000107_add_fulfillment_item_progress"
                )
            })
        {
            migration
                .up(&manager)
                .await
                .unwrap_or_else(|error| panic!("{}: {error}", migration.name()));
        }
    }
    // The fixture built the current entity schema. Let the production fence add its column.
    db.execute_unprepared("ALTER TABLE checkout_operations DROP COLUMN inventory_cancelled_at")
        .await
        .unwrap();
    for name in [
        "m20260713_000005_reserve_inventory_on_order_confirmation",
        "m20260713_000013_cutover_checkout_inventory_lifecycle",
        "m20261218_000001_scope_checkout_inventory_cancellation_triggers",
        "m20261218_000003_fence_compensating_inventory_cancellation",
    ] {
        rustok_commerce::migrations::migrations()
            .into_iter()
            .find(|migration| migration.name() == name)
            .unwrap()
            .up(&manager)
            .await
            .unwrap_or_else(|error| panic!("{name}: {error}"));
    }
}

#[tokio::test]
async fn sqlite_mounted_order_cancellation_releases_adopted_stock_through_inventory() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema_with_outbox(&db).await;
    install_checkout_cancellation_fence(&db).await;
    assert_order_cancellation_releases_adopted_stock(db.clone(), true, true).await;
    assert_order_cancellation_releases_adopted_stock(db.clone(), true, false).await;
    assert_typed_order_cancellation_closes_cart_bound_stock(db).await;
}

async fn assert_order_cancellation_releases_adopted_stock(
    db: DatabaseConnection,
    typed: bool,
    checkpoint: bool,
) {
    use sea_orm::{ColumnTrait, PaginatorTrait, QueryFilter};
    let fixture = build_fixture_on_db(
        db,
        CartFixture::GuestWithStock(stock::StockPhase::ConfirmedForAdoption),
    )
    .await;
    let tenant_id = fixture.operation.tenant_id;
    let order_id = fixture.operation.order_id.unwrap();
    let stock = fixture.stock.as_ref().unwrap();
    let order_line_item_id = stock.adopt(&fixture, checkpoint).await;
    if !checkpoint {
        // Order's durable identity exists, but neither Commerce checkpoint did commit.
        checkout_operation::ActiveModel {
            id: Set(fixture.operation.id),
            stage: Set("inventory_reserved".into()),
            order_id: Set(None),
            ..Default::default()
        }
        .update(&fixture.db)
        .await
        .unwrap();
    }
    let events = support::outbox_event_bus(&fixture.db);
    let orders = OrderService::new(fixture.db.clone(), events.clone()).with_native_runtime(Some(
        rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        ),
    ));
    let order_port = if typed {
        {
            let cancellation_events = events;
            let cancellation =
                rustok_inventory::reservation_cancellation::in_process_checkout_cancellation_port(
                    crate::product_reference::transaction(),
                    cancellation_events.clone(),
                );
            rustok_order::in_process_checkout_order_compensation_with_effect(fixture.db.clone(), cancellation_events, rustok_commerce::services::checkout_inventory_order_cancellation::checkout_inventory_compensation_effect(Some(cancellation)), Some(rustok_order::OrderServiceRuntime::new(None, Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()))))
        }
    } else {
        rustok_order::in_process_checkout_order_compensation_port(
            fixture.db.clone(),
            events,
            Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            )),
        )
    };
    let host = fixture
        .host
        .clone()
        .with_shared_value(
            rustok_payment::in_process_checkout_payment_compensation_port(fixture.db.clone()),
        )
        .with_shared_value(order_port);
    let cart_status = || async {
        crate::support::native_cart_shipping_runtime(fixture.db.clone())
            .cart_service(fixture.db.clone())
            .get_cart(tenant_id, fixture.operation.cart_id)
            .await
            .unwrap()
            .status
    };
    let cancellation_events = || async {
        rustok_outbox::SysEvents::find()
            .filter(rustok_outbox::entity::Column::TenantId.eq(tenant_id))
            .filter(rustok_outbox::entity::Column::EventType.eq("order.cancelled"))
            .count(&fixture.db)
            .await
            .unwrap()
    };

    // Both the SQL and typed paths already attempted the stock and journal
    // updates when this AFTER trigger aborts the cancellation statement.
    let failure_trigger = match fixture.db.get_database_backend() {
        DatabaseBackend::Postgres =>
            "CREATE FUNCTION reject_adopted_order_cancellation() RETURNS trigger LANGUAGE plpgsql AS $$
               BEGIN RAISE EXCEPTION 'simulated failure after Order release'; END;
             $$;
             CREATE TRIGGER fail_adopted_order_cancellation AFTER UPDATE OF status ON orders
             FOR EACH ROW WHEN (NEW.status = 'cancelled')
             EXECUTE FUNCTION reject_adopted_order_cancellation();",
        DatabaseBackend::Sqlite =>
            "CREATE TRIGGER fail_adopted_order_cancellation AFTER UPDATE OF status ON orders
             WHEN NEW.status = 'cancelled' BEGIN SELECT RAISE(ABORT, 'simulated Order failure'); END;",
        backend => panic!("unexpected test backend: {backend:?}"),
    };
    fixture
        .db
        .execute_unprepared(failure_trigger)
        .await
        .unwrap();
    let (status, body) = compensate_request(fixture.router(&host), &fixture.single).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "checkout_compensation_pending", "{body}");
    let retained = fixture.operation().await;
    assert_eq!(
        retained.status, "compensation_required",
        "{:?}",
        retained.last_error_message
    );
    assert!(retained.inventory_cancelled_at.is_none());
    assert_eq!(retained.order_id, checkpoint.then_some(order_id));
    fixture.assert_order_pending().await;
    assert_eq!(cart_status().await, "checking_out");
    assert_eq!(closed_admission_count(&fixture).await, 0);
    assert_eq!(cancellation_events().await, 0);
    stock
        .assert_adopted_stock_untouched(&fixture, order_line_item_id, checkpoint)
        .await;
    let drop_trigger = if fixture.db.get_database_backend() == DatabaseBackend::Postgres {
        "DROP TRIGGER fail_adopted_order_cancellation ON orders; DROP FUNCTION reject_adopted_order_cancellation();"
    } else {
        "DROP TRIGGER fail_adopted_order_cancellation"
    };
    fixture.db.execute_unprepared(drop_trigger).await.unwrap();

    let mut saved_marker = None;
    for replay in [false, true] {
        let (status, body) = compensate_request(fixture.router(&host), &fixture.single).await;
        let operation = fixture.operation().await;
        assert_eq!(
            status,
            StatusCode::OK,
            "{body}: {:?}",
            operation.last_error_message
        );
        assert_eq!(operation.status, "compensated");
        assert_eq!(operation.inventory_cancelled_at.is_some(), typed);
        assert_eq!(operation.order_id, Some(order_id));
        if replay {
            assert_eq!(operation.inventory_cancelled_at, saved_marker);
        }
        saved_marker = operation.inventory_cancelled_at;
        assert_eq!(
            orders.get_order(tenant_id, order_id).await.unwrap().status,
            "cancelled"
        );
        assert_eq!(cart_status().await, "active");
        assert_eq!(closed_admission_count(&fixture).await, 1);
        assert_eq!(cancellation_events().await, 1);
        stock
            .assert_order_release(&fixture, order_line_item_id, typed)
            .await;
    }
}

async fn assert_typed_order_cancellation_closes_cart_bound_stock(db: DatabaseConnection) {
    let fixture = build_fixture_on_db(
        db,
        CartFixture::GuestWithStock(stock::StockPhase::ConfirmedForAdoption),
    )
    .await;
    let stock = fixture.stock.as_ref().unwrap();
    let host = fixture
        .host
        .clone()
        .with_shared_value(rustok_payment::in_process_checkout_payment_compensation_port(
            fixture.db.clone(),
        ))
        .with_shared_value(
            {
                let cancellation_events = support::outbox_event_bus(&fixture.db);
                let cancellation = rustok_inventory::reservation_cancellation::in_process_checkout_cancellation_port(
                    crate::product_reference::transaction(),
                    cancellation_events.clone()
                );
                rustok_order::in_process_checkout_order_compensation_with_effect(fixture.db.clone(), cancellation_events, rustok_commerce::services::checkout_inventory_order_cancellation::checkout_inventory_compensation_effect(Some(cancellation)), Some(rustok_order::OrderServiceRuntime::new(None, Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()))))
            },
        );
    // Interrupt the outer Cart settlement after Order commits, leaving the
    // exact interval in which an in-flight adoption used to move the hold.
    let postgres = fixture.db.get_database_backend() == DatabaseBackend::Postgres;
    let fail = if postgres {
        "CREATE FUNCTION reject_cart_bound_checkout_reopen() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN RAISE EXCEPTION 'interrupted checkout after Order cancellation'; END; $$;
         CREATE TRIGGER fail_cart_bound_checkout_reopen AFTER UPDATE OF status ON carts FOR EACH ROW
         WHEN (OLD.status = 'checking_out' AND NEW.status = 'active')
         EXECUTE FUNCTION reject_cart_bound_checkout_reopen();"
    } else {
        "CREATE TRIGGER fail_cart_bound_checkout_reopen AFTER UPDATE OF status ON carts
         WHEN OLD.status = 'checking_out' AND NEW.status = 'active'
         BEGIN SELECT RAISE(ABORT, 'interrupted checkout after Order cancellation'); END;"
    };
    fixture.db.execute_unprepared(fail).await.unwrap();
    let (status, body) = compensate_request(fixture.router(&host), &fixture.single).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "checkout_compensation_pending");
    let retained = fixture.operation().await;
    let receipt = retained
        .inventory_cancelled_at
        .expect("Order closed the Cart-bound allocation");
    let order = OrderService::new(fixture.db.clone(), support::outbox_event_bus(&fixture.db))
        .with_native_runtime(Some(rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )))
        .get_order(retained.tenant_id, retained.order_id.unwrap())
        .await
        .unwrap();
    assert_eq!(order.status, "cancelled");
    assert_eq!(closed_admission_count(&fixture).await, 0);
    stock.assert_cart_line_release(&fixture).await;
    let late = stock.try_adopt(&fixture, false).await.unwrap_err();
    assert_eq!(late.code, "inventory.adoption_identity_conflict");
    stock.assert_cart_line_release(&fixture).await;

    let drop_failure = if postgres {
        "DROP TRIGGER fail_cart_bound_checkout_reopen ON carts;
         DROP FUNCTION reject_cart_bound_checkout_reopen();"
    } else {
        "DROP TRIGGER fail_cart_bound_checkout_reopen"
    };
    fixture.db.execute_unprepared(drop_failure).await.unwrap();
    let (status, body) = compensate_request(fixture.router(&host), &fixture.single).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let operation = fixture.operation().await;
    assert_eq!(operation.status, "compensated");
    assert_eq!(operation.inventory_cancelled_at, Some(receipt));
    assert_eq!(closed_admission_count(&fixture).await, 1);
    stock.assert_cart_line_release(&fixture).await;
}

async fn assert_superseded_attempt_cannot_cancel_order(db: DatabaseConnection, with_stock: bool) {
    use rustok_commerce::services::CheckoutOperationJournal;
    use sea_orm::{ColumnTrait, PaginatorTrait, QueryFilter, TransactionTrait};

    let cart = if with_stock {
        CartFixture::GuestWithStock(stock::StockPhase::ConfirmedForAdoption)
    } else {
        CartFixture::Guest
    };
    let fixture = build_fixture_on_db(db.clone(), cart).await;
    let id = fixture.operation.id;
    let tenant = fixture.operation.tenant_id;
    let stock = fixture.stock.as_ref();
    let order_line = if let Some(stock) = stock {
        Some(stock.adopt(&fixture, false).await)
    } else {
        None
    };
    let events = support::outbox_event_bus(&db);
    let host = fixture
        .host
        .clone()
        .with_shared_value(rustok_payment::in_process_checkout_payment_compensation_port(db.clone()))
        .with_shared_value(
            {
                let cancellation_events = events.clone();
                let cancellation = rustok_inventory::reservation_cancellation::in_process_checkout_cancellation_port(
                    crate::product_reference::transaction(),
                    cancellation_events.clone()
                );
                rustok_order::in_process_checkout_order_compensation_with_effect(db.clone(), cancellation_events, rustok_commerce::services::checkout_inventory_order_cancellation::checkout_inventory_compensation_effect(Some(cancellation)), Some(rustok_order::OrderServiceRuntime::new(None, Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()))))
            },
        );
    let order_events = || async {
        rustok_outbox::SysEvents::find()
            .filter(rustok_outbox::entity::Column::TenantId.eq(tenant))
            .filter(rustok_outbox::entity::Column::EventType.eq("order.cancelled"))
            .count(&db)
            .await
            .unwrap()
    };

    // Force the mounted Order effect to pause in the Inventory read, after it
    // saw the incumbent claim. Observe the real PostgreSQL wait, not a sleep.
    let gate = db.begin().await.unwrap();
    gate.execute_unprepared("LOCK TABLE reservation_items IN ACCESS EXCLUSIVE MODE")
        .await
        .unwrap();
    let gate_pid: i32 = gate
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT pg_backend_pid() AS pid",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "pid")
        .unwrap();
    let waiting = Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        r#"SELECT EXISTS (SELECT 1 FROM pg_stat_activity
         WHERE query LIKE '%FROM "reservation_items"%' AND $1 = ANY(pg_blocking_pids(pid))) AS waiting"#,
        [gate_pid.into()],
    );
    let route = fixture.router(&host);
    let path = fixture.single.clone();
    let previous = tokio::spawn(async move { compensate_request(route, &path).await });
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if db
                .query_one_raw(waiting.clone())
                .await
                .unwrap()
                .unwrap()
                .try_get::<bool>("", "waiting")
                .unwrap()
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("Order compensation must wait inside the Inventory read");

    let old = fixture.operation().await;
    assert_eq!(old.status, "compensating");
    let expire = || async {
        checkout_operation::ActiveModel {
            id: Set(id),
            lease_expires_at: Set(Some(
                (chrono::Utc::now() - chrono::Duration::seconds(1)).fixed_offset(),
            )),
            ..Default::default()
        }
        .update(&db)
        .await
        .unwrap();
    };
    expire().await;
    let replacement = CheckoutOperationJournal::new(db.clone(), events)
        .with_payment_admission_fence(Some(
            rustok_payment::in_process_checkout_payment_admission_fence_port(),
        ))
        .claim_compensation(tenant, id, "replacement-checkout-worker", 60)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(replacement.attempt_count, old.attempt_count + 1);
    gate.commit().await.unwrap();

    let (status, body) = previous.await.unwrap();
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "checkout_compensation_conflict");
    assert_eq!(fixture.operation().await, replacement);
    fixture.assert_order_pending().await;
    assert_eq!(order_events().await, 0);
    assert_eq!(closed_admission_count(&fixture).await, 0);
    if let (Some(stock), Some(line)) = (stock, order_line) {
        stock
            .assert_adopted_stock_untouched(&fixture, line, false)
            .await;
    }

    expire().await;
    let (status, body) = compensate_request(fixture.router(&host), &fixture.single).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let recovered = fixture.operation().await;
    assert_eq!(recovered.attempt_count, replacement.attempt_count + 1);
    assert_eq!(recovered.status, "compensated");
    assert_eq!(recovered.inventory_cancelled_at.is_some(), with_stock);
    assert_eq!(order_events().await, 1);
    assert_eq!(closed_admission_count(&fixture).await, 1);
    if let (Some(stock), Some(line)) = (stock, order_line) {
        stock.assert_order_release(&fixture, line, true).await;
    }
}

async fn assert_typed_cancellation_refuses_conflicting_adoption(db: DatabaseConnection) {
    let fixture = build_fixture_on_db(
        db,
        CartFixture::GuestWithStock(stock::StockPhase::ConfirmedForAdoption),
    )
    .await;
    let stock = fixture.stock.as_ref().unwrap();
    let order_line = stock.adopt(&fixture, false).await;
    stock.corrupt_journal_quantity(&fixture).await;
    let host = fixture
        .host
        .clone()
        .with_shared_value(rustok_payment::in_process_checkout_payment_compensation_port(
            fixture.db.clone(),
        ))
        .with_shared_value(
            {
                let cancellation_events = support::outbox_event_bus(&fixture.db);
                let cancellation = rustok_inventory::reservation_cancellation::in_process_checkout_cancellation_port(
                    crate::product_reference::transaction(),
                    cancellation_events.clone()
                );
                rustok_order::in_process_checkout_order_compensation_with_effect(fixture.db.clone(), cancellation_events, rustok_commerce::services::checkout_inventory_order_cancellation::checkout_inventory_compensation_effect(Some(cancellation)), Some(rustok_order::OrderServiceRuntime::new(None, Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()))))
            },
        );
    let (status, body) = compensate_request(fixture.router(&host), &fixture.single).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "checkout_reconciliation_required", "{body}");
    let operation = fixture.operation().await;
    assert!(operation.inventory_cancelled_at.is_none());
    assert_eq!(closed_admission_count(&fixture).await, 0);
    assert_eq!(
        crate::support::native_cart_shipping_runtime(fixture.db.clone())
            .cart_service(fixture.db.clone())
            .get_cart(operation.tenant_id, operation.cart_id)
            .await
            .unwrap()
            .status,
        "checking_out"
    );
    fixture.assert_order_pending().await;
    stock
        .assert_adopted_stock_untouched(&fixture, order_line, false)
        .await;
}

async fn apply_checkout_retirement_migration(db: &DatabaseConnection) {
    use sea_orm_migration::SchemaManager;

    // The fixture models the pre-upgrade journal before applying the real
    // migration, including its allocation-free constraint.
    db.execute_unprepared(
        "ALTER TABLE checkout_inventory_reservations DROP COLUMN retired_unallocated_at",
    )
    .await
    .unwrap();
    rustok_commerce::migrations::migrations()
        .into_iter()
        .find(|migration| {
            migration.name() == "m20261218_000002_checkout_inventory_retirement_checkpoint"
        })
        .unwrap()
        .up(&SchemaManager::new(db))
        .await
        .unwrap();
}

#[tokio::test]
async fn sqlite_mounted_compensation_reopens_cart_only_after_inventory_retirement() {
    let fixture = build_fixture(CartFixture::GuestWithStock(stock::StockPhase::NeverStarted)).await;
    assert_eq!(fixture.db.get_database_backend(), DatabaseBackend::Sqlite);
    apply_checkout_retirement_migration(&fixture.db).await;
    let stock = fixture.stock.as_ref().unwrap();
    stock.assert(&fixture, false).await;
    let host = fixture
        .host
        .clone()
        .with_shared_value(
            rustok_payment::in_process_checkout_payment_compensation_port(fixture.db.clone()),
        )
        .with_shared_value(rustok_order::in_process_checkout_order_compensation_port(
            fixture.db.clone(),
            support::outbox_event_bus(&fixture.db),
            Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            )),
        ));
    let (status, body) = compensate_request(fixture.router(&host), &fixture.single).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(fixture.operation().await.status, "compensated");
    assert_eq!(closed_admission_count(&fixture).await, 1);
    stock.assert_retired_without_allocation(&fixture).await;
    stock.assert_late_reserve_refused(&fixture).await;
    assert_eq!(
        crate::support::native_cart_shipping_runtime(fixture.db.clone())
            .cart_service(fixture.db.clone())
            .get_cart(fixture.operation.tenant_id, fixture.operation.cart_id)
            .await
            .unwrap()
            .status,
        "active"
    );
}

async fn stock_plan_input(
    fixture: &CompensationFixture,
) -> rustok_commerce::services::PlanCheckoutInventoryReservation {
    let operation = &fixture.operation;
    let cart = crate::support::native_cart_shipping_runtime(fixture.db.clone())
        .cart_service(fixture.db.clone())
        .get_cart(operation.tenant_id, operation.cart_id)
        .await
        .unwrap();
    assert_eq!(cart.line_items.len(), 1);
    let line = &cart.line_items[0];
    rustok_commerce::services::PlanCheckoutInventoryReservation {
        tenant_id: operation.tenant_id,
        checkout_operation_id: operation.id,
        cart_line_item_id: line.id,
        variant_id: line.variant_id.unwrap(),
        quantity: line.quantity,
    }
}

struct SubstitutedCartTransaction {
    inner: rustok_commerce::CheckoutCartTransaction,
}

#[async_trait]
impl rustok_cart_ports::CartCheckoutTransactionPort for SubstitutedCartTransaction {
    type Transaction = sea_orm::DatabaseTransaction;

    async fn read_checkout_line_in_tx(
        &self,
        txn: &Self::Transaction,
        context: &PortContext,
        request: rustok_cart_ports::CartCheckoutLineBindingRequest,
    ) -> Result<rustok_cart_ports::CartCheckoutLineBinding, PortError> {
        let mut proof = self
            .inner
            .read_checkout_line_in_tx(txn, context, request)
            .await?;
        proof.line.id = Uuid::new_v4();
        Ok(proof)
    }

    async fn settle_failed_checkout_in_tx(
        &self,
        txn: &Self::Transaction,
        context: &PortContext,
        request: rustok_cart_ports::CartCheckoutTransactionRequest,
    ) -> Result<rustok_cart_ports::CartCheckoutSettlement, PortError> {
        let mut proof = self
            .inner
            .settle_failed_checkout_in_tx(txn, context, request)
            .await?;
        proof.checkout.cart_id = Uuid::new_v4();
        Ok(proof)
    }
}

#[tokio::test]
async fn selected_cart_settlement_mismatch_rolls_back_cart_and_admission() {
    let fixture = build_fixture(CartFixture::Guest).await;
    let host = fixture
        .host
        .clone()
        .with_shared_value(rustok_order::in_process_checkout_order_compensation_port(
            fixture.db.clone(),
            support::outbox_event_bus(&fixture.db),
            Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            )),
        ))
        .with_shared_value(
            rustok_payment::in_process_checkout_payment_compensation_port(fixture.db.clone()),
        )
        .with_shared_value::<rustok_commerce::CheckoutCartTransaction>(Arc::new(
            SubstitutedCartTransaction {
                inner: rustok_cart::in_process_cart_checkout_transaction_port(),
            },
        ));
    let (status, body) = compensate_request(fixture.router(&host), &fixture.single).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    let retained = fixture.operation().await;
    assert_eq!(retained.status, "compensation_required");
    assert_eq!(retained.execution_admission, "settling");
    assert_eq!(closed_admission_count(&fixture).await, 0);
    let cart = rustok_cart::entities::cart::Entity::find_by_id(fixture.operation.cart_id)
        .one(&fixture.db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cart.status, "checking_out");
    let restored = host.with_shared_value::<rustok_commerce::CheckoutCartTransaction>(
        rustok_cart::in_process_cart_checkout_transaction_port(),
    );
    let (status, body) = compensate_request(fixture.router(&restored), &fixture.single).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "compensated");
    assert_eq!(closed_admission_count(&fixture).await, 1);
    let withheld = restored.with_shared_value(None::<rustok_commerce::CheckoutCartTransaction>);
    let (status, body) = compensate_request(fixture.router(&withheld), &fixture.single).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "compensated");
}

#[tokio::test]
async fn sqlite_inventory_planning_replays_only_under_a_live_execution_lease() {
    use rustok_commerce::services::{
        CheckoutInventoryReservationError, CheckoutInventoryReservationJournal,
    };

    let fixture = build_fixture(CartFixture::GuestWithStock(
        stock::StockPhase::BeforePlanning,
    ))
    .await;
    assert_eq!(fixture.db.get_database_backend(), DatabaseBackend::Sqlite);
    let plan = stock_plan_input(&fixture).await;
    let journal = CheckoutInventoryReservationJournal::new(fixture.db.clone())
        .with_cart_transaction_port(Some(
            rustok_cart::in_process_cart_checkout_transaction_port(),
        ));
    let unbound = CheckoutInventoryReservationJournal::new(fixture.db.clone());
    assert!(matches!(
        unbound.plan(STOCK_EXECUTOR_LEASE, plan.clone()).await,
        Err(CheckoutInventoryReservationError::CartOwner { retryable: true })
    ));
    assert!(
        unbound
            .list_by_operation(fixture.operation.tenant_id, fixture.operation.id)
            .await
            .unwrap()
            .is_empty()
    );
    let substituted = CheckoutInventoryReservationJournal::new(fixture.db.clone())
        .with_cart_transaction_port(Some(Arc::new(SubstitutedCartTransaction {
            inner: rustok_cart::in_process_cart_checkout_transaction_port(),
        })));
    assert!(matches!(
        substituted.plan(STOCK_EXECUTOR_LEASE, plan.clone()).await,
        Err(CheckoutInventoryReservationError::Conflict(_))
    ));
    assert!(
        substituted
            .list_by_operation(fixture.operation.tenant_id, fixture.operation.id)
            .await
            .unwrap()
            .is_empty()
    );
    let first = journal
        .plan(STOCK_EXECUTOR_LEASE, plan.clone())
        .await
        .unwrap();
    let replay = journal
        .plan(STOCK_EXECUTOR_LEASE, plan.clone())
        .await
        .unwrap();
    assert_eq!(first, replay);
    assert_eq!(
        unbound
            .plan(STOCK_EXECUTOR_LEASE, plan.clone())
            .await
            .unwrap(),
        first
    );
    assert_eq!(fixture.operation().await, fixture.operation);
    assert!(matches!(
        journal.plan("another-worker", plan.clone()).await,
        Err(CheckoutInventoryReservationError::Conflict(_))
    ));
    checkout_operation::ActiveModel {
        id: Set(fixture.operation.id),
        lease_expires_at: Set(Some(
            chrono::Utc::now().fixed_offset() - chrono::Duration::seconds(1),
        )),
        ..Default::default()
    }
    .update(&fixture.db)
    .await
    .unwrap();
    assert!(matches!(
        journal.plan(STOCK_EXECUTOR_LEASE, plan).await,
        Err(CheckoutInventoryReservationError::Conflict(_))
    ));
    assert_eq!(
        journal
            .list_by_operation(fixture.operation.tenant_id, fixture.operation.id)
            .await
            .unwrap(),
        vec![first]
    );
}

async fn assert_late_planner_cannot_race_compensation(db: DatabaseConnection) {
    use rustok_commerce::services::{
        CheckoutInventoryReservationError, CheckoutInventoryReservationJournal,
    };
    use sea_orm::TransactionTrait;

    let fixture = build_fixture_on_db(
        db.clone(),
        CartFixture::GuestWithStock(stock::StockPhase::BeforePlanning),
    )
    .await;
    let tenant = fixture.operation.tenant_id;
    let id = fixture.operation.id;
    let plan = stock_plan_input(&fixture).await;
    let journal = CheckoutInventoryReservationJournal::new(db.clone()).with_cart_transaction_port(
        Some(rustok_cart::in_process_cart_checkout_transaction_port()),
    );
    assert!(matches!(
        journal.plan("stale-worker", plan.clone()).await,
        Err(CheckoutInventoryReservationError::Conflict(_))
    ));

    // The competing lease transition holds the checkout row. A planner must
    // block there, not insert based on its previously committed executing view.
    let transition = db.begin().await.unwrap();
    checkout_operation::ActiveModel {
        id: Set(id),
        status: Set("compensation_required".into()),
        execution_admission: Set("settling".into()),
        admission_epoch: Set(1),
        lease_owner: Set(None),
        lease_expires_at: Set(None),
        ..Default::default()
    }
    .update(&transition)
    .await
    .unwrap();
    let pending = journal.plan(STOCK_EXECUTOR_LEASE, plan.clone());
    tokio::pin!(pending);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(250), &mut pending)
            .await
            .is_err(),
        "the planner must wait for the operation row"
    );
    transition.commit().await.unwrap();
    assert!(matches!(
        tokio::time::timeout(std::time::Duration::from_secs(5), pending)
            .await
            .unwrap(),
        Err(CheckoutInventoryReservationError::Conflict(_))
    ));
    assert!(
        journal
            .list_by_operation(tenant, id)
            .await
            .unwrap()
            .is_empty()
    );

    let host = fixture
        .host
        .clone()
        .with_shared_value(
            rustok_payment::in_process_checkout_payment_compensation_port(db.clone()),
        )
        .with_shared_value(rustok_order::in_process_checkout_order_compensation_port(
            db.clone(),
            support::outbox_event_bus(&db),
            Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            )),
        ));
    let (status, body) = compensate_request(fixture.router(&host), &fixture.single).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(fixture.operation().await.status, "compensated");
    assert_eq!(closed_admission_count(&fixture).await, 1);
    assert!(matches!(
        journal.plan(STOCK_EXECUTOR_LEASE, plan).await,
        Err(CheckoutInventoryReservationError::Conflict(_))
    ));
    assert!(
        journal
            .list_by_operation(tenant, id)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        crate::support::native_cart_shipping_runtime(db.clone())
            .cart_service(db)
            .get_cart(tenant, fixture.operation.cart_id)
            .await
            .unwrap()
            .status,
        "active"
    );
}

async fn assert_early_guest_stock_compensation(db: DatabaseConnection, phase: stock::StockPhase) {
    let fixture = build_fixture_on_db(db, CartFixture::GuestWithStock(phase)).await;
    assert!(fixture.operation.order_id.is_none());
    assert!(fixture.operation.payment_collection_id.is_none());
    assert_eq!(fixture.operation.stage, "cart_locked");
    let stock = fixture.stock.as_ref().unwrap();
    stock.assert(&fixture, false).await;
    let events = support::outbox_event_bus(&fixture.db);
    let host = fixture
        .host
        .clone()
        .with_shared_value(
            rustok_payment::in_process_checkout_payment_compensation_port(fixture.db.clone()),
        )
        .with_shared_value(rustok_order::in_process_checkout_order_compensation_port(
            fixture.db.clone(),
            events,
            Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            )),
        ));
    if phase == stock::StockPhase::CommitWithoutCheckpoint {
        // Inventory and Commerce commit separately. Fail the Commerce receipt
        // write once, so the next attempt must accept an exact zero-quantity replay.
        fixture
            .db
            .execute_unprepared(
                "CREATE FUNCTION reject_recovered_inventory_receipt() RETURNS trigger LANGUAGE plpgsql AS $$
                   BEGIN RAISE EXCEPTION 'simulated inventory journal failure'; END;
                 $$;
                 CREATE TRIGGER fail_recovered_inventory_receipt
                 AFTER UPDATE OF status ON checkout_inventory_reservations
                 FOR EACH ROW WHEN (OLD.status = 'planned' AND NEW.status = 'reserved')
                 EXECUTE FUNCTION reject_recovered_inventory_receipt();",
            )
            .await
            .unwrap();
        let (status, body) = compensate_request(fixture.router(&host), &fixture.single).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], "checkout_compensation_pending");
        assert_eq!(fixture.operation().await.status, "compensation_required");
        assert_eq!(closed_admission_count(&fixture).await, 0);
        stock.assert_uncheckpointed_release(&fixture).await;
        fixture
            .db
            .execute_unprepared(
                "DROP TRIGGER fail_recovered_inventory_receipt ON checkout_inventory_reservations",
            )
            .await
            .unwrap();
    }
    if phase == stock::StockPhase::NeverStarted {
        // Inventory's closure is committed before the local checkpoint. Crash at
        // that boundary, then prove both late reserve rejection and safe replay.
        fixture.db.execute_unprepared(
            "CREATE FUNCTION reject_inventory_retirement_checkpoint() RETURNS trigger LANGUAGE plpgsql AS $$
               BEGIN RAISE EXCEPTION 'simulated retirement checkpoint failure'; END;
             $$;
             CREATE TRIGGER fail_inventory_retirement_checkpoint
             AFTER UPDATE OF retired_unallocated_at ON checkout_inventory_reservations
             FOR EACH ROW WHEN (NEW.retired_unallocated_at IS NOT NULL)
             EXECUTE FUNCTION reject_inventory_retirement_checkpoint();"
        ).await.unwrap();
        let (status, body) = compensate_request(fixture.router(&host), &fixture.single).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], "checkout_compensation_pending");
        assert_eq!(fixture.operation().await.status, "compensation_required");
        assert_eq!(closed_admission_count(&fixture).await, 0);
        assert_eq!(
            crate::support::native_cart_shipping_runtime(fixture.db.clone())
                .cart_service(fixture.db.clone())
                .get_cart(fixture.operation.tenant_id, fixture.operation.cart_id)
                .await
                .unwrap()
                .status,
            "checking_out"
        );
        stock.assert(&fixture, false).await;
        stock.assert_late_reserve_refused(&fixture).await;
        fixture.db.execute_unprepared(
            "DROP TRIGGER fail_inventory_retirement_checkpoint ON checkout_inventory_reservations",
        ).await.unwrap();
    }
    let (status, body) = compensate_request(fixture.router(&host), &fixture.single).await;
    let operation = fixture.operation().await;
    if phase == stock::StockPhase::CommitWithoutCheckpoint {
        assert_eq!(
            status,
            StatusCode::OK,
            "{body}: {:?}",
            operation.last_error_message
        );
        assert_eq!(operation.status, "compensated");
        assert_eq!(closed_admission_count(&fixture).await, 1);
        stock.assert(&fixture, true).await;
        let (replay, body) = compensate_request(fixture.router(&host), &fixture.single).await;
        assert_eq!(replay, StatusCode::OK, "{body}");
        assert_eq!(fixture.operation().await, operation);
        stock.assert(&fixture, true).await;
    } else if phase == stock::StockPhase::NeverStarted {
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(operation.status, "compensated");
        assert_eq!(closed_admission_count(&fixture).await, 1);
        stock.assert_retired_without_allocation(&fixture).await;
        stock.assert_late_reserve_refused(&fixture).await;
        let (replay, body) = compensate_request(fixture.router(&host), &fixture.single).await;
        assert_eq!(replay, StatusCode::OK, "{body}");
        assert_eq!(fixture.operation().await, operation);
        assert_eq!(closed_admission_count(&fixture).await, 1);
        stock.assert_retired_without_allocation(&fixture).await;
    } else {
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], "checkout_reconciliation_required");
        assert_eq!(operation.status, "reconciliation_required");
        assert_eq!(closed_admission_count(&fixture).await, 0);
        stock.assert(&fixture, false).await;
    }
    assert_eq!(
        crate::support::native_cart_shipping_runtime(fixture.db.clone())
            .cart_service(fixture.db.clone())
            .get_cart(fixture.operation.tenant_id, fixture.operation.cart_id)
            .await
            .unwrap()
            .status,
        if matches!(
            phase,
            stock::StockPhase::CommitWithoutCheckpoint | stock::StockPhase::NeverStarted
        ) {
            "active"
        } else {
            "checking_out"
        }
    );
}

async fn closed_admission_count(fixture: &CompensationFixture) -> usize {
    use rustok_events::{
        CHECKOUT_OPERATION_ADMISSION_CHANGED_EVENT_TYPE, CheckoutOperationEvent,
        ContractEventEnvelope, ContractEventPayload,
    };

    rustok_outbox::SysEvents::find()
        .all(&fixture.db)
        .await
        .unwrap()
        .into_iter()
        .filter(|event| {
            event.tenant_id == Some(fixture.operation.tenant_id)
                && event.event_type == CHECKOUT_OPERATION_ADMISSION_CHANGED_EVENT_TYPE
        })
        .filter(|row| {
            let envelope = serde_json::from_value::<ContractEventEnvelope>(row.payload.clone())
                .expect("checkout admission event should have a typed payload");
            matches!(
                envelope.into_payload().expect("stored admission event must validate"),
                ContractEventPayload::CheckoutOperation(CheckoutOperationEvent::AdmissionChanged {
                    operation_id,
                    ref admission,
                    ..
                }) if operation_id == fixture.operation.id && admission == "closed"
            )
        })
        .count()
}

async fn assert_guest_token_still_required(fixture: &CompensationFixture) {
    let Some(token) = &fixture.guest_token else {
        return;
    };
    let cart_id = fixture.operation.cart_id;
    let port = crate::support::native_cart_shipping_runtime(fixture.db.clone())
        .checkout_port(fixture.db.clone());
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

async fn assert_interrupted_compensation(fixture: CompensationFixture) {
    use rustok_cart::entities::cart;
    use rustok_payment::{
        InProcessCheckoutPaymentCompensationPort, PaymentProviderOperationJournal,
    };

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
    if let Some(stock) = &fixture.stock {
        stock.assert(&fixture, false).await;
    }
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
            Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            )),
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
    assert_eq!(closed_admission_count(&fixture).await, 0);
    let attempts_before_success = if fixture.guest_token.is_some() {
        let failure_trigger = match fixture.db.get_database_backend() {
            DatabaseBackend::Postgres => {
                "CREATE FUNCTION reject_guest_cart_settlement() RETURNS trigger LANGUAGE plpgsql AS $$
                     BEGIN RAISE EXCEPTION 'simulated Cart settlement failure'; END;
                 $$;
                 CREATE TRIGGER fail_guest_cart_settlement AFTER UPDATE OF status ON carts
                 FOR EACH ROW WHEN (OLD.status = 'checking_out' AND NEW.status = 'active')
                 EXECUTE FUNCTION reject_guest_cart_settlement();"
            }
            DatabaseBackend::Sqlite => {
                "CREATE TRIGGER fail_guest_cart_settlement AFTER UPDATE OF status ON carts
                 WHEN OLD.status = 'checking_out' AND NEW.status = 'active'
                 BEGIN SELECT RAISE(ABORT, 'simulated Cart settlement failure'); END;"
            }
            backend => panic!("unexpected test backend {backend:?}"),
        };
        fixture
            .db
            .execute_unprepared(failure_trigger)
            .await
            .unwrap();
        let (status, body) =
            compensate_request(fixture.router(&recovered_host), &fixture.single).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], "checkout_compensation_pending");
        let retained = fixture.operation().await;
        assert_eq!(retained.status, "compensation_required");
        assert_eq!(
            retained.last_error_message.as_deref(),
            Some(
                "checkout compensation boundary `release_cart` failed with `cart.checkout_compensation_storage` (retryable=true): Checkout cart settlement was not accepted"
            )
        );
        assert!(
            !body
                .to_string()
                .contains("simulated Cart settlement failure")
        );
        assert_eq!(
            OrderService::new(fixture.db.clone(), events.clone())
                .with_native_runtime(Some(rustok_order::OrderServiceRuntime::new(
                    None,
                    Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy())
                )))
                .get_order(tenant, order_id)
                .await
                .unwrap()
                .status,
            "cancelled"
        );
        assert!(retained.completed_at.is_none());
        assert_eq!(retained.execution_admission, "settling");
        assert_eq!(retained.admission_epoch, claimed.admission_epoch);
        assert_eq!(read_cart().await.status, "checking_out");
        assert_eq!(closed_admission_count(&fixture).await, 0);
        if let Some(stock) = &fixture.stock {
            stock.assert(&fixture, true).await;
        }
        // Payment was already committed, whereas Cart and Commerce settlement
        // rolled back together. The sweep can now finish the same operation.
        assert_eq!(provider.0.lock().unwrap().len(), 1);
        let drop_trigger = if fixture.db.get_database_backend() == DatabaseBackend::Postgres {
            "DROP TRIGGER fail_guest_cart_settlement ON carts"
        } else {
            "DROP TRIGGER fail_guest_cart_settlement"
        };
        fixture.db.execute_unprepared(drop_trigger).await.unwrap();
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
    assert_eq!(completed.execution_admission, "closed");
    assert_eq!(completed.admission_epoch, claimed.admission_epoch + 1);
    assert_eq!(closed_admission_count(&fixture).await, 1);

    let orders = OrderService::new(fixture.db.clone(), events).with_native_runtime(Some(
        rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        ),
    ));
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
    assert_eq!(closed_admission_count(&fixture).await, 1);
    if let Some(stock) = &fixture.stock {
        stock.assert(&fixture, true).await;
    }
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
