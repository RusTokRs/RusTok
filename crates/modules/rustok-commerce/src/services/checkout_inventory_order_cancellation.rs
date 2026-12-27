//! Commerce journal integration for embedded Inventory release on Order cancellation.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use chrono::Utc;
use rustok_api::{PortCallPolicy, PortContext, PortError};
use rustok_core::events::TransactionalEventBus;
use rustok_inventory_ports::{
    InventoryCheckoutCancellationNativePort, InventoryCheckoutCancellationTransactionPort,
    InventoryIdentityReservationAdoptionItem, InventoryIdentityReservationAdoptionRequest,
    MAX_RESERVATION_ADOPTION_ITEMS,
};
use rustok_order::{
    CheckoutOrderCompensationPort, CheckoutOrderCompensationRequest,
    InProcessCheckoutOrderCompensationPort, LocalCheckoutOrderCompensationEffect, OrderError,
    OrderResponse,
    services::cancellation::{LocalOrderCancellationEffect, OrderCancellationScope},
};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend,
    EntityTrait, QueryFilter, QueryOrder, QuerySelect, Set,
};
use serde_json::Value;
use thiserror::Error;
use uuid::Uuid;

use crate::entities::{
    checkout_inventory_reservation as journal, checkout_operation, checkout_order_plan,
};

use super::{
    CheckoutInventoryReservationStatus, CheckoutOperationStage, CheckoutOperationStatus,
    checkout_inventory_order_adoption::{order_line_bindings_from, validate_mapping},
    checkout_order_plan::read_bound_model,
};

