//! Embedded release of adopted checkout reservations inside the caller's cancellation transaction.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

use async_trait::async_trait;
use chrono::Utc;
use rustok_api::{PortCallPolicy, PortContext, PortError};
use rustok_core::events::TransactionalEventBus;
use rustok_inventory_ports::{
    InventoryCheckoutCancellationNativePort, InventoryCheckoutCancellationTransactionPort,
    InventoryIdentityReservationAdoptionRequest,
};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseTransaction, DbBackend, EntityTrait, QueryFilter,
    QuerySelect,
    sea_query::{Expr, ExprTrait},
};
use uuid::Uuid;

use crate::entities::{inventory_level, reservation_item, stock_location};
use crate::ports_impl::{
    inventory_error_to_port_error, load_inventory_item_for_update, load_tenant_variants,
    parse_port_tenant_id, storage_unavailable_with_context,
};
use crate::reservation_adoption::{validate_request, validate_saved_reservation};
use crate::reservation_events::ReservationEventPlan;

const OPERATION: &str = "release_adopted_checkout";

struct EmbeddedCheckoutCancellation {
    events: TransactionalEventBus,
    product: crate::InventoryProductAvailabilityRuntime,
}

#[async_trait]
impl InventoryCheckoutCancellationTransactionPort for EmbeddedCheckoutCancellation {
    type Transaction = DatabaseTransaction;

    fn supports_tracked_cancellation(&self) -> bool {
        self.product.has_native_reference()
    }

    async fn release_adopted_checkout_in_tx(
        &self,
        txn: &Self::Transaction,
        context: &PortContext,
        adoption: InventoryIdentityReservationAdoptionRequest,
    ) -> Result<(), PortError> {
        release_adopted_checkout_in_tx(txn, &self.events, context, adoption, &self.product).await
    }

    async fn release_compensating_checkout_in_tx(
        &self,
        txn: &Self::Transaction,
        context: &PortContext,
        adoption: InventoryIdentityReservationAdoptionRequest,
        cart_bound: &BTreeSet<Uuid>,
    ) -> Result<(), PortError> {
        release_compensating_checkout_in_tx(
            txn,
            &self.events,
            context,
            adoption,
            cart_bound,
            &self.product,
        )
        .await
    }

    async fn verify_checkout_adoptions_in_tx(
        &self,
        txn: &Self::Transaction,
        context: &PortContext,
        adoption: InventoryIdentityReservationAdoptionRequest,
    ) -> Result<BTreeSet<Uuid>, PortError> {
        verify_checkout_adoptions_in_tx(txn, context, adoption, &self.product).await
    }

    async fn require_no_active_order_line_reservations(
        &self,
        txn: &Self::Transaction,
        context: &PortContext,
        order_line_ids: &[Uuid],
    ) -> Result<(), PortError> {
        context.require_policy(PortCallPolicy::write())?;
        parse_port_tenant_id(context, OPERATION)?;
        require_no_active_order_line_reservations(txn, context, order_line_ids).await
    }
}

/// Bind Product proof and Events to the same native Inventory participant
/// used for completed checkout cancellation and interrupted compensation.
pub fn in_process_checkout_cancellation_port(
    product: crate::InventoryProductAvailabilityRuntime,
    events: TransactionalEventBus,
) -> InventoryCheckoutCancellationNativePort<DatabaseTransaction> {
    std::sync::Arc::new(EmbeddedCheckoutCancellation { events, product })
}

/// Releases a complete, still-active checkout allocation batch at its saved locations.
///
/// The caller must hold the Order cancellation transition and correlate the batch from the
/// original adoption with the checkout journal. Order, journal and owner events must commit
/// with this call or all roll back. This method neither commits nor retries; the caller admits
/// a completed cancellation before calling it. A co-located SQL writer must be fenced.
/// Legacy/unkeyed allocations, incomplete adoption and partially consumed stock are not admitted.
pub async fn release_adopted_checkout_in_tx(
    txn: &DatabaseTransaction,
    events: &TransactionalEventBus,
    context: &PortContext,
    adoption: InventoryIdentityReservationAdoptionRequest,
    product: &crate::InventoryProductAvailabilityRuntime,
) -> Result<(), PortError> {
    release_checkout_in_tx(txn, events, context, adoption, &BTreeSet::new(), product).await
}

