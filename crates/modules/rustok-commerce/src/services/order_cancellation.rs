//! Order cancellation orchestration.
//!
//! Order owns the cancellation transition. For a verified completed checkout the stock owner
//! releases reservations in that transaction; other cancellations retain the schema path. Cancelling an order that still
//! has open fulfillments or customer money must also unwind those effects; this module is the
//! commerce-owned orchestration boundary that does it
//! (`DECISIONS/2026-10-21-order-cancellation-orchestration.md`).
//!
//! The orchestration is a stateless, idempotent saga:
//!
//! 1. validate everything that can reject the command (order status, shipped items, payment
//!    collection states) before any effect is executed;
//! 2. cancel open fulfillments, void or refund the payment collections, and only then flip the
//!    order to `cancelled`.
//!
//! Every step is idempotent and keyed by stable identities, and the order status is the last
//! write, so a failure in the middle leaves the order in its previous status and the same command
//! can simply be repeated to resume.

use std::sync::Arc;

use async_trait::async_trait;
use rust_decimal::Decimal;
use rustok_api::{PortContext, PortError};
use rustok_core::events::TransactionalEventBus;
use rustok_fulfillment_ports::{CancelAdminFulfillmentRequest, FulfillmentAdminCommandPort};
use rustok_fulfillment_ports::{
    FulfillmentReadPort, FulfillmentStatusKind, ListFulfillmentProjectionsRequest,
};
use rustok_order::{
    CancelOrderRequest, DeliverOrderRequest, MarkOrderPaidRequest, OrderAdminCommandPort,
    OrderAdminCommandRuntime, OrderError, OrderResponse, OrderService, ShipOrderRequest,
};
use rustok_payment::dto::{
    CancelPaymentInput, CreateRefundInput, PaymentCollectionResponse, PaymentCollectionStatusKind,
    RefundStatusKind,
};
use rustok_payment::{
    CancelAdminPaymentCollectionRequest, CreateAdminRefundRequest,
    ListPaymentCollectionProjectionsRequest, PaymentAdminCollectionCommandPort,
    PaymentAdminReadPort, PaymentAdminRefundCommandPort,
};
use sea_orm::DatabaseConnection;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::dto::{CancelFulfillmentInput, FulfillmentResponse};

use super::checkout_inventory_order_cancellation::{
    CheckoutCancellationRoute, CompletedCheckoutCancellationError,
    MountedCheckoutCancellationEffect, plan_checkout_cancellation,
};
use super::order_shipment_projection::{ManualShipmentCommand, OrderShipmentProjector};

const ORDER_CANCELLATION_BOUNDARY: &str = "commerce_order_cancellation";
const ORDER_CANCELLATION_METADATA_KEY: &str = "order_cancellation";
const COLLECTION_PAGE_SIZE: u64 = 100;

/// Longest cancellation reason the fulfillment owner accepts; checked up front so an over-long
/// reason is a validation error instead of a retryable failure in the middle of the saga.
const MAX_CANCELLATION_REASON_CHARS: usize = 500;

/// Order statuses an operator may cancel from (mirrors the order owner's `can_cancel`).
const CANCELLABLE_ORDER_STATUSES: [&str; 4] = ["pending", "confirmed", "paid", "shipped"];

/// A payment effect the cancellation has to perform for one collection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PaymentCancellationAction {
    /// Void an unpaid or only authorized collection through the provider.
    Void { collection_id: Uuid },
    /// Refund the captured amount that no other refund already claims.
    Refund {
        collection_id: Uuid,
        amount: Decimal,
    },
}

/// Why a cancellation cannot be planned. Reported before any effect is executed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CancellationBlock {
    ShippedItems { fulfillment_id: Uuid },
    UnknownFulfillmentStatus { fulfillment_id: Uuid },
    UnknownCollectionStatus { collection_id: Uuid },
    PaymentAmountsUnverified,
}

