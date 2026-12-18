//! Commerce's journal side of embedded Inventory release for completed checkout.

use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use chrono::Utc;
use rustok_api::{PortCallPolicy, PortContext, PortError};
use rustok_core::events::TransactionalEventBus;
use rustok_inventory::reservation_cancellation::release_adopted_checkout_in_tx;
use rustok_inventory_ports::{
    InventoryIdentityReservationAdoptionItem, InventoryIdentityReservationAdoptionRequest,
    MAX_RESERVATION_ADOPTION_ITEMS,
};
use rustok_order::{
    OrderError,
    services::cancellation::{LocalOrderCancellationEffect, OrderCancellationScope},
};
use sea_orm::{
    ColumnTrait, DatabaseTransaction, EntityTrait, QueryFilter, QueryOrder, QuerySelect, Set,
};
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

/// Local composition for the future completed-checkout trigger replacement.
pub struct CompletedCheckoutCancellationEffect<'a> {
    pub context: &'a PortContext,
    pub events: &'a TransactionalEventBus,
}

#[derive(Debug, Error)]
pub enum CompletedCheckoutCancellationError {
    #[error(transparent)]
    Order(#[from] OrderError),
    #[error("checkout Inventory release refused: {0:?}")]
    Inventory(#[from] PortError),
}

#[async_trait]
impl LocalOrderCancellationEffect for CompletedCheckoutCancellationEffect<'_> {
    type Error = CompletedCheckoutCancellationError;

    async fn apply(
        &self,
        txn: &DatabaseTransaction,
        scope: &OrderCancellationScope,
    ) -> Result<(), Self::Error> {
        release_completed_checkout_inventory_in_tx(txn, self.events, self.context, scope)
            .await
            .map_err(Self::Error::from)
    }
}

/// Prepare for replacing the checkout cancellation trigger, not for use beside it.
///
/// `order` is the Order owner's complete snapshot under the cancellation lock on `txn`.
/// The caller must roll back on any refusal and commit Order status/outbox with this operation.
/// A completed cancellation replay is admitted by Order, not inferred from released journal rows.
pub async fn release_completed_checkout_inventory_in_tx(
    txn: &DatabaseTransaction,
    events: &TransactionalEventBus,
    context: &PortContext,
    order: &OrderCancellationScope,
) -> Result<(), PortError> {
    let started = Instant::now();
    context.require_policy(PortCallPolicy::write())?;
    let remaining = || {
        Duration::from_millis(context.deadline_ms.unwrap_or_default().min(30_000))
            .checked_sub(started.elapsed())
            .filter(|duration| duration.as_millis() > 0)
            .ok_or_else(|| {
                PortError::timeout(
                    "checkout.cancellation_inventory_deadline",
                    "checkout reservation release exceeded its admitted transaction budget",
                )
            })
    };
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
    let operation_id = checkout
        .get("operation_id")
        .and_then(|value| value.as_str())
        .and_then(|value| Uuid::parse_str(value).ok())
        .filter(|id| !id.is_nil())
        .ok_or_else(unverified)?;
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
    let operation = checkout_operation::Entity::find_by_id(operation_id)
        .filter(checkout_operation::Column::TenantId.eq(tenant_id))
        .filter(checkout_operation::Column::OrderId.eq(order.order_id))
        .filter(checkout_operation::Column::Status.eq(CheckoutOperationStatus::Completed.as_str()))
        .filter(checkout_operation::Column::Stage.eq(CheckoutOperationStage::Completed.as_str()))
        .one(txn)
        .await
        .map_err(storage)?
        .ok_or_else(unverified)?;
    let snapshot = operation.snapshot_hash.as_deref().ok_or_else(unverified)?;
    if checkout
        .get("snapshot_hash")
        .and_then(|value| value.as_str())
        != Some(snapshot)
        || operation.cart_id.is_nil()
    {
        return Err(unverified());
    }
    let plan = checkout_order_plan::Entity::find_by_id(operation_id)
        .filter(checkout_order_plan::Column::TenantId.eq(tenant_id))
        .one(txn)
        .await
        .map_err(storage)?
        .ok_or_else(unverified)?;
    read_bound_model(plan, Some(snapshot)).map_err(|_| unverified())?;

    // Do not lock Commerce mapping rows ahead of Inventory: shipment takes the Inventory
    // lock first, then updates the journal. Instead compare all saved facts on the final update.
    let rows = journal::Entity::find()
        .filter(journal::Column::TenantId.eq(tenant_id))
        .filter(journal::Column::CheckoutOperationId.eq(operation_id))
        .order_by_asc(journal::Column::ReservationId)
        .limit((MAX_RESERVATION_ADOPTION_ITEMS + 1) as u64)
        .all(txn)
        .await
        .map_err(storage)?;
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
    let budget = remaining()?;
    if items.is_empty() {
        return Ok(());
    }
    release_adopted_checkout_in_tx(
        txn,
        events,
        &context.clone().with_deadline(budget),
        InventoryIdentityReservationAdoptionRequest {
            checkout_operation_id: operation_id,
            cart_id: operation.cart_id,
            order_id: order.order_id,
            items,
        },
    )
    .await?;

    let now = Utc::now();
    for row in rows {
        remaining()?;
        let updated = journal::Entity::update_many()
            .filter(journal::Column::ReservationId.eq(row.reservation_id))
            .filter(journal::Column::TenantId.eq(tenant_id))
            .filter(journal::Column::CheckoutOperationId.eq(operation_id))
            .filter(journal::Column::CartLineItemId.eq(row.cart_line_item_id))
            .filter(journal::Column::OrderLineItemId.eq(row.order_line_item_id))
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
    remaining().map(|_| ())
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