/// Close an incomplete checkout's exact active allocations under the Order
/// cancellation lock. IDs in `cart_bound` must still belong to their original
/// Cart lines; all other allocations must be attached to their exact Order lines.
/// No allocation is reassigned. A waiting adoption cannot move a released row.
pub async fn release_compensating_checkout_in_tx(
    txn: &DatabaseTransaction,
    events: &TransactionalEventBus,
    context: &PortContext,
    adoption: InventoryIdentityReservationAdoptionRequest,
    cart_bound: &BTreeSet<Uuid>,
    product: &crate::InventoryProductAvailabilityRuntime,
) -> Result<(), PortError> {
    release_checkout_in_tx(txn, events, context, adoption, cart_bound, product).await
}

async fn release_checkout_in_tx(
    txn: &DatabaseTransaction,
    events: &TransactionalEventBus,
    context: &PortContext,
    mut adoption: InventoryIdentityReservationAdoptionRequest,
    cart_bound: &BTreeSet<Uuid>,
    product: &crate::InventoryProductAvailabilityRuntime,
) -> Result<(), PortError> {
    let started = Instant::now();
    context.require_policy(PortCallPolicy::write())?;
    let tenant_id = parse_port_tenant_id(context, OPERATION)?;
    validate_request(&mut adoption)?;
    if !cart_bound
        .iter()
        .all(|id| adoption.items.iter().any(|part| part.reservation_id == *id))
    {
        return Err(binding_unverified());
    }
    let backend = txn.get_database_backend();
    if !matches!(backend, DbBackend::Postgres | DbBackend::Sqlite) {
        return Err(PortError::validation(
            "inventory.cancellation_backend_unsupported",
            "embedded reservation cancellation requires PostgreSQL or SQLite",
        ));
    }
    let budget = Duration::from_millis(std::cmp::min(
        context.deadline_ms.unwrap_or_default(),
        30_000,
    ));
    let check_budget = || {
        if started.elapsed() >= budget {
            Err(PortError::timeout(
                "inventory.cancellation_deadline_expired",
                "reservation cancellation exceeded its admitted transaction budget",
            ))
        } else {
            Ok(())
        }
    };
    let storage = |cause| storage_unavailable_with_context(context, OPERATION, cause);

    let variant_ids = adoption
        .items
        .iter()
        .map(|binding| binding.variant_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let variants =
        load_tenant_variants(product, context, OPERATION, txn, tenant_id, &variant_ids).await?;
    let mut items = BTreeMap::new();
    let mut event_plans = Vec::new();
    // Same Variant order as adoption and shipment. Hold all item locks before touching allocations.
    for variant_id in variant_ids {
        check_budget()?;
        let item = load_inventory_item_for_update(context, OPERATION, txn, variant_id)
            .await?
            .ok_or_else(binding_unverified)?;
        items.insert(variant_id, item);
        event_plans.push(
            ReservationEventPlan::prepare(txn, context, OPERATION, &variants[&variant_id])
                .await
                .map_err(|error| inventory_error_to_port_error(context, OPERATION, error))?,
        );
    }
    let bindings = adoption
        .items
        .iter()
        .map(|binding| (binding.reservation_id, binding))
        .collect::<BTreeMap<_, _>>();
    let mut checked_locations = BTreeSet::new();
    let mut releases = BTreeMap::<(Uuid, Uuid), i32>::new();
    let mut allocations = Vec::with_capacity(bindings.len());
    for (reservation_id, binding) in bindings {
        check_budget()?;
        let item = &items[&binding.variant_id];
        let expected_line = if cart_bound.contains(&reservation_id) {
            binding.cart_line_item_id
        } else {
            binding.order_line_item_id
        };
        let query = reservation_item::Entity::find()
            .filter(reservation_item::Column::InventoryItemId.eq(item.id))
            .filter(reservation_item::Column::LineItemId.eq(expected_line))
            .filter(reservation_item::Column::DeletedAt.is_null())
            .limit(2);
        let query = if backend == DbBackend::Postgres {
            query.lock_exclusive()
        } else {
            query
        };
        let rows = query.all(txn).await.map_err(storage)?;
        let [reservation] = rows.as_slice() else {
            return Err(binding_unverified());
        };
        if reservation.id != reservation_id {
            return Err(binding_unverified());
        }
        validate_saved_reservation(&adoption, binding, reservation, item)?;
        if checked_locations.insert(binding.location_id) {
            // No active/channel condition: release the original tenant-owned allocation.
            stock_location::Entity::find_by_id(binding.location_id)
                .filter(stock_location::Column::TenantId.eq(tenant_id))
                .one(txn)
                .await
                .map_err(storage)?
                .ok_or_else(binding_unverified)?;
        }
        let release = releases.entry((item.id, binding.location_id)).or_default();
        *release = release
            .checked_add(binding.quantity)
            .ok_or_else(ledger_inconsistent)?;
        allocations.extend(rows);
    }

    let now = Utc::now();
    for ((item_id, location_id), quantity) in releases {
        check_budget()?;
        let updated = inventory_level::Entity::update_many()
            .col_expr(
                inventory_level::Column::ReservedQuantity,
                Expr::col(inventory_level::Column::ReservedQuantity).sub(quantity),
            )
            .col_expr(inventory_level::Column::UpdatedAt, Expr::value(now))
            .filter(inventory_level::Column::InventoryItemId.eq(item_id))
            .filter(inventory_level::Column::LocationId.eq(location_id))
            .filter(inventory_level::Column::ReservedQuantity.gte(quantity))
            .exec(txn)
            .await
            .map_err(storage)?;
        if updated.rows_affected != 1 {
            return Err(ledger_inconsistent());
        }
    }
    for allocation in allocations {
        check_budget()?;
        // The saved allocation is locked; retain the original identities and metadata for audit.
        let mut update = reservation_item::Entity::update_many();
        if cart_bound.contains(&allocation.id) {
            let mut metadata = allocation
                .metadata
                .as_object()
                .cloned()
                .ok_or_else(binding_unverified)?;
            metadata.insert(
                "inventory_disposition".into(),
                serde_json::Value::from("released"),
            );
            metadata.insert(
                "identity_release_quantity".into(),
                serde_json::Value::from(allocation.quantity),
            );
            metadata.insert(
                "released_at".into(),
                serde_json::Value::from(now.to_rfc3339()),
            );
            update = update.col_expr(
                reservation_item::Column::Metadata,
                Expr::value(serde_json::Value::Object(metadata)),
            );
        }
        let updated = update
            .col_expr(reservation_item::Column::Quantity, Expr::value(0))
            .col_expr(reservation_item::Column::DeletedAt, Expr::value(now))
            .col_expr(reservation_item::Column::UpdatedAt, Expr::value(now))
            .filter(reservation_item::Column::Id.eq(allocation.id))
            .filter(reservation_item::Column::InventoryItemId.eq(allocation.inventory_item_id))
            .filter(reservation_item::Column::LocationId.eq(allocation.location_id))
            .filter(reservation_item::Column::Quantity.eq(allocation.quantity))
            .filter(reservation_item::Column::DeletedAt.is_null())
            .exec(txn)
            .await
            .map_err(storage)?;
        if updated.rows_affected != 1 {
            return Err(ledger_inconsistent());
        }
    }
    for plan in event_plans {
        check_budget()?;
        plan.publish(txn, events, product)
            .await
            .map_err(|error| inventory_error_to_port_error(context, OPERATION, error))?;
    }
    check_budget()
}

/// Verify the actual line assignment of exact checkout reservations. The Order
/// cancellation lock must already be held. Inventory locks the same items as
/// adoption, and keeps them locked until the caller's transaction finishes.
pub async fn verify_checkout_adoptions_in_tx(
    txn: &DatabaseTransaction,
    context: &PortContext,
    mut adoption: InventoryIdentityReservationAdoptionRequest,
    product: &crate::InventoryProductAvailabilityRuntime,
) -> Result<BTreeSet<Uuid>, PortError> {
    let started = Instant::now();
    context.require_policy(PortCallPolicy::write())?;
    let tenant_id = parse_port_tenant_id(context, OPERATION)?;
    validate_request(&mut adoption)?;
    if !matches!(
        txn.get_database_backend(),
        DbBackend::Postgres | DbBackend::Sqlite
    ) {
        return Err(binding_unverified());
    }
    let budget = Duration::from_millis(std::cmp::min(
        context.deadline_ms.unwrap_or_default(),
        30_000,
    ));
    let check_budget = || {
        if started.elapsed() >= budget {
            Err(PortError::timeout(
                "inventory.cancellation_deadline_expired",
                "reservation cancellation exceeded its admitted transaction budget",
            ))
        } else {
            Ok(())
        }
    };
    check_budget()?;
    let variants = adoption
        .items
        .iter()
        .map(|part| part.variant_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    load_tenant_variants(product, context, OPERATION, txn, tenant_id, &variants).await?;
    let mut items = BTreeMap::new();
    for variant in variants {
        check_budget()?;
        let item = load_inventory_item_for_update(context, OPERATION, txn, variant)
            .await?
            .ok_or_else(binding_unverified)?;
        items.insert(variant, item);
    }
    let mut verified = BTreeSet::new();
    for part in &adoption.items {
        check_budget()?;
        let item = &items[&part.variant_id];
        let query = reservation_item::Entity::find_by_id(part.reservation_id)
            .filter(reservation_item::Column::InventoryItemId.eq(item.id));
        let query = if txn.get_database_backend() == DbBackend::Postgres {
            query.lock_exclusive()
        } else {
            query
        };
        let reservation = query
            .one(txn)
            .await
            .map_err(|cause| storage_unavailable_with_context(context, OPERATION, cause))?
            .ok_or_else(binding_unverified)?;
        // An active Cart-line binding is not evidence of Order adoption. Refuse
        // mismatched, consumed, or otherwise ambiguous rows in either state.
        validate_saved_reservation(&adoption, part, &reservation, item)?;
        if reservation.line_item_id == Some(part.order_line_item_id) {
            verified.insert(part.reservation_id);
        }
    }
    check_budget()?;
    Ok(verified)
}

/// Fail closed if the order still has an allocation not covered by the saved checkout batch.
/// The caller holds the Order lock and passes its complete set of persisted line identities.
pub async fn require_no_active_order_line_reservations(
    txn: &DatabaseTransaction,
    context: &PortContext,
    order_line_ids: &[Uuid],
) -> Result<(), PortError> {
    if order_line_ids.len() > rustok_inventory_ports::MAX_RESERVATION_ADOPTION_ITEMS
        || order_line_ids.iter().any(Uuid::is_nil)
    {
        return Err(binding_unverified());
    }
    // Use chunks below SQLite's bind limit; even a zero-quantity active row is inconsistent.
    for chunk in order_line_ids.chunks(500) {
        if reservation_item::Entity::find()
            .select_only()
            .column(reservation_item::Column::Id)
            .filter(reservation_item::Column::LineItemId.is_in(chunk.iter().copied()))
            .filter(reservation_item::Column::DeletedAt.is_null())
            .into_tuple::<Uuid>()
            .one(txn)
            .await
            .map_err(|error| storage_unavailable_with_context(context, OPERATION, error))?
            .is_some()
        {
            return Err(binding_unverified());
        }
    }
    Ok(())
}

fn binding_unverified() -> PortError {
    PortError::conflict(
        "inventory.cancellation_binding_unverified",
        "saved checkout allocation is missing, ambiguous or bound elsewhere",
    )
}

fn ledger_inconsistent() -> PortError {
    PortError::invariant_violation(
        "inventory.cancellation_ledger_inconsistent",
        "original reserved counters do not cover the checkout allocation batch",
    )
}