impl CancellationBlock {
    fn into_port_error(self) -> PortError {
        match self {
            Self::ShippedItems { fulfillment_id } => PortError::conflict(
                "order_cancellation.shipped_items",
                format!(
                    "fulfillment {fulfillment_id} already shipped items; use a return instead of a cancellation"
                ),
            ),
            Self::UnknownFulfillmentStatus { fulfillment_id } => PortError::conflict(
                "order_cancellation.unknown_fulfillment_status",
                format!("fulfillment {fulfillment_id} has an unknown status"),
            ),
            Self::PaymentAmountsUnverified => unverified_payment_scope(),
            Self::UnknownCollectionStatus { collection_id } => PortError::conflict(
                "order_cancellation.unknown_collection_status",
                format!("payment collection {collection_id} has an unknown status"),
            ),
        }
    }
}

/// Fulfillments that must be cancelled. Cancelled fulfillments are already done; a fulfillment
/// with shipped quantity is physically out of the warehouse and blocks the cancellation.
pub(crate) fn plan_fulfillment_cancellation(
    fulfillments: &[FulfillmentResponse],
) -> Result<Vec<Uuid>, CancellationBlock> {
    let mut to_cancel = Vec::new();
    for fulfillment in fulfillments {
        match fulfillment.status_kind() {
            FulfillmentStatusKind::Cancelled => {}
            FulfillmentStatusKind::Unknown => {
                return Err(CancellationBlock::UnknownFulfillmentStatus {
                    fulfillment_id: fulfillment.id,
                });
            }
            FulfillmentStatusKind::Shipped | FulfillmentStatusKind::Delivered => {
                return Err(CancellationBlock::ShippedItems {
                    fulfillment_id: fulfillment.id,
                });
            }
            FulfillmentStatusKind::Pending => {
                if fulfillment
                    .items
                    .iter()
                    .any(|item| item.shipped_quantity > 0)
                {
                    return Err(CancellationBlock::ShippedItems {
                        fulfillment_id: fulfillment.id,
                    });
                }
                to_cancel.push(fulfillment.id);
            }
        }
    }
    Ok(to_cancel)
}

/// Payment effects for the collections of an order.
///
/// A captured collection is refunded for `captured - other refunds`, where "other" excludes a
/// refund this cancellation already created (it carries the cancellation marker in its metadata),
/// so a retry after a provider failure re-submits the same amount under the same creation key
/// instead of concluding that nothing is left to refund.
pub(crate) fn plan_payment_cancellation(
    collections: &[PaymentCollectionResponse],
) -> Result<Vec<PaymentCancellationAction>, CancellationBlock> {
    let mut actions = Vec::new();
    for collection in collections {
        match collection.status_kind() {
            PaymentCollectionStatusKind::Cancelled => {}
            PaymentCollectionStatusKind::Unknown => {
                return Err(CancellationBlock::UnknownCollectionStatus {
                    collection_id: collection.id,
                });
            }
            PaymentCollectionStatusKind::Pending | PaymentCollectionStatusKind::Authorized => {
                actions.push(PaymentCancellationAction::Void {
                    collection_id: collection.id,
                });
            }
            PaymentCollectionStatusKind::Captured => {
                let claimed_by_others = collection
                    .refunds
                    .iter()
                    .filter(|refund| refund.status_kind() != RefundStatusKind::Cancelled)
                    .filter(|refund| !is_cancellation_refund(&refund.metadata))
                    .try_fold(Decimal::ZERO, |acc, refund| acc.checked_add(refund.amount))
                    .ok_or(CancellationBlock::PaymentAmountsUnverified)?;
                let refundable = collection
                    .captured_amount
                    .checked_sub(claimed_by_others)
                    .ok_or(CancellationBlock::PaymentAmountsUnverified)?;
                if refundable > Decimal::ZERO {
                    actions.push(PaymentCancellationAction::Refund {
                        collection_id: collection.id,
                        amount: refundable,
                    });
                }
            }
        }
    }
    Ok(actions)
}

pub(crate) fn validate_cancellation_reason(reason: Option<&str>) -> Result<(), PortError> {
    match reason {
        Some(reason) if reason.trim().chars().count() > MAX_CANCELLATION_REASON_CHARS => {
            Err(PortError::validation(
                "order_cancellation.reason_too_long",
                format!(
                    "cancellation reason must be at most {MAX_CANCELLATION_REASON_CHARS} characters"
                ),
            ))
        }
        _ => Ok(()),
    }
}