#[derive(Debug, Error)]
pub(super) enum CompletedCheckoutCancellationError {
    #[error(transparent)]
    Order(#[from] OrderError),
    #[error("checkout Inventory release refused: {0:?}")]
    Inventory(#[from] PortError),
}

/// The Order cancellation route only takes over stock for a verified completed operation.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CheckoutCancellationRoute {
    Ordinary,
    Incomplete,
    Completed(Uuid),
}

async fn checkout_cancellation_route(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    order_id: Uuid,
    metadata: &Value,
) -> Result<CheckoutCancellationRoute, PortError> {
    if !matches!(
        db.get_database_backend(),
        DbBackend::Postgres | DbBackend::Sqlite
    ) {
        return Ok(CheckoutCancellationRoute::Ordinary);
    }
    let Some(checkout) = metadata.get("checkout") else {
        return Ok(CheckoutCancellationRoute::Ordinary);
    };
    let Some(operation_id) = checkout
        .get("operation_id")
        .filter(|value| !value.is_null())
    else {
        return Ok(CheckoutCancellationRoute::Ordinary);
    };
    let saved_operation_id = operation_id.as_str().ok_or_else(unverified)?;
    let operation_id = Uuid::parse_str(saved_operation_id)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(unverified)?;
    let operation = checkout_operation::Entity::find_by_id(operation_id)
        .filter(checkout_operation::Column::TenantId.eq(tenant_id))
        .one(db)
        .await
        .map_err(storage)?
        .ok_or_else(unverified)?;
    if operation.order_id.is_some_and(|saved| saved != order_id) {
        return Err(unverified());
    }
    let completed = operation.status == CheckoutOperationStatus::Completed.as_str();
    if completed != (operation.stage == CheckoutOperationStage::Completed.as_str())
        || operation.inventory_cancelled_at.is_some()
    {
        return Err(unverified());
    }
    if !completed {
        return Ok(CheckoutCancellationRoute::Incomplete);
    }
    // The owner persists a hyphenated UUID in Order metadata, and both schema fences
    // must resolve precisely that spelling. Do not mount a typed writer for other forms.
    if !saved_operation_id.eq_ignore_ascii_case(&operation_id.hyphenated().to_string()) {
        return Err(unverified());
    }
    Ok(CheckoutCancellationRoute::Completed(operation_id))
}

pub(super) async fn plan_checkout_cancellation(
    db: &impl ConnectionTrait,
    order: &OrderResponse,
    inventory: Option<
        &dyn InventoryCheckoutCancellationTransactionPort<Transaction = DatabaseTransaction>,
    >,
) -> Result<CheckoutCancellationRoute, PortError> {
    let route = checkout_cancellation_route(db, order.tenant_id, order.id, &order.metadata).await?;
    if let CheckoutCancellationRoute::Completed(operation_id) = route {
        if order.line_items.len() > MAX_RESERVATION_ADOPTION_ITEMS {
            return Err(unverified());
        }
        let bindings = order_line_bindings_from(
            order.id,
            order
                .line_items
                .iter()
                .map(|line| (line.id, line.variant_id, line.quantity, &line.metadata)),
        )
        .map_err(|_| unverified())?;
        read_completed_checkout(
            db,
            order.tenant_id,
            order.id,
            operation_id,
            &order.metadata["checkout"],
        )
        .await?;
        let (_, items) = read_release_batch(db, order.tenant_id, operation_id, &bindings).await?;
        let inventory = inventory.ok_or_else(inventory_unavailable)?;
        if !items.is_empty() && !inventory.supports_tracked_cancellation() {
            return Err(inventory_unavailable());
        }
    }
    Ok(route)
}

fn inventory_unavailable() -> PortError {
    PortError::unavailable(
        "checkout.inventory_transaction_unavailable",
        "Checkout Inventory transaction capability is unavailable",
    )
}

async fn read_completed_checkout(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    order_id: Uuid,
    operation_id: Uuid,
    checkout: &Value,
) -> Result<checkout_operation::Model, PortError> {
    let operation = checkout_operation::Entity::find_by_id(operation_id)
        .filter(checkout_operation::Column::TenantId.eq(tenant_id))
        .filter(checkout_operation::Column::OrderId.eq(order_id))
        .filter(checkout_operation::Column::Status.eq(CheckoutOperationStatus::Completed.as_str()))
        .filter(checkout_operation::Column::Stage.eq(CheckoutOperationStage::Completed.as_str()))
        .filter(checkout_operation::Column::InventoryCancelledAt.is_null())
        .one(db)
        .await
        .map_err(storage)?
        .ok_or_else(unverified)?;
    verify_completed_checkout(db, &operation, order_id, checkout).await?;
    Ok(operation)
}

async fn verify_completed_checkout(
    db: &impl ConnectionTrait,
    operation: &checkout_operation::Model,
    order_id: Uuid,
    checkout: &Value,
) -> Result<(), PortError> {
    let snapshot = operation.snapshot_hash.as_deref().ok_or_else(unverified)?;
    if operation.order_id != Some(order_id)
        || checkout.get("snapshot_hash").and_then(Value::as_str) != Some(snapshot)
        || operation.cart_id.is_nil()
    {
        return Err(unverified());
    }
    let plan = checkout_order_plan::Entity::find_by_id(operation.id)
        .filter(checkout_order_plan::Column::TenantId.eq(operation.tenant_id))
        .one(db)
        .await
        .map_err(storage)?
        .ok_or_else(unverified)?;
    read_bound_model(plan, Some(snapshot)).map_err(|_| unverified())?;
    Ok(())
}

pub(super) struct MountedCheckoutCancellationEffect<'a> {
    pub context: &'a PortContext,
    pub expected_route: CheckoutCancellationRoute,
    pub inventory: Option<
        &'a dyn InventoryCheckoutCancellationTransactionPort<Transaction = DatabaseTransaction>,
    >,
}

