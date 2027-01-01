//! Persistence regression sources for the registered inventory_service_test target.
//! These are deliberately not executed by the agent; the maintainer runs this target.

use super::*;
use rustok_inventory_ports::{
    InventoryIdentityReservationAdoptionItem, InventoryIdentityReservationAdoptionRequest,
    InventoryReservationIdentityPort,
};
use sea_orm::{ActiveModelTrait, QueryOrder, Set, TransactionTrait};
use std::sync::Arc;

struct AdoptionStock {
    db: DatabaseConnection,
    port: Arc<dyn InventoryReservationIdentityPort>,
    tenant_id: Uuid,
    request: InventoryIdentityReservationAdoptionRequest,
}

impl AdoptionStock {
    fn context(&self) -> PortContext {
        inventory_port_context(self.tenant_id, "immutable-checkout-adoption", true)
    }

    async fn rows(&self) -> Vec<entities::reservation_item::Model> {
        entities::reservation_item::Entity::find()
            .filter(
                entities::reservation_item::Column::Id
                    .is_in(self.request.items.iter().map(|item| item.reservation_id)),
            )
            .order_by_asc(entities::reservation_item::Column::Id)
            .all(&self.db)
            .await
            .unwrap()
    }

    async fn levels(&self) -> Vec<entities::inventory_level::Model> {
        let item = entities::inventory_item::Entity::find()
            .filter(
                entities::inventory_item::Column::VariantId.eq(self.request.items[0].variant_id),
            )
            .one(&self.db)
            .await
            .unwrap()
            .unwrap();
        entities::inventory_level::Entity::find()
            .filter(entities::inventory_level::Column::InventoryItemId.eq(item.id))
            .order_by_asc(entities::inventory_level::Column::Id)
            .all(&self.db)
            .await
            .unwrap()
    }
}

async fn adoption_stock(count: usize) -> AdoptionStock {
    let (db, service, catalog) = setup().await;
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
    let (_, variant_id) = create_test_product(&catalog, tenant_id).await;
    service
        .set_inventory(tenant_id, Uuid::new_v4(), variant_id, 50)
        .await
        .unwrap();
    let port = in_process_inventory_reservation_identity_port(
        crate::product_reference::transaction(),
        db.clone(),
        support::outbox_event_bus(&db),
    );
    let operation_id = Uuid::new_v4();
    let cart_id = Uuid::new_v4();
    let mut items = Vec::new();
    for index in 0..count {
        let reservation_id = Uuid::new_v4();
        let cart_line_item_id = Uuid::new_v4();
        let external_id = format!("checkout:{operation_id}:line:{cart_line_item_id}");
        let quantity = i32::try_from(index).unwrap() + 3;
        let saved = port
            .reserve_inventory_by_identity(
                inventory_port_context(tenant_id, &external_id, true),
                InventoryIdentityReservationRequest {
                    reservation_id,
                    external_id: external_id.clone(),
                    variant_id,
                    quantity,
                    line_item_id: Some(cart_line_item_id),
                    metadata: serde_json::json!({
                        "source": "checkout_operation",
                        "checkout_operation_id": operation_id,
                        "cart_id": cart_id,
                        "cart_line_item_id": cart_line_item_id,
                        "snapshot_hash": "frozen-checkout-snapshot",
                    }),
                },
            )
            .await
            .unwrap();
        items.push(InventoryIdentityReservationAdoptionItem {
            reservation_id,
            external_id,
            variant_id,
            quantity,
            location_id: saved.location_id,
            cart_line_item_id,
            order_line_item_id: Uuid::new_v4(),
        });
    }
    AdoptionStock {
        db,
        port,
        tenant_id,
        request: InventoryIdentityReservationAdoptionRequest {
            checkout_operation_id: operation_id,
            cart_id,
            order_id: Uuid::new_v4(),
            items,
        },
    }
}

#[tokio::test]
async fn owner_adoption_and_exact_replay_preserve_allocations_quantities_and_timestamps() {
    let stock = adoption_stock(2).await;
    let before_levels = stock.levels().await;
    let before_rows = stock.rows().await;
    let first = stock
        .port
        .adopt_inventory_by_identity(stock.context(), stock.request.clone())
        .await
        .unwrap();
    assert_eq!(
        first.checkout_operation_id,
        stock.request.checkout_operation_id
    );
    assert_eq!(first.cart_id, stock.request.cart_id);
    assert_eq!(first.order_id, stock.request.order_id);
    assert_eq!(first.items, stock.request.items);
    let adopted = stock.rows().await;
    assert_eq!(adopted.len(), before_rows.len());
    for (before, after) in before_rows.iter().zip(&adopted) {
        let binding = stock
            .request
            .items
            .iter()
            .find(|item| item.reservation_id == after.id)
            .unwrap();
        assert_eq!(after.line_item_id, Some(binding.order_line_item_id));
        assert_eq!(after.id, before.id);
        assert_eq!(after.inventory_item_id, before.inventory_item_id);
        assert_eq!(after.location_id, before.location_id);
        assert_eq!(after.external_id, before.external_id);
        assert_eq!(after.quantity, before.quantity);
        assert_eq!(after.created_at, before.created_at);
        assert_eq!(after.deleted_at, before.deleted_at);
        for key in [
            "source",
            "checkout_operation_id",
            "cart_id",
            "cart_line_item_id",
            "snapshot_hash",
            "allocated_channel_slug",
        ] {
            assert_eq!(after.metadata.get(key), before.metadata.get(key));
        }
        assert_eq!(
            after.metadata["order_id"],
            serde_json::json!(stock.request.order_id)
        );
        assert_eq!(
            after.metadata["order_line_item_id"],
            serde_json::json!(binding.order_line_item_id)
        );
    }
    let replay = stock
        .port
        .adopt_inventory_by_identity(stock.context(), stock.request.clone())
        .await
        .unwrap();
    assert_eq!(replay, first);
    assert_eq!(stock.rows().await, adopted);
    assert_eq!(stock.levels().await, before_levels);
}