fn is_cancellation_refund(metadata: &Value) -> bool {
    metadata.get(ORDER_CANCELLATION_METADATA_KEY).is_some()
}

fn refund_creation_key(collection_id: Uuid) -> String {
    format!("order_cancellation:{collection_id}:refund")
}

/// Orchestrates the cancellation of an order across the fulfillment and payment owners.
#[derive(Clone)]
pub struct OrderCancellationOrchestrator {
    order_native_runtime: Option<rustok_order::OrderServiceRuntime>,
    db: DatabaseConnection,
    event_bus: TransactionalEventBus,
    inventory: Option<
        rustok_inventory_ports::InventoryCheckoutCancellationNativePort<
            sea_orm::DatabaseTransaction,
        >,
    >,
    payment_reads: Arc<dyn PaymentAdminReadPort>,
    payment_collections: Arc<dyn PaymentAdminCollectionCommandPort>,
    payment_refunds: Arc<dyn PaymentAdminRefundCommandPort>,
    fulfillment_reads: Arc<dyn FulfillmentReadPort>,
    fulfillment_commands: Arc<dyn FulfillmentAdminCommandPort>,
}

impl OrderCancellationOrchestrator {
    /// Fulfillment and Payment ports are selected at composition. Cancellation never
    /// substitutes a native owner or executes a payment provider itself.
    pub fn new(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        fulfillment_reads: Arc<dyn FulfillmentReadPort>,
        fulfillment_commands: Arc<dyn FulfillmentAdminCommandPort>,
        payment_reads: Arc<dyn PaymentAdminReadPort>,
        payment_collections: Arc<dyn PaymentAdminCollectionCommandPort>,
        payment_refunds: Arc<dyn PaymentAdminRefundCommandPort>,
        inventory: Option<
            rustok_inventory_ports::InventoryCheckoutCancellationNativePort<
                sea_orm::DatabaseTransaction,
            >,
        >,
    ) -> Self {
        Self {
            order_native_runtime: None,
            db,
            event_bus,
            inventory,
            payment_reads,
            payment_collections,
            payment_refunds,
            fulfillment_reads,
            fulfillment_commands,
        }
    }

    pub fn with_order_native_runtime(
        mut self,
        runtime: Option<rustok_order::OrderServiceRuntime>,
    ) -> Self {
        self.order_native_runtime = runtime;
        self
    }