#[async_trait]
impl LocalOrderCancellationEffect for MountedCheckoutCancellationEffect<'_> {
    type Error = CompletedCheckoutCancellationError;

    async fn apply(
        &self,
        txn: &DatabaseTransaction,
        order: &OrderCancellationScope,
    ) -> Result<(), Self::Error> {
        let current =
            checkout_cancellation_route(txn, order.tenant_id, order.order_id, &order.metadata)
                .await?;
        if current != self.expected_route {
            return Err(unverified().into());
        }
        let CheckoutCancellationRoute::Completed(operation_id) = current else {
            return Ok(());
        };

        release_completed_checkout_inventory_in_tx(
            txn,
            self.context,
            order,
            operation_id,
            self.inventory.ok_or_else(inventory_unavailable)?,
        )
        .await?;

        // Only written after the owner release and journal CAS, under the Order lock.
        // This persisted fact, not a request flag, makes the old triggers skip this Order.
        let updated = checkout_operation::Entity::update_many()
            .col_expr(
                checkout_operation::Column::InventoryCancelledAt,
                sea_orm::sea_query::Expr::value(Utc::now().fixed_offset()),
            )
            .filter(checkout_operation::Column::Id.eq(operation_id))
            .filter(checkout_operation::Column::TenantId.eq(order.tenant_id))
            .filter(checkout_operation::Column::OrderId.eq(order.order_id))
            .filter(
                checkout_operation::Column::SnapshotHash.eq(order
                    .metadata
                    .pointer("/checkout/snapshot_hash")
                    .and_then(Value::as_str)),
            )
            .filter(
                checkout_operation::Column::Status.eq(CheckoutOperationStatus::Completed.as_str()),
            )
            .filter(
                checkout_operation::Column::Stage.eq(CheckoutOperationStage::Completed.as_str()),
            )
            .filter(checkout_operation::Column::InventoryCancelledAt.is_null())
            .exec(txn)
            .await
            .map_err(storage)?;
        if updated.rows_affected != 1 {
            return Err(unverified().into());
        }
        Ok(())
    }
}

const COMPENSATION_ATTEMPT_CLAIM: &str = "checkout:order-compensation-attempt:";
pub(super) const COMPENSATION_ATTEMPT_CHANGED: &str = "checkout.order_compensation_attempt_changed";

pub(super) fn compensation_attempt_claim(attempt: i32) -> String {
    format!("{COMPENSATION_ATTEMPT_CLAIM}{attempt}")
}

/// Default embedded Order provider for Commerce. An explicitly host-selected
/// provider must be kept by the composition root instead of constructing this.
pub fn in_process_order_compensation_with_inventory(
    db: DatabaseConnection,
    events: TransactionalEventBus,
    inventory: Option<InventoryCheckoutCancellationNativePort<DatabaseTransaction>>,
) -> Arc<dyn CheckoutOrderCompensationPort> {
    in_process_order_compensation_with_inventory_and_runtime(db, events, inventory, None)
}

pub fn in_process_order_compensation_with_inventory_and_runtime(
    db: DatabaseConnection,
    events: TransactionalEventBus,
    inventory: Option<InventoryCheckoutCancellationNativePort<DatabaseTransaction>>,
    runtime: Option<rustok_order::OrderServiceRuntime>,
) -> Arc<dyn CheckoutOrderCompensationPort> {
    match db.get_database_backend() {
        DbBackend::Postgres | DbBackend::Sqlite => Arc::new(
            InProcessCheckoutOrderCompensationPort::with_local_effect_and_runtime(
                db,
                events.clone(),
                Arc::new(CompensatingCheckoutInventoryEffect { inventory }),
                runtime,
            ),
        ),
        _ => Arc::new(InProcessCheckoutOrderCompensationPort::new_with_runtime(
            db, events, runtime,
        )),
    }
}

struct CompensatingCheckoutInventoryEffect {
    inventory: Option<InventoryCheckoutCancellationNativePort<DatabaseTransaction>>,
}

#[async_trait]
impl LocalCheckoutOrderCompensationEffect for CompensatingCheckoutInventoryEffect {
    async fn apply(
        &self,
        txn: &DatabaseTransaction,
        context: &PortContext,
        request: &CheckoutOrderCompensationRequest,
        order: &OrderCancellationScope,
    ) -> Result<(), PortError> {
        self.release(txn, context, request, order)
            .await
            .map_err(|error| {
                if error.retryable {
                    error
                } else {
                    PortError::conflict(
                        "order.checkout_compensation_manual_reconciliation",
                        "checkout requires manual reconciliation",
                    )
                }
            })
    }
}