#[tokio::test]
async fn invalid_binding_or_foreign_tenant_never_partially_adopts_the_batch() {
    let stock = adoption_stock(2).await;
    let before_rows = stock.rows().await;
    let before_levels = stock.levels().await;
    for field in 0..7 {
        let mut bad = stock.request.clone();
        match field {
            0 => bad.items[1].external_id.push_str(":different"),
            1 => bad.items[1].quantity += 1,
            2 => bad.items[1].location_id = Uuid::new_v4(),
            3 => bad.items[1].variant_id = Uuid::new_v4(),
            4 => bad.items[1].cart_line_item_id = Uuid::new_v4(),
            5 => bad.checkout_operation_id = Uuid::new_v4(),
            6 => bad.cart_id = Uuid::new_v4(),
            _ => unreachable!(),
        }
        assert!(
            stock
                .port
                .adopt_inventory_by_identity(stock.context(), bad)
                .await
                .is_err()
        );
        assert_eq!(stock.rows().await, before_rows);
        assert_eq!(stock.levels().await, before_levels);
    }
    let foreign = inventory_port_context(Uuid::new_v4(), "foreign-adoption", true);
    let error = stock
        .port
        .adopt_inventory_by_identity(foreign, stock.request.clone())
        .await
        .unwrap_err();
    assert_eq!(error.code, "inventory.variant_not_found");
    assert_eq!(stock.rows().await, before_rows);
    assert_eq!(stock.levels().await, before_levels);
}

#[tokio::test]
async fn owner_adoption_retains_hidden_archived_allocation_without_channel_reselection() {
    let stock = adoption_stock(1).await;
    let location = entities::stock_location::Entity::find_by_id(stock.request.items[0].location_id)
        .one(&stock.db)
        .await
        .unwrap()
        .unwrap();
    let mut active: entities::stock_location::ActiveModel = location.into();
    active.metadata =
        Set(serde_json::json!({"channel_visibility": {"allowed_channel_slugs": ["mobile"]}}));
    active.deleted_at = Set(Some(chrono::Utc::now().into()));
    active.update(&stock.db).await.unwrap();
    let levels = stock.levels().await;
    let mut context = stock.context();
    context.channel = Some("web".to_string());
    let first = stock
        .port
        .adopt_inventory_by_identity(context.clone(), stock.request.clone())
        .await
        .unwrap();
    assert_eq!(
        first.items[0].location_id,
        stock.request.items[0].location_id
    );
    let replay = stock
        .port
        .adopt_inventory_by_identity(context, stock.request.clone())
        .await
        .unwrap();
    assert_eq!(replay, first);
    assert_eq!(stock.levels().await, levels);
}

#[tokio::test]
async fn adopted_identity_cannot_be_rebound_to_another_order_or_line() {
    let stock = adoption_stock(2).await;
    stock
        .port
        .adopt_inventory_by_identity(stock.context(), stock.request.clone())
        .await
        .unwrap();
    let adopted = stock.rows().await;
    let levels = stock.levels().await;
    for field in 0..2 {
        let mut bad = stock.request.clone();
        if field == 0 {
            bad.order_id = Uuid::new_v4();
        } else {
            bad.items[1].order_line_item_id = Uuid::new_v4();
        }
        let error = stock
            .port
            .adopt_inventory_by_identity(stock.context(), bad)
            .await
            .unwrap_err();
        assert_eq!(error.code, "inventory.adoption_identity_conflict");
        assert_eq!(stock.rows().await, adopted);
        assert_eq!(stock.levels().await, levels);
    }
}

#[tokio::test]
async fn released_binding_refuses_the_entire_adoption_without_reallocating() {
    let stock = adoption_stock(2).await;
    let released = &stock.request.items[1];
    stock
        .port
        .release_inventory_by_identity(
            stock.context(),
            InventoryIdentityReservationReleaseRequest {
                variant_id: released.variant_id,
                reservation_id: released.reservation_id,
                external_id: released.external_id.clone(),
                expected_quantity: released.quantity,
                expected_location_id: Some(released.location_id),
                expected_line_item_id: Some(released.cart_line_item_id),
            },
        )
        .await
        .unwrap();
    let before_rows = stock.rows().await;
    let before_levels = stock.levels().await;
    let error = stock
        .port
        .adopt_inventory_by_identity(stock.context(), stock.request.clone())
        .await
        .unwrap_err();
    assert_eq!(error.code, "inventory.adoption_identity_conflict");
    assert_eq!(stock.rows().await, before_rows);
    assert_eq!(stock.levels().await, before_levels);
}

