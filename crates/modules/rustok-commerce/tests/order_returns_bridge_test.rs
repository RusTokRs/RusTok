use rust_decimal::Decimal;
use rustok_order::dto::{
    CreateOrderInput, CreateOrderLineItemInput, CreateOrderReturnInput, ListOrderReturnsInput,
    OrderLineFulfillmentRequirement,
};
use rustok_order::services::OrderService;
use rustok_test_utils::mock_non_durable_event_bus;
use sea_orm::Database;
use uuid::Uuid;

mod support;

// These fixtures compose the same selected owner ports as mounted REST and
// GraphQL. No alternate native Commerce post-order service.
fn return_decision_service(
    db: &sea_orm::DatabaseConnection,
    fulfillment: std::sync::Arc<dyn rustok_fulfillment_ports::FulfillmentReadPort>,
) -> rustok_commerce::ReturnDecisionOwnerOrchestrationService {
    let events = mock_non_durable_event_bus();
    rustok_commerce::ReturnDecisionOwnerOrchestrationService::new(
        rustok_order::in_process_order_post_order_command_port(db.clone(), events.clone()),
        rustok_payment_ports::PaymentAdminReadRuntime::new(
            rustok_payment::in_process_payment_admin_read_port(db.clone()),
        )
        .read_port(),
        rustok_payment_ports::PaymentAdminRefundCommandRuntime::new(
            rustok_payment::in_process_payment_admin_refund_command_port(
                db.clone(),
                rustok_payment::providers::PaymentProviderRegistry::with_manual_provider(),
            ),
        )
        .command_port(),
        fulfillment,
    )
    .with_order_read_port(rustok_order::in_process_order_read_port(db.clone(), events))
}

fn selected_return_decision_service(
    db: &sea_orm::DatabaseConnection,
) -> rustok_commerce::ReturnDecisionOwnerOrchestrationService {
    return_decision_service(
        db,
        rustok_fulfillment::in_process_fulfillment_read_port(db.clone()),
    )
}

fn selected_change_service(
    db: &sea_orm::DatabaseConnection,
) -> rustok_commerce::OrderChangeOrchestrationService {
    let events = mock_non_durable_event_bus();
    rustok_commerce::OrderChangeOrchestrationService::from_order_ports(
        rustok_order::in_process_order_read_port(db.clone(), events.clone()),
        rustok_order::in_process_order_post_order_command_port(db.clone(), events),
        rustok_payment_ports::PaymentAdminReadRuntime::new(
            rustok_payment::in_process_payment_admin_read_port(db.clone()),
        )
        .read_port(),
        rustok_payment_ports::PaymentAdminRefundCommandRuntime::new(
            rustok_payment::in_process_payment_admin_refund_command_port(
                db.clone(),
                rustok_payment::providers::PaymentProviderRegistry::with_manual_provider(),
            ),
        )
        .command_port(),
    )
}

fn command_context(tenant_id: Uuid, actor_id: Uuid, key: &str) -> rustok_api::PortContext {
    rustok_api::PortContext::new(
        tenant_id.to_string(),
        rustok_api::PortActor::user(actor_id.to_string()),
        "en",
        key,
    )
    .with_deadline(std::time::Duration::from_secs(5))
    .with_idempotency_key(key)
}

#[tokio::test]
async fn commerce_test_schema_supports_order_returns_filters() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    support::ensure_commerce_schema(&db).await;

    let tenant_id = Uuid::new_v4();
    rustok_test_host::insert_project(
        &db,
        tenant_id,
        "Order fixture",
        &format!("order-{tenant_id}"),
        "en",
        None,
    )
    .await
    .unwrap();
    let actor_id = Uuid::new_v4();
    let service = OrderService::new(db.clone(), mock_non_durable_event_bus()).with_native_runtime(
        Some(rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )),
    );

    let order = service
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
                    sku: Some("RET-SKU-1".to_string()),
                    title: "Return Candidate".to_string(),
                    quantity: 1,
                    unit_price: Decimal::new(2500, 2),
                    metadata: serde_json::json!({"slot":1}),
                }],
                adjustments: Vec::new(),
                tax_lines: Vec::new(),
                metadata: serde_json::json!({"source":"commerce-order-returns-bridge-test"}),
            },
        )
        .await
        .unwrap();

    let created = service
        .create_return(
            tenant_id,
            actor_id,
            order.id,
            "commerce-order-returns-bridge-test",
            CreateOrderReturnInput {
                reason: Some("damaged".to_string()),
                note: None,
                items: Vec::new(),
                metadata: serde_json::json!({"source":"commerce-order-returns-bridge-test"}),
            },
        )
        .await
        .unwrap();

    let (filtered, filtered_total) = service
        .list_returns(
            tenant_id,
            ListOrderReturnsInput {
                page: 1,
                per_page: 20,
                order_id: Some(order.id),
                status: Some("pending".to_string()),
            },
        )
        .await
        .unwrap();

    assert_eq!(filtered_total, 1);
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].id, created.id);
    assert_eq!(filtered[0].order_id, order.id);
    assert_eq!(filtered[0].status, "pending");
    assert_eq!(filtered[0].reason.as_deref(), Some("damaged"));
}