impl CompensatingCheckoutInventoryEffect {
    async fn release(
        &self,
        txn: &DatabaseTransaction,
        context: &PortContext,
        request: &CheckoutOrderCompensationRequest,
        order: &OrderCancellationScope,
    ) -> Result<(), PortError> {
        let started = Instant::now();
        let attempt = context
            .claims
            .iter()
            .filter_map(|claim| claim.strip_prefix(COMPENSATION_ATTEMPT_CLAIM))
            .collect::<Vec<_>>();
        let [attempt] = attempt.as_slice() else {
            return Err(compensation_lease_changed());
        };
        let attempt: i32 = attempt.parse().map_err(|_| compensation_lease_changed())?;
        let operation_id = request.checkout_operation_id;
        let operation = checkout_operation::Entity::find_by_id(operation_id)
            .filter(checkout_operation::Column::TenantId.eq(order.tenant_id))
            .filter(checkout_operation::Column::CartId.eq(request.cart_id))
            .one(txn)
            .await
            .map_err(storage)?
            .ok_or_else(unverified)?;
        require_current_compensation_attempt(&operation, attempt)?;
        if operation.order_id.is_some_and(|id| id != order.order_id)
            || operation.inventory_cancelled_at.is_some()
            || !matches!(
                operation.stage.as_str(),
                "created"
                    | "cart_locked"
                    | "inventory_reserved"
                    | "order_created"
                    | "payment_ready"
                    | "payment_authorized"
            )
        {
            return Err(unverified());
        }

        let inventory = self
            .inventory
            .as_deref()
            .ok_or_else(inventory_unavailable)?;
        let rows = journal::Entity::find()
            .filter(journal::Column::TenantId.eq(order.tenant_id))
            .filter(journal::Column::CheckoutOperationId.eq(operation_id))
            .filter(
                Condition::any()
                    .add(journal::Column::OrderLineItemId.is_not_null())
                    .add(
                        journal::Column::Status
                            .eq(CheckoutInventoryReservationStatus::Reserved.as_str()),
                    ),
            )
            .order_by_asc(journal::Column::ReservationId)
            .limit((MAX_RESERVATION_ADOPTION_ITEMS + 1) as u64)
            .all(txn)
            .await
            .map_err(storage)?;
        let line_ids = order.lines.iter().map(|line| line.id).collect::<Vec<_>>();
        let checkout_order_proof = order.metadata.pointer("/checkout/operation_id");
        if checkout_order_proof.is_some_and(|proof| {
            !proof.as_str().is_some_and(|value| {
                value.eq_ignore_ascii_case(&operation_id.hyphenated().to_string())
            })
        }) {
            return Err(unverified());
        }
        if rows.is_empty() || checkout_order_proof.is_none() {
            if rows.iter().any(|row| row.order_line_item_id.is_some()) {
                return Err(unverified());
            }
            inventory
                .require_no_active_order_line_reservations(txn, context, &line_ids)
                .await?;
            remaining_release_budget(context, started)?;
            lock_current_compensation_attempt(txn, &operation, attempt).await?;
            remaining_release_budget(context, started)?;
            return Ok(());
        }
        if rows.len() > MAX_RESERVATION_ADOPTION_ITEMS
            || operation.snapshot_hash.as_deref().is_some_and(|hash| {
                order
                    .metadata
                    .pointer("/checkout/snapshot_hash")
                    .and_then(Value::as_str)
                    != Some(hash)
            })
        {
            return Err(unverified());
        }
        let bindings = order_line_bindings_from(
            order.order_id,
            order
                .lines
                .iter()
                .map(|line| (line.id, line.variant_id, line.quantity, &line.metadata)),
        )
        .map_err(|_| unverified())?;
        let (batch, cart_bound) = recover_adoption_checkpoints_in_tx(
            txn, context, &operation, order, rows, &bindings, started, inventory,
        )
        .await?;
        release_and_checkpoint_in_tx(
            txn,
            context,
            order,
            &operation,
            batch,
            Some(&cart_bound),
            started,
            inventory,
        )
        .await?;

        // Acquire the checkout lock after the Inventory locks, consistent with
        // the stock-writing path. Check expiry after any wait for the checkout row.
        lock_current_compensation_attempt(txn, &operation, attempt).await?;
        remaining_release_budget(context, started)?;

        // Set only after Inventory, the exact journal checkpoints and the residual checks.
        // Recheck the attempt on this write; a stale worker rolls back every local effect.
        let updated = checkout_operation::Entity::update_many()
            .col_expr(
                checkout_operation::Column::InventoryCancelledAt,
                sea_orm::sea_query::Expr::value(Utc::now().fixed_offset()),
            )
            .col_expr(
                checkout_operation::Column::OrderId,
                sea_orm::sea_query::Expr::value(order.order_id),
            )
            .filter(checkout_operation::Column::Id.eq(operation_id))
            .filter(checkout_operation::Column::TenantId.eq(order.tenant_id))
            .filter(checkout_operation::Column::CartId.eq(request.cart_id))
            .filter(match operation.order_id {
                Some(order_id) => checkout_operation::Column::OrderId.eq(order_id),
                None => checkout_operation::Column::OrderId.is_null(),
            })
            .filter(checkout_operation::Column::Status.eq("compensating"))
            .filter(checkout_operation::Column::ExecutionAdmission.eq("settling"))
            .filter(checkout_operation::Column::Stage.eq(operation.stage))
            .filter(checkout_operation::Column::AttemptCount.eq(attempt))
            .filter(checkout_operation::Column::LeaseExpiresAt.gt(Utc::now().fixed_offset()))
            .filter(checkout_operation::Column::InventoryCancelledAt.is_null())
            .exec(txn)
            .await
            .map_err(storage)?;
        if updated.rows_affected != 1 {
            return Err(compensation_lease_changed());
        }
        Ok(())
    }
}