#[tokio::test]
async fn partially_shipped_reservation_is_not_restored_by_an_adoption_replay() {
    let stock = adoption_stock(2).await;
    stock
        .port
        .adopt_inventory_by_identity(stock.context(), stock.request.clone())
        .await
        .unwrap();
    let txn = stock.db.begin().await.unwrap();
    let runtime = rustok_inventory::shipment_stock::InventoryShipmentRuntime::in_process(
        crate::product_reference::transaction(),
        stock.db.clone(),
        support::outbox_event_bus(&stock.db),
    );
    runtime
        .apply_in_tx(
            &txn,
            &stock
                .context()
                .with_idempotency_key("native-shipment-before-adoption-replay"),
            &rustok_inventory_ports::ShipmentStockBatch {
                order_id: stock.request.order_id,
                fulfillment_id: Uuid::new_v4(),
                lines: vec![rustok_inventory_ports::ShipmentStockLine {
                    fulfillment_item_id: Uuid::new_v4(),
                    order_line_item_id: stock.request.items[0].order_line_item_id,
                    variant_id: Some(stock.request.items[0].variant_id),
                    fulfillment_quantity: stock.request.items[0].quantity,
                    shipped_quantity: 0,
                    delivered_quantity: 0,
                    quantity: 1,
                }],
            },
            rustok_inventory_ports::ShipmentStockAction::Ship,
        )
        .await
        .unwrap();
    txn.commit().await.unwrap();
    let before_rows = stock.rows().await;
    let before_levels = stock.levels().await;
    let error = stock
        .port
        .adopt_inventory_by_identity(stock.context(), stock.request.clone())
        .await
        .unwrap_err();
    assert_eq!(error.code, "inventory.adoption_identity_conflict");
    assert_eq!(stock.rows().await, before_rows);
    assert_eq!(stock.levels().await, before_levels);
}

