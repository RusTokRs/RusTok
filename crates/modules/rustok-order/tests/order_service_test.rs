use chrono::Utc;
use flex::attached;
use rust_decimal::Decimal;
use rustok_order::dto::{
    ApplyOrderChangeInput, CancelOrderChangeInput, CreateOrderAdjustmentInput,
    CreateOrderChangeInput, CreateOrderInput, CreateOrderLineItemInput, CreateOrderReturnInput,
    CreateOrderReturnItemInput, ListOrderChangesInput, ListOrderReturnsInput, ListOrdersInput,
    OrderLineFulfillmentRequirement,
};
use rustok_order::entities::{order, order_tax_line};
use rustok_order::error::OrderError;
use rustok_order::services::OrderService;
use rustok_test_utils::{db::setup_test_db, mock_non_durable_event_bus};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, DbBackend, EntityTrait,
    QueryFilter, Statement, TransactionTrait,
};
use std::str::FromStr;
use uuid::Uuid;

mod support;

mod order_field_definitions {
    rustok_core::define_field_definitions_entity!("order_field_definitions");
}

fn selected_order_service(db: sea_orm::DatabaseConnection) -> OrderService {
    OrderService::new(db, mock_non_durable_event_bus()).with_native_runtime(Some(
        rustok_order::OrderServiceRuntime::new(
            Some(flex::in_process_attached_values_transaction_port(
                flex_ports::FlexDonorRegistry::owner_values([("order", "order")])
                    .expect("static fixture donor declarations"),
            )),
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        ),
    ))
}

async fn setup() -> (sea_orm::DatabaseConnection, OrderService) {
    let db = setup_test_db().await;
    support::ensure_order_schema(&db).await;
    (db.clone(), selected_order_service(db))
}

fn create_order_input() -> CreateOrderInput {
    CreateOrderInput {
        customer_id: Some(Uuid::new_v4()),
        currency_code: "usd".to_string(),
        shipping_total: Decimal::ZERO,
        line_items: vec![
            CreateOrderLineItemInput {
                product_id: Some(Uuid::new_v4()),
                variant_id: Some(Uuid::new_v4()),
                fulfillment_requirement: OrderLineFulfillmentRequirement::Physical,
                shipping_profile_slug: Some("default".to_string()),
                seller_id: None,
                sku: Some("SKU-1".to_string()),
                title: "Test product".to_string(),
                quantity: 2,
                unit_price: Decimal::from_str("19.99").unwrap(),
                metadata: serde_json::json!({ "slot": 1 }),
            },
            CreateOrderLineItemInput {
                product_id: None,
                variant_id: None,
                fulfillment_requirement: OrderLineFulfillmentRequirement::Physical,
                shipping_profile_slug: Some("gift".to_string()),
                seller_id: None,
                sku: Some("SKU-2".to_string()),
                title: "Gift wrap".to_string(),
                quantity: 1,
                unit_price: Decimal::from_str("4.00").unwrap(),
                metadata: serde_json::json!({ "slot": 2 }),
            },
        ],
        adjustments: Vec::new(),
        tax_lines: Vec::new(),
        metadata: serde_json::json!({ "source": "order-test" }),
    }
}

async fn insert_order_field_definition(
    db: &sea_orm::DatabaseConnection,
    tenant_id: Uuid,
    field_key: &str,
    is_localized: bool,
    is_required: bool,
    default_value: Option<serde_json::Value>,
    position: i32,
) {
    let now = Utc::now();
    order_field_definitions::ActiveModel {
        id: Set(rustok_core::generate_id()),
        tenant_id: Set(tenant_id),
        field_key: Set(field_key.to_string()),
        field_type: Set("text".to_string()),
        label: Set(serde_json::json!({ "en": field_key })),
        description: Set(None),
        is_localized: Set(is_localized),
        is_required: Set(is_required),
        default_value: Set(default_value),
        validation: Set(None),
        position: Set(position),
        is_active: Set(true),
        created_at: Set(now.into()),
        updated_at: Set(now.into()),
    }
    .insert(db)
    .await
    .expect("field definition should insert");
}

#[tokio::test]
async fn create_order_persists_snapshot_and_total() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();

    let created = service
        .create_order(tenant_id, actor_id, create_order_input())
        .await
        .unwrap();

    assert_eq!(created.status, "pending");
    assert_eq!(created.currency_code, "USD");
    assert_eq!(created.line_items.len(), 2);
    assert_eq!(created.subtotal_amount, Decimal::from_str("43.98").unwrap());
    assert_eq!(created.adjustment_total, Decimal::ZERO);
    assert_eq!(created.total_amount, Decimal::from_str("43.98").unwrap());
}

#[tokio::test]
async fn order_tax_lines_insert_without_provider_id_use_region_default() {
    let db = setup_test_db().await;
    support::ensure_order_schema(&db).await;
    let service = selected_order_service(db.clone());
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();

    let created = service
        .create_order(tenant_id, actor_id, create_order_input())
        .await
        .expect("order should be created");

    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO order_tax_lines (id, order_id, order_line_item_id, shipping_option_id, rate, amount, currency_code, description, metadata, created_at, updated_at) VALUES (?, ?, NULL, NULL, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        vec![
            rustok_core::generate_id().into(),
            created.id.into(),
            Decimal::from_str("7.00").expect("valid decimal").into(),
            Decimal::from_str("3.50").expect("valid decimal").into(),
            created.currency_code.clone().into(),
            "VAT backfill smoke".to_string().into(),
            serde_json::json!({"scope": "order"}).into(),
        ],
    ))
    .await
    .expect("legacy-style insert should use provider_id default");

    let inserted = order_tax_line::Entity::find()
        .filter(order_tax_line::Column::OrderId.eq(created.id))
        .filter(order_tax_line::Column::Description.eq("VAT backfill smoke"))
        .one(&db)
        .await
        .expect("tax line query should succeed")
        .expect("tax line should exist");

    assert_eq!(inserted.provider_id, "region_default");

    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO order_tax_lines (id, order_id, order_line_item_id, shipping_option_id, rate, amount, currency_code, description, provider_id, metadata, created_at, updated_at) VALUES (?, ?, NULL, NULL, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        vec![
            rustok_core::generate_id().into(),
            created.id.into(),
            Decimal::from_str("9.00").expect("valid decimal").into(),
            Decimal::from_str("4.00").expect("valid decimal").into(),
            created.currency_code.clone().into(),
            "VAT explicit provider".to_string().into(),
            "custom_tax".to_string().into(),
            serde_json::json!({"scope": "order"}).into(),
        ],
    ))
    .await
    .expect("explicit provider insert should succeed");

    let explicit = order_tax_line::Entity::find()
        .filter(order_tax_line::Column::OrderId.eq(created.id))
        .filter(order_tax_line::Column::Description.eq("VAT explicit provider"))
        .one(&db)
        .await
        .expect("explicit provider tax line query should succeed")
        .expect("explicit provider tax line should exist");

    assert_eq!(explicit.provider_id, "custom_tax");
}

#[tokio::test]
async fn create_order_persists_typed_adjustments_and_net_total() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();

    let created = service
        .create_order(
            tenant_id,
            actor_id,
            CreateOrderInput {
                adjustments: vec![CreateOrderAdjustmentInput {
                    line_item_index: Some(0),
                    source_type: "Promotion".to_string(),
                    source_id: Some("promo-spring".to_string()),
                    amount: Decimal::from_str("3.98").unwrap(),
                    metadata: serde_json::json!({
                        "rule_code": "spring",
                        "display_label": "Spring sale"
                    }),
                }],
                ..create_order_input()
            },
        )
        .await
        .unwrap();

    assert_eq!(created.subtotal_amount, Decimal::from_str("43.98").unwrap());
    assert_eq!(created.adjustment_total, Decimal::from_str("3.98").unwrap());
    assert_eq!(created.total_amount, Decimal::from_str("40.00").unwrap());
    assert_eq!(created.adjustments.len(), 1);
    assert_eq!(
        created.adjustments[0].line_item_id,
        Some(created.line_items[0].id)
    );
    assert_eq!(created.adjustments[0].source_type, "promotion");
    assert_eq!(created.adjustments[0].currency_code, "USD");
    assert!(
        created.adjustments[0]
            .metadata
            .get("display_label")
            .is_none()
    );
}