    /// Cancels the order and unwinds its fulfillments and payments. Safe to repeat.
    pub async fn cancel(
        &self,
        context: PortContext,
        request: CancelOrderRequest,
    ) -> Result<OrderResponse, PortError> {
        context.require_write_semantics()?;
        if request.order_id.is_nil() {
            return Err(PortError::validation(
                "order.order_id_nil",
                "order_id must not be a nil UUID",
            ));
        }
        validate_cancellation_reason(request.reason.as_deref())?;
        let tenant_id = parse_uuid(context.tenant_id.as_str(), "tenant_id")?;
        let actor_id = parse_uuid(context.actor.id.as_str(), "actor_id")?;
        let order_id = request.order_id;
        tracing::debug!(
            boundary = ORDER_CANCELLATION_BOUNDARY,
            tenant_id = %tenant_id,
            order_id = %order_id,
            "order cancellation entered"
        );

        let order_service = OrderService::new(self.db.clone(), self.event_bus.clone())
            .with_native_runtime(self.order_native_runtime.clone());
        let order = order_service
            .get_order(tenant_id, order_id)
            .await
            .map_err(map_order_error)?;
        if order.status == "cancelled" {
            return Ok(order);
        }
        if !CANCELLABLE_ORDER_STATUSES.contains(&order.status.as_str()) {
            return Err(PortError::conflict(
                "order_cancellation.status_not_cancellable",
                format!("order in status `{}` cannot be cancelled", order.status),
            ));
        }

        // Phase 1: reject known scope/plan conflicts before effects. Concurrent changes and
        // later owner/storage failures remain possible; this is not distributed atomicity.
        let checkout_route =
            match plan_checkout_cancellation(&self.db, &order, self.inventory.as_deref()).await {
                Ok(route) => route,
                Err(error) => {
                    // A concurrent winner may have written the fence after our initial read.
                    let current = order_service
                        .get_order(tenant_id, order_id)
                        .await
                        .map_err(map_order_error)?;
                    if current.status == "cancelled" {
                        return Ok(current);
                    }
                    return Err(error);
                }
            };
        let fulfillments = self
            .read_fulfillments(&context, tenant_id, order_id)
            .await?;
        let fulfillment_ids = plan_fulfillment_cancellation(&fulfillments)
            .map_err(CancellationBlock::into_port_error)?;

        let collections = self.read_payments(&context, tenant_id, order_id).await?;
        let payment_actions =
            plan_payment_cancellation(&collections).map_err(CancellationBlock::into_port_error)?;

        // Phase 2: effects, safest first. Money moves last, right before the order status flips.
        self.cancel_fulfillments(&context, &request, &fulfillment_ids)
            .await?;
        self.unwind_payments(&context, tenant_id, &request, &payment_actions)
            .await?;

        let result = if checkout_route != CheckoutCancellationRoute::Ordinary {
            order_service
                .cancel_order_with_local_effect(
                    tenant_id,
                    actor_id,
                    order_id,
                    request.reason,
                    &MountedCheckoutCancellationEffect {
                        context: &context,
                        expected_route: checkout_route,
                        inventory: self.inventory.as_deref(),
                    },
                )
                .await
        } else {
            order_service
                .cancel_order(tenant_id, actor_id, order_id, request.reason)
                .await
                .map_err(CompletedCheckoutCancellationError::from)
        };
        match result {
            Ok(order) => Ok(order),
            // A concurrent cancellation won the race; the result is the same cancelled order.
            Err(CompletedCheckoutCancellationError::Order(OrderError::InvalidTransition {
                from,
                ..
            })) if from == "cancelled" => order_service
                .get_order(tenant_id, order_id)
                .await
                .map_err(map_order_error),
            Err(CompletedCheckoutCancellationError::Order(error)) => Err(map_order_error(error)),
            Err(CompletedCheckoutCancellationError::Inventory(error)) => Err(error),
        }
    }

    async fn read_fulfillments(
        &self,
        context: &PortContext,
        tenant_id: Uuid,
        order_id: Uuid,
    ) -> Result<Vec<FulfillmentResponse>, PortError> {
        const MAX_FULFILLMENTS: u64 = 1024;
        const PAGE_SIZE: u64 = 100;
        let mut result = Vec::new();
        let mut ids = std::collections::BTreeSet::new();
        let mut child_ids = std::collections::BTreeSet::new();
        let mut expected_total = None;
        for page in 1..=MAX_FULFILLMENTS.div_ceil(PAGE_SIZE) {
            let response = self
                .fulfillment_reads
                .list_fulfillment_projections(
                    context.clone(),
                    ListFulfillmentProjectionsRequest {
                        page,
                        per_page: PAGE_SIZE,
                        status: None,
                        order_id: Some(order_id),
                        customer_id: None,
                    },
                )
                .await?;
            if response.total > MAX_FULFILLMENTS || response.items.len() > PAGE_SIZE as usize {
                return Err(PortError::invariant_violation(
                    "order_cancellation.fulfillment_limit",
                    "cancellation requires a complete bounded Fulfillment plan; split or reconcile owner work",
                ));
            }
            // Freeze the first total; shrinking/growing totals or short nonterminal pages can
            // otherwise skip a fulfillment while still claiming complete coverage.
            let total = *expected_total.get_or_insert(response.total);
            let remaining = total
                .checked_sub(result.len() as u64)
                .ok_or_else(unverified_fulfillment_scope)?;
            if response.total != total || response.items.len() as u64 != remaining.min(PAGE_SIZE) {
                return Err(unverified_fulfillment_scope());
            }
            for item in response.items {
                let mut order_lines = std::collections::BTreeSet::new();
                if item.id.is_nil()
                    || item.tenant_id != tenant_id
                    || item.order_id != order_id
                    || !ids.insert(item.id)
                    || item.items.len() > rustok_fulfillment_ports::MAX_SHIPMENT_STOCK_ITEMS
                    || item.items.iter().any(|line| {
                        line.id.is_nil()
                            || line.order_line_item_id.is_nil()
                            || line.fulfillment_id != item.id
                            || !child_ids.insert(line.id)
                            || !order_lines.insert(line.order_line_item_id)
                            || line.quantity <= 0
                            || line.shipped_quantity < 0
                            || line.delivered_quantity < 0
                            || line.delivered_quantity > line.shipped_quantity
                            || line.shipped_quantity > line.quantity
                            || (item.status == "pending"
                                && (line.shipped_quantity != 0 || line.delivered_quantity != 0))
                    })
                {
                    return Err(unverified_fulfillment_scope());
                }
                result.push(item);
            }
            if result.len() as u64 == total {
                return Ok(result);
            }
        }
        Err(PortError::invariant_violation(
            "order_cancellation.fulfillment_limit",
            "Fulfillment plan exceeded its bounded page budget",
        ))
    }

