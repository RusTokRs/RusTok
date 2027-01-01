//! Real Inventory and Order-line bindings for the mounted PostgreSQL compensation regressions.
use rustok_commerce::services::{
    CheckoutInventoryReservationJournal, PlanCheckoutInventoryReservation,
};
use rustok_inventory::entities::{
    inventory_item, inventory_level, reservation_item, stock_location,
};
use rustok_inventory_ports::{
    InventoryIdentityReservationAdoptionItem, InventoryIdentityReservationAdoptionRequest,
    InventoryIdentityReservationRequest, InventoryIdentityReservationRetirement,
    InventoryIdentityReservationRetirementRequest, InventoryIdentityReservationSnapshot,
    InventoryReservationIdentityPort,
};
use rustok_product::entities::{product, product_variant};
use sea_orm::{ColumnTrait, QueryFilter, QuerySelect, Schema, TransactionTrait};
use sea_orm_migration::SchemaManager;

use super::*;

const STOCKED: i32 = 20;
pub(super) const CHECKOUT_QUANTITY: i32 = 3;
const OTHER_QUANTITY: i32 = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StockPhase {
    Confirmed,
    ConfirmedForAdoption,
    CommitWithoutCheckpoint,
    NeverStarted,
    BeforePlanning,
    MismatchedVariant,
    MismatchedConfirmedVariant,
    MismatchedQuantity,
    MismatchedConfirmedLocation,
}

pub(super) async fn prepare_schema(manager: &SchemaManager<'_>) {
    let schema = Schema::new(DatabaseBackend::Postgres);
    manager
        .create_type(
            schema
                .create_enum_from_active_enum::<product::ProductStatus>()
                .expect("PostgreSQL Product status enum"),
        )
        .await
        .unwrap();
    for table in [
        schema.create_table_from_entity(product::Entity),
        schema.create_table_from_entity(product_variant::Entity),
    ] {
        manager.create_table(table).await.unwrap();
    }
    for migration in rustok_inventory::migrations::migrations()
        .into_iter()
        .filter(|migration| {
            matches!(
                migration.name(),
                "m20250130_000016_create_commerce_inventory"
                    | "m20260411_000001_add_stock_location_translations"
                    | "m20260713_000017_enforce_reservation_identity"
                    | "m20260713_000018_enforce_inventory_state_invariants"
                    | "m20261101_000027_create_inventory_source_history"
                    | "m20261218_000031_create_inventory_reservation_identities"
            )
        })
    {
        migration
            .up(manager)
            .await
            .unwrap_or_else(|error| panic!("{}: {error}", migration.name()));
    }
}

pub(super) struct StockFixture {
    pub product: Uuid,
    pub variant: Uuid,
    level: Uuid,
}

impl StockPhase {
    pub(super) fn creates_order(self) -> bool {
        matches!(self, Self::Confirmed | Self::ConfirmedForAdoption)
    }

    fn checkpointed(self) -> bool {
        matches!(
            self,
            Self::Confirmed
                | Self::ConfirmedForAdoption
                | Self::MismatchedConfirmedVariant
                | Self::MismatchedConfirmedLocation
        )
    }
}