/// Repair only a positively verified, still-active Inventory handoff. The existing
/// adoption guard requires that row remain active, so repair precedes release;
/// both run under the same owner locks and commit with Order cancellation.
async fn recover_adoption_checkpoints_in_tx(
    txn: &DatabaseTransaction,
    context: &PortContext,
    operation: &checkout_operation::Model,
    order: &OrderCancellationScope,
    candidates: Vec<journal::Model>,
    bindings: &[super::checkout_inventory_order_adoption::OrderLineBinding],
    started: Instant,
    inventory: &dyn InventoryCheckoutCancellationTransactionPort<Transaction = DatabaseTransaction>,
) -> Result<(CancellationBatch, BTreeSet<Uuid>), PortError> {
    let mut expected = bindings
        .iter()
        .map(|part| (part.cart_line_item_id, part))
        .collect::<BTreeMap<_, _>>();
    let mut rows = Vec::new();
    let mut items = Vec::new();
    for row in candidates {
        let Some(binding) = expected.remove(&row.cart_line_item_id) else {
            return Err(unverified());
        };
        validate_mapping(&row, order.tenant_id, operation.id, binding).map_err(|_| unverified())?;
        if row
            .order_line_item_id
            .is_some_and(|id| id != binding.order_line_item_id)
            || row.released_at.is_some()
            || row.consumed_at.is_some()
            || row.retired_unallocated_at.is_some()
        {
            return Err(unverified());
        }
        items.push(InventoryIdentityReservationAdoptionItem {
            reservation_id: row.reservation_id,
            external_id: row.external_id.clone(),
            variant_id: row.variant_id,
            quantity: row.quantity,
            location_id: row
                .location_id
                .filter(|id| !id.is_nil())
                .ok_or_else(unverified)?,
            cart_line_item_id: row.cart_line_item_id,
            order_line_item_id: binding.order_line_item_id,
        });
        rows.push(row);
    }
    let budget = remaining_release_budget(context, started)?;
    let request = InventoryIdentityReservationAdoptionRequest {
        checkout_operation_id: operation.id,
        cart_id: operation.cart_id,
        order_id: order.order_id,
        items,
    };
    let pairs = request.items.clone();
    let verified = inventory
        .verify_checkout_adoptions_in_tx(txn, &context.clone().with_deadline(budget), request)
        .await?;
    if !verified
        .iter()
        .all(|id| pairs.iter().any(|part| part.reservation_id == *id))
    {
        return Err(unverified());
    }

    let mut cart_bound = BTreeSet::new();
    for (row, item) in rows.iter_mut().zip(&pairs) {
        remaining_release_budget(context, started)?;
        if !verified.contains(&row.reservation_id) {
            if row.order_line_item_id.is_some() {
                return Err(unverified());
            }
            cart_bound.insert(row.reservation_id);
            continue;
        }
        if row.order_line_item_id.is_none() {
            let write = journal::Entity::update_many()
                .set(journal::ActiveModel {
                    order_line_item_id: Set(Some(item.order_line_item_id)),
                    updated_at: Set(Utc::now().fixed_offset()),
                    ..Default::default()
                })
                .filter(journal::Column::ReservationId.eq(row.reservation_id))
                .filter(journal::Column::TenantId.eq(order.tenant_id))
                .filter(journal::Column::CheckoutOperationId.eq(operation.id))
                .filter(journal::Column::CartLineItemId.eq(row.cart_line_item_id))
                .filter(journal::Column::VariantId.eq(row.variant_id))
                .filter(journal::Column::ExternalId.eq(&row.external_id))
                .filter(journal::Column::Quantity.eq(row.quantity))
                .filter(journal::Column::LocationId.eq(row.location_id))
                .filter(
                    journal::Column::Status
                        .eq(CheckoutInventoryReservationStatus::Reserved.as_str()),
                )
                .filter(journal::Column::OrderLineItemId.is_null())
                .filter(journal::Column::RetiredUnallocatedAt.is_null())
                .filter(journal::Column::ReleasedAt.is_null())
                .filter(journal::Column::ConsumedAt.is_null())
                .exec(txn)
                .await
                .map_err(storage)?;
            if write.rows_affected != 1 {
                return Err(unverified());
            }
            row.order_line_item_id = Some(item.order_line_item_id);
        }
    }
    Ok((CancellationBatch { rows, items: pairs }, cart_bound))
}