    async fn cancel_fulfillments(
        &self,
        context: &PortContext,
        request: &CancelOrderRequest,
        fulfillment_ids: &[Uuid],
    ) -> Result<(), PortError> {
        for fulfillment_id in fulfillment_ids {
            self.fulfillment_commands
                .cancel_pending_fulfillment(
                    context.clone().with_idempotency_key(format!(
                        "order-cancellation:{}:fulfillment:{}:cancel",
                        request.order_id, fulfillment_id
                    )),
                    CancelAdminFulfillmentRequest {
                        fulfillment_id: *fulfillment_id,
                        input: CancelFulfillmentInput {
                            reason: request.reason.clone(),
                            metadata: cancellation_metadata(request.order_id),
                        },
                    },
                )
                .await?;
        }
        Ok(())
    }

    async fn read_payments(
        &self,
        context: &PortContext,
        tenant_id: Uuid,
        order_id: Uuid,
    ) -> Result<Vec<PaymentCollectionResponse>, PortError> {
        let page = self
            .payment_reads
            .list_payment_collection_projections(
                context.clone(),
                ListPaymentCollectionProjectionsRequest {
                    page: 1,
                    per_page: COLLECTION_PAGE_SIZE,
                    status: None,
                    order_id: Some(order_id),
                    cart_id: None,
                    customer_id: None,
                },
            )
            .await?;
        // A truncated plan could close the order while leaving a payment behind.
        if page.total > COLLECTION_PAGE_SIZE || page.items.len() as u64 != page.total {
            return Err(unverified_payment_scope());
        }
        let mut ids = std::collections::BTreeSet::new();
        let mut refund_ids = std::collections::BTreeSet::new();
        for collection in &page.items {
            if collection.id.is_nil()
                || !ids.insert(collection.id)
                || collection.tenant_id != tenant_id
                || collection.order_id != Some(order_id)
                || collection.captured_amount < Decimal::ZERO
                || collection.refunds.iter().any(|refund| {
                    refund.id.is_nil()
                        || !refund_ids.insert(refund.id)
                        || refund.tenant_id != tenant_id
                        || refund.payment_collection_id != collection.id
                        || refund.currency_code != collection.currency_code
                        || refund.amount <= Decimal::ZERO
                        || refund.status_kind() == RefundStatusKind::Unknown
                })
            {
                return Err(unverified_payment_scope());
            }
        }
        Ok(page.items)
    }