impl StockFixture {
    pub(super) async fn seed(db: &DatabaseConnection, tenant: Uuid) -> Self {
        let now = chrono::Utc::now().fixed_offset();
        let product_id = Uuid::new_v4();
        let variant_id = Uuid::new_v4();
        let location_id = Uuid::new_v4();
        let item_id = Uuid::new_v4();
        let level_id = Uuid::new_v4();
        product::ActiveModel {
            id: Set(product_id),
            tenant_id: Set(tenant),
            status: Set(product::ProductStatus::Active),
            metadata: Set(json!({})),
            revision: Set(1),
            created_at: Set(now),
            updated_at: Set(now),
            ..Default::default()
        }
        .insert(db)
        .await
        .unwrap();
        product_variant::ActiveModel {
            id: Set(variant_id),
            product_id: Set(product_id),
            tenant_id: Set(tenant),
            inventory_policy: Set("deny".into()),
            inventory_management: Set("rustok".into()),
            inventory_quantity: Set(STOCKED),
            position: Set(0),
            index_revision: Set(0),
            created_at: Set(now),
            updated_at: Set(now),
            ..Default::default()
        }
        .insert(db)
        .await
        .unwrap();
        stock_location::ActiveModel {
            id: Set(location_id),
            tenant_id: Set(tenant),
            metadata: Set(json!({})),
            created_at: Set(now),
            updated_at: Set(now),
            ..Default::default()
        }
        .insert(db)
        .await
        .unwrap();
        inventory_item::ActiveModel {
            id: Set(item_id),
            variant_id: Set(variant_id),
            requires_shipping: Set(true),
            metadata: Set(json!({})),
            created_at: Set(now),
            updated_at: Set(now),
            ..Default::default()
        }
        .insert(db)
        .await
        .unwrap();
        inventory_level::ActiveModel {
            id: Set(level_id),
            inventory_item_id: Set(item_id),
            location_id: Set(location_id),
            stocked_quantity: Set(STOCKED),
            reserved_quantity: Set(0),
            incoming_quantity: Set(0),
            updated_at: Set(now),
            ..Default::default()
        }
        .insert(db)
        .await
        .unwrap();
        Self {
            product: product_id,
            variant: variant_id,
            level: level_id,
        }
    }

    pub(super) async fn reserve(
        self,
        fixture: &CompensationFixture,
        line: Uuid,
        phase: StockPhase,
    ) -> StockRecoveryProof {
        let db = &fixture.db;
        let tenant = fixture.operation.tenant_id;
        let operation = fixture.operation.id;
        let journal = CheckoutInventoryReservationJournal::new(db.clone())
            .with_cart_transaction_port(Some(
                rustok_cart::in_process_cart_checkout_transaction_port(),
            ));
        let plan = journal
            .plan(
                super::STOCK_EXECUTOR_LEASE,
                PlanCheckoutInventoryReservation {
                    tenant_id: tenant,
                    checkout_operation_id: operation,
                    cart_line_item_id: line,
                    variant_id: self.variant,
                    quantity: CHECKOUT_QUANTITY,
                },
            )
            .await
            .unwrap();
        let port = rustok_inventory::in_process_inventory_reservation_identity_port(
            crate::product_reference::transaction(),
            db.clone(),
            support::outbox_event_bus(db),
        );
        let context = |key: &str| {
            PortContext::new(
                tenant.to_string(),
                rustok_api::PortActor::user(fixture.actor.to_string()),
                "en",
                "checkout-stock-compensation-test",
            )
            .with_idempotency_key(key)
            .with_deadline(std::time::Duration::from_secs(5))
        };
        if phase != StockPhase::NeverStarted {
            let receipt = reserve_checkout_identity(
                port.as_ref(),
                context(&plan.external_id),
                fixture,
                &plan,
            )
            .await
            .unwrap();
            if phase.checkpointed() {
                let recorded = journal
                    .mark_reserved(tenant, plan.reservation_id, receipt.location_id)
                    .await
                    .unwrap();
                assert!(recorded.order_line_item_id.is_none());
            }
        }
        if matches!(
            phase,
            StockPhase::MismatchedVariant | StockPhase::MismatchedConfirmedVariant
        ) {
            // Simulate a stale/mismatched journal pointing at another real SKU.
            // Keep the original owner UUID and external ID to exercise the guard.
            use rustok_commerce::entities::checkout_inventory_reservation as row;
            let other_sku = Self::seed(db, tenant).await;
            assert_eq!(
                row::Entity::update_many()
                    .col_expr(
                        row::Column::VariantId,
                        sea_orm::sea_query::Expr::value(other_sku.variant)
                    )
                    .filter(row::Column::ReservationId.eq(plan.reservation_id))
                    .exec(db)
                    .await
                    .unwrap()
                    .rows_affected,
                1
            );
        }
        if matches!(
            phase,
            StockPhase::MismatchedQuantity | StockPhase::MismatchedConfirmedLocation
        ) {
            use rustok_commerce::entities::checkout_inventory_reservation as row;
            let mut mismatch = row::ActiveModel {
                reservation_id: Set(plan.reservation_id),
                ..Default::default()
            };
            if phase == StockPhase::MismatchedQuantity {
                mismatch.quantity = Set(CHECKOUT_QUANTITY + 1);
            } else {
                mismatch.location_id = Set(Some(Uuid::new_v4()));
            }
            mismatch.update(db).await.unwrap();
        }
        let other_id = Uuid::new_v4();
        let other_external_id = format!("unrelated-stock-hold:{other_id}");
        port.reserve_inventory_by_identity(
            context(&other_external_id),
            InventoryIdentityReservationRequest {
                reservation_id: other_id,
                external_id: other_external_id.clone(),
                variant_id: self.variant,
                quantity: OTHER_QUANTITY,
                line_item_id: None,
                metadata: json!({}),
            },
        )
        .await
        .unwrap();
        let other = reservation_item::Entity::find_by_id(other_id)
            .one(db)
            .await
            .unwrap()
            .unwrap();
        StockRecoveryProof {
            level: self.level,
            reservation: plan.reservation_id,
            phase,
            other,
        }
    }
}