#[tokio::test]
async fn commerce_order_returns_listing_ignores_blank_status_filter() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    support::ensure_commerce_schema(&db).await;

    let tenant_id = Uuid::new_v4();
    rustok_test_host::insert_project(
        &db,
        tenant_id,
        "Order fixture",
        &format!("order-{tenant_id}"),
        "en",
        None,
    )
    .await
    .unwrap();
    let actor_id = Uuid::new_v4();
    let service = OrderService::new(db.clone(), mock_non_durable_event_bus()).with_native_runtime(
        Some(rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )),
    );

    let order = service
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
                    sku: Some("RET-SKU-2".to_string()),
                    title: "Return Candidate 2".to_string(),
                    quantity: 1,
                    unit_price: Decimal::new(1500, 2),
                    metadata: serde_json::json!({"slot":2}),
                }],
                adjustments: Vec::new(),
                tax_lines: Vec::new(),
                metadata: serde_json::json!({"source":"commerce-order-returns-blank-filter-test"}),
            },
        )
        .await
        .unwrap();

    let created = service
        .create_return(
            tenant_id,
            actor_id,
            order.id,
            "commerce-order-returns-blank-filter-test",
            CreateOrderReturnInput {
                reason: Some("wrong-size".to_string()),
                note: None,
                items: Vec::new(),
                metadata: serde_json::json!({"source":"commerce-order-returns-blank-filter-test"}),
            },
        )
        .await
        .unwrap();

    let (rows, total) = service
        .list_returns(
            tenant_id,
            ListOrderReturnsInput {
                page: 1,
                per_page: 20,
                order_id: Some(order.id),
                status: Some("   ".to_string()),
            },
        )
        .await
        .unwrap();

    assert_eq!(total, 1);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, created.id);
}