fn require_current_compensation_attempt(
    operation: &checkout_operation::Model,
    attempt: i32,
) -> Result<(), PortError> {
    if operation.status != "compensating"
        || operation.execution_admission != "settling"
        || operation.attempt_count != attempt
        || !operation
            .lease_expires_at
            .is_some_and(|deadline| deadline > Utc::now())
    {
        return Err(compensation_lease_changed());
    }
    Ok(())
}

/// Commit Order cancellation only while the exact compensation attempt still
/// owns the checkout. For SQLite, Order acquired the single writer before
/// running this effect; PostgreSQL needs the checkout row lock explicitly.
async fn lock_current_compensation_attempt(
    txn: &DatabaseTransaction,
    expected: &checkout_operation::Model,
    attempt: i32,
) -> Result<(), PortError> {
    let query = checkout_operation::Entity::find_by_id(expected.id)
        .filter(checkout_operation::Column::TenantId.eq(expected.tenant_id))
        .filter(checkout_operation::Column::CartId.eq(expected.cart_id));
    let query = if txn.get_database_backend() == DbBackend::Postgres {
        query.lock_exclusive()
    } else {
        query
    };
    let current = query
        .one(txn)
        .await
        .map_err(storage)?
        .ok_or_else(compensation_lease_changed)?;
    require_current_compensation_attempt(&current, attempt)?;
    if current.order_id != expected.order_id
        || current.stage != expected.stage
        || current.snapshot_hash != expected.snapshot_hash
        || current.inventory_cancelled_at.is_some()
    {
        return Err(compensation_lease_changed());
    }
    Ok(())
}

fn compensation_lease_changed() -> PortError {
    PortError::unavailable(
        COMPENSATION_ATTEMPT_CHANGED,
        "checkout compensation attempt is no longer current",
    )
}

