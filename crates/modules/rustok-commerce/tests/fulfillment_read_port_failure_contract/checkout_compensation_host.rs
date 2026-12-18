use rustok_commerce::entities::checkout_operation;
use rustok_order::{
    CheckoutOrderCompensationPort, CheckoutOrderCompensationRequest,
    CheckoutOrderCompensationSnapshot, OrderCheckoutIdentityJournal, RecordOrderCheckoutIdentity,
};
use rustok_payment::{PaymentService, dto::CreatePaymentCollectionInput};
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

#[tokio::test]
async fn mounted_checkout_compensation_rejects_missing_order_before_payment_and_never_falls_back() {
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
    let get_operation = || checkout_operation::Entity::find_by_id(id).one(&db);

    let host = host_runtime(&db, Arc::new(ScriptedFulfillmentReadPort::recording()))
        .with_shared_value(events.clone())
        .with_shared_value(rustok_inventory::InventoryCheckoutRuntime::in_process(
            db.clone(),
            events,
        ));
    let router = |host: &HostRuntimeContext| {
        let mut auth = auth_context(tenant, actor);
        auth.permissions.push(Permission::ORDERS_MANAGE);
        rustok_commerce::controllers::axum_router(host)
            .unwrap()
            .layer(Extension(AuthContextExtension(auth)))
            .layer(Extension(TenantContextExtension(tenant_context(tenant))))
    };
    let single = format!("/admin/checkout-operations/{id}/compensate");
    let sweep = "/admin/checkout-operations/compensation-sweep";
    for endpoint in [&single[..], sweep] {
        let (status, body) = compensate_request(router(&host), endpoint).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
        assert_eq!(
            body["code"], "checkout_order_compensation_unavailable",
            "{body}"
        );
    }
    assert_eq!(get_operation().await.unwrap(), Some(operation));
    assert_eq!(
        payments
            .get_collection(tenant, collection.id)
            .await
            .unwrap()
            .status,
        "pending"
    );

    let selected = Arc::new(RejectSelectedOrder::default());
    let host = host.with_shared_value::<Arc<dyn CheckoutOrderCompensationPort>>(selected.clone());
    let (status, body) = compensate_request(router(&host), &single).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "checkout_compensation_pending", "{body}");
    let (status, body) = compensate_request(router(&host), sweep).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["retryable"], 1, "{body}");
    assert_eq!(
        order_owner
            .get_order(tenant, order.id)
            .await
            .unwrap()
            .status,
        "pending"
    );
    assert_eq!(
        get_operation().await.unwrap().unwrap().status,
        "compensation_required"
    );
    let calls = selected.0.lock().unwrap();
    assert_eq!(calls.len(), 2);
    for (context, request) in &*calls {
        assert_eq!(context.tenant_id, tenant.to_string());
        assert_eq!(context.actor.id, actor.to_string());
        assert_eq!(
            context.causation_id.as_deref(),
            Some(id.to_string().as_str())
        );
        assert_eq!(request.checkout_operation_id, id);
        assert_eq!(request.cart_id, cart);
        assert_eq!(request.expected_order_id, Some(order.id));
    }
}