#[tokio::test]
async fn commerce_post_order_decision_creates_return_bound_refund() {
    use rustok_commerce::{
        CreateReturnDecisionInput, ReturnDecisionInput, ReturnRefundDecisionInput,
    };
    use rustok_payment::dto::{
        AuthorizePaymentInput, CapturePaymentInput, CreatePaymentCollectionInput,
    };
    use rustok_payment::services::PaymentService;

    let db = Database::connect("sqlite::memory:").await.unwrap();
    support::ensure_commerce_schema(&db).await;

    let tenant_id = Uuid::new_v4();
    rustok_test_host::insert_project(
        &db,
        tenant_id,
        "Order fixture",
        &format!("order-{tenant_id}"),
        "en",
        None,
    )
    .await
    .unwrap();
    let actor_id = Uuid::new_v4();
    let order_service = OrderService::new(db.clone(), mock_non_durable_event_bus())
        .with_native_runtime(Some(rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )));
    let payment_service = PaymentService::new(db.clone());

    let order = order_service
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
                    sku: Some("RET-REFUND-1".to_string()),
                    title: "Refundable Return Candidate".to_string(),
                    quantity: 1,
                    unit_price: Decimal::new(4200, 2),
                    metadata: serde_json::json!({"slot":3}),
                }],
                adjustments: Vec::new(),
                tax_lines: Vec::new(),
                metadata: serde_json::json!({"source":"commerce-return-refund-decision-test"}),
            },
        )
        .await
        .unwrap();

    let collection = payment_service
        .create_collection(
            tenant_id,
            CreatePaymentCollectionInput {
                cart_id: None,
                order_id: Some(order.id),
                customer_id: order.customer_id,
                currency_code: "usd".to_string(),
                amount: order.total_amount,
                metadata: serde_json::json!({"source":"commerce-return-refund-decision-test"}),
            },
        )
        .await
        .unwrap();
    payment_service
        .authorize_collection(
            tenant_id,
            collection.id,
            AuthorizePaymentInput {
                provider_id: Some("manual".to_string()),
                provider_payment_id: Some("ret-refund-payment".to_string()),
                amount: Some(order.total_amount),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap();
    payment_service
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

    let input = CreateReturnDecisionInput {
        return_request: CreateOrderReturnInput {
            reason: Some("damaged".to_string()),
            note: Some("refund the returned item".to_string()),
            items: Vec::new(),
            metadata: serde_json::json!({"source":"commerce-return-refund-decision-test"}),
        },
        decision: ReturnDecisionInput {
            action: "refund".to_string(),
            refund: Some(ReturnRefundDecisionInput {
                payment_collection_id: Some(collection.id),
                amount: Some(Decimal::new(4200, 2)),
                reason: Some("damaged".to_string()),
                metadata: serde_json::json!({"operator":"returns-desk"}),
            }),
            exchange: None,
            claim: None,
            metadata: serde_json::json!({"flow":"refund"}),
        },
    };
    let service = return_decision_service(
        &db,
        rustok_commerce::graphql_runtime::CommerceFulfillmentLifecycleReadRuntime::unavailable()
            .fulfillment_read_port(),
    );
    let denied = service
        .create_return_decision(
            command_context(tenant_id, actor_id, "commerce-return-refund-decision-test"),
            tenant_id,
            order.id,
            input.clone(),
        )
        .await
        .unwrap_err();
    assert!(matches!(
        denied,
        rustok_commerce::ReturnDecisionOwnerOrchestrationError::PostOrder(
            rustok_commerce::PostOrderOrchestrationError::OwnerPort {
                owner: "fulfillment",
                ..
            }
        )
    ));
    let (_, total) = order_service
        .list_returns(
            tenant_id,
            rustok_order::dto::ListOrderReturnsInput {
                page: 1,
                per_page: 20,
                status: None,
                order_id: Some(order.id),
            },
        )
        .await
        .unwrap();
    assert_eq!(total, 0);

    let decision = selected_return_decision_service(&db)
        .create_return_decision(
            command_context(tenant_id, actor_id, "commerce-return-refund-decision-test"),
            tenant_id,
            order.id,
            input,
        )
        .await
        .unwrap();

    assert_eq!(decision.action, "refund");
    assert_eq!(decision.order_return.order_id, order.id);
    assert_eq!(decision.order_return.status, "completed");
    assert_eq!(
        decision.order_return.resolution_type.as_deref(),
        Some("refund")
    );
    let refund = decision.refund.expect("refund should be created");
    assert_eq!(refund.payment_collection_id, collection.id);
    assert_eq!(decision.order_return.refund_id, Some(refund.id));
    assert_eq!(refund.amount, Decimal::new(4200, 2));
    assert_eq!(
        refund.metadata["order_return_id"],
        serde_json::json!(decision.order_return.id.to_string())
    );
    assert!(decision.order_change.is_none());
}

#[tokio::test]
async fn commerce_post_order_decision_creates_return_bound_exchange_change() {
    use rustok_commerce::{
        CreateReturnDecisionInput, ReturnDecisionInput, ReturnExchangeDecisionInput,
    };

    let db = Database::connect("sqlite::memory:").await.unwrap();
    support::ensure_commerce_schema(&db).await;

    let tenant_id = Uuid::new_v4();
    rustok_test_host::insert_project(
        &db,
        tenant_id,
        "Order fixture",
        &format!("order-{tenant_id}"),
        "en",
        None,
    )
    .await
    .unwrap();
    let actor_id = Uuid::new_v4();
    let order_service = OrderService::new(db.clone(), mock_non_durable_event_bus())
        .with_native_runtime(Some(rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )));

    let order = order_service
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
                    sku: Some("RET-EXCHANGE-1".to_string()),
                    title: "Exchange Return Candidate".to_string(),
                    quantity: 1,
                    unit_price: Decimal::new(3300, 2),
                    metadata: serde_json::json!({"slot":4}),
                }],
                adjustments: Vec::new(),
                tax_lines: Vec::new(),
                metadata: serde_json::json!({"source":"commerce-return-exchange-decision-test"}),
            },
        )
        .await
        .unwrap();

    let decision = selected_return_decision_service(&db)
        .create_return_decision(
            command_context(tenant_id, actor_id, "commerce-return-exchange-decision-test"),
            tenant_id,
            order.id,
            CreateReturnDecisionInput {
                return_request: CreateOrderReturnInput {
                    reason: Some("wrong-size".to_string()),
                    note: None,
                    items: Vec::new(),
                    metadata: serde_json::json!({"source":"commerce-return-exchange-decision-test"}),
                },
                decision: ReturnDecisionInput {
                    action: "exchange".to_string(),
                    refund: None,
                    exchange: Some(ReturnExchangeDecisionInput {
                        description: Some("Exchange for another size".to_string()),
                        preview: serde_json::json!({"remove":["old-line"],"add":["new-line"]}),
                        metadata: serde_json::json!({"operator":"returns-desk"}),
                    }),
                    claim: None,
                    metadata: serde_json::json!({"flow":"exchange"}),
                },
            },
        )
        .await
        .unwrap();

    assert_eq!(decision.action, "exchange");
    assert_eq!(decision.order_return.status, "completed");
    assert_eq!(
        decision.order_return.resolution_type.as_deref(),
        Some("exchange")
    );
    assert!(decision.refund.is_none());
    let change = decision
        .order_change
        .expect("exchange change should be created");
    assert_eq!(change.order_id, order.id);
    assert_eq!(change.change_type, "exchange");
    assert_eq!(decision.order_return.order_change_id, Some(change.id));
    assert_eq!(
        change.metadata["order_return_id"],
        serde_json::json!(decision.order_return.id.to_string())
    );
    assert_eq!(
        change.preview["order_return_id"],
        serde_json::json!(decision.order_return.id.to_string())
    );
    assert_eq!(
        change.preview["return_decision_action"],
        serde_json::json!("exchange")
    );
    assert_eq!(
        change.metadata["return_decision_source"],
        serde_json::json!("rustok-commerce")
    );
}