#[tokio::test]
async fn create_order_with_channel_persists_channel_snapshot() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();
    let channel_id = Uuid::new_v4();

    let created = service
        .create_order_with_channel(
            tenant_id,
            actor_id,
            create_order_input(),
            Some(channel_id),
            Some("marketplace-eu".to_string()),
        )
        .await
        .unwrap();

    assert_eq!(created.channel_id, Some(channel_id));
    assert_eq!(created.channel_slug.as_deref(), Some("marketplace-eu"));
}

#[tokio::test]
async fn order_lifecycle_transitions_persist_status_metadata() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();

    let created = service
        .create_order(tenant_id, actor_id, create_order_input())
        .await
        .unwrap();

    let confirmed = service
        .confirm_order(tenant_id, actor_id, created.id)
        .await
        .unwrap();
    assert_eq!(confirmed.status, "confirmed");
    assert!(confirmed.confirmed_at.is_some());

    let paid = service
        .mark_paid(
            tenant_id,
            actor_id,
            created.id,
            "pay_123".to_string(),
            "manual".to_string(),
        )
        .await
        .unwrap();
    assert_eq!(paid.status, "paid");
    assert_eq!(paid.payment_id.as_deref(), Some("pay_123"));

    let shipped = service
        .ship_order(
            tenant_id,
            actor_id,
            created.id,
            "trk_123".to_string(),
            "dhl".to_string(),
        )
        .await
        .unwrap();
    assert_eq!(shipped.status, "shipped");
    assert_eq!(shipped.tracking_number.as_deref(), Some("trk_123"));

    let delivered = service
        .deliver_order(
            tenant_id,
            actor_id,
            created.id,
            Some("front-desk".to_string()),
        )
        .await
        .unwrap();
    assert_eq!(delivered.status, "delivered");
    assert_eq!(delivered.delivered_signature.as_deref(), Some("front-desk"));
}

#[tokio::test]
async fn invalid_transition_is_rejected() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();

    let created = service
        .create_order(tenant_id, actor_id, create_order_input())
        .await
        .unwrap();

    let error = service
        .ship_order(
            tenant_id,
            actor_id,
            created.id,
            "trk_123".to_string(),
            "dhl".to_string(),
        )
        .await
        .unwrap_err();

    match error {
        OrderError::InvalidTransition { from, to } => {
            assert_eq!(from, "pending");
            assert_eq!(to, "shipped");
        }
        other => panic!("expected invalid transition, got {other:?}"),
    }
}