async fn reserve_checkout_identity(
    port: &dyn InventoryReservationIdentityPort,
    context: PortContext,
    fixture: &CompensationFixture,
    plan: &rustok_commerce::entities::checkout_inventory_reservation::Model,
) -> Result<InventoryIdentityReservationSnapshot, PortError> {
    port.reserve_inventory_by_identity(
        context.with_causation_id(plan.checkout_operation_id.to_string()),
        InventoryIdentityReservationRequest {
            reservation_id: plan.reservation_id,
            external_id: plan.external_id.clone(),
            variant_id: plan.variant_id,
            quantity: plan.quantity,
            line_item_id: Some(plan.cart_line_item_id),
            metadata: json!({
                "source": "checkout_operation",
                "checkout_operation_id": plan.checkout_operation_id,
                "cart_id": fixture.operation.cart_id,
                "cart_line_item_id": plan.cart_line_item_id,
            }),
        },
    )
    .await
}

pub(super) struct StockRecoveryProof {
    level: Uuid,
    reservation: Uuid,
    phase: StockPhase,
    other: reservation_item::Model,
}

impl StockRecoveryProof {
    pub(super) async fn adopt(&self, fixture: &CompensationFixture, checkpoint: bool) -> Uuid {
        self.try_adopt(fixture, checkpoint).await.unwrap()
    }