#[tokio::test]
async fn original_release_identity_still_releases_only_its_allocation_after_adoption() {
    let stock = adoption_stock(2).await;
    stock
        .port
        .adopt_inventory_by_identity(stock.context(), stock.request.clone())
        .await
        .unwrap();
    let first = &stock.request.items[0];
    let before_rows = stock.rows().await;
    let before_levels = stock.levels().await;
    let error = stock
        .port
        .release_inventory_by_identity(
            stock.context(),
            InventoryIdentityReservationReleaseRequest {
                variant_id: first.variant_id,
                reservation_id: first.reservation_id,
                external_id: first.external_id.clone(),
                expected_quantity: first.quantity,
                expected_location_id: Some(first.location_id),
                expected_line_item_id: Some(first.cart_line_item_id),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, "inventory.release_line_binding_mismatch");
    assert_eq!(stock.rows().await, before_rows);
    assert_eq!(stock.levels().await, before_levels);
    let released = stock
        .port
        .release_inventory_by_identity(
            stock.context(),
            InventoryIdentityReservationReleaseRequest {
                variant_id: first.variant_id,
                reservation_id: first.reservation_id,
                external_id: first.external_id.clone(),
                expected_quantity: first.quantity,
                expected_location_id: Some(first.location_id),
                expected_line_item_id: Some(first.order_line_item_id),
            },
        )
        .await
        .unwrap();
    assert_eq!(released.released_quantity, first.quantity);
    let second = &stock.request.items[1];
    let surviving = stock
        .rows()
        .await
        .into_iter()
        .find(|row| row.id == second.reservation_id)
        .unwrap();
    assert_eq!(surviving.quantity, second.quantity);
    assert_eq!(surviving.line_item_id, Some(second.order_line_item_id));
    assert_eq!(
        stock
            .levels()
            .await
            .iter()
            .map(|level| level.reserved_quantity)
            .sum::<i32>(),
        second.quantity
    );
}

#[tokio::test]
async fn inconsistent_saved_ledger_refuses_adoption_without_repair_or_stock_movement() {
    let stock = adoption_stock(2).await;
    let level = stock.levels().await.remove(0);
    let mut active: entities::inventory_level::ActiveModel = level.into();
    active.reserved_quantity = Set(0);
    active.update(&stock.db).await.unwrap();
    let before_rows = stock.rows().await;
    let before_levels = stock.levels().await;
    let error = stock
        .port
        .adopt_inventory_by_identity(stock.context(), stock.request.clone())
        .await
        .unwrap_err();
    assert_eq!(error.code, "inventory.adoption_ledger_inconsistent");
    assert_eq!(stock.rows().await, before_rows);
    assert_eq!(stock.levels().await, before_levels);
}

#[tokio::test]
async fn metadata_capacity_refuses_the_whole_batch_without_truncation_or_retry_advice() {
    for filler in ["x", "\u{1f642}"] {
        let stock = adoption_stock(2).await;
        let mut row = stock.rows().await.pop().unwrap();
        row.metadata["retained_payload"] = serde_json::json!("");
        let empty_bytes = serde_json::to_vec(&row.metadata).unwrap().len();
        // The saved metadata fits; adding both target binding UUIDs will not. UTF-8 must be
        // measured in bytes, not characters. Leave less space than one target UUID field.
        let payload = filler.repeat((32 * 1024 - empty_bytes - 32) / filler.len());
        row.metadata["retained_payload"] = serde_json::json!(payload);
        assert!(serde_json::to_vec(&row.metadata).unwrap().len() < 32 * 1024);
        let mut active: entities::reservation_item::ActiveModel = row.clone().into();
        active.metadata = Set(row.metadata);
        active.update(&stock.db).await.unwrap();
        let before_rows = stock.rows().await;
        let before_levels = stock.levels().await;
        let error = stock
            .port
            .adopt_inventory_by_identity(stock.context(), stock.request.clone())
            .await
            .unwrap_err();
        assert_eq!(error.code, "inventory.adoption_metadata_too_large");
        assert_eq!(error.kind, rustok_api::PortErrorKind::Conflict);
        assert!(!error.retryable);
        assert_eq!(stock.rows().await, before_rows);
        assert_eq!(stock.levels().await, before_levels);
    }
}

#[tokio::test]
async fn metadata_exact_sqlite_byte_boundary_adopts_and_replays_without_rewriting_payload() {
    let stock = adoption_stock(1).await;
    let mut row = stock.rows().await.pop().unwrap();
    row.metadata["retained_payload"] = serde_json::json!("");
    let mut target = row.metadata.clone();
    target["order_id"] = serde_json::json!(stock.request.order_id);
    target["order_line_item_id"] = serde_json::json!(stock.request.items[0].order_line_item_id);
    let payload = "x".repeat(32 * 1024 - serde_json::to_vec(&target).unwrap().len());
    row.metadata["retained_payload"] = serde_json::json!(payload);
    let mut active: entities::reservation_item::ActiveModel = row.clone().into();
    active.metadata = Set(row.metadata);
    active.update(&stock.db).await.unwrap();
    stock
        .port
        .adopt_inventory_by_identity(stock.context(), stock.request.clone())
        .await
        .unwrap();
    let adopted = stock.rows().await;
    assert_eq!(
        serde_json::to_vec(&adopted[0].metadata).unwrap().len(),
        32 * 1024
    );
    stock
        .port
        .adopt_inventory_by_identity(stock.context(), stock.request.clone())
        .await
        .unwrap();
    assert_eq!(stock.rows().await, adopted);
}

#[tokio::test]
async fn checkout_release_requires_exact_adoption_and_joins_caller_transaction() {
    use rustok_inventory::reservation_cancellation::release_adopted_checkout_in_tx;
    use rustok_outbox::entity as outbox;

    let stock = adoption_stock(3).await;
    // One other reserved Cart line shares the level but was not adopted into this Order.
    let mut batch = stock.request.clone();
    let other = batch.items.pop().unwrap();
    let events = support::outbox_event_bus(&stock.db);
    let count_events = || {
        outbox::Entity::find()
            .filter(outbox::Column::TenantId.eq(stock.tenant_id))
            .filter(outbox::Column::EventType.eq("inventory.reservation.changed"))
            .all(&stock.db)
    };
    let txn = stock.db.begin().await.unwrap();
    assert!(
        release_adopted_checkout_in_tx(
            &txn,
            &events,
            &stock.context(),
            batch.clone(),
            &crate::product_reference::transaction()
        )
        .await
        .is_err(),
        "Cart reservations cannot be released by Order cancellation"
    );
    txn.rollback().await.unwrap();
    stock
        .port
        .adopt_inventory_by_identity(stock.context(), batch.clone())
        .await
        .unwrap();
    let saved = stock.rows().await;
    let levels_before = stock.levels().await;
    let event_count = count_events().await.unwrap().len();

    // A different Order cannot use a genuine allocation even if it knows all Cart identities.
    let txn = stock.db.begin().await.unwrap();
    let mut wrong_order = batch.clone();
    wrong_order.order_id = Uuid::new_v4();
    assert!(
        release_adopted_checkout_in_tx(
            &txn,
            &events,
            &stock.context(),
            wrong_order,
            &crate::product_reference::transaction()
        )
        .await
        .is_err()
    );
    txn.rollback().await.unwrap();

    let txn = stock.db.begin().await.unwrap();
    let foreign_context = inventory_port_context(Uuid::new_v4(), "foreign-release", true);
    assert!(
        release_adopted_checkout_in_tx(
            &txn,
            &events,
            &foreign_context,
            batch.clone(),
            &crate::product_reference::transaction()
        )
        .await
        .is_err()
    );
    txn.rollback().await.unwrap();

    let other_before = saved
        .iter()
        .find(|row| row.id == other.reservation_id)
        .unwrap();
    let released_quantity: i32 = batch.items.iter().map(|binding| binding.quantity).sum();
    let txn = stock.db.begin().await.unwrap();
    release_adopted_checkout_in_tx(
        &txn,
        &events,
        &stock.context(),
        batch.clone(),
        &crate::product_reference::transaction(),
    )
    .await
    .unwrap();
    txn.rollback().await.unwrap(); // Order status/event failed after Inventory completed.
    assert_eq!(stock.rows().await, saved);
    assert_eq!(stock.levels().await, levels_before);
    assert_eq!(count_events().await.unwrap().len(), event_count);

    let txn = stock.db.begin().await.unwrap();
    release_adopted_checkout_in_tx(
        &txn,
        &events,
        &stock.context(),
        batch.clone(),
        &crate::product_reference::transaction(),
    )
    .await
    .unwrap();
    txn.commit().await.unwrap();
    let after = stock.rows().await;
    assert_eq!(
        after
            .iter()
            .find(|row| row.id == other.reservation_id)
            .unwrap(),
        other_before
    );
    for row in after.iter().filter(|row| row.id != other.reservation_id) {
        assert_eq!(row.quantity, 0);
        assert!(row.deleted_at.is_some());
        assert_eq!(
            row.metadata,
            saved
                .iter()
                .find(|saved| saved.id == row.id)
                .unwrap()
                .metadata
        );
    }
    let levels_after = stock.levels().await;
    assert_eq!(
        levels_after[0].stocked_quantity,
        levels_before[0].stocked_quantity
    );
    assert_eq!(
        levels_after[0].reserved_quantity,
        levels_before[0].reserved_quantity - released_quantity
    );
    assert_eq!(count_events().await.unwrap().len(), event_count + 1);

    let txn = stock.db.begin().await.unwrap();
    assert!(
        release_adopted_checkout_in_tx(
            &txn,
            &events,
            &stock.context(),
            batch,
            &crate::product_reference::transaction()
        )
        .await
        .is_err()
    );
    txn.rollback().await.unwrap();
    assert_eq!(stock.levels().await, levels_after);
    assert_eq!(count_events().await.unwrap().len(), event_count + 1);
}

#[tokio::test]
async fn completed_checkout_cancellation_rolls_back_journal_inventory_and_order() {
    mounted_checkout_cancellation(true).await;
}

#[tokio::test]
async fn incomplete_checkout_cancellation_keeps_trigger_release() {
    mounted_checkout_cancellation(false).await;
}

async fn mounted_checkout_cancellation(completed: bool) {
    use rustok_commerce::{
        OrderCancellationOrchestrator,
        dto::StoreContextResponse,
        entities::{checkout_inventory_reservation as journal, checkout_operation},
        services::{CheckoutOrderPlanJournal, CheckoutOrderPlanPayload},
    };
    use rustok_order::{
        CancelOrderRequest, CreateOrderInput, CreateOrderLineItemInput,
        OrderLineFulfillmentRequirement, OrderService,
    };
    use rustok_outbox::entity as outbox;
    use sea_orm::ConnectionTrait;

    let mut stock = adoption_stock(2).await;
    // Test the actual schema cutover. The lightweight fixture built the current entity shape.
    stock
        .db
        .execute_unprepared("ALTER TABLE checkout_operations DROP COLUMN inventory_cancelled_at")
        .await
        .unwrap();
    let manager = sea_orm_migration::SchemaManager::new(&stock.db);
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
            .unwrap();
    }
    let events = support::outbox_event_bus(&stock.db);
    let orders = OrderService::new(stock.db.clone(), events.clone()).with_native_runtime(Some(
        rustok_order::OrderServiceRuntime::new(
            None,
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        ),
    ));
    let actor_id = Uuid::new_v4();
    let operation_id = stock.request.checkout_operation_id;
    let snapshot_hash = "a1".repeat(32);
    let metadata = serde_json::json!({
        "checkout": { "operation_id": operation_id, "snapshot_hash": snapshot_hash }
    });
    let input = CreateOrderInput {
        customer_id: None,
        currency_code: "USD".into(),
        shipping_total: Decimal::ZERO,
        line_items: stock.request.items.iter().map(|item| CreateOrderLineItemInput {
            product_id: None,
            variant_id: Some(item.variant_id),
            fulfillment_requirement: OrderLineFulfillmentRequirement::Physical,
            shipping_profile_slug: Some("default".into()),
            seller_id: None,
            sku: None,
            title: "Reserved item".into(),
            quantity: item.quantity,
            unit_price: Decimal::ONE,
            metadata: serde_json::json!({ "checkout": { "cart_line_item_id": item.cart_line_item_id } }),
        }).collect(),
        adjustments: Vec::new(),
        tax_lines: Vec::new(),
        metadata: metadata.clone(),
    };
    let order = orders
        .create_order(stock.tenant_id, actor_id, input.clone())
        .await
        .unwrap();
    let now = chrono::Utc::now().fixed_offset();
    checkout_operation::ActiveModel {
        id: Set(operation_id),
        tenant_id: Set(stock.tenant_id),
        cart_id: Set(stock.request.cart_id),
        idempotency_key: Set("frozen-checkout".into()),
        request_hash: Set("frozen-request".into()),
        snapshot_hash: Set(Some(snapshot_hash.clone())),
        status: Set("executing".into()),
        stage: Set("cart_locked".into()),
        execution_admission: Set("open".into()),
        admission_epoch: Set(1),
        attempt_count: Set(1),
        created_at: Set(now),
        updated_at: Set(now),
        ..Default::default()
    }
    .insert(&stock.db)
    .await
    .unwrap();
    let payload = CheckoutOrderPlanPayload {
        inventory_owner: "inventory.embedded".into(),
        order_input: input,
        channel_id: None,
        channel_slug: None,
        context: StoreContextResponse {
            region: None,
            locale: "en".into(),
            default_locale: "en".into(),
            available_locales: vec!["en".into()],
            currency_code: Some("USD".into()),
        },
        create_fulfillment: false,
        fulfillment_plans: Vec::new(),
        marketplace_lines: Vec::new(),
        checkout_metadata: metadata,
    };
    CheckoutOrderPlanJournal::new(stock.db.clone())
        .persist(stock.tenant_id, operation_id, snapshot_hash, payload)
        .await
        .unwrap();
    checkout_operation::ActiveModel {
        id: Set(operation_id),
        order_id: Set(Some(order.id)),
        stage: Set("order_created".into()),
        ..Default::default()
    }
    .update(&stock.db)
    .await
    .unwrap();
    stock.request.order_id = order.id;
    for item in &mut stock.request.items {
        item.order_line_item_id = order
            .line_items
            .iter()
            .find(|line| {
                line.metadata["checkout"]["cart_line_item_id"] == item.cart_line_item_id.to_string()
            })
            .unwrap()
            .id;
        journal::ActiveModel {
            reservation_id: Set(item.reservation_id),
            tenant_id: Set(stock.tenant_id),
            checkout_operation_id: Set(operation_id),
            cart_line_item_id: Set(item.cart_line_item_id),
            order_line_item_id: Set(Some(item.order_line_item_id)),
            external_id: Set(item.external_id.clone()),
            variant_id: Set(item.variant_id),
            quantity: Set(item.quantity),
            location_id: Set(Some(item.location_id)),
            status: Set("reserved".into()),
            created_at: Set(now),
            updated_at: Set(now),
            ..Default::default()
        }
        .insert(&stock.db)
        .await
        .unwrap();
    }
    stock
        .port
        .adopt_inventory_by_identity(stock.context(), stock.request.clone())
        .await
        .unwrap();

    let order = orders
        .confirm_order(stock.tenant_id, actor_id, order.id)
        .await
        .unwrap();
    if completed {
        checkout_operation::ActiveModel {
            id: Set(operation_id),
            status: Set("completed".into()),
            stage: Set("completed".into()),
            completed_at: Set(Some(now)),
            ..Default::default()
        }
        .update(&stock.db)
        .await
        .unwrap();
    }
    let operation = || checkout_operation::Entity::find_by_id(operation_id).one(&stock.db);
    let journal_rows = || {
        journal::Entity::find()
            .filter(journal::Column::CheckoutOperationId.eq(operation_id))
            .order_by_asc(journal::Column::ReservationId)
            .all(&stock.db)
    };
    let count_events = || {
        outbox::Entity::find()
            .filter(outbox::Column::TenantId.eq(stock.tenant_id))
            .filter(outbox::Column::EventType.eq("inventory.reservation.changed"))
            .count(&stock.db)
    };
    let saved = stock.rows().await;
    let levels = stock.levels().await;
    let mappings = journal_rows().await.unwrap();
    let event_count = count_events().await.unwrap();

    let mut context = stock.context();
    context.actor = PortActor::user(actor_id.to_string());
    let db = &stock.db;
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
    let payments =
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
        );
    if completed {
        for selected in [
            None,
            Some(
                rustok_inventory::reservation_cancellation::in_process_checkout_cancellation_port(
                    rustok_inventory::InventoryProductAvailabilityRuntime::default(),
                    events.clone(),
                ),
            ),
        ] {
            let unavailable = OrderCancellationOrchestrator::new(
                db.clone(),
                Some(
                    rustok_order::in_process_order_cancellation_transaction_port(
                        db.clone(),
                        events.clone(),
                        Some(rustok_order::OrderServiceRuntime::new(
                            None,
                            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
                        )),
                    ),
                ),
                rustok_fulfillment::in_process_fulfillment_read_port(db.clone()),
                commands.clone(),
                rustok_payment::in_process_payment_admin_read_port(db.clone()),
                payments.collection_command_port(),
                payments.refund_command_port(),
                selected,
            );
            let error = unavailable
                .cancel(
                    context.clone(),
                    CancelOrderRequest {
                        order_id: order.id,
                        reason: None,
                    },
                )
                .await
                .unwrap_err();
            assert_eq!(error.code, "checkout.inventory_transaction_unavailable");
            assert_eq!(stock.rows().await, saved);
            assert_eq!(stock.levels().await, levels);
            assert_eq!(journal_rows().await.unwrap(), mappings);
            assert_eq!(count_events().await.unwrap(), event_count);
            assert_eq!(
                orders
                    .get_order(stock.tenant_id, order.id)
                    .await
                    .unwrap()
                    .status,
                order.status
            );
        }
    }
    let orchestrator = OrderCancellationOrchestrator::new(
        db.clone(),
        Some(
            rustok_order::in_process_order_cancellation_transaction_port(
                db.clone(),
                events.clone(),
                Some(rustok_order::OrderServiceRuntime::new(
                    None,
                    Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
                )),
            ),
        ),
        rustok_fulfillment::in_process_fulfillment_read_port(db.clone()),
        commands,
        rustok_payment::in_process_payment_admin_read_port(db.clone()),
        payments.collection_command_port(),
        payments.refund_command_port(),
        Some(
            rustok_inventory::reservation_cancellation::in_process_checkout_cancellation_port(
                crate::product_reference::transaction(),
                events.clone(),
            ),
        ),
    );
    let cancel = || {
        orchestrator.cancel(
            context.clone(),
            CancelOrderRequest {
                order_id: order.id,
                reason: None,
            },
        )
    };
    if !completed {
        assert_eq!(cancel().await.unwrap().status, "cancelled");
        assert_eq!(stock.levels().await[0].reserved_quantity, 0);
        assert!(
            journal_rows()
                .await
                .unwrap()
                .iter()
                .all(|row| row.status == "released")
        );
        assert!(
            operation()
                .await
                .unwrap()
                .unwrap()
                .inventory_cancelled_at
                .is_none()
        );
        assert_eq!(count_events().await.unwrap(), event_count);
        return;
    }

    stock.db.execute_unprepared(
        "CREATE TRIGGER refuse_released_journal BEFORE UPDATE ON checkout_inventory_reservations
         WHEN NEW.status = 'released' BEGIN SELECT RAISE(ABORT, 'journal write fixture'); END"
    ).await.unwrap();
    let error = cancel().await.unwrap_err();
    assert_eq!(
        error.code,
        "checkout.cancellation_inventory_journal_unavailable"
    );
    assert!(
        operation()
            .await
            .unwrap()
            .unwrap()
            .inventory_cancelled_at
            .is_none()
    );
    assert_eq!(stock.rows().await, saved);
    assert_eq!(stock.levels().await, levels);
    assert_eq!(journal_rows().await.unwrap(), mappings);
    assert_eq!(count_events().await.unwrap(), event_count);
    assert_eq!(
        orders
            .get_order(stock.tenant_id, order.id)
            .await
            .unwrap()
            .status,
        order.status
    );

    stock
        .db
        .execute_unprepared("DROP TRIGGER refuse_released_journal")
        .await
        .unwrap();
    stock.db.execute_unprepared(
        "CREATE TRIGGER refuse_cancel_event BEFORE INSERT ON sys_events
         WHEN NEW.event_type = 'order.cancelled' BEGIN SELECT RAISE(ABORT, 'order event fixture'); END"
    ).await.unwrap();
    let error = cancel().await.unwrap_err();
    assert_eq!(error.code, "order.storage_unavailable");
    assert!(
        operation()
            .await
            .unwrap()
            .unwrap()
            .inventory_cancelled_at
            .is_none()
    );
    assert_eq!(stock.rows().await, saved);
    assert_eq!(stock.levels().await, levels);
    assert_eq!(journal_rows().await.unwrap(), mappings);
    assert_eq!(count_events().await.unwrap(), event_count);
    assert_eq!(
        orders
            .get_order(stock.tenant_id, order.id)
            .await
            .unwrap()
            .status,
        order.status
    );

    stock
        .db
        .execute_unprepared("DROP TRIGGER refuse_cancel_event")
        .await
        .unwrap();
    assert_eq!(cancel().await.unwrap().status, "cancelled");
    let marker = operation()
        .await
        .unwrap()
        .unwrap()
        .inventory_cancelled_at
        .unwrap();
    assert_eq!(cancel().await.unwrap().status, "cancelled");
    assert_eq!(
        operation().await.unwrap().unwrap().inventory_cancelled_at,
        Some(marker)
    );
    assert!(
        stock
            .rows()
            .await
            .iter()
            .all(|row| row.quantity == 0 && row.deleted_at.is_some())
    );
    assert!(
        journal_rows()
            .await
            .unwrap()
            .iter()
            .all(|row| row.status == "released" && row.released_at.is_some())
    );
    assert_eq!(stock.levels().await[0].reserved_quantity, 0);
    assert_eq!(count_events().await.unwrap(), event_count + 1);
}