#[tokio::test]
async fn post_order_command_replay_is_stable_and_conflicts_are_typed() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();
    let order = service
        .create_order(tenant_id, actor_id, create_order_input())
        .await
        .expect("order should be created");

    let input = CreateOrderChangeInput {
        change_type: "exchange".to_string(),
        description: Some("replay-safe change".to_string()),
        preview: serde_json::json!({"quantity": 1}),
        metadata: serde_json::json!({"source": "idempotency-test"}),
    };

    let created = service
        .create_order_change(
            tenant_id,
            actor_id,
            order.id,
            "order-service-test-replay-create",
            input.clone(),
        )
        .await
        .expect("first command should create the order change");

    let replayed = service
        .create_order_change(
            tenant_id,
            actor_id,
            order.id,
            "order-service-test-replay-create",
            input,
        )
        .await
        .expect("same command should replay");

    assert_eq!(replayed, created);

    let conflict = service
        .create_order_change(
            tenant_id,
            actor_id,
            order.id,
            "order-service-test-replay-create",
            CreateOrderChangeInput {
                description: Some("different payload".to_string()),
                ..CreateOrderChangeInput {
                    change_type: "exchange".to_string(),
                    description: None,
                    preview: serde_json::json!({"quantity": 1}),
                    metadata: serde_json::json!({"source": "idempotency-test"}),
                }
            },
        )
        .await
        .expect_err("same key with a different payload must conflict");

    assert!(matches!(conflict, OrderError::IdempotencyConflict));

    let created_return = service
        .create_return(
            tenant_id,
            actor_id,
            order.id,
            "order-service-test-replay-return",
            CreateOrderReturnInput {
                reason: Some("damaged".to_string()),
                note: None,
                items: Vec::new(),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .expect("return should be created");

    let replayed_return = service
        .create_return(
            tenant_id,
            actor_id,
            order.id,
            "order-service-test-replay-return",
            CreateOrderReturnInput {
                reason: Some("damaged".to_string()),
                note: None,
                items: Vec::new(),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .expect("return should replay");

    assert_eq!(replayed_return, created_return);
}

#[tokio::test]
async fn create_list_apply_and_cancel_order_changes() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();
    let order = service
        .create_order(tenant_id, actor_id, create_order_input())
        .await
        .expect("order should be created");

    let created = service
        .create_order_change(
            tenant_id,
            actor_id,
            order.id,
            "order-service-test-create_order_change-1",
            CreateOrderChangeInput {
                change_type: "  Draft-Edit  ".to_string(),
                description: Some("  update line quantity  ".to_string()),
                preview: serde_json::json!({
                    "operations": [{"op": "set_quantity", "line_item_id": order.line_items[0].id, "quantity": 1}],
                    "totals": {"before": "43.98", "after": "24.00"}
                }),
                metadata: serde_json::json!({"source": "order-change-test"}),
            },
        )
        .await
        .expect("order change should be created");

    assert_eq!(created.status, "pending");
    assert_eq!(created.change_type, "draft_edit");
    assert_eq!(created.description.as_deref(), Some("update line quantity"));
    assert_eq!(created.order_id, order.id);
    assert_eq!(created.created_by, actor_id);
    assert!(created.applied_at.is_none());

    let (rows, total) = service
        .list_order_changes(
            tenant_id,
            ListOrderChangesInput {
                page: 1,
                per_page: 20,
                order_id: Some(order.id),
                status: Some(" PENDING ".to_string()),
                change_type: Some("draft-edit".to_string()),
            },
        )
        .await
        .expect("order changes should list");
    assert_eq!(total, 1);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, created.id);

    let applied = service
        .apply_order_change(
            tenant_id,
            actor_id,
            created.id,
            "order-service-test-apply_order_change-1",
            ApplyOrderChangeInput {
                metadata: serde_json::json!({"applied_by": "test"}),
            },
        )
        .await
        .expect("order change should apply");
    assert_eq!(applied.status, "applied");
    assert!(applied.applied_at.is_some());
    assert_eq!(
        applied.metadata["source"],
        serde_json::json!("order-change-test")
    );
    assert_eq!(applied.metadata["applied_by"], serde_json::json!("test"));

    let second = service
        .create_order_change(
            tenant_id,
            actor_id,
            order.id,
            "order-service-test-create_order_change-2",
            CreateOrderChangeInput {
                change_type: "claim".to_string(),
                description: None,
                preview: serde_json::json!({}),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .expect("second order change should be created");
    let cancelled = service
        .cancel_order_change(
            tenant_id,
            actor_id,
            second.id,
            "order-service-test-cancel_order_change-1",
            CancelOrderChangeInput {
                reason: Some(" duplicate request ".to_string()),
                metadata: serde_json::json!({"cancelled_by": "test"}),
            },
        )
        .await
        .expect("order change should cancel");
    assert_eq!(cancelled.status, "cancelled");
    assert_eq!(
        cancelled.metadata["cancellation_reason"],
        serde_json::json!("duplicate request")
    );
    assert!(cancelled.cancelled_at.is_some());
}

#[tokio::test]
async fn order_change_rejects_invalid_payloads_and_transitions() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();
    let order = service
        .create_order(tenant_id, actor_id, create_order_input())
        .await
        .expect("order should be created");

    let invalid_preview = service
        .create_order_change(
            tenant_id,
            actor_id,
            order.id,
            "order-service-test-create_order_change-3",
            CreateOrderChangeInput {
                change_type: "draft_edit".to_string(),
                description: None,
                preview: serde_json::json!(["not", "object"]),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(invalid_preview, OrderError::Validation(message) if message.contains("preview must be a JSON object"))
    );

    let change = service
        .create_order_change(
            tenant_id,
            actor_id,
            order.id,
            "order-service-test-create_order_change-4",
            CreateOrderChangeInput {
                change_type: "exchange".to_string(),
                description: None,
                preview: serde_json::json!({}),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .expect("order change should be created");
    service
        .apply_order_change(
            tenant_id,
            actor_id,
            change.id,
            "order-service-test-apply_order_change-2",
            ApplyOrderChangeInput {
                metadata: serde_json::json!({}),
            },
        )
        .await
        .expect("order change should apply");
    let error = service
        .cancel_order_change(
            tenant_id,
            actor_id,
            change.id,
            "order-service-test-cancel_order_change-2",
            CancelOrderChangeInput {
                reason: None,
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap_err();
    match error {
        OrderError::InvalidTransition { from, to } => {
            assert_eq!(from, "applied");
            assert_eq!(to, "cancelled");
        }
        other => panic!("expected invalid transition, got {other:?}"),
    }
}

#[tokio::test]
async fn create_and_list_order_returns() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();
    let created_order = service
        .create_order(tenant_id, actor_id, create_order_input())
        .await
        .expect("order should be created");

    let created_return = service
        .create_return(
            tenant_id,
            actor_id,
            created_order.id,
            "order-service-test-create_return-1",
            CreateOrderReturnInput {
                reason: Some("  damaged  ".to_string()),
                note: Some("   ".to_string()),
                items: vec![CreateOrderReturnItemInput {
                    line_item_id: created_order.line_items[0].id,
                    quantity: 1,
                    reason: Some("  torn packaging  ".to_string()),
                    note: Some("   ".to_string()),
                    metadata: serde_json::json!({ "condition": "opened" }),
                }],
                metadata: serde_json::json!({ "source": "admin-test" }),
            },
        )
        .await
        .expect("return should be created");
    assert_eq!(created_return.status, "pending");
    assert_eq!(created_return.reason.as_deref(), Some("damaged"));
    assert_eq!(created_return.note, None);
    assert_eq!(created_return.items.len(), 1);
    assert_eq!(
        created_return.items[0].line_item_id,
        created_order.line_items[0].id
    );
    assert_eq!(created_return.items[0].quantity, 1);
    assert_eq!(
        created_return.items[0].reason.as_deref(),
        Some("torn packaging")
    );
    assert_eq!(created_return.items[0].note, None);

    let (rows, total) = service
        .list_returns(
            tenant_id,
            ListOrderReturnsInput {
                page: 1,
                per_page: 20,
                order_id: Some(created_order.id),
                status: Some("PENDING".to_string()),
            },
        )
        .await
        .expect("returns list should succeed");
    assert_eq!(total, 1);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, created_return.id);
    assert_eq!(rows[0].items.len(), 1);
    assert_eq!(
        rows[0].items[0].line_item_id,
        created_order.line_items[0].id
    );
}

#[tokio::test]
async fn create_order_return_rejects_duplicate_line_items_and_excess_quantity() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();
    let order = service
        .create_order(tenant_id, actor_id, create_order_input())
        .await
        .expect("order should be created");

    let duplicate_error = service
        .create_return(
            tenant_id,
            actor_id,
            order.id,
            "order-service-test-create_return-2",
            CreateOrderReturnInput {
                reason: Some("damaged".to_string()),
                note: None,
                items: vec![
                    CreateOrderReturnItemInput {
                        line_item_id: order.line_items[0].id,
                        quantity: 1,
                        reason: None,
                        note: None,
                        metadata: serde_json::json!({}),
                    },
                    CreateOrderReturnItemInput {
                        line_item_id: order.line_items[0].id,
                        quantity: 1,
                        reason: None,
                        note: None,
                        metadata: serde_json::json!({}),
                    },
                ],
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(duplicate_error, OrderError::Validation(message) if message.contains("duplicate return line item"))
    );

    let quantity_error = service
        .create_return(
            tenant_id,
            actor_id,
            order.id,
            "order-service-test-create_return-3",
            CreateOrderReturnInput {
                reason: Some("damaged".to_string()),
                note: None,
                items: vec![CreateOrderReturnItemInput {
                    line_item_id: order.line_items[1].id,
                    quantity: order.line_items[1].quantity + 1,
                    reason: None,
                    note: None,
                    metadata: serde_json::json!({}),
                }],
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(quantity_error, OrderError::Validation(message) if message.contains("exceeds remaining ordered quantity"))
    );
}

#[tokio::test]
async fn create_order_return_rejects_cumulative_quantity_above_ordered_quantity() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();
    let order = service
        .create_order(tenant_id, actor_id, create_order_input())
        .await
        .expect("order should be created");

    service
        .create_return(
            tenant_id,
            actor_id,
            order.id,
            "order-service-test-create_return-4",
            CreateOrderReturnInput {
                reason: Some("partial".to_string()),
                note: None,
                items: vec![CreateOrderReturnItemInput {
                    line_item_id: order.line_items[0].id,
                    quantity: 1,
                    reason: None,
                    note: None,
                    metadata: serde_json::json!({}),
                }],
                metadata: serde_json::json!({}),
            },
        )
        .await
        .expect("first partial return should be created");

    let error = service
        .create_return(
            tenant_id,
            actor_id,
            order.id,
            "order-service-test-create_return-5",
            CreateOrderReturnInput {
                reason: Some("over-return".to_string()),
                note: None,
                items: vec![CreateOrderReturnItemInput {
                    line_item_id: order.line_items[0].id,
                    quantity: order.line_items[0].quantity,
                    reason: None,
                    note: None,
                    metadata: serde_json::json!({}),
                }],
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap_err();

    assert!(
        matches!(error, OrderError::Validation(message) if message.contains("exceeds remaining ordered quantity"))
    );
}

#[tokio::test]
async fn complete_order_return_rejects_unknown_resolution_type() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();
    let order = service
        .create_order(tenant_id, actor_id, create_order_input())
        .await
        .expect("order should be created");
    let created_return = service
        .create_return(
            tenant_id,
            actor_id,
            order.id,
            "order-service-test-create_return-6",
            CreateOrderReturnInput {
                reason: Some("damaged".to_string()),
                note: None,
                items: Vec::new(),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .expect("return should be created");

    let error = service
        .complete_return(
            tenant_id,
            actor_id,
            created_return.id,
            "order-service-test-complete_return-1",
            rustok_order::dto::CompleteOrderReturnInput {
                resolution_type: Some("replacement_without_exchange".to_string()),
                refund_id: None,
                order_change_id: None,
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap_err();

    assert!(
        matches!(error, OrderError::Validation(message) if message.contains("invalid return resolution_type"))
    );
}

#[tokio::test]
async fn complete_order_return_validates_resolution_link_requirements() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();
    let order = service
        .create_order(tenant_id, actor_id, create_order_input())
        .await
        .expect("order should be created");
    let created_return = service
        .create_return(
            tenant_id,
            actor_id,
            order.id,
            "order-service-test-create_return-7",
            CreateOrderReturnInput {
                reason: Some("damaged".to_string()),
                note: None,
                items: Vec::new(),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .expect("return should be created");

    let error = service
        .complete_return(
            tenant_id,
            actor_id,
            created_return.id,
            "order-service-test-complete_return-2",
            rustok_order::dto::CompleteOrderReturnInput {
                resolution_type: Some("refund".to_string()),
                refund_id: None,
                order_change_id: None,
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(error, OrderError::Validation(message) if message.contains("requires refund_id"))
    );

    let error = service
        .complete_return(
            tenant_id,
            actor_id,
            created_return.id,
            "order-service-test-complete_return-3",
            rustok_order::dto::CompleteOrderReturnInput {
                resolution_type: None,
                refund_id: Some(Uuid::new_v4()),
                order_change_id: None,
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(error, OrderError::Validation(message) if message.contains("require resolution_type"))
    );
}

#[tokio::test]
async fn complete_order_return_supports_claim_resolution_with_order_change() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();
    let order = service
        .create_order(tenant_id, actor_id, create_order_input())
        .await
        .expect("order should be created");
    let order_change = service
        .create_order_change(
            tenant_id,
            actor_id,
            order.id,
            "order-service-test-create_order_change-5",
            CreateOrderChangeInput {
                change_type: "claim".to_string(),
                description: Some("Damaged item claim".to_string()),
                preview: serde_json::json!({"claim_type":"damaged_item"}),
                metadata: serde_json::json!({"source":"claim-resolution-test"}),
            },
        )
        .await
        .expect("claim order change should be created");
    let created_return = service
        .create_return(
            tenant_id,
            actor_id,
            order.id,
            "order-service-test-create_return-8",
            CreateOrderReturnInput {
                reason: Some("damaged".to_string()),
                note: None,
                items: Vec::new(),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .expect("return should be created");

    let completed = service
        .complete_return(
            tenant_id,
            actor_id,
            created_return.id,
            "order-service-test-complete_return-4",
            rustok_order::dto::CompleteOrderReturnInput {
                resolution_type: Some("claim".to_string()),
                refund_id: None,
                order_change_id: Some(order_change.id),
                metadata: serde_json::json!({"resolved_by":"claims-desk"}),
            },
        )
        .await
        .expect("claim return should complete");

    assert_eq!(completed.status, "completed");
    assert_eq!(completed.resolution_type.as_deref(), Some("claim"));
    assert_eq!(completed.order_change_id, Some(order_change.id));
    assert_eq!(completed.refund_id, None);
}

#[tokio::test]
async fn list_order_returns_clamps_per_page_upper_bound_to_100() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();

    let order = service
        .create_order(tenant_id, actor_id, create_order_input())
        .await
        .expect("order should be created");

    for index in 0..101 {
        service
            .create_return(
                tenant_id,
                actor_id,
                order.id,
                format!("order-service-test-create_return-9-{index}"),
                CreateOrderReturnInput {
                    reason: Some(format!("reason-{index}")),
                    note: None,
                    items: Vec::new(),
                    metadata: serde_json::json!({ "source": "per-page-upper-bound-test", "index": index }),
                },
            )
            .await
            .expect("return should be created");
    }

    let (rows, total) = service
        .list_returns(
            tenant_id,
            ListOrderReturnsInput {
                page: 1,
                per_page: 1_000,
                order_id: Some(order.id),
                status: None,
            },
        )
        .await
        .expect("per_page upper bound should clamp");

    assert_eq!(total, 101);
    assert_eq!(rows.len(), 100, "per_page > 100 should clamp to 100 rows");
}

#[tokio::test]
async fn list_order_returns_clamps_pagination_bounds() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();

    let order = service
        .create_order(tenant_id, actor_id, create_order_input())
        .await
        .expect("order should be created");

    service
        .create_return(
            tenant_id,
            actor_id,
            order.id,
            "order-service-test-create_return-10",
            CreateOrderReturnInput {
                reason: Some("damaged".to_string()),
                note: None,
                items: Vec::new(),
                metadata: serde_json::json!({ "source": "pagination-clamp-test-1" }),
            },
        )
        .await
        .expect("first return should be created");

    service
        .create_return(
            tenant_id,
            actor_id,
            order.id,
            "order-service-test-create_return-11",
            CreateOrderReturnInput {
                reason: Some("wrong-size".to_string()),
                note: None,
                items: Vec::new(),
                metadata: serde_json::json!({ "source": "pagination-clamp-test-2" }),
            },
        )
        .await
        .expect("second return should be created");

    let (rows_page1, total_page1) = service
        .list_returns(
            tenant_id,
            ListOrderReturnsInput {
                page: 0,
                per_page: 0,
                order_id: Some(order.id),
                status: None,
            },
        )
        .await
        .expect("page/per_page lower bound should clamp");

    assert_eq!(total_page1, 2);
    assert_eq!(rows_page1.len(), 1, "per_page=0 should clamp to 1");

    let (rows_page2, total_page2) = service
        .list_returns(
            tenant_id,
            ListOrderReturnsInput {
                page: 2,
                per_page: 1,
                order_id: Some(order.id),
                status: None,
            },
        )
        .await
        .expect("second page should resolve");

    assert_eq!(total_page2, 2);
    assert_eq!(rows_page2.len(), 1);
    assert_ne!(rows_page1[0].id, rows_page2[0].id);
}

#[tokio::test]
async fn list_order_returns_ignores_blank_status_filter() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();

    let order = service
        .create_order(tenant_id, actor_id, create_order_input())
        .await
        .expect("order should be created");

    let created_return = service
        .create_return(
            tenant_id,
            actor_id,
            order.id,
            "order-service-test-create_return-12",
            CreateOrderReturnInput {
                reason: Some("damaged".to_string()),
                note: None,
                items: Vec::new(),
                metadata: serde_json::json!({ "source": "blank-status-filter-test" }),
            },
        )
        .await
        .expect("return should be created");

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
        .expect("returns list should ignore blank status filter");

    assert_eq!(total, 1);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, created_return.id);
}

#[tokio::test]
async fn list_order_returns_applies_status_trim_and_tenant_isolation() {
    let (db, service) = setup().await;
    let tenant_a = Uuid::new_v4();
    support::seed_project(&db, tenant_a).await;
    let tenant_b = Uuid::new_v4();
    support::seed_project(&db, tenant_b).await;
    let actor_id = Uuid::new_v4();

    let order_a = service
        .create_order(tenant_a, actor_id, create_order_input())
        .await
        .expect("tenant A order should be created");
    let order_b = service
        .create_order(tenant_b, actor_id, create_order_input())
        .await
        .expect("tenant B order should be created");

    let return_a = service
        .create_return(
            tenant_a,
            actor_id,
            order_a.id,
            "order-service-test-create_return-13",
            CreateOrderReturnInput {
                reason: Some("damaged".to_string()),
                note: None,
                items: Vec::new(),
                metadata: serde_json::json!({ "source": "tenant-a" }),
            },
        )
        .await
        .expect("tenant A return should be created");

    service
        .create_return(
            tenant_b,
            actor_id,
            order_b.id,
            "order-service-test-create_return-14",
            CreateOrderReturnInput {
                reason: Some("wrong-size".to_string()),
                note: None,
                items: Vec::new(),
                metadata: serde_json::json!({ "source": "tenant-b" }),
            },
        )
        .await
        .expect("tenant B return should be created");

    let (rows, total) = service
        .list_returns(
            tenant_a,
            ListOrderReturnsInput {
                page: 1,
                per_page: 20,
                order_id: None,
                status: Some("  PENDING  ".to_string()),
            },
        )
        .await
        .expect("tenant A filtered returns should load");

    assert_eq!(total, 1);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, return_a.id);
    assert_eq!(rows[0].order_id, order_a.id);
}

#[tokio::test]
async fn localized_order_custom_fields_resolve_from_attached_values() {
    let db = setup_test_db().await;
    support::ensure_order_schema(&db).await;
    let service = selected_order_service(db.clone());
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();
    let now = Utc::now();

    order_field_definitions::ActiveModel {
        id: Set(rustok_core::generate_id()),
        tenant_id: Set(tenant_id),
        field_key: Set("gift_message".to_string()),
        field_type: Set("text".to_string()),
        label: Set(serde_json::json!({ "en": "Gift message" })),
        description: Set(None),
        is_localized: Set(true),
        is_required: Set(false),
        default_value: Set(None),
        validation: Set(None),
        position: Set(0),
        is_active: Set(true),
        created_at: Set(now.into()),
        updated_at: Set(now.into()),
    }
    .insert(&db)
    .await
    .expect("field definition should insert");

    let created = service
        .create_order(
            tenant_id,
            actor_id,
            CreateOrderInput {
                metadata: serde_json::json!({
                    "locale": "de-DE",
                    "gift_message": "Danke",
                    "source": "order-test"
                }),
                ..create_order_input()
            },
        )
        .await
        .expect("order should be created");

    assert_eq!(created.metadata["gift_message"], serde_json::json!("Danke"));
    assert_eq!(created.metadata["source"], serde_json::json!("order-test"));

    let storefront_view = service
        .get_order_with_locale_fallback(tenant_id, created.id, "de-DE", Some("en"))
        .await
        .expect("order should load with locale fallback");
    assert_eq!(
        storefront_view.metadata["gift_message"],
        serde_json::json!("Danke")
    );
    assert_eq!(
        storefront_view.metadata["source"],
        serde_json::json!("order-test")
    );

    let localized_rows = attached::Entity::find()
        .filter(attached::Column::TenantId.eq(tenant_id))
        .filter(attached::Column::EntityType.eq("order"))
        .filter(attached::Column::EntityId.eq(created.id))
        .all(&db)
        .await
        .expect("localized rows query should succeed");
    assert_eq!(localized_rows.len(), 1);
    assert_eq!(localized_rows[0].field_key, "gift_message");
    assert_eq!(localized_rows[0].locale, "de-DE");
    assert_eq!(localized_rows[0].value, serde_json::json!("Danke"));
}

#[tokio::test]
async fn embedded_flex_order_commands_share_the_caller_transaction() {
    exercise_embedded_flex_order_commands(setup_test_db().await).await;
}

#[tokio::test]
#[ignore = "requires an isolated PostgreSQL database (RUSTOK_ORDER_DONOR_TEST_POSTGRES_URL)"]
async fn embedded_flex_order_commands_share_the_caller_transaction_postgres() {
    let url = std::env::var("RUSTOK_ORDER_DONOR_TEST_POSTGRES_URL").unwrap();
    let db = sea_orm::Database::connect(url).await.unwrap();
    exercise_embedded_flex_order_commands(db).await;
}

async fn exercise_embedded_flex_order_commands(db: sea_orm::DatabaseConnection) {
    support::ensure_order_schema(&db).await;
    let service = selected_order_service(db.clone());
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    insert_order_field_definition(&db, tenant_id, "delivery_note", false, false, None, 0).await;
    insert_order_field_definition(&db, tenant_id, "gift_message", true, false, None, 1).await;

    let created = service
        .create_order(tenant_id, Uuid::new_v4(), create_order_input())
        .await
        .unwrap();
    let txn = db.begin().await.unwrap();
    OrderService::update_flex_attached_values_in_tx(
        &txn,
        flex::in_process_attached_values_transaction_port(
            flex_ports::FlexDonorRegistry::owner_values([("order", "order")])
                .expect("static fixture donor declarations"),
        )
        .as_ref(),
        tenant_id,
        created.id,
        "en",
        Some(serde_json::json!({"delivery_note": "careful", "gift_message": "hello"})),
    )
    .await
    .unwrap();
    let stored = order::Entity::find_by_id(created.id)
        .one(&txn)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.metadata["delivery_note"], "careful");
    assert_eq!(stored.metadata["source"], "order-test");
    assert!(stored.metadata.get("gift_message").is_none());
    txn.rollback().await.unwrap();

    let stored = order::Entity::find_by_id(created.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.metadata["source"], "order-test");
    assert!(stored.metadata.get("delivery_note").is_none());
    assert!(
        flex::load_exact_locale_values(&db, tenant_id, "order", created.id, "en")
            .await
            .unwrap()
            .is_none()
    );

    // Simulate a selected provider that performs the native persistence but
    // returns evidence for a different donor. The caller must roll back both
    // the owner aggregate and the localized storage participant.
    use flex_ports::{
        FlexAttachedBatchScope, FlexAttachedBatchSnapshot, FlexAttachedLocaleSnapshot,
        FlexAttachedValueScope, FlexAttachedValuesReadPort, FlexAttachedValuesTransactionPort,
        FlexAttachedWriteProof, SharedFlexAttachedValuesTransactionPort,
    };
    use sea_orm::DatabaseTransaction;
    struct ForgedProof(SharedFlexAttachedValuesTransactionPort<DatabaseTransaction>);
    #[async_trait::async_trait]
    impl FlexAttachedValuesReadPort<DatabaseTransaction> for ForgedProof {
        async fn read_exact_locale_on(
            &self,
            txn: &DatabaseTransaction,
            scope: &FlexAttachedValueScope,
            locale: &str,
        ) -> Result<FlexAttachedLocaleSnapshot, rustok_api::PortError> {
            self.0.read_exact_locale_on(txn, scope, locale).await
        }
        async fn read_localized_batch_on(
            &self,
            txn: &DatabaseTransaction,
            scope: &FlexAttachedBatchScope,
        ) -> Result<FlexAttachedBatchSnapshot, rustok_api::PortError> {
            self.0.read_localized_batch_on(txn, scope).await
        }
    }
    #[async_trait::async_trait]
    impl FlexAttachedValuesTransactionPort<DatabaseTransaction> for ForgedProof {
        async fn replace_exact_locale_in_tx(
            &self,
            txn: &DatabaseTransaction,
            scope: &FlexAttachedValueScope,
            locale: &str,
            values: &serde_json::Map<String, serde_json::Value>,
        ) -> Result<FlexAttachedWriteProof, rustok_api::PortError> {
            let mut result = self
                .0
                .replace_exact_locale_in_tx(txn, scope, locale, values)
                .await?;
            result.scope.entity_id = Uuid::new_v4();
            Ok(result)
        }
        async fn delete_all_locales_in_tx(
            &self,
            txn: &DatabaseTransaction,
            scope: &FlexAttachedValueScope,
        ) -> Result<FlexAttachedWriteProof, rustok_api::PortError> {
            self.0.delete_all_locales_in_tx(txn, scope).await
        }
    }
    // The ordinary create/read path must use the same selected authority, not
    // bypass it via a private Flex storage helper.
    let detached = OrderService::new(db.clone(), mock_non_durable_event_bus()).with_native_runtime(
        Some(rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )),
    );
    let mut localized_input = create_order_input();
    localized_input.metadata = serde_json::json!({"gift_message": "selected"});
    let actor_id = Uuid::new_v4();
    assert!(
        detached
            .create_order(tenant_id, actor_id, localized_input.clone())
            .await
            .is_err()
    );
    assert!(detached.get_order(tenant_id, created.id).await.is_err());
    let forged_service = OrderService::new(db.clone(), mock_non_durable_event_bus())
        .with_native_runtime(Some(rustok_order::OrderServiceRuntime::new(
            Some(std::sync::Arc::new(ForgedProof(
                flex::in_process_attached_values_transaction_port(
                    flex_ports::FlexDonorRegistry::owner_values([("order", "order")])
                        .expect("static fixture donor declarations"),
                ),
            ))),
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        )));
    assert!(
        forged_service
            .create_order(tenant_id, actor_id, localized_input.clone())
            .await
            .is_err()
    );
    let orders = order::Entity::find()
        .filter(order::Column::TenantId.eq(tenant_id))
        .all(&db)
        .await
        .unwrap();
    assert_eq!(
        orders.len(),
        1,
        "failed provider proof must roll back ordinary create"
    );
    let rows = attached::Entity::find()
        .filter(attached::Column::TenantId.eq(tenant_id))
        .all(&db)
        .await
        .unwrap();
    assert!(
        rows.is_empty(),
        "failed provider proof must roll back attached values"
    );
    let next = service
        .create_order(tenant_id, actor_id, localized_input)
        .await
        .unwrap();
    assert_eq!(next.metadata["gift_message"], "selected");
    let read = service.get_order(tenant_id, next.id).await.unwrap();
    assert_eq!(read.metadata["gift_message"], "selected");
    let filter = ListOrdersInput {
        page: 1,
        per_page: 10,
        status: None,
        customer_id: None,
    };
    assert!(
        detached
            .list_orders(tenant_id, filter.clone())
            .await
            .is_err()
    );
    let (items, total) = service.list_orders(tenant_id, filter).await.unwrap();
    assert_eq!(total, 2);
    assert_eq!(
        items
            .iter()
            .find(|item| item.id == next.id)
            .unwrap()
            .metadata["gift_message"],
        "selected"
    );

    let forged = ForgedProof(flex::in_process_attached_values_transaction_port(
        flex_ports::FlexDonorRegistry::owner_values([("order", "order")])
            .expect("static fixture donor declarations"),
    ));
    let txn = db.begin().await.unwrap();
    assert!(
        OrderService::update_flex_attached_values_in_tx(
            &txn,
            &forged,
            tenant_id,
            created.id,
            "en",
            Some(serde_json::json!({"delivery_note":"forged", "gift_message":"never commit"})),
        )
        .await
        .is_err()
    );
    txn.rollback().await.unwrap();
    let stored = order::Entity::find_by_id(created.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert!(stored.metadata.get("delivery_note").is_none());
    assert!(
        flex::load_exact_locale_values(&db, tenant_id, "order", created.id, "en")
            .await
            .unwrap()
            .is_none()
    );

    let txn = db.begin().await.unwrap();
    OrderService::update_flex_attached_values_in_tx(
        &txn,
        flex::in_process_attached_values_transaction_port(
            flex_ports::FlexDonorRegistry::owner_values([("order", "order")])
                .expect("static fixture donor declarations"),
        )
        .as_ref(),
        tenant_id,
        created.id,
        "en",
        Some(serde_json::json!({"delivery_note": "careful", "gift_message": "hello"})),
    )
    .await
    .unwrap();
    txn.commit().await.unwrap();
    let localized = flex::load_exact_locale_values(&db, tenant_id, "order", created.id, "en")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(localized["gift_message"], "hello");
    let txn = db.begin().await.unwrap();
    let result = OrderService::read_flex_attached_values_on(
        &txn,
        flex::in_process_attached_values_transaction_port(
            flex_ports::FlexDonorRegistry::owner_values([("order", "order")])
                .expect("static fixture donor declarations"),
        )
        .as_ref(),
        tenant_id,
        created.id,
        "en",
        "en",
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(result["delivery_note"], "careful");
    assert_eq!(result["gift_message"], "hello");
    assert!(result.get("source").is_none());
    let unadmitted = OrderService::read_flex_attached_values_on(
        &txn,
        flex::in_process_attached_values_transaction_port(
            flex_ports::FlexDonorRegistry::owner_values([("order", "order")]).unwrap(),
        )
        .as_ref(),
        tenant_id,
        created.id,
        "gd",
        "fr-CA",
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(unadmitted, serde_json::json!({"delivery_note":"careful"}));
    txn.rollback().await.unwrap();

    if db.get_database_backend() == DbBackend::Postgres {
        let schema_tx = db.begin().await.unwrap();
        let blocker: i32 = schema_tx
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT pg_backend_pid() AS pid",
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "pid")
            .unwrap();
        schema_tx
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE order_field_definitions SET position = position + 1 WHERE tenant_id = $1",
                [tenant_id.into()],
            ))
            .await
            .unwrap();
        let peer = db.clone();
        let id = created.id;
        let pending = tokio::spawn(async move {
            let tx = peer.begin().await.unwrap();
            let port = flex::in_process_attached_values_transaction_port(
                flex_ports::FlexDonorRegistry::owner_values([("order", "order")]).unwrap(),
            );
            let result = OrderService::update_flex_attached_values_in_tx(
                &tx, port.as_ref(), tenant_id, id, "en",
                Some(serde_json::json!({"delivery_note":"must rollback", "gift_message":"must rollback"})),
            ).await;
            tx.rollback().await.unwrap();
            result
        });
        rustok_test_utils::db::wait_for_postgres_blocked_statement(
            &db,
            blocker,
            "flex_field_definition_cache_generation WHERE id = 1 FOR SHARE",
        )
        .await;
        schema_tx.commit().await.unwrap();
        let error = pending.await.unwrap().unwrap_err();
        assert!(
            error
                .to_string()
                .contains("schema changed during owner write")
        );
        let row = order::Entity::find_by_id(created.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.metadata["delivery_note"], "careful");
        assert_eq!(
            flex::load_exact_locale_values(&db, tenant_id, "order", created.id, "en")
                .await
                .unwrap()
                .unwrap()["gift_message"],
            "hello"
        );
    }

    let txn = db.begin().await.unwrap();
    assert!(matches!(
        OrderService::delete_flex_attached_values_in_tx(&txn, flex::in_process_attached_values_transaction_port(flex_ports::FlexDonorRegistry::owner_values([("order", "order")]).expect("static fixture donor declarations")).as_ref(), Uuid::new_v4(), created.id).await,
        Err(rustok_core::field_schema::FlexError::NotFound(id)) if id == created.id
    ));
    txn.rollback().await.unwrap();

    let txn = db.begin().await.unwrap();
    OrderService::delete_flex_attached_values_in_tx(
        &txn,
        flex::in_process_attached_values_transaction_port(
            flex_ports::FlexDonorRegistry::owner_values([("order", "order")])
                .expect("static fixture donor declarations"),
        )
        .as_ref(),
        tenant_id,
        created.id,
    )
    .await
    .unwrap();
    txn.commit().await.unwrap();
    let stored = order::Entity::find_by_id(created.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.metadata["source"], "order-test");
    assert!(stored.metadata.get("delivery_note").is_none());
    assert!(
        flex::load_exact_locale_values(&db, tenant_id, "order", created.id, "en")
            .await
            .unwrap()
            .is_none()
    );

    // With only a localized active definition, normalize an identical legacy
    // inline copy even when the prepared shared envelope is absent.
    let shared_definition = order_field_definitions::Entity::find()
        .filter(order_field_definitions::Column::TenantId.eq(tenant_id))
        .filter(order_field_definitions::Column::FieldKey.eq("delivery_note"))
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let mut shared_definition: order_field_definitions::ActiveModel = shared_definition.into();
    shared_definition.is_active = Set(false);
    shared_definition.update(&db).await.unwrap();
    let row = order::Entity::find_by_id(next.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let mut row: order::ActiveModel = row.into();
    row.metadata = Set(serde_json::json!({"gift_message":"selected"}));
    row.update(&db).await.unwrap();
    let txn = db.begin().await.unwrap();
    OrderService::update_flex_attached_values_in_tx(
        &txn,
        flex::in_process_attached_values_transaction_port(
            flex_ports::FlexDonorRegistry::owner_values([("order", "order")]).unwrap(),
        )
        .as_ref(),
        tenant_id,
        next.id,
        "en",
        Some(serde_json::json!({"gift_message":"changed"})),
    )
    .await
    .unwrap();
    txn.commit().await.unwrap();
    let row = order::Entity::find_by_id(next.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.metadata, serde_json::json!({}));
    assert_eq!(
        flex::load_exact_locale_values(&db, tenant_id, "order", next.id, "en")
            .await
            .unwrap()
            .unwrap()["gift_message"],
        "changed"
    );
}

#[tokio::test]
async fn create_order_applies_defaults_and_splits_localized_values() {
    let db = setup_test_db().await;
    support::ensure_order_schema(&db).await;
    let service = selected_order_service(db.clone());
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();

    insert_order_field_definition(
        &db,
        tenant_id,
        "delivery_note",
        false,
        false,
        Some(serde_json::json!("pack carefully")),
        0,
    )
    .await;
    insert_order_field_definition(&db, tenant_id, "gift_message", true, false, None, 1).await;

    let created = service
        .create_order(
            tenant_id,
            actor_id,
            CreateOrderInput {
                metadata: serde_json::json!({
                    "locale": "de-DE",
                    "gift_message": "Danke",
                    "source": "order-test",
                    "unknown_custom": "drop-me"
                }),
                ..create_order_input()
            },
        )
        .await
        .expect("order should be created");

    assert_eq!(created.metadata["gift_message"], serde_json::json!("Danke"));
    assert_eq!(
        created.metadata["delivery_note"],
        serde_json::json!("pack carefully")
    );
    assert_eq!(created.metadata["source"], serde_json::json!("order-test"));
    assert_eq!(
        created.metadata["unknown_custom"],
        serde_json::json!("drop-me")
    );

    let stored_order = order::Entity::find_by_id(created.id)
        .one(&db)
        .await
        .expect("stored order query should succeed")
        .expect("stored order should exist");
    assert_eq!(
        stored_order.metadata,
        serde_json::json!({
            "locale": "de-DE",
            "source": "order-test",
            "unknown_custom": "drop-me",
            "delivery_note": "pack carefully"
        })
    );

    let localized_rows = attached::Entity::find()
        .filter(attached::Column::TenantId.eq(tenant_id))
        .filter(attached::Column::EntityType.eq("order"))
        .filter(attached::Column::EntityId.eq(created.id))
        .all(&db)
        .await
        .expect("localized rows query should succeed");
    assert_eq!(localized_rows.len(), 1);
    assert_eq!(localized_rows[0].field_key, "gift_message");
    assert_eq!(localized_rows[0].locale, "de-DE");
    assert_eq!(localized_rows[0].value, serde_json::json!("Danke"));
}

#[tokio::test]
async fn create_order_rejects_missing_required_custom_field() {
    let db = setup_test_db().await;
    support::ensure_order_schema(&db).await;
    let service = selected_order_service(db.clone());
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();

    insert_order_field_definition(&db, tenant_id, "gift_message", true, true, None, 0).await;

    let error = service
        .create_order(
            tenant_id,
            actor_id,
            CreateOrderInput {
                metadata: serde_json::json!({
                    "locale": "de-DE",
                    "source": "order-test"
                }),
                ..create_order_input()
            },
        )
        .await
        .expect_err("order creation should fail without required custom field");

    match error {
        OrderError::Validation(message) => {
            assert!(
                message.contains("Custom field validation failed"),
                "unexpected error: {message}"
            );
        }
        other => panic!("expected validation error, got {other:?}"),
    }
}

#[tokio::test]
async fn order_return_lifecycle_completes_and_rejects_second_transition() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();
    let order = service
        .create_order(tenant_id, actor_id, create_order_input())
        .await
        .expect("order should be created");
    let created_return = service
        .create_return(
            tenant_id,
            actor_id,
            order.id,
            "order-service-test-create_return-15",
            CreateOrderReturnInput {
                reason: Some("damaged".to_string()),
                note: None,
                items: Vec::new(),
                metadata: serde_json::json!({ "source": "lifecycle-test" }),
            },
        )
        .await
        .expect("return should be created");

    let completed = service
        .complete_return(
            tenant_id,
            actor_id,
            created_return.id,
            "order-service-test-complete_return-5",
            rustok_order::dto::CompleteOrderReturnInput {
                resolution_type: Some(" refund ".to_string()),
                refund_id: Some(Uuid::new_v4()),
                order_change_id: None,
                metadata: serde_json::json!({ "completed_by": "admin" }),
            },
        )
        .await
        .expect("return should complete");

    assert_eq!(completed.status, "completed");
    assert!(completed.completed_at.is_some());
    assert_eq!(completed.resolution_type.as_deref(), Some("refund"));
    assert!(completed.refund_id.is_some());
    assert_eq!(completed.order_change_id, None);
    assert_eq!(completed.metadata["source"], "lifecycle-test");
    assert_eq!(completed.metadata["completed_by"], "admin");

    let error = service
        .cancel_return(
            tenant_id,
            actor_id,
            created_return.id,
            "order-service-test-cancel_return-1",
            rustok_order::dto::CancelOrderReturnInput {
                reason: Some("duplicate".to_string()),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap_err();
    match error {
        OrderError::InvalidTransition { from, to } => {
            assert_eq!(from, "completed");
            assert_eq!(to, "cancelled");
        }
        other => panic!("expected invalid return transition, got {other:?}"),
    }
}

#[tokio::test]
async fn order_return_lifecycle_cancels_and_show_is_tenant_scoped() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let other_tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let order = service
        .create_order(tenant_id, actor_id, create_order_input())
        .await
        .expect("order should be created");
    let created_return = service
        .create_return(
            tenant_id,
            actor_id,
            order.id,
            "order-service-test-create_return-16",
            CreateOrderReturnInput {
                reason: Some("wrong size".to_string()),
                note: None,
                items: Vec::new(),
                metadata: serde_json::json!({ "source": "cancel-test" }),
            },
        )
        .await
        .expect("return should be created");

    let shown = service
        .get_return(tenant_id, created_return.id)
        .await
        .expect("return should be readable by tenant");
    assert_eq!(shown.id, created_return.id);

    let cancelled = service
        .cancel_return(
            tenant_id,
            actor_id,
            created_return.id,
            "order-service-test-cancel_return-2",
            rustok_order::dto::CancelOrderReturnInput {
                reason: Some(" customer withdrew ".to_string()),
                metadata: serde_json::json!({ "cancelled_by": "admin" }),
            },
        )
        .await
        .expect("return should cancel");
    assert_eq!(cancelled.status, "cancelled");
    assert_eq!(cancelled.reason.as_deref(), Some("customer withdrew"));
    assert!(cancelled.cancelled_at.is_some());
    assert_eq!(cancelled.metadata["source"], "cancel-test");
    assert_eq!(cancelled.metadata["cancelled_by"], "admin");

    let error = service
        .get_return(other_tenant_id, created_return.id)
        .await
        .unwrap_err();
    match error {
        OrderError::OrderReturnNotFound(id) => assert_eq!(id, created_return.id),
        other => panic!("expected scoped return not found, got {other:?}"),
    }
}

#[tokio::test]
async fn cancel_order_trims_reason_and_normalizes_empty() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();

    let order = service
        .create_order(tenant_id, actor_id, create_order_input())
        .await
        .expect("order should be created");

    let cancelled = service
        .cancel_order(
            tenant_id,
            actor_id,
            order.id,
            Some("   Customer changed their mind   ".to_string()),
        )
        .await
        .expect("order should cancel");
    assert_eq!(cancelled.status, "cancelled");
    assert_eq!(
        cancelled.cancellation_reason.as_deref(),
        Some("Customer changed their mind")
    );
    assert!(cancelled.cancelled_at.is_some());

    // Test cancelling with whitespace-only turns into None
    let order2 = service
        .create_order(tenant_id, actor_id, create_order_input())
        .await
        .expect("order2 should be created");
    let cancelled2 = service
        .cancel_order(
            tenant_id,
            actor_id,
            order2.id,
            Some("   \t\n  ".to_string()),
        )
        .await
        .expect("order2 should cancel");
    assert_eq!(cancelled2.status, "cancelled");
    assert_eq!(cancelled2.cancellation_reason, None);

    // Test cancelling with too long reason (> 500 chars) fails validation
    let order3 = service
        .create_order(tenant_id, actor_id, create_order_input())
        .await
        .expect("order3 should be created");
    let err = service
        .cancel_order(tenant_id, actor_id, order3.id, Some("x".repeat(501)))
        .await
        .unwrap_err();
    assert!(
        matches!(err, OrderError::Validation(msg) if msg.contains("cancellation reason must not exceed 500 characters"))
    );
}

#[tokio::test]
async fn deliver_order_trims_signature_and_validates_bounds() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();

    let order = service
        .create_order(tenant_id, actor_id, create_order_input())
        .await
        .expect("order should be created");
    service
        .confirm_order(tenant_id, actor_id, order.id)
        .await
        .expect("confirm");
    service
        .mark_paid(
            tenant_id,
            actor_id,
            order.id,
            "pay_1".to_string(),
            "card".to_string(),
        )
        .await
        .expect("mark_paid");
    service
        .ship_order(
            tenant_id,
            actor_id,
            order.id,
            "trk_1".to_string(),
            "carrier".to_string(),
        )
        .await
        .expect("ship");

    let delivered = service
        .deliver_order(
            tenant_id,
            actor_id,
            order.id,
            Some("  Jane Doe (Front Desk)  ".to_string()),
        )
        .await
        .expect("deliver");
    assert_eq!(delivered.status, "delivered");
    assert_eq!(
        delivered.delivered_signature.as_deref(),
        Some("Jane Doe (Front Desk)")
    );

    // Test > 255 chars validation
    let order2 = service
        .create_order(tenant_id, actor_id, create_order_input())
        .await
        .expect("order2");
    service
        .confirm_order(tenant_id, actor_id, order2.id)
        .await
        .unwrap();
    service
        .mark_paid(
            tenant_id,
            actor_id,
            order2.id,
            "p".to_string(),
            "c".to_string(),
        )
        .await
        .unwrap();
    service
        .ship_order(
            tenant_id,
            actor_id,
            order2.id,
            "t".to_string(),
            "c".to_string(),
        )
        .await
        .unwrap();
    let err = service
        .deliver_order(tenant_id, actor_id, order2.id, Some("s".repeat(256)))
        .await
        .unwrap_err();
    assert!(
        matches!(err, OrderError::Validation(msg) if msg.contains("delivered_signature must not exceed 255 characters"))
    );
}

#[tokio::test]
async fn mark_paid_and_ship_order_validate_bounds_and_trim() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();

    let order = service
        .create_order(tenant_id, actor_id, create_order_input())
        .await
        .expect("order should be created");
    service
        .confirm_order(tenant_id, actor_id, order.id)
        .await
        .expect("confirm");

    // Rejects empty / whitespace payment_id
    let empty_err = service
        .mark_paid(
            tenant_id,
            actor_id,
            order.id,
            "   ".to_string(),
            "card".to_string(),
        )
        .await
        .unwrap_err();
    assert!(matches!(empty_err, OrderError::Validation(_)));

    // Rejects > 100 char payment_id
    let long_err = service
        .mark_paid(
            tenant_id,
            actor_id,
            order.id,
            "p".repeat(101),
            "card".to_string(),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(long_err, OrderError::Validation(msg) if msg.contains("payment_id must not exceed 100 characters"))
    );

    // Rejects > 100 char payment_method
    let long_method_err = service
        .mark_paid(
            tenant_id,
            actor_id,
            order.id,
            "p1".to_string(),
            "m".repeat(101),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(long_method_err, OrderError::Validation(msg) if msg.contains("payment_method must not exceed 100 characters"))
    );

    // Trims whitespace on payment_id & payment_method
    let paid = service
        .mark_paid(
            tenant_id,
            actor_id,
            order.id,
            "  pay_999  ".to_string(),
            "  stripe  ".to_string(),
        )
        .await
        .expect("mark paid");
    assert_eq!(paid.payment_id.as_deref(), Some("pay_999"));
    assert_eq!(paid.payment_method.as_deref(), Some("stripe"));

    // Ship: rejects empty tracking_number
    let empty_track = service
        .ship_order(
            tenant_id,
            actor_id,
            order.id,
            "  ".to_string(),
            "dhl".to_string(),
        )
        .await
        .unwrap_err();
    assert!(matches!(empty_track, OrderError::Validation(_)));

    // Ship: rejects > 100 chars
    let long_track = service
        .ship_order(
            tenant_id,
            actor_id,
            order.id,
            "t".repeat(101),
            "dhl".to_string(),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(long_track, OrderError::Validation(msg) if msg.contains("tracking_number must not exceed 100 characters"))
    );

    // Ship: trims tracking_number and carrier
    let shipped = service
        .ship_order(
            tenant_id,
            actor_id,
            order.id,
            "  TRACK-42  ".to_string(),
            "  fedex  ".to_string(),
        )
        .await
        .expect("ship");
    assert_eq!(shipped.tracking_number.as_deref(), Some("TRACK-42"));
    assert_eq!(shipped.carrier.as_deref(), Some("fedex"));
}

#[tokio::test]
async fn list_orders_matches_status_case_insensitively() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    support::seed_project(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();

    let order1 = service
        .create_order(tenant_id, actor_id, create_order_input())
        .await
        .expect("order1");
    let order2 = service
        .create_order(tenant_id, actor_id, create_order_input())
        .await
        .expect("order2");
    service
        .confirm_order(tenant_id, actor_id, order2.id)
        .await
        .expect("confirm order2");

    // Filter with uppercase "PENDING"
    let (pending_orders, total_pending) = service
        .list_orders(
            tenant_id,
            ListOrdersInput {
                page: 1,
                per_page: 10,
                status: Some("  PENDING  ".to_string()),
                customer_id: None,
            },
        )
        .await
        .expect("list pending");
    assert_eq!(total_pending, 1);
    assert_eq!(pending_orders.len(), 1);
    assert_eq!(pending_orders[0].id, order1.id);

    // Filter with mixed case "Confirmed"
    let (confirmed_orders, total_confirmed) = service
        .list_orders(
            tenant_id,
            ListOrdersInput {
                page: 1,
                per_page: 10,
                status: Some("Confirmed".to_string()),
                customer_id: None,
            },
        )
        .await
        .expect("list confirmed");
    assert_eq!(total_confirmed, 1);
    assert_eq!(confirmed_orders.len(), 1);
    assert_eq!(confirmed_orders[0].id, order2.id);
}

#[tokio::test]
async fn selected_native_channel_policy_admits_order_and_freezes_checkout_language() {
    use rustok_channel::entities::channel;
    use rustok_channel_ports::{
        CHANNEL_LOCALE_POLICY_KEY, ChannelLocaleConfiguration, ChannelLocalePolicy,
    };
    use rustok_order::entities::order_line_item_translation;
    use sea_orm::{PaginatorTrait, Schema};
    let db = setup_test_db().await;
    support::ensure_order_schema(&db).await;
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    support::seed_project(&db, tenant).await;
    let schema = Schema::new(db.get_database_backend());
    db.execute_raw(
        db.get_database_backend()
            .build(&schema.create_table_from_entity(channel::Entity)),
    )
    .await
    .unwrap();
    let channel_id = Uuid::new_v4();
    let sr = rustok_api::RuntimeLocale::new("sr-Latn-RS").unwrap();
    let en = rustok_api::RuntimeLocale::new("en").unwrap();
    let now = Utc::now().fixed_offset();
    let config = ChannelLocaleConfiguration {
        revision: 1,
        policy: ChannelLocalePolicy {
            default_locale: sr.clone(),
            locales: vec![sr.clone(), en.clone()],
            fallbacks: Default::default(),
        },
    };
    channel::ActiveModel {
        id: Set(channel_id),
        tenant_id: Set(tenant),
        slug: Set("shop".into()),
        is_active: Set(true),
        is_default: Set(true),
        settings: Set(serde_json::json!({(CHANNEL_LOCALE_POLICY_KEY): config})),
        created_at: Set(now),
        updated_at: Set(now),
    }
    .insert(&db)
    .await
    .unwrap();
    let native = rustok_channel::locale_policy::in_process_channel_locale_policy_transaction_port();
    let selected = rustok_order::OrderServiceRuntime::new(None, Some(native));
    let service = selected.service(db.clone(), mock_non_durable_event_bus());
    let created = service
        .create_order_with_channel(
            tenant,
            actor,
            create_order_input(),
            Some(channel_id),
            Some("shop".into()),
        )
        .await
        .unwrap();
    assert_eq!(created.metadata["locale"], "sr-Latn-RS");
    let rows = order_line_item_translation::Entity::find()
        .all(&db)
        .await
        .unwrap();
    assert_eq!(rows.len(), created.line_items.len());
    assert!(rows.iter().all(|row| row.locale == "sr-Latn-RS"));

    let config = ChannelLocaleConfiguration {
        revision: 2,
        policy: ChannelLocalePolicy {
            default_locale: en.clone(),
            locales: vec![en],
            fallbacks: Default::default(),
        },
    };
    let mut row: channel::ActiveModel = channel::Entity::find_by_id(channel_id)
        .one(&db)
        .await
        .unwrap()
        .unwrap()
        .into();
    row.settings = Set(serde_json::json!({(CHANNEL_LOCALE_POLICY_KEY): config}));
    row.update(&db).await.unwrap();
    let before = order::Entity::find().count(&db).await.unwrap();
    for metadata in [
        serde_json::json!({"locale": "sr-Latn-RS"}),
        serde_json::json!({"locale": "und"}),
        serde_json::json!({"locale": {"invalid": true}}),
    ] {
        let mut input = create_order_input();
        input.metadata = metadata;
        assert!(matches!(
            service
                .create_order_with_channel(
                    tenant,
                    actor,
                    input,
                    Some(channel_id),
                    Some("shop".into())
                )
                .await,
            Err(OrderError::Validation(_))
        ));
    }
    assert!(
        service
            .create_order_with_channel(
                tenant,
                actor,
                create_order_input(),
                Some(channel_id),
                Some("foreign".into())
            )
            .await
            .is_err()
    );
    let withheld = OrderService::new(db.clone(), mock_non_durable_event_bus());
    assert!(
        withheld
            .create_order_with_channel(
                tenant,
                actor,
                create_order_input(),
                Some(channel_id),
                Some("shop".into())
            )
            .await
            .is_err()
    );
    assert_eq!(order::Entity::find().count(&db).await.unwrap(), before);
    assert_eq!(
        withheld
            .get_order(tenant, created.id)
            .await
            .unwrap()
            .metadata["locale"],
        "sr-Latn-RS"
    );
    assert_eq!(
        withheld
            .confirm_order(tenant, actor, created.id)
            .await
            .unwrap()
            .id,
        created.id
    );
    let mut explicit = create_order_input();
    explicit.metadata = serde_json::json!({"locale":"sr-Latn-RS"});
    let detached = withheld
        .create_order(tenant, actor, explicit)
        .await
        .unwrap();
    assert_eq!(detached.metadata["locale"], "sr-Latn-RS");
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "UPDATE tenants SET is_active = 0 WHERE id = ?1",
        [tenant.into()],
    ))
    .await
    .unwrap();
    assert!(
        withheld
            .create_order(tenant, actor, create_order_input())
            .await
            .is_err()
    );
    assert_eq!(order::Entity::find().count(&db).await.unwrap(), before + 1);
}