    pub(super) async fn try_adopt(
        &self,
        fixture: &CompensationFixture,
        checkpoint: bool,
    ) -> Result<Uuid, PortError> {
        use rustok_commerce::entities::checkout_inventory_reservation as journal;
        let db = &fixture.db;
        let tenant_id = fixture.operation.tenant_id;
        let order_id = fixture.operation.order_id.unwrap();
        let order = OrderService::new(db.clone(), support::outbox_event_bus(db))
            .with_native_runtime(Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            )))
            .get_order(tenant_id, order_id)
            .await
            .unwrap();
        let item = journal::Entity::find_by_id(self.reservation)
            .one(db)
            .await
            .unwrap()
            .unwrap();
        let order_line_item_id = order.line_items[0].id;
        let context = PortContext::new(
            tenant_id.to_string(),
            rustok_api::PortActor::user(fixture.actor.to_string()),
            "en",
            "checkout-adopted-stock-compensation-test",
        )
        .with_idempotency_key(format!("test-adopt:{}", item.reservation_id))
        .with_deadline(std::time::Duration::from_secs(5));
        rustok_inventory::in_process_inventory_reservation_identity_port(
            crate::product_reference::transaction(),
            db.clone(),
            support::outbox_event_bus(db),
        )
        .adopt_inventory_by_identity(
            context,
            InventoryIdentityReservationAdoptionRequest {
                checkout_operation_id: item.checkout_operation_id,
                cart_id: fixture.operation.cart_id,
                order_id,
                items: vec![InventoryIdentityReservationAdoptionItem {
                    reservation_id: item.reservation_id,
                    external_id: item.external_id,
                    variant_id: item.variant_id,
                    quantity: item.quantity,
                    location_id: item.location_id.unwrap(),
                    cart_line_item_id: item.cart_line_item_id,
                    order_line_item_id,
                }],
            },
        )
        .await?;
        if checkpoint {
            journal::ActiveModel {
                reservation_id: Set(item.reservation_id),
                order_line_item_id: Set(Some(order_line_item_id)),
                ..Default::default()
            }
            .update(db)
            .await
            .unwrap();
        }
        Ok(order_line_item_id)
    }

    pub(super) async fn corrupt_journal_quantity(&self, fixture: &CompensationFixture) {
        rustok_commerce::entities::checkout_inventory_reservation::ActiveModel {
            reservation_id: Set(self.reservation),
            quantity: Set(CHECKOUT_QUANTITY + 1),
            ..Default::default()
        }
        .update(&fixture.db)
        .await
        .unwrap();
    }

    pub(super) async fn assert_adopted_stock_untouched(
        &self,
        fixture: &CompensationFixture,
        order_line_item_id: Uuid,
        checkpoint: bool,
    ) {
        self.assert(fixture, false).await;
        let owner_row = reservation_item::Entity::find_by_id(self.reservation)
            .one(&fixture.db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(owner_row.line_item_id, Some(order_line_item_id));
        let saved = CheckoutInventoryReservationJournal::new(fixture.db.clone())
            .get(fixture.operation.tenant_id, self.reservation)
            .await
            .unwrap();
        assert_eq!(
            saved.order_line_item_id,
            checkpoint.then_some(order_line_item_id)
        );
    }

    pub(super) async fn assert(&self, fixture: &CompensationFixture, released: bool) {
        self.assert_state(fixture, released, released, released)
            .await;
    }

    pub(super) async fn assert_late_reserve_refused(&self, fixture: &CompensationFixture) {
        let db = &fixture.db;
        let tenant = fixture.operation.tenant_id;
        let plan = CheckoutInventoryReservationJournal::new(db.clone())
            .get(tenant, self.reservation)
            .await
            .unwrap();
        assert_eq!(plan.status, "planned");
        let context = PortContext::new(
            tenant.to_string(),
            rustok_api::PortActor::user(fixture.actor.to_string()),
            "en",
            "late-checkout-reservation-test",
        )
        .with_idempotency_key(plan.external_id.clone())
        .with_deadline(std::time::Duration::from_secs(5));
        let port = rustok_inventory::in_process_inventory_reservation_identity_port(
            crate::product_reference::transaction(),
            db.clone(),
            support::outbox_event_bus(db),
        );
        let error = reserve_checkout_identity(port.as_ref(), context, fixture, &plan)
            .await
            .unwrap_err();
        assert_eq!(error.code, "inventory.reservation_retired");
    }

    pub(super) async fn assert_retired_without_allocation(&self, fixture: &CompensationFixture) {
        self.assert(fixture, false).await;
        let saved = CheckoutInventoryReservationJournal::new(fixture.db.clone())
            .get(fixture.operation.tenant_id, self.reservation)
            .await
            .unwrap();
        assert!(saved.retired_unallocated_at.is_some());
        assert!(saved.location_id.is_none());
        assert!(saved.order_line_item_id.is_none());
        assert!(saved.released_at.is_none());
        // The production migration prevents this historical intent from later
        // masquerading as a physical reservation.
        use rustok_commerce::entities::checkout_inventory_reservation as row;
        assert!(
            row::ActiveModel {
                reservation_id: Set(self.reservation),
                status: Set("reserved".into()),
                location_id: Set(Some(Uuid::new_v4())),
                ..Default::default()
            }
            .update(&fixture.db)
            .await
            .is_err()
        );
    }

    pub(super) async fn assert_uncheckpointed_release(&self, fixture: &CompensationFixture) {
        self.assert_state(fixture, true, false, true).await;
    }

    pub(super) async fn assert_cart_line_release(&self, fixture: &CompensationFixture) {
        self.assert(fixture, true).await;
        let saved = CheckoutInventoryReservationJournal::new(fixture.db.clone())
            .get(fixture.operation.tenant_id, self.reservation)
            .await
            .unwrap();
        assert!(saved.order_line_item_id.is_none());
        let owner_row = reservation_item::Entity::find_by_id(self.reservation)
            .one(&fixture.db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(owner_row.line_item_id, Some(saved.cart_line_item_id));
        assert_eq!(
            owner_row.metadata["identity_release_quantity"],
            json!(CHECKOUT_QUANTITY)
        );
    }

    pub(super) async fn assert_order_release(
        &self,
        fixture: &CompensationFixture,
        order_line_item_id: Uuid,
        typed: bool,
    ) {
        self.assert_state(fixture, true, true, typed).await;
        let owner_row = reservation_item::Entity::find_by_id(self.reservation)
            .one(&fixture.db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(owner_row.line_item_id, Some(order_line_item_id));
        assert!(
            owner_row
                .metadata
                .get("identity_release_quantity")
                .is_none()
        );
        let saved = CheckoutInventoryReservationJournal::new(fixture.db.clone())
            .get(fixture.operation.tenant_id, self.reservation)
            .await
            .unwrap();
        assert_eq!(saved.order_line_item_id, Some(order_line_item_id));
        assert!(saved.retired_unallocated_at.is_none());
    }

    async fn assert_state(
        &self,
        fixture: &CompensationFixture,
        released: bool,
        journal_released: bool,
        identity_release_event: bool,
    ) {
        let db = &fixture.db;
        let level = inventory_level::Entity::find_by_id(self.level)
            .one(db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(level.stocked_quantity, STOCKED);
        let acquired = self.phase != StockPhase::NeverStarted;
        let held = acquired && !released;
        assert_eq!(
            level.reserved_quantity,
            OTHER_QUANTITY + if held { CHECKOUT_QUANTITY } else { 0 }
        );
        let actual = reservation_item::Entity::find_by_id(self.reservation)
            .one(db)
            .await
            .unwrap();
        if acquired {
            let actual = actual.expect("Inventory kept the original reservation identity");
            assert_eq!(
                actual.quantity,
                if released { 0 } else { CHECKOUT_QUANTITY }
            );
            assert_eq!(actual.deleted_at.is_some(), released);
        } else {
            assert!(actual.is_none());
        }
        assert_eq!(
            reservation_item::Entity::find_by_id(self.other.id)
                .one(db)
                .await
                .unwrap()
                .unwrap(),
            self.other,
        );
        let saved = CheckoutInventoryReservationJournal::new(db.clone())
            .get(fixture.operation.tenant_id, self.reservation)
            .await
            .unwrap();
        let expected_status = if journal_released {
            "released"
        } else if self.phase.checkpointed() {
            "reserved"
        } else {
            "planned"
        };
        assert_eq!(saved.status, expected_status);
        assert_eq!(saved.released_at.is_some(), journal_released);
        let event_count = rustok_outbox::SysEvents::find()
            .all(db)
            .await
            .unwrap()
            .into_iter()
            .filter(|row| {
                row.tenant_id == Some(fixture.operation.tenant_id)
                    && row.event_type == rustok_events::INVENTORY_RESERVATION_CHANGED_EVENT_TYPE
            })
            .count();
        assert_eq!(
            event_count,
            1 + usize::from(acquired) + usize::from(identity_release_event)
        );
    }
}

pub(super) async fn prove_retirement_arbitration(db: &DatabaseConnection) {
    use InventoryIdentityReservationRetirement::{AllocationExists, RetiredUnallocated};
    for retirement_first in [true, false] {
        let tenant = Uuid::new_v4();
        rustok_test_host::insert_project(
            db,
            tenant,
            "Inventory retirement",
            &format!("inventory-retirement-{tenant}"),
            "en",
            None,
        )
        .await
        .unwrap();
        let stock = StockFixture::seed(db, tenant).await;
        let port = rustok_inventory::in_process_inventory_reservation_identity_port(
            crate::product_reference::transaction(),
            db.clone(),
            support::outbox_event_bus(db),
        );
        let context = |key: &str| {
            PortContext::new(
                tenant.to_string(),
                rustok_api::PortActor::service("inventory-test"),
                "en",
                "inventory-retirement-race",
            )
            .with_idempotency_key(key)
            .with_deadline(std::time::Duration::from_secs(10))
        };
        let reserve = InventoryIdentityReservationRequest {
            reservation_id: Uuid::new_v4(),
            external_id: "race-with-retirement".into(),
            variant_id: stock.variant,
            quantity: CHECKOUT_QUANTITY,
            line_item_id: None,
            metadata: json!({}),
        };
        let retirement = InventoryIdentityReservationRetirementRequest {
            reservation_id: reserve.reservation_id,
            external_id: reserve.external_id.clone(),
            variant_id: stock.variant,
        };
        let other = InventoryIdentityReservationRequest {
            reservation_id: Uuid::new_v4(),
            external_id: "unrelated-hold".into(),
            quantity: OTHER_QUANTITY,
            ..reserve.clone()
        };
        port.reserve_inventory_by_identity(context("other"), other.clone())
            .await
            .unwrap();
        let original_other = reservation_item::Entity::find_by_id(other.reservation_id)
            .one(db)
            .await
            .unwrap()
            .unwrap();

        // Hold the Inventory item: the first operation acquires the UUID/external
        // claim, then waits on this item. The second must wait for that claim.
        let blocker = db.begin().await.unwrap();
        inventory_item::Entity::find()
            .filter(inventory_item::Column::VariantId.eq(stock.variant))
            .lock_exclusive()
            .one(&blocker)
            .await
            .unwrap()
            .unwrap();
        let reserve_call = port.reserve_inventory_by_identity(context("reserve"), reserve.clone());
        let retire_call =
            port.retire_unallocated_inventory_by_identity(context("retire"), retirement.clone());
        tokio::pin!(reserve_call, retire_call);
        let probe = std::time::Duration::from_millis(200);
        if retirement_first {
            assert!(tokio::time::timeout(probe, &mut retire_call).await.is_err());
            assert!(
                tokio::time::timeout(probe, &mut reserve_call)
                    .await
                    .is_err()
            );
        } else {
            assert!(
                tokio::time::timeout(probe, &mut reserve_call)
                    .await
                    .is_err()
            );
            assert!(tokio::time::timeout(probe, &mut retire_call).await.is_err());
        }
        blocker.commit().await.unwrap();
        let (allocated, retired) =
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                tokio::join!(reserve_call, retire_call)
            })
            .await
            .unwrap();
        let expected = if retirement_first {
            assert_eq!(allocated.unwrap_err().code, "inventory.reservation_retired");
            let duplicate = InventoryIdentityReservationRequest {
                reservation_id: Uuid::new_v4(),
                ..reserve.clone()
            };
            assert_eq!(
                port.reserve_inventory_by_identity(context("changed-id"), duplicate)
                    .await
                    .unwrap_err()
                    .code,
                "inventory.reservation_identity_conflict"
            );
            assert!(
                reservation_item::Entity::find_by_id(reserve.reservation_id)
                    .one(db)
                    .await
                    .unwrap()
                    .is_none()
            );
            RetiredUnallocated
        } else {
            assert_eq!(allocated.unwrap().reserved_quantity, CHECKOUT_QUANTITY);
            let actual = reservation_item::Entity::find_by_id(reserve.reservation_id)
                .one(db)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(actual.quantity, CHECKOUT_QUANTITY);
            assert!(actual.deleted_at.is_none());
            AllocationExists
        };
        assert_eq!(retired.unwrap(), expected);
        assert_eq!(
            port.retire_unallocated_inventory_by_identity(context("retire"), retirement)
                .await
                .unwrap(),
            expected
        );
        assert_eq!(
            reservation_item::Entity::find_by_id(other.reservation_id)
                .one(db)
                .await
                .unwrap()
                .unwrap(),
            original_other
        );
        let level = inventory_level::Entity::find_by_id(stock.level)
            .one(db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            level.reserved_quantity,
            OTHER_QUANTITY
                + if retirement_first {
                    0
                } else {
                    CHECKOUT_QUANTITY
                }
        );
        let events = rustok_outbox::SysEvents::find()
            .all(db)
            .await
            .unwrap()
            .into_iter()
            .filter(|event| {
                event.tenant_id == Some(tenant)
                    && event.event_type == rustok_events::INVENTORY_RESERVATION_CHANGED_EVENT_TYPE
            })
            .count();
        assert_eq!(events, if retirement_first { 1 } else { 2 });
    }
}