#[tokio::test]
async fn commerce_post_order_decision_creates_return_bound_claim_change() {
    use rustok_commerce::{
        CreateReturnDecisionInput, ReturnClaimDecisionInput, ReturnDecisionInput,
    };

    let db = Database::connect("sqlite::memory:").await.unwrap();
    support::ensure_commerce_schema(&db).await;

    let tenant_id = Uuid::new_v4();
    rustok_test_host::insert_project(
        &db,
        tenant_id,
        "Order fixture",
        &format!("order-{tenant_id}"),
        "en",
        None,
    )
    .await
    .unwrap();
    let actor_id = Uuid::new_v4();
    let order_service = OrderService::new(db.clone(), mock_non_durable_event_bus())
        .with_native_runtime(Some(rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )));

    let order = order_service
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
                    sku: Some("RET-CLAIM-1".to_string()),
                    title: "Claim Return Candidate".to_string(),
                    quantity: 1,
                    unit_price: Decimal::new(2700, 2),
                    metadata: serde_json::json!({"slot":5}),
                }],
                adjustments: Vec::new(),
                tax_lines: Vec::new(),
                metadata: serde_json::json!({"source":"commerce-return-claim-decision-test"}),
            },
        )
        .await
        .unwrap();

    let decision = selected_return_decision_service(&db)
        .create_return_decision(
            command_context(tenant_id, actor_id, "commerce-return-claim-decision-test"),
            tenant_id,
            order.id,
            CreateReturnDecisionInput {
                return_request: CreateOrderReturnInput {
                    reason: Some("damaged".to_string()),
                    note: Some("claim for damaged inbound item".to_string()),
                    items: Vec::new(),
                    metadata: serde_json::json!({"source":"commerce-return-claim-decision-test"}),
                },
                decision: ReturnDecisionInput {
                    action: "claim".to_string(),
                    refund: None,
                    exchange: None,
                    claim: Some(ReturnClaimDecisionInput {
                        description: Some("Operator claim review".to_string()),
                        preview: serde_json::json!({"claim_type":"damaged_item","resolution":"review"}),
                        metadata: serde_json::json!({"operator":"claims-desk"}),
                    }),
                    metadata: serde_json::json!({"flow":"claim"}),
                },
            },
        )
        .await
        .unwrap();

    assert_eq!(decision.action, "claim");
    assert_eq!(decision.order_return.status, "completed");
    assert_eq!(
        decision.order_return.resolution_type.as_deref(),
        Some("claim")
    );
    assert!(decision.refund.is_none());
    let change = decision
        .order_change
        .expect("claim change should be created");
    assert_eq!(change.order_id, order.id);
    assert_eq!(change.change_type, "claim");
    assert_eq!(decision.order_return.order_change_id, Some(change.id));
    assert_eq!(
        change.metadata["order_return_id"],
        serde_json::json!(decision.order_return.id.to_string())
    );
    assert_eq!(
        change.preview["order_return_id"],
        serde_json::json!(decision.order_return.id.to_string())
    );
}