#[tokio::test]
#[ignore = "requires an isolated PostgreSQL test database"]
async fn postgres_checkout_cancellation_fence_keeps_unmarked_and_incomplete_legacy_paths() {
    use sea_orm::{ConnectOptions, ConnectionTrait, Database};
    use sea_orm_migration::SchemaManager;

    let url = std::env::var("RUSTOK_COMMERCE_TEST_POSTGRES_URL").unwrap();
    let mut options = ConnectOptions::new(url);
    options.max_connections(1);
    let db = Database::connect(options).await.unwrap();
    let schema = format!("checkout_cancel_{}", Uuid::new_v4().simple());
    db.execute_unprepared(&format!(
        "CREATE SCHEMA {schema}; SET search_path TO {schema};"
    ))
    .await
    .unwrap();
    db.execute_unprepared(
        "CREATE TABLE orders (id UUID PRIMARY KEY, tenant_id UUID NOT NULL, status TEXT NOT NULL, metadata JSONB NOT NULL);
         CREATE TABLE order_line_items (id UUID PRIMARY KEY, order_id UUID NOT NULL);
         CREATE TABLE checkout_operations (
             id UUID PRIMARY KEY, tenant_id UUID NOT NULL, order_id UUID NOT NULL, status TEXT NOT NULL, stage TEXT NOT NULL
         );
         CREATE TABLE checkout_inventory_reservations (
             tenant_id UUID NOT NULL, checkout_operation_id UUID NOT NULL, order_line_item_id UUID NOT NULL,
             reservation_id UUID NOT NULL, status TEXT NOT NULL, released_at TIMESTAMPTZ, consumed_at TIMESTAMPTZ,
             updated_at TIMESTAMPTZ, last_error_code TEXT, last_error_message TEXT
         );
         CREATE TABLE fulfillment_items (order_line_item_id UUID, shipped_quantity INT);
         CREATE TABLE inventory_levels (
             inventory_item_id UUID NOT NULL, location_id UUID NOT NULL, reserved_quantity INT NOT NULL, updated_at TIMESTAMPTZ
         );
         CREATE TABLE reservation_items (
             id UUID PRIMARY KEY, line_item_id UUID NOT NULL, inventory_item_id UUID NOT NULL, location_id UUID NOT NULL,
             quantity INT NOT NULL, updated_at TIMESTAMPTZ, deleted_at TIMESTAMPTZ
         );",
    ).await.unwrap();
    let find = |name: &str| {
        rustok_commerce::migrations::migrations()
            .into_iter()
            .find(|m| m.name() == name)
            .unwrap()
    };
    let manager = SchemaManager::new(&db);
    for name in [
        "m20260713_000005_reserve_inventory_on_order_confirmation",
        "m20260713_000013_cutover_checkout_inventory_lifecycle",
    ] {
        find(name).up(&manager).await.unwrap();
    }
    let fence = find("m20261218_000001_scope_checkout_inventory_cancellation_triggers");
    fence.up(&manager).await.unwrap();

    // The legacy writer has active stock to release. Exercise the actual database trigger
    // independently of Rust (where a genuine receipt is set only after typed release).
    for (marked, completed, expected) in [(true, true, 5), (false, true, 0), (true, false, 0)] {
        let tenant = Uuid::new_v4();
        let order = Uuid::new_v4();
        let operation = Uuid::new_v4();
        let line = Uuid::new_v4();
        let item = Uuid::new_v4();
        let location = Uuid::new_v4();
        let reservation = Uuid::new_v4();
        let txn = db.begin().await.unwrap();
        let marker = if marked { "CURRENT_TIMESTAMP" } else { "NULL" };
        let status = if completed { "completed" } else { "executing" };
        let stage = if completed {
            "completed"
        } else {
            "order_created"
        };
        txn.execute_unprepared(&format!(
            "INSERT INTO orders VALUES ('{order}', '{tenant}', 'pending',
                jsonb_build_object('checkout', jsonb_build_object('operation_id', '{operation}'::text)));
             INSERT INTO order_line_items VALUES ('{line}', '{order}');
             INSERT INTO checkout_operations VALUES ('{operation}', '{tenant}', '{order}', '{status}', '{stage}');
             INSERT INTO inventory_levels VALUES ('{item}', '{location}', 5, NULL);
             INSERT INTO reservation_items VALUES ('{reservation}', '{line}', '{item}', '{location}', 5, NULL, NULL);
             INSERT INTO checkout_inventory_reservations
                 (tenant_id, checkout_operation_id, order_line_item_id, reservation_id, status)
                 VALUES ('{tenant}', '{operation}', '{line}', '{reservation}', 'reserved');
             UPDATE checkout_operations SET inventory_cancelled_at = {marker} WHERE id = '{operation}';
             UPDATE orders SET status = 'cancelled' WHERE id = '{order}';"
        )).await.unwrap();
        let row = txn
            .query_one_raw(sea_orm::Statement::from_string(
                sea_orm::DbBackend::Postgres,
                format!(
                    "SELECT il.reserved_quantity, ri.quantity, cir.status
              FROM inventory_levels il
              JOIN reservation_items ri ON ri.inventory_item_id = il.inventory_item_id
              JOIN checkout_inventory_reservations cir ON cir.reservation_id = ri.id
              WHERE ri.id = '{reservation}'"
                ),
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            row.try_get::<i32>("", "reserved_quantity").unwrap(),
            expected
        );
        assert_eq!(row.try_get::<i32>("", "quantity").unwrap(), expected);
        assert_eq!(
            row.try_get::<String>("", "status").unwrap(),
            if expected == 0 {
                "released"
            } else {
                "reserved"
            }
        );
        txn.rollback().await.unwrap();
    }

    fence.down(&manager).await.unwrap();
    assert!(
        !manager
            .has_column("checkout_operations", "inventory_cancelled_at")
            .await
            .unwrap()
    );
    db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE;"))
        .await
        .unwrap();
}