    async fn unwind_payments(
        &self,
        context: &PortContext,
        tenant_id: Uuid,
        request: &CancelOrderRequest,
        actions: &[PaymentCancellationAction],
    ) -> Result<(), PortError> {
        for action in actions {
            match *action {
                PaymentCancellationAction::Void { collection_id } => {
                    let collection = self
                        .payment_collections
                        .cancel_payment_collection(
                            context.clone().with_idempotency_key(format!(
                                "payment_collection:{collection_id}:cancel"
                            )),
                            CancelAdminPaymentCollectionRequest {
                                collection_id,
                                input: CancelPaymentInput {
                                    reason: request.reason.clone(),
                                    metadata: cancellation_metadata(request.order_id),
                                },
                            },
                        )
                        .await?;
                    if collection.tenant_id != tenant_id
                        || collection.order_id != Some(request.order_id)
                        || collection.id != collection_id
                        || collection.status_kind() != PaymentCollectionStatusKind::Cancelled
                    {
                        return Err(unverified_payment_scope());
                    }
                }
                PaymentCancellationAction::Refund {
                    collection_id,
                    amount,
                } => {
                    let creation_key = refund_creation_key(collection_id);
                    let refund = self
                        .payment_refunds
                        .create_refund(
                            context.clone().with_idempotency_key(creation_key.clone()),
                            CreateAdminRefundRequest {
                                collection_id,
                                creation_key,
                                input: CreateRefundInput {
                                    amount,
                                    reason: request
                                        .reason
                                        .clone()
                                        .or_else(|| Some("order_cancelled".into())),
                                    metadata: cancellation_metadata(request.order_id),
                                },
                            },
                        )
                        .await?;
                    if refund.id.is_nil()
                        || refund.tenant_id != tenant_id
                        || refund.payment_collection_id != collection_id
                        || refund.amount != amount
                        || !matches!(
                            refund.status_kind(),
                            RefundStatusKind::Pending | RefundStatusKind::Refunded
                        )
                    {
                        return Err(unverified_payment_scope());
                    }
                }
            }
        }
        Ok(())
    }
}

fn unverified_payment_scope() -> PortError {
    PortError::invariant_violation(
        "order_cancellation.payment_scope_unverified",
        "selected Payment owner could not confirm the order's payment plan or effect",
    )
}

fn unverified_fulfillment_scope() -> PortError {
    PortError::invariant_violation(
        "order_cancellation.fulfillment_scope_unverified",
        "selected Fulfillment page coverage, child identity or counters do not correlate to the frozen tenant/Order scope; re-read before effects",
    )
}

fn cancellation_metadata(order_id: Uuid) -> Value {
    json!({
        (ORDER_CANCELLATION_METADATA_KEY): {
            "order_id": order_id,
        }
    })
}

pub(super) fn parse_uuid(value: &str, field: &'static str) -> Result<Uuid, PortError> {
    Uuid::parse_str(value.trim()).map_err(|_| {
        PortError::validation(
            format!("order_cancellation.{field}_invalid"),
            format!("{field} must be a UUID"),
        )
    })
}

pub(super) fn unavailable(code: &'static str, error: impl std::fmt::Display) -> PortError {
    PortError::unavailable(code, error.to_string())
}

pub(super) fn map_order_error(error: OrderError) -> PortError {
    match error {
        OrderError::OrderNotFound(order_id) => PortError::not_found(
            "order.order_not_found",
            format!("order {order_id} was not found"),
        ),
        OrderError::Validation(message) => PortError::validation("order.validation", message),
        OrderError::InvalidTransition { from, to } => PortError::conflict(
            "order.invalid_transition",
            format!("invalid order status transition: {from} -> {to}"),
        ),
        OrderError::IdempotencyConflict => PortError::conflict(
            "order.idempotency_conflict",
            "order command idempotency key conflicts with another request",
        ),
        other => unavailable("order.storage_unavailable", other),
    }
}

/// Order admin command port that routes `cancel` through [`OrderCancellationOrchestrator`] and
/// delegates every other command to the order owner unchanged.
pub struct OrchestratedOrderAdminCommandPort {
    inner: OrderAdminCommandRuntime,
    orchestrator: OrderCancellationOrchestrator,
    shipment_projector: OrderShipmentProjector,
}

impl OrchestratedOrderAdminCommandPort {
    pub fn new(
        inner: OrderAdminCommandRuntime,
        orchestrator: OrderCancellationOrchestrator,
        shipment_projector: OrderShipmentProjector,
    ) -> Self {
        Self {
            inner,
            orchestrator,
            shipment_projector,
        }
    }
}