#[derive(Default)]
struct RefusingExchangeRefund(std::sync::Mutex<Vec<String>>);

#[async_trait::async_trait]
impl rustok_payment::PaymentAdminRefundCommandPort for RefusingExchangeRefund {
    async fn create_refund(
        &self,
        context: rustok_api::PortContext,
        request: rustok_payment::CreateAdminRefundRequest,
    ) -> Result<rustok_payment::RefundResponse, rustok_api::PortError> {
        assert_eq!(
            context.idempotency_key.as_deref(),
            Some(request.creation_key.as_str())
        );
        self.0.lock().unwrap().push(request.creation_key);
        Err(rustok_api::PortError::unavailable(
            "payment.fixture_refused",
            "fixture refused",
        ))
    }

    async fn complete_refund(
        &self,
        _: rustok_api::PortContext,
        _: rustok_payment::CompleteAdminRefundRequest,
    ) -> Result<rustok_payment::RefundResponse, rustok_api::PortError> {
        panic!("applying an exchange should not complete a refund")
    }

    async fn cancel_refund(
        &self,
        _: rustok_api::PortContext,
        _: rustok_payment::CancelAdminRefundRequest,
    ) -> Result<rustok_payment::RefundResponse, rustok_api::PortError> {
        panic!("applying an exchange should not cancel a refund")
    }
}