/// Release Inventory and the Commerce journal; the mounted caller also fences the SQL writer.
///
/// `order` is the Order owner's complete snapshot under the cancellation lock on `txn`.
/// The caller must roll back on any refusal and commit Order status/outbox with this operation.
/// A completed cancellation replay is admitted by Order, not inferred from released journal rows.
async fn release_completed_checkout_inventory_in_tx(
    txn: &DatabaseTransaction,
    context: &PortContext,
    order: &OrderCancellationScope,
    operation_id: Uuid,
    inventory: &dyn InventoryCheckoutCancellationTransactionPort<Transaction = DatabaseTransaction>,
) -> Result<(), PortError> {
    let started = Instant::now();
    context.require_policy(PortCallPolicy::write())?;
    let tenant_id = Uuid::parse_str(context.tenant_id.trim())
        .ok()
        .filter(|id| !id.is_nil() && *id == order.tenant_id)
        .ok_or_else(unverified)?;
    if order.actor_id.is_nil()
        || Uuid::parse_str(context.actor.id.trim()).ok() != Some(order.actor_id)
    {
        return Err(unverified());
    }
    let checkout = order.metadata.get("checkout").ok_or_else(unverified)?;
    if order.order_id.is_nil() || order.lines.len() > MAX_RESERVATION_ADOPTION_ITEMS {
        return Err(unverified());
    }
    let bindings = order_line_bindings_from(
        order.order_id,
        order
            .lines
            .iter()
            .map(|line| (line.id, line.variant_id, line.quantity, &line.metadata)),
    )
    .map_err(|_| unverified())?;
    let operation =
        read_completed_checkout(txn, tenant_id, order.order_id, operation_id, checkout).await?;
    let (rows, items) = read_release_batch(txn, tenant_id, operation_id, &bindings).await?;
    release_and_checkpoint_in_tx(
        txn,
        context,
        order,
        &operation,
        CancellationBatch { rows, items },
        None,
        started,
        inventory,
    )
    .await
}

struct CancellationBatch {
    rows: Vec<journal::Model>,
    items: Vec<InventoryIdentityReservationAdoptionItem>,
}

async fn release_and_checkpoint_in_tx(
    txn: &DatabaseTransaction,
    context: &PortContext,
    order: &OrderCancellationScope,
    operation: &checkout_operation::Model,
    CancellationBatch { rows, items }: CancellationBatch,
    cart_bound: Option<&BTreeSet<Uuid>>,
    started: Instant,
    inventory: &dyn InventoryCheckoutCancellationTransactionPort<Transaction = DatabaseTransaction>,
) -> Result<(), PortError> {
    context.require_policy(PortCallPolicy::write())?;
    let remaining = || remaining_release_budget(context, started);
    let tenant_id = order.tenant_id;
    let operation_id = operation.id;
    let budget = remaining()?;
    if !items.is_empty() {
        let request = InventoryIdentityReservationAdoptionRequest {
            checkout_operation_id: operation_id,
            cart_id: operation.cart_id,
            order_id: order.order_id,
            items,
        };
        let context = context.clone().with_deadline(budget);
        if let Some(cart_bound) = cart_bound {
            inventory
                .release_compensating_checkout_in_tx(txn, &context, request, cart_bound)
                .await?;
        } else {
            inventory
                .release_adopted_checkout_in_tx(txn, &context, request)
                .await?;
        }
    }
    let all_line_ids = order.lines.iter().map(|line| line.id).collect::<Vec<_>>();
    inventory
        .require_no_active_order_line_reservations(txn, context, &all_line_ids)
        .await?;

    let now = Utc::now();
    for row in rows {
        remaining()?;
        let updated = journal::Entity::update_many()
            .filter(journal::Column::ReservationId.eq(row.reservation_id))
            .filter(journal::Column::TenantId.eq(tenant_id))
            .filter(journal::Column::CheckoutOperationId.eq(operation_id))
            .filter(journal::Column::CartLineItemId.eq(row.cart_line_item_id))
            .filter(match row.order_line_item_id {
                Some(id) => journal::Column::OrderLineItemId.eq(id),
                None => journal::Column::OrderLineItemId.is_null(),
            })
            .filter(journal::Column::VariantId.eq(row.variant_id))
            .filter(journal::Column::Quantity.eq(row.quantity))
            .filter(journal::Column::LocationId.eq(row.location_id))
            .filter(journal::Column::ExternalId.eq(row.external_id))
            .filter(
                journal::Column::Status.eq(CheckoutInventoryReservationStatus::Reserved.as_str()),
            )
            .filter(journal::Column::ReleasedAt.is_null())
            .filter(journal::Column::ConsumedAt.is_null())
            .set(journal::ActiveModel {
                status: Set(CheckoutInventoryReservationStatus::Released
                    .as_str()
                    .to_owned()),
                released_at: Set(Some(now.into())),
                updated_at: Set(now.into()),
                last_error_code: Set(None),
                last_error_message: Set(None),
                ..Default::default()
            })
            .exec(txn)
            .await
            .map_err(storage)?;
        if updated.rows_affected != 1 {
            return Err(unverified());
        }
    }
    for chunk in all_line_ids.chunks(500) {
        remaining()?;
        if journal::Entity::find()
            .select_only()
            .column(journal::Column::ReservationId)
            .filter(journal::Column::OrderLineItemId.is_in(chunk.iter().copied()))
            .filter(
                journal::Column::Status.eq(CheckoutInventoryReservationStatus::Reserved.as_str()),
            )
            .into_tuple::<Uuid>()
            .one(txn)
            .await
            .map_err(storage)?
            .is_some()
        {
            return Err(unverified());
        }
    }
    remaining().map(|_| ())
}