#[async_trait]
impl OrderAdminCommandPort for OrchestratedOrderAdminCommandPort {
    async fn mark_paid(
        &self,
        context: PortContext,
        request: MarkOrderPaidRequest,
    ) -> Result<OrderResponse, PortError> {
        self.inner.command_port().mark_paid(context, request).await
    }

    async fn ship(
        &self,
        context: PortContext,
        request: ShipOrderRequest,
    ) -> Result<OrderResponse, PortError> {
        self.shipment_projector
            .ensure_manual_command_allowed(&context, request.order_id, ManualShipmentCommand::Ship)
            .await?;
        self.inner.command_port().ship(context, request).await
    }

    async fn deliver(
        &self,
        context: PortContext,
        request: DeliverOrderRequest,
    ) -> Result<OrderResponse, PortError> {
        self.shipment_projector
            .ensure_manual_command_allowed(
                &context,
                request.order_id,
                ManualShipmentCommand::Deliver,
            )
            .await?;
        self.inner.command_port().deliver(context, request).await
    }

    async fn cancel(
        &self,
        context: PortContext,
        request: CancelOrderRequest,
    ) -> Result<OrderResponse, PortError> {
        if !self.inner.is_in_process() {
            return Err(PortError::unavailable(
                "order_cancellation.embedded_order_required",
                "Commerce cancellation requires the embedded Order transaction owner",
            ));
        }
        self.orchestrator.cancel(context, request).await
    }
}