#[tokio::test]
async fn commerce_apply_exchange_order_change_with_explicit_refund() {
    use rustok_commerce::{
        CreateReturnDecisionInput, ExchangeDifferenceRefundInput, ReturnDecisionInput,
        ReturnExchangeDecisionInput,
    };
    use rustok_payment::dto::{
        AuthorizePaymentInput, CapturePaymentInput, CreatePaymentCollectionInput,
    };
    use rustok_payment::services::PaymentService;

    let db = Database::connect("sqlite::memory:").await.unwrap();
    support::ensure_commerce_schema(&db).await;

    let tenant_id = Uuid::new_v4();
    rustok_test_host::insert_project(
        &db,
        tenant_id,
        "Order fixture",
        &format!("order-{tenant_id}"),
        "en",
        None,
    )
    .await
    .unwrap();
    let actor_id = Uuid::new_v4();
    let order_service = OrderService::new(db.clone(), mock_non_durable_event_bus())
        .with_native_runtime(Some(rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )));
    let payment_service = PaymentService::new(db.clone());

    let order = order_service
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
                    sku: Some("RET-EXCHANGE-2".to_string()),
                    title: "Exchange Return Candidate 2".to_string(),
                    quantity: 1,
                    unit_price: Decimal::new(3300, 2),
                    metadata: serde_json::json!({"slot":4}),
                }],
                adjustments: Vec::new(),
                tax_lines: Vec::new(),
                metadata: serde_json::json!({"source":"commerce-apply-exchange-test"}),
            },
        )
        .await
        .unwrap();

    let collection = payment_service
        .create_collection(
            tenant_id,
            CreatePaymentCollectionInput {
                cart_id: None,
                order_id: Some(order.id),
                customer_id: order.customer_id,
                currency_code: "usd".to_string(),
                amount: order.total_amount,
                metadata: serde_json::json!({"source":"commerce-apply-exchange-test"}),
            },
        )
        .await
        .unwrap();

    payment_service
        .authorize_collection(
            tenant_id,
            collection.id,
            AuthorizePaymentInput {
                provider_id: Some("manual".to_string()),
                provider_payment_id: Some("exchange-refund-payment".to_string()),
                amount: Some(order.total_amount),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap();

    payment_service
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

    let orchestration = selected_return_decision_service(&db);
    let decision = orchestration
        .create_return_decision(
            command_context(tenant_id, actor_id, "commerce-apply-exchange-decision-test"),
            tenant_id,
            order.id,
            CreateReturnDecisionInput {
                return_request: CreateOrderReturnInput {
                    reason: Some("wrong-size".to_string()),
                    note: None,
                    items: Vec::new(),
                    metadata: serde_json::json!({"source":"commerce-apply-exchange-test"}),
                },
                decision: ReturnDecisionInput {
                    action: "exchange".to_string(),
                    refund: None,
                    exchange: Some(ReturnExchangeDecisionInput {
                        description: Some("Exchange for another size".to_string()),
                        preview: serde_json::json!({"remove":["old-line"],"add":["new-line"]}),
                        metadata: serde_json::json!({"operator":"returns-desk"}),
                    }),
                    claim: None,
                    metadata: serde_json::json!({"flow":"exchange"}),
                },
            },
        )
        .await
        .unwrap();

    let change = decision.order_change.expect("change created");

    use rustok_api::{PortActor, PortContext, PortErrorKind};
    use sha2::{Digest, Sha256};
    let order_context = PortContext::new(
        tenant_id.to_string(),
        PortActor::user(actor_id.to_string()),
        "en",
        "exchange-owner-test",
    )
    .with_deadline(std::time::Duration::from_secs(5));
    let owner_key = hex::encode(Sha256::digest(
        format!(
            "order-post-order/v1/commerce-apply-exchange-test:apply_order_change:{}",
            change.id
        )
        .as_bytes(),
    ));
    let command_context = order_context.clone().with_idempotency_key(owner_key);
    let selected = selected_change_service(&db);
    let difference = ExchangeDifferenceRefundInput {
        amount: Decimal::new(1000, 2),
        reason: Some("Exchange size price diff".to_string()),
        metadata: serde_json::json!({}),
    };
    let metadata = serde_json::json!({"operator":"returns-desk"});
    let denied = selected
        .apply_order_change_with_owner_ports(
            tenant_id,
            change.id,
            order_context.clone(),
            command_context.clone(),
            false,
            Some(difference.clone()),
            metadata.clone(),
        )
        .await
        .unwrap_err();
    assert!(matches!(
        denied,
        rustok_commerce::OrderChangeOrchestrationError::Payment(error)
        if error.kind == PortErrorKind::Forbidden
    ));
    assert_eq!(
        order_service
            .get_order_change(tenant_id, change.id)
            .await
            .unwrap()
            .status,
        "pending"
    );
    assert!(
        payment_service
            .get_collection(tenant_id, collection.id)
            .await
            .unwrap()
            .refunds
            .is_empty()
    );

    let inferred_denied = selected
        .apply_order_change_with_owner_ports(
            tenant_id,
            change.id,
            order_context.clone(),
            command_context.clone(),
            false,
            None,
            serde_json::json!({"difference_refund_amount": "10.00"}),
        )
        .await
        .unwrap_err();
    assert!(matches!(
        inferred_denied,
        rustok_commerce::OrderChangeOrchestrationError::Payment(error)
        if error.kind == PortErrorKind::Forbidden
    ));
    assert_eq!(
        order_service
            .get_order_change(tenant_id, change.id)
            .await
            .unwrap()
            .status,
        "pending"
    );

    let result = selected
        .apply_order_change_with_owner_ports(
            tenant_id,
            change.id,
            order_context.clone(),
            command_context.clone(),
            true,
            Some(difference.clone()),
            metadata.clone(),
        )
        .await
        .unwrap();

    assert_eq!(result.order_change.status, "applied");
    let refund = result.refund.expect("refund created");
    assert_eq!(refund.amount, Decimal::new(1000, 2));
    assert_eq!(refund.reason.as_deref(), Some("Exchange size price diff"));

    let refusing = std::sync::Arc::new(RefusingExchangeRefund::default());
    let events = mock_non_durable_event_bus();
    let refused = rustok_commerce::OrderChangeOrchestrationService::from_order_ports(
        rustok_order::in_process_order_read_port(db.clone(), events.clone()),
        rustok_order::in_process_order_post_order_command_port(db.clone(), events),
        rustok_payment_ports::PaymentAdminReadRuntime::new(
            rustok_payment::in_process_payment_admin_read_port(db.clone()),
        )
        .read_port(),
        refusing.clone(),
    )
    .apply_order_change_with_owner_ports(
        tenant_id,
        change.id,
        order_context.clone(),
        command_context.clone(),
        true,
        Some(difference.clone()),
        metadata.clone(),
    )
    .await
    .unwrap_err();
    assert!(matches!(
        refused,
        rustok_commerce::OrderChangeOrchestrationError::Payment(error)
        if error.code == "payment.fixture_refused"
    ));
    assert_eq!(
        *refusing.0.lock().unwrap(),
        [format!("order_change:{}:difference_refund", change.id)]
    );

    // Both transports bind refund terms to the same owner receipt. A caller
    // cannot change terms under the first key even if Payment has no receipt.
    let mut changed = difference.clone();
    changed.amount += Decimal::ONE;
    let conflict = selected
        .apply_order_change_with_owner_ports(
            tenant_id,
            change.id,
            order_context.clone(),
            command_context.clone(),
            true,
            Some(changed),
            metadata.clone(),
        )
        .await
        .unwrap_err();
    assert!(matches!(conflict,
        rustok_commerce::OrderChangeOrchestrationError::OrderCommand(error)
            if error.kind == rustok_api::PortErrorKind::Conflict
    ));
    let replay = selected
        .apply_order_change_with_owner_ports(
            tenant_id,
            change.id,
            order_context,
            command_context,
            true,
            Some(difference),
            metadata,
        )
        .await
        .unwrap();
    assert_eq!(replay.order_change.id, change.id);
    assert_eq!(replay.refund.unwrap().id, refund.id);
    let after = payment_service
        .get_collection(tenant_id, collection.id)
        .await
        .unwrap();
    assert_eq!(after.refunds.len(), 1);
    assert_eq!(after.refunds[0].id, refund.id);
}

#[tokio::test]
async fn commerce_apply_exchange_order_change_with_automated_refund() {
    use rustok_commerce::{
        CreateReturnDecisionInput, ReturnDecisionInput, ReturnExchangeDecisionInput,
    };
    use rustok_payment::dto::{
        AuthorizePaymentInput, CapturePaymentInput, CreatePaymentCollectionInput,
    };
    use rustok_payment::services::PaymentService;

    let db = Database::connect("sqlite::memory:").await.unwrap();
    support::ensure_commerce_schema(&db).await;

    let tenant_id = Uuid::new_v4();
    rustok_test_host::insert_project(
        &db,
        tenant_id,
        "Order fixture",
        &format!("order-{tenant_id}"),
        "en",
        None,
    )
    .await
    .unwrap();
    let actor_id = Uuid::new_v4();
    let order_service = OrderService::new(db.clone(), mock_non_durable_event_bus())
        .with_native_runtime(Some(rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )));
    let payment_service = PaymentService::new(db.clone());

    let order = order_service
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
                    sku: Some("RET-EXCHANGE-3".to_string()),
                    title: "Exchange Return Candidate 3".to_string(),
                    quantity: 1,
                    unit_price: Decimal::new(3300, 2),
                    metadata: serde_json::json!({"slot":4}),
                }],
                adjustments: Vec::new(),
                tax_lines: Vec::new(),
                metadata: serde_json::json!({"source":"commerce-auto-exchange-test"}),
            },
        )
        .await
        .unwrap();

    let collection = payment_service
        .create_collection(
            tenant_id,
            CreatePaymentCollectionInput {
                cart_id: None,
                order_id: Some(order.id),
                customer_id: order.customer_id,
                currency_code: "usd".to_string(),
                amount: order.total_amount,
                metadata: serde_json::json!({"source":"commerce-auto-exchange-test"}),
            },
        )
        .await
        .unwrap();

    payment_service
        .authorize_collection(
            tenant_id,
            collection.id,
            AuthorizePaymentInput {
                provider_id: Some("manual".to_string()),
                provider_payment_id: Some("exchange-auto-refund-payment".to_string()),
                amount: Some(order.total_amount),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap();

    payment_service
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

    let orchestration = selected_return_decision_service(&db);
    let decision = orchestration
        .create_return_decision(
            command_context(tenant_id, actor_id, "commerce-auto-exchange-decision-test"),
            tenant_id,
            order.id,
            CreateReturnDecisionInput {
                return_request: CreateOrderReturnInput {
                    reason: Some("wrong-size".to_string()),
                    note: None,
                    items: Vec::new(),
                    metadata: serde_json::json!({"source":"commerce-auto-exchange-test"}),
                },
                decision: ReturnDecisionInput {
                    action: "exchange".to_string(),
                    refund: None,
                    exchange: Some(ReturnExchangeDecisionInput {
                        description: Some("Exchange for another size".to_string()),
                        preview: serde_json::json!({
                            "remove":["old-line"],
                            "add":["new-line"],
                            "difference_refund_amount": "15.50",
                            "difference_refund_reason": "Exchange automated size price diff"
                        }),
                        metadata: serde_json::json!({"operator":"returns-desk"}),
                    }),
                    claim: None,
                    metadata: serde_json::json!({"flow":"exchange"}),
                },
            },
        )
        .await
        .unwrap();

    let change = decision.order_change.expect("change created");

    let context = command_context(tenant_id, actor_id, "commerce-auto-exchange-test");
    let result = selected_change_service(&db)
        .apply_order_change_with_owner_ports(
            tenant_id,
            change.id,
            context.clone(),
            context,
            true,
            None,
            serde_json::json!({"operator":"returns-desk"}),
        )
        .await
        .unwrap();

    assert_eq!(result.order_change.status, "applied");
    let refund = result.refund.expect("automated refund created");
    assert_eq!(refund.amount, Decimal::new(1550, 2));
    assert_eq!(
        refund.reason.as_deref(),
        Some("Exchange automated size price diff")
    );
}

#[tokio::test]
async fn commerce_apply_claim_order_change() {
    use rustok_commerce::{
        CreateReturnDecisionInput, ReturnClaimDecisionInput, ReturnDecisionInput,
    };

    let db = Database::connect("sqlite::memory:").await.unwrap();
    support::ensure_commerce_schema(&db).await;

    let tenant_id = Uuid::new_v4();
    rustok_test_host::insert_project(
        &db,
        tenant_id,
        "Order fixture",
        &format!("order-{tenant_id}"),
        "en",
        None,
    )
    .await
    .unwrap();
    let actor_id = Uuid::new_v4();
    let order_service = OrderService::new(db.clone(), mock_non_durable_event_bus())
        .with_native_runtime(Some(rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )));

    let order = order_service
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
                    sku: Some("RET-CLAIM-2".to_string()),
                    title: "Claim Return Candidate 2".to_string(),
                    quantity: 1,
                    unit_price: Decimal::new(2700, 2),
                    metadata: serde_json::json!({"slot":5}),
                }],
                adjustments: Vec::new(),
                tax_lines: Vec::new(),
                metadata: serde_json::json!({"source":"commerce-apply-claim-test"}),
            },
        )
        .await
        .unwrap();

    let orchestration = selected_return_decision_service(&db);
    let decision = orchestration
        .create_return_decision(
            command_context(tenant_id, actor_id, "commerce-claim-decision-test"),
            tenant_id,
            order.id,
            CreateReturnDecisionInput {
                return_request: CreateOrderReturnInput {
                    reason: Some("damaged".to_string()),
                    note: Some("claim for damaged item".to_string()),
                    items: Vec::new(),
                    metadata: serde_json::json!({"source":"commerce-apply-claim-test"}),
                },
                decision: ReturnDecisionInput {
                    action: "claim".to_string(),
                    refund: None,
                    exchange: None,
                    claim: Some(ReturnClaimDecisionInput {
                        description: Some("Claim free replacement".to_string()),
                        preview: serde_json::json!({"claim_type":"damaged_item"}),
                        metadata: serde_json::json!({"operator":"claims-desk"}),
                    }),
                    metadata: serde_json::json!({"flow":"claim"}),
                },
            },
        )
        .await
        .unwrap();

    let change = decision.order_change.expect("claim change created");

    let context = command_context(tenant_id, actor_id, "commerce-apply-claim-test");
    let result = selected_change_service(&db)
        .apply_order_change_with_owner_ports(
            tenant_id,
            change.id,
            context.clone(),
            context,
            false,
            None,
            serde_json::json!({"operator":"claims-desk"}),
        )
        .await
        .unwrap();

    assert_eq!(result.order_change.status, "applied");
    assert!(result.refund.is_none());
}