fn remaining_release_budget(
    context: &PortContext,
    started: Instant,
) -> Result<Duration, PortError> {
    Duration::from_millis(context.deadline_ms.unwrap_or_default().min(30_000))
        .checked_sub(started.elapsed())
        .filter(|duration| duration.as_millis() > 0)
        .ok_or_else(|| {
            PortError::timeout(
                "checkout.cancellation_inventory_deadline",
                "checkout reservation release exceeded its admitted transaction budget",
            )
        })
}

async fn read_release_batch(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    operation_id: Uuid,
    bindings: &[super::checkout_inventory_order_adoption::OrderLineBinding],
) -> Result<
    (
        Vec<journal::Model>,
        Vec<InventoryIdentityReservationAdoptionItem>,
    ),
    PortError,
> {
    // Do not lock Commerce mapping rows ahead of Inventory: shipment takes the Inventory
    // lock first, then updates the journal. Instead compare all saved facts on the final update.
    let rows = journal::Entity::find()
        .filter(journal::Column::TenantId.eq(tenant_id))
        .filter(journal::Column::CheckoutOperationId.eq(operation_id))
        .order_by_asc(journal::Column::ReservationId)
        .limit((MAX_RESERVATION_ADOPTION_ITEMS + 1) as u64)
        .all(db)
        .await
        .map_err(storage)?;
    validate_release_batch(rows, tenant_id, operation_id, bindings)
}

fn validate_release_batch(
    rows: Vec<journal::Model>,
    tenant_id: Uuid,
    operation_id: Uuid,
    bindings: &[super::checkout_inventory_order_adoption::OrderLineBinding],
) -> Result<
    (
        Vec<journal::Model>,
        Vec<InventoryIdentityReservationAdoptionItem>,
    ),
    PortError,
> {
    if rows.len() != bindings.len() {
        return Err(unverified());
    }
    let mut expected = bindings
        .iter()
        .map(|binding| (binding.cart_line_item_id, binding))
        .collect::<BTreeMap<_, _>>();
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        let binding = expected
            .remove(&row.cart_line_item_id)
            .ok_or_else(unverified)?;
        validate_mapping(row, tenant_id, operation_id, binding).map_err(|_| unverified())?;
        if row.order_line_item_id != Some(binding.order_line_item_id)
            || row.released_at.is_some()
            || row.consumed_at.is_some()
        {
            return Err(unverified());
        }
        items.push(InventoryIdentityReservationAdoptionItem {
            reservation_id: row.reservation_id,
            external_id: row.external_id.clone(),
            variant_id: row.variant_id,
            quantity: row.quantity,
            location_id: row
                .location_id
                .filter(|id| !id.is_nil())
                .ok_or_else(unverified)?,
            cart_line_item_id: row.cart_line_item_id,
            order_line_item_id: binding.order_line_item_id,
        });
    }
    Ok((rows, items))
}

fn storage(error: sea_orm::DbErr) -> PortError {
    tracing::warn!(error_kind = ?std::mem::discriminant(&error), "checkout cancellation reservation journal failed");
    PortError::unavailable(
        "checkout.cancellation_inventory_journal_unavailable",
        "checkout reservation journal could not be verified or updated",
    )
}

fn unverified() -> PortError {
    PortError::conflict(
        "checkout.cancellation_inventory_unverified",
        "completed checkout or its saved Inventory mappings could not be verified",
    )
}