/// Wraps an order admin command runtime so that `cancel` unwinds fulfillments and payments.
pub fn orchestrated_order_admin_command_runtime(
    inner: OrderAdminCommandRuntime,
    orchestrator: OrderCancellationOrchestrator,
    shipment_projector: OrderShipmentProjector,
) -> OrderAdminCommandRuntime {
    OrderAdminCommandRuntime::new(Arc::new(OrchestratedOrderAdminCommandPort::new(
        inner,
        orchestrator,
        shipment_projector,
    )))
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use rust_decimal_macros::dec;
    use rustok_fulfillment_ports::FulfillmentItemResponse;
    use rustok_payment::dto::RefundResponse;

    use super::*;

    fn fulfillment(status: &str, shipped_quantity: i32) -> FulfillmentResponse {
        let now = Utc::now();
        let id = Uuid::new_v4();
        FulfillmentResponse {
            id,
            tenant_id: Uuid::new_v4(),
            order_id: Uuid::new_v4(),
            shipping_option_id: None,
            customer_id: None,
            status: status.to_string(),
            carrier: None,
            tracking_number: None,
            delivered_note: None,
            cancellation_reason: None,
            items: vec![FulfillmentItemResponse {
                id: Uuid::new_v4(),
                fulfillment_id: id,
                order_line_item_id: Uuid::new_v4(),
                quantity: 2,
                shipped_quantity,
                delivered_quantity: 0,
                metadata: json!({}),
                created_at: now,
                updated_at: now,
            }],
            metadata: json!({}),
            created_at: now,
            updated_at: now,
            shipped_at: None,
            delivered_at: None,
            cancelled_at: None,
        }
    }

    fn refund(status: &str, amount: Decimal, metadata: Value) -> RefundResponse {
        let now = Utc::now();
        RefundResponse {
            id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            payment_collection_id: Uuid::new_v4(),
            status: status.to_string(),
            currency_code: "USD".to_string(),
            amount,
            reason: None,
            metadata,
            created_at: now,
            updated_at: now,
            refunded_at: None,
            cancelled_at: None,
        }
    }

    fn collection(
        status: &str,
        captured_amount: Decimal,
        refunds: Vec<RefundResponse>,
    ) -> PaymentCollectionResponse {
        let now = Utc::now();
        PaymentCollectionResponse {
            id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            cart_id: None,
            order_id: Some(Uuid::new_v4()),
            customer_id: None,
            status: status.to_string(),
            currency_code: "USD".to_string(),
            amount: dec!(100),
            authorized_amount: dec!(100),
            captured_amount,
            refunded_amount: Decimal::ZERO,
            provider_id: None,
            cancellation_reason: None,
            metadata: json!({}),
            created_at: now,
            updated_at: now,
            authorized_at: None,
            captured_at: None,
            cancelled_at: None,
            payments: Vec::new(),
            refunds,
        }
    }

    #[test]
    fn pending_fulfillments_are_cancelled_and_cancelled_ones_are_skipped() {
        let pending = fulfillment("pending", 0);
        let cancelled = fulfillment("cancelled", 0);
        let plan = plan_fulfillment_cancellation(&[pending.clone(), cancelled])
            .expect("plan must succeed");
        assert_eq!(plan, vec![pending.id]);
    }

    #[test]
    fn shipped_items_block_the_cancellation() {
        let shipped = fulfillment("shipped", 2);
        assert_eq!(
            plan_fulfillment_cancellation(std::slice::from_ref(&shipped)),
            Err(CancellationBlock::ShippedItems {
                fulfillment_id: shipped.id
            })
        );
        let partially = fulfillment("pending", 1);
        assert_eq!(
            plan_fulfillment_cancellation(std::slice::from_ref(&partially)),
            Err(CancellationBlock::ShippedItems {
                fulfillment_id: partially.id
            })
        );
        let unknown = fulfillment("mystery", 0);
        assert!(plan_fulfillment_cancellation(&[unknown]).is_err());
    }

    #[test]
    fn unpaid_collections_are_voided_and_cancelled_ones_skipped() {
        let pending = collection("pending", Decimal::ZERO, Vec::new());
        let authorized = collection("authorized", Decimal::ZERO, Vec::new());
        let cancelled = collection("cancelled", Decimal::ZERO, Vec::new());
        let plan = plan_payment_cancellation(&[pending.clone(), authorized.clone(), cancelled])
            .expect("plan must succeed");
        assert_eq!(
            plan,
            vec![
                PaymentCancellationAction::Void {
                    collection_id: pending.id
                },
                PaymentCancellationAction::Void {
                    collection_id: authorized.id
                },
            ]
        );
    }

    #[test]
    fn captured_collection_is_refunded_for_the_unclaimed_amount() {
        let captured = collection(
            "captured",
            dec!(100),
            vec![
                refund("refunded", dec!(30), json!({})),
                refund("cancelled", dec!(50), json!({})),
            ],
        );
        let plan =
            plan_payment_cancellation(std::slice::from_ref(&captured)).expect("plan must succeed");
        assert_eq!(
            plan,
            vec![PaymentCancellationAction::Refund {
                collection_id: captured.id,
                amount: dec!(70)
            }]
        );
    }

    #[test]
    fn retry_resubmits_the_refund_that_the_cancellation_already_reserved() {
        let marker = cancellation_metadata(Uuid::new_v4());
        let captured = collection(
            "captured",
            dec!(100),
            vec![refund("pending", dec!(100), marker)],
        );
        let plan =
            plan_payment_cancellation(std::slice::from_ref(&captured)).expect("plan must succeed");
        assert_eq!(
            plan,
            vec![PaymentCancellationAction::Refund {
                collection_id: captured.id,
                amount: dec!(100)
            }]
        );
    }

    #[test]
    fn fully_refunded_collection_needs_no_action() {
        let captured = collection(
            "captured",
            dec!(100),
            vec![refund("refunded", dec!(100), json!({}))],
        );
        assert!(
            plan_payment_cancellation(&[captured])
                .expect("plan must succeed")
                .is_empty()
        );
    }

    #[test]
    fn unknown_collection_status_blocks_the_cancellation() {
        let unknown = collection("mystery", Decimal::ZERO, Vec::new());
        assert!(plan_payment_cancellation(&[unknown]).is_err());
    }

    #[test]
    fn over_long_reason_is_a_validation_error() {
        assert!(validate_cancellation_reason(None).is_ok());
        assert!(validate_cancellation_reason(Some("customer asked")).is_ok());
        assert!(validate_cancellation_reason(Some(&"x".repeat(500))).is_ok());
        assert!(validate_cancellation_reason(Some(&"x".repeat(501))).is_err());
    }
}

#[cfg(test)]
#[path = "order_cancellation/selected_fulfillment_tests.rs"]
mod selected_fulfillment_tests;
