use std::{sync::Arc, time::Duration};

use rustok_api::{PLATFORM_FALLBACK_LOCALE, PortActor, PortContext, PortError, PortErrorKind};
use rustok_cart_ports::{
    CART_CHECKOUT_TRANSACTION_CLAIM, CartCheckoutTransactionRequest, CartStatus,
};
use rustok_core::events::TransactionalEventBus;
use rustok_inventory::{
    InventoryIdentityReservationReleaseRequest, InventoryIdentityReservationRetirement,
    InventoryIdentityReservationRetirementRequest, InventoryReservationIdentityPort,
};
use rustok_order::{
    CheckoutOrderCompensationPort, CheckoutOrderCompensationRequest, OrderStatusKind,
};
use rustok_payment_ports::PaymentCollectionStatusKind;
use rustok_payment_ports::{CheckoutPaymentCompensationPort, CheckoutPaymentCompensationRequest};
use sea_orm::{DatabaseConnection, TransactionTrait};
use serde_json::json;
use thiserror::Error;
use uuid::Uuid;

use crate::entities::{checkout_inventory_reservation, checkout_operation};

use super::{
    CheckoutInventoryReservationError, CheckoutInventoryReservationJournal,
    CheckoutInventoryReservationStatus, CheckoutOperationError, CheckoutOperationJournal,
    CheckoutOperationStage, CheckoutOperationStatus, DEFAULT_CHECKOUT_LEASE_SECONDS,
};

const COMPENSATION_PORT_DEADLINE_SECONDS: u64 = 3;
const CHECKOUT_COMPENSATION_OWNER_BOUNDARY: &str = "checkout_compensation_owner_port";
const PAYMENT_COMPENSATION_OWNER: &str = "rustok_payment";
const ORDER_COMPENSATION_OWNER: &str = "rustok_order";
const INVENTORY_COMPENSATION_OWNER: &str = "rustok_inventory";
const CART_COMPENSATION_OWNER: &str = "rustok_cart";
const PAYMENT_COMPENSATION_OPERATION: &str = "compensate_checkout_payment";
const ORDER_COMPENSATION_OPERATION: &str = "compensate_checkout_order";
const INVENTORY_COMPENSATION_OPERATION: &str = "release_inventory_by_identity";
const INVENTORY_RETIREMENT_OPERATION: &str = "retire_unallocated_inventory_by_identity";
const ORDER_MANUAL_RECONCILIATION_CODE: &str = "order.checkout_compensation_manual_reconciliation";
const PAYMENT_MANUAL_RECONCILIATION_CODE: &str =
    "payment.checkout_compensation_manual_reconciliation";

#[derive(Debug, Error)]
pub enum CheckoutCompensationError {
    #[error(transparent)]
    Operation(#[from] CheckoutOperationError),
    #[error(transparent)]
    ReservationJournal(#[from] CheckoutInventoryReservationError),
    #[error("checkout compensation requires manual reconciliation: {0}")]
    ManualReconciliation(String),
    #[error("checkout compensation conflict: {0}")]
    Conflict(String),
    #[error(
        "checkout compensation boundary `{stage}` failed with `{code}` (retryable={retryable}): {message}"
    )]
    Boundary {
        stage: &'static str,
        code: String,
        message: String,
        retryable: bool,
    },
    #[error("checkout compensation failed: {compensation}; journal update failed: {journal}")]
    CompensationAndJournal {
        compensation: Box<CheckoutCompensationError>,
        journal: CheckoutOperationError,
    },
}

pub type CheckoutCompensationResult<T> = Result<T, CheckoutCompensationError>;

pub struct CheckoutCompensationService {
    owner_db: DatabaseConnection,
    operation_journal: CheckoutOperationJournal,
    reservation_journal: CheckoutInventoryReservationJournal,
    reservation_port: Arc<dyn InventoryReservationIdentityPort>,
    order_compensation_port: Option<Arc<dyn CheckoutOrderCompensationPort>>,
    payment_compensation_port: Option<Arc<dyn CheckoutPaymentCompensationPort>>,
    cart_transaction: Option<crate::CheckoutCartTransaction>,
    lease_seconds: i64,
    port_deadline: Duration,
}

impl CheckoutCompensationService {
    pub fn new(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        reservation_port: Arc<dyn InventoryReservationIdentityPort>,
        order_compensation_port: Option<Arc<dyn CheckoutOrderCompensationPort>>,
        payment_compensation_port: Option<Arc<dyn CheckoutPaymentCompensationPort>>,
        payment_admission_fence: Option<crate::CheckoutPaymentAdmissionFence>,
        cart_transaction: Option<crate::CheckoutCartTransaction>,
    ) -> Self {
        Self {
            owner_db: db.clone(),
            operation_journal: CheckoutOperationJournal::new(db.clone(), event_bus.clone())
                .with_payment_admission_fence(payment_admission_fence),
            reservation_journal: CheckoutInventoryReservationJournal::new(db.clone()),
            reservation_port,
            order_compensation_port,
            payment_compensation_port,
            cart_transaction,
            lease_seconds: DEFAULT_CHECKOUT_LEASE_SECONDS,
            port_deadline: Duration::from_secs(COMPENSATION_PORT_DEADLINE_SECONDS),
        }
    }

    pub fn with_lease_seconds(mut self, lease_seconds: i64) -> Self {
        self.lease_seconds = lease_seconds;
        self
    }

    pub async fn compensate(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        operation_id: Uuid,
        lease_owner: impl Into<String>,
    ) -> CheckoutCompensationResult<checkout_operation::Model> {
        if tenant_id.is_nil() || operation_id.is_nil() {
            return Err(CheckoutCompensationError::Conflict(
                "tenant_id and operation_id must not be nil UUID".to_string(),
            ));
        }
        // Both owners may already have durable effects even if Commerce has not saved
        // their IDs. Resolve both before claiming an attempt or touching any owner.
        let (Some(order_port), Some(payment_port)) = (
            self.order_compensation_port.as_deref(),
            self.payment_compensation_port.as_deref(),
        ) else {
            let current = self.operation_journal.get(tenant_id, operation_id).await?;
            if current.status == CheckoutOperationStatus::Compensated.as_str() {
                return Ok(current);
            }
            let (stage, code, message) = if self.order_compensation_port.is_none() {
                (
                    "compensate_order",
                    "checkout.order_compensation_provider_missing",
                    "Checkout Order compensation is temporarily unavailable",
                )
            } else {
                (
                    "compensate_payment",
                    "checkout.payment_compensation_provider_missing",
                    "Checkout Payment compensation is temporarily unavailable",
                )
            };
            return Err(CheckoutCompensationError::Boundary {
                stage,
                code: code.into(),
                message: message.into(),
                retryable: true,
            });
        };
        if self.cart_transaction.is_none() {
            let current = self.operation_journal.get(tenant_id, operation_id).await?;
            if current.status == CheckoutOperationStatus::Compensated.as_str() {
                return Ok(current);
            }
            return Err(CheckoutCompensationError::Boundary {
                stage: "release_cart",
                code: "checkout.cart_transaction_provider_missing".into(),
                message: "Checkout Cart settlement is temporarily unavailable".into(),
                retryable: true,
            });
        }
        if let Err(error) = self.operation_journal.require_payment_admission_fence() {
            let current = self.operation_journal.get(tenant_id, operation_id).await?;
            if current.status == CheckoutOperationStatus::Compensated.as_str() {
                return Ok(current);
            }
            return Err(error.into());
        }
        let lease_owner = lease_owner.into();
        tracing::debug!(
            tenant_id = %tenant_id,
            actor_id = %actor_id,
            operation_id = %operation_id,
            lease_owner = %lease_owner,
            "CheckoutCompensationService (owner ports)::compensate entry"
        );
        let Some(operation) = self
            .operation_journal
            .claim_compensation(
                tenant_id,
                operation_id,
                lease_owner.as_str(),
                self.lease_seconds,
            )
            .await?
        else {
            let current = self.operation_journal.get(tenant_id, operation_id).await?;
            if current.status == CheckoutOperationStatus::Compensated.as_str() {
                return Ok(current);
            }
            return Err(CheckoutCompensationError::Conflict(
                "checkout operation cannot be claimed for compensation".into(),
            ));
        };

        let result = match self
            .compensate_claimed(order_port, payment_port, tenant_id, actor_id, &operation)
            .await
        {
            Ok(()) => {
                self.finish_compensation(tenant_id, operation.id, &lease_owner)
                    .await
            }
            Err(error) => Err(error),
        };
        match result {
            Ok(operation) => Ok(operation),
            Err(compensation) => {
                let code = compensation_error_code(&compensation);
                let message = compensation.to_string();
                match self
                    .operation_journal
                    .mark_compensation_retryable(
                        tenant_id,
                        operation.id,
                        lease_owner,
                        code,
                        message,
                    )
                    .await
                {
                    Ok(_) => Err(compensation),
                    Err(CheckoutOperationError::Conflict(_))
                        if matches!(
                            &compensation,
                            CheckoutCompensationError::Boundary { stage: "compensate_order", code, .. }
                                if code == super::super::checkout_inventory_order_cancellation::COMPENSATION_ATTEMPT_CHANGED
                        ) =>
                    {
                        Err(CheckoutCompensationError::Conflict(
                            "checkout compensation attempt is no longer current".into(),
                        ))
                    }
                    Err(journal) => Err(CheckoutCompensationError::CompensationAndJournal {
                        compensation: Box::new(compensation),
                        journal,
                    }),
                }
            }
        }
    }

    async fn compensate_claimed(
        &self,
        order_port: &dyn CheckoutOrderCompensationPort,
        payment_port: &dyn CheckoutPaymentCompensationPort,
        tenant_id: Uuid,
        actor_id: Uuid,
        operation: &checkout_operation::Model,
    ) -> CheckoutCompensationResult<()> {
        if stage_rank(operation.stage.as_str())?
            >= stage_rank(CheckoutOperationStage::PaymentCaptured.as_str())?
        {
            return Err(CheckoutCompensationError::ManualReconciliation(
                "captured checkout state requires refund reconciliation".into(),
            ));
        }

        // Refuse a foreign or corrupted binding before any Payment, Order, or
        // Inventory mutation. Order compensation can also release adopted stock.
        use super::super::checkout_order_plan::{CheckoutOrderPlanError, CheckoutOrderPlanJournal};
        CheckoutOrderPlanJournal::new(self.owner_db.clone())
            .find_bound(tenant_id, operation.id, operation.snapshot_hash.as_deref())
            .await
            .map_err(|error| match error {
                CheckoutOrderPlanError::Database(_) => CheckoutCompensationError::Boundary {
                    stage: "read_inventory_owner_binding",
                    code: "checkout.inventory_owner_binding_unavailable".into(),
                    message: "Checkout plan storage is temporarily unavailable".into(),
                    retryable: true,
                },
                _ => CheckoutCompensationError::ManualReconciliation(
                    "checkout Inventory owner binding could not be verified".into(),
                ),
            })?;

        self.compensate_payment(payment_port, tenant_id, actor_id, operation)
            .await?;
        self.compensate_order(order_port, tenant_id, actor_id, operation)
            .await?;

        // Order cancellation owns the disposition of adopted reservations.
        // Release pre-adoption identities only after Inventory independently
        // verifies that they are still bound to their original Cart lines.
        self.release_remaining_reservations(tenant_id, operation)
            .await?;
        Ok(())
    }

    async fn compensate_payment(
        &self,
        payment_port: &dyn CheckoutPaymentCompensationPort,
        tenant_id: Uuid,
        actor_id: Uuid,
        operation: &checkout_operation::Model,
    ) -> CheckoutCompensationResult<()> {
        let payment_context = payment_context(tenant_id, actor_id, operation, self.port_deadline);
        let snapshot = payment_port
            .compensate_checkout_payment(
                payment_context.clone(),
                CheckoutPaymentCompensationRequest {
                    checkout_operation_id: operation.id,
                    cart_id: operation.cart_id,
                    collection_id: operation.payment_collection_id,
                    reason: Some("checkout_compensation".to_string()),
                    metadata: json!({
                        "checkout": {
                            "operation_id": operation.id,
                            "compensation": true,
                        }
                    }),
                },
            )
            .await
            .map_err(|error| {
                owner_boundary_error(
                    &payment_context,
                    PAYMENT_COMPENSATION_OWNER,
                    PAYMENT_COMPENSATION_OPERATION,
                    "compensate_payment",
                    error,
                )
            })?;
        if let Some(snapshot) = snapshot {
            // The binding is checked only when the journal recorded one: a park
            // between the collection being created and `checkpoint` leaves the
            // column null, and the payment owner resolves that attempt's
            // collection from its own metadata link, so there is no binding here
            // to compare against. The status check is the same in both cases —
            // the compensation is done only once the collection is cancelled.
            if snapshot.collection_id.is_nil()
                || operation
                    .payment_collection_id
                    .is_some_and(|id| id != snapshot.collection_id)
            {
                return Err(CheckoutCompensationError::Conflict(
                    "payment compensation result does not match checkout operation".into(),
                ));
            }
            if !snapshot.captured_amount.is_zero() {
                return Err(CheckoutCompensationError::ManualReconciliation(
                    "Payment reported captured funds during checkout compensation".into(),
                ));
            }
            if snapshot.status_kind() != PaymentCollectionStatusKind::Cancelled {
                return Err(CheckoutCompensationError::Conflict(
                    "payment collection is not cancelled after checkout compensation".into(),
                ));
            }
        } else if operation.payment_collection_id.is_some() {
            return Err(CheckoutCompensationError::ManualReconciliation("checkout records a payment collection but payment owner returned no compensation result".into()));
        }
        Ok(())
    }

    async fn compensate_order(
        &self,
        order_port: &dyn CheckoutOrderCompensationPort,
        tenant_id: Uuid,
        actor_id: Uuid,
        operation: &checkout_operation::Model,
    ) -> CheckoutCompensationResult<()> {
        let order_context = order_context(tenant_id, actor_id, operation, self.port_deadline);
        let snapshot = order_port
            .compensate_checkout_order(
                order_context.clone(),
                CheckoutOrderCompensationRequest {
                    checkout_operation_id: operation.id,
                    cart_id: operation.cart_id,
                    expected_order_id: operation.order_id,
                    reason: Some("checkout_compensation".to_string()),
                },
            )
            .await
            .map_err(|error| {
                owner_boundary_error(
                    &order_context,
                    ORDER_COMPENSATION_OWNER,
                    ORDER_COMPENSATION_OPERATION,
                    "compensate_order",
                    error,
                )
            })?;
        if let Some(snapshot) = snapshot {
            if snapshot.order_id.is_nil()
                || operation
                    .order_id
                    .is_some_and(|order_id| order_id != snapshot.order_id)
            {
                return Err(CheckoutCompensationError::Conflict(
                    "order compensation result does not match checkout operation".into(),
                ));
            }
            if snapshot.status_kind() != OrderStatusKind::Cancelled {
                return Err(CheckoutCompensationError::Conflict(
                    "order is not cancelled after checkout compensation".into(),
                ));
            }
        } else if operation.order_id.is_some() {
            return Err(CheckoutCompensationError::ManualReconciliation(
                "checkout records an order but order owner returned no compensation result".into(),
            ));
        }
        Ok(())
    }

    async fn release_remaining_reservations(
        &self,
        tenant_id: Uuid,
        operation: &checkout_operation::Model,
    ) -> CheckoutCompensationResult<()> {
        let reservations = self
            .reservation_journal
            .list_by_operation(tenant_id, operation.id)
            .await?;
        for reservation in reservations {
            if reservation.retired_unallocated_at.is_some() {
                continue;
            }
            let planned = match reservation.status.as_str() {
                status if status == CheckoutInventoryReservationStatus::Planned.as_str() => true,
                status if status == CheckoutInventoryReservationStatus::Reserved.as_str() => false,
                status if status == CheckoutInventoryReservationStatus::Released.as_str() => {
                    continue;
                }
                status if status == CheckoutInventoryReservationStatus::Consumed.as_str() => {
                    return Err(CheckoutCompensationError::ManualReconciliation(
                        "consumed inventory reservation requires reconciliation".into(),
                    ));
                }
                _ => {
                    return Err(CheckoutCompensationError::Conflict(
                        "inventory reservation state does not allow compensation".into(),
                    ));
                }
            };
            if reservation.order_line_item_id.is_some() {
                return Err(CheckoutCompensationError::ManualReconciliation(
                    "adopted checkout stock lacks its Order cancellation disposition".into(),
                ));
            }
            // The owner may have committed after Commerce planned the identity
            // but before it persisted the receipt. Release the same identity,
            // never allocate again or substitute a different reservation.
            let inventory_context =
                inventory_context(tenant_id, operation, &reservation, self.port_deadline);
            if planned {
                let request = InventoryIdentityReservationRetirementRequest {
                    variant_id: reservation.variant_id,
                    reservation_id: reservation.reservation_id,
                    external_id: reservation.external_id.clone(),
                };
                let retirement_context = inventory_context.clone().with_idempotency_key(format!(
                    "checkout-retire:{}",
                    reservation.reservation_id
                ));
                match self
                    .reservation_port
                    .retire_unallocated_inventory_by_identity(retirement_context.clone(), request)
                    .await
                    .map_err(|error| {
                        inventory_settlement_error(
                            &retirement_context,
                            INVENTORY_RETIREMENT_OPERATION,
                            "retire_inventory",
                            error,
                        )
                    })? {
                    InventoryIdentityReservationRetirement::RetiredUnallocated => {
                        self.reservation_journal
                            .mark_retired_unallocated(
                                tenant_id,
                                operation.id,
                                reservation.reservation_id,
                            )
                            .await?;
                        continue;
                    }
                    InventoryIdentityReservationRetirement::AllocationExists => {}
                }
            }
            let released = self
                .reservation_port
                .release_inventory_by_identity(
                    inventory_context.clone(),
                    InventoryIdentityReservationReleaseRequest {
                        variant_id: reservation.variant_id,
                        reservation_id: reservation.reservation_id,
                        external_id: reservation.external_id.clone(),
                        expected_quantity: reservation.quantity,
                        expected_location_id: reservation.location_id,
                        expected_line_item_id: Some(reservation.cart_line_item_id),
                    },
                )
                .await
                .map_err(|error| {
                    inventory_settlement_error(
                        &inventory_context,
                        INVENTORY_COMPENSATION_OPERATION,
                        "release_inventory",
                        error,
                    )
                })?;
            if released.reservation_id != reservation.reservation_id
                || released.external_id != reservation.external_id
                || released.variant_id != reservation.variant_id
            {
                return Err(CheckoutCompensationError::Conflict(
                    "inventory release response does not match checkout reservation".into(),
                ));
            }
            if released.location_id.is_nil()
                || reservation
                    .location_id
                    .is_some_and(|location| released.location_id != location)
                || (released.released_quantity != 0
                    && released.released_quantity != reservation.quantity)
            {
                return Err(CheckoutCompensationError::ManualReconciliation(
                    "inventory release could not verify the original allocation".into(),
                ));
            }
            if planned {
                // Record the original allocation before the terminal disposition.
                // If this write or the next fails, the same owner identity can be
                // released again without changing counters (quantity zero replay).
                self.reservation_journal
                    .mark_reserved(tenant_id, reservation.reservation_id, released.location_id)
                    .await?;
            }
            self.reservation_journal
                .mark_released(tenant_id, reservation.reservation_id)
                .await?;
        }
        Ok(())
    }

    async fn finish_compensation(
        &self,
        tenant_id: Uuid,
        operation_id: Uuid,
        lease_owner: &str,
    ) -> CheckoutCompensationResult<checkout_operation::Model> {
        let txn = self
            .owner_db
            .begin()
            .await
            .map_err(CheckoutOperationError::from)?;
        // This CAS fences the lease and obtains the journal row's write lock.
        // Cart release and settlement commit together; a competing checkout
        // cannot start in between. Never obtain the cart ID from request data.
        let operation = self
            .operation_journal
            .mark_compensated_in_tx(&txn, tenant_id, operation_id, lease_owner.to_owned())
            .await?;
        let port = self.cart_transaction.as_deref().ok_or_else(|| {
            CheckoutCompensationError::Boundary {
                stage: "release_cart",
                code: "checkout.cart_transaction_provider_missing".into(),
                message: "Checkout Cart settlement is temporarily unavailable".into(),
                retryable: true,
            }
        })?;
        let request = CartCheckoutTransactionRequest {
            checkout_operation_id: operation.id,
            cart_id: operation.cart_id,
        };
        let context = PortContext::new(
            operation.tenant_id.to_string(),
            PortActor::service("rustok-commerce.checkout-compensation"),
            PLATFORM_FALLBACK_LOCALE,
            format!("checkout:{}:cart-settlement", operation.id),
        )
        .with_claim(CART_CHECKOUT_TRANSACTION_CLAIM)
        .with_causation_id(operation.id.to_string())
        .with_idempotency_key(format!("checkout:{}:cart-settlement", operation.id))
        .with_deadline(self.port_deadline);
        let result = tokio::time::timeout(
            self.port_deadline,
            port.settle_failed_checkout_in_tx(&txn, &context, request),
        )
        .await
        .map_err(|_| {
            PortError::timeout(
                "cart.checkout_settlement_timeout",
                "Cart settlement deadline exceeded",
            )
        })
        .and_then(|result| result)
        .and_then(|proof| {
            proof.validate(operation.tenant_id, request)?;
            Ok(proof)
        });
        let previous = match result {
            Ok(proof) => proof.previous_status,
            Err(error) => {
                let (code, retryable) = if error.retryable {
                    ("cart.checkout_compensation_storage", true)
                } else {
                    ("cart.checkout_compensation_rejected", false)
                };
                ::tracing::warn!(
                    owner = CART_COMPENSATION_OWNER,
                    operation_id = %operation.id,
                    code,
                    retryable,
                    "Cart failed-checkout settlement was rejected",
                );
                txn.rollback().await.map_err(CheckoutOperationError::from)?;
                return Err(CheckoutCompensationError::Boundary {
                    stage: "release_cart",
                    code: code.into(),
                    message: "Checkout cart settlement was not accepted".into(),
                    retryable,
                });
            }
        };
        let refusal = match previous {
            Some(CartStatus::CheckingOut | CartStatus::Active) => None,
            Some(CartStatus::Abandoned) => Some(CheckoutCompensationError::Conflict(
                "abandoned cart cannot be released".into(),
            )),
            Some(CartStatus::Completed) | None => {
                Some(CheckoutCompensationError::ManualReconciliation(
                    "cart is completed or has an unknown lifecycle state".into(),
                ))
            }
        };
        if let Some(error) = refusal {
            txn.rollback().await.map_err(CheckoutOperationError::from)?;
            return Err(error);
        }
        txn.commit().await.map_err(CheckoutOperationError::from)?;
        Ok(operation)
    }
}

fn inventory_context(
    tenant_id: Uuid,
    operation: &checkout_operation::Model,
    reservation: &checkout_inventory_reservation::Model,
    deadline: Duration,
) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::service("rustok-commerce.checkout-compensation"),
        PLATFORM_FALLBACK_LOCALE,
        format!(
            "checkout:{}:compensation:inventory:{}",
            operation.id, reservation.cart_line_item_id
        ),
    )
    .with_causation_id(operation.id.to_string())
    .with_idempotency_key(reservation.external_id.clone())
    .with_deadline(deadline)
}

fn order_context(
    tenant_id: Uuid,
    actor_id: Uuid,
    operation: &checkout_operation::Model,
    deadline: Duration,
) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::user(actor_id.to_string()),
        PLATFORM_FALLBACK_LOCALE,
        format!("checkout:{}:compensation:order", operation.id),
    )
    .with_causation_id(operation.id.to_string())
    .with_idempotency_key(format!("checkout:{}:compensation:order", operation.id))
    .with_claim(
        super::super::checkout_inventory_order_cancellation::compensation_attempt_claim(
            operation.attempt_count,
        ),
    )
    .with_deadline(deadline)
}

fn payment_context(
    tenant_id: Uuid,
    actor_id: Uuid,
    operation: &checkout_operation::Model,
    deadline: Duration,
) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::user(actor_id.to_string()),
        PLATFORM_FALLBACK_LOCALE,
        format!("checkout:{}:compensation:payment", operation.id),
    )
    .with_causation_id(operation.id.to_string())
    .with_idempotency_key(format!("checkout:{}:compensation:payment", operation.id))
    .with_deadline(deadline)
}

fn inventory_settlement_error(
    context: &PortContext,
    operation: &'static str,
    stage: &'static str,
    error: PortError,
) -> CheckoutCompensationError {
    if !error.retryable
        && matches!(
            (&error.kind, error.code.as_str()),
            (
                PortErrorKind::NotFound,
                "inventory.reservation_not_found" | "inventory.variant_not_found"
            ) | (
                PortErrorKind::Conflict,
                "inventory.reservation_identity_conflict"
                    | "inventory.release_allocation_mismatch"
                    | "inventory.release_line_binding_mismatch"
            ) | (
                PortErrorKind::InvariantViolation,
                "inventory.bound_reservation_missing" | "inventory.retired_identity_has_allocation"
            )
        )
    {
        return CheckoutCompensationError::ManualReconciliation(
            "checkout inventory reservation could not be verified in its expected scope".into(),
        );
    }
    owner_boundary_error(
        context,
        INVENTORY_COMPENSATION_OWNER,
        operation,
        stage,
        error,
    )
}

fn owner_boundary_error(
    context: &PortContext,
    owner: &'static str,
    operation: &'static str,
    stage: &'static str,
    error: PortError,
) -> CheckoutCompensationError {
    log_owner_boundary_error(context, owner, operation, stage, &error);
    if matches!(
        error.code.as_str(),
        ORDER_MANUAL_RECONCILIATION_CODE | PAYMENT_MANUAL_RECONCILIATION_CODE
    ) {
        CheckoutCompensationError::ManualReconciliation(error.message)
    } else {
        boundary_error(stage, error)
    }
}

fn log_owner_boundary_error(
    context: &PortContext,
    owner: &'static str,
    operation: &'static str,
    stage: &'static str,
    error: &PortError,
) {
    match &error.kind {
        PortErrorKind::Unavailable | PortErrorKind::Timeout | PortErrorKind::InvariantViolation => {
            tracing::error!(
                error = ?error,
                owner = owner,
                correlation_id = %context.correlation_id,
                tenant_id = %context.tenant_id,
                actor = ?context.actor,
                channel = ?context.channel,
                locale = %context.locale,
                causation_id = ?context.causation_id,
                traceparent = ?context.traceparent,
                idempotency_key = ?context.idempotency_key,
                deadline_ms = ?context.deadline_ms,
                operation = operation,
                stage = stage,
                code = %error.code,
                internal_message = %error.message,
                error_kind = ?error.kind,
                retryable = error.retryable,
                boundary = CHECKOUT_COMPENSATION_OWNER_BOUNDARY,
                "checkout compensation owner call failed"
            );
        }
        _ => {
            tracing::warn_event!(
                error = ?error,
                owner = owner,
                correlation_id = %context.correlation_id,
                tenant_id = %context.tenant_id,
                actor = ?context.actor,
                channel = ?context.channel,
                locale = %context.locale,
                causation_id = ?context.causation_id,
                traceparent = ?context.traceparent,
                idempotency_key = ?context.idempotency_key,
                deadline_ms = ?context.deadline_ms,
                operation = operation,
                stage = stage,
                code = %error.code,
                internal_message = %error.message,
                error_kind = ?error.kind,
                retryable = error.retryable,
                boundary = CHECKOUT_COMPENSATION_OWNER_BOUNDARY,
                "checkout compensation owner call was rejected"
            );
        }
    }
}

fn boundary_error(stage: &'static str, error: PortError) -> CheckoutCompensationError {
    CheckoutCompensationError::Boundary {
        stage,
        code: error.code,
        message: error.message,
        retryable: error.retryable,
    }
}

fn compensation_error_code(error: &CheckoutCompensationError) -> &'static str {
    match error {
        CheckoutCompensationError::ManualReconciliation(_) => {
            "checkout.compensation_manual_reconciliation"
        }
        CheckoutCompensationError::Boundary { .. } => "checkout.compensation_boundary_failed",
        CheckoutCompensationError::ReservationJournal(_) => {
            "checkout.compensation_inventory_failed"
        }
        CheckoutCompensationError::Operation(_)
        | CheckoutCompensationError::Conflict(_)
        | CheckoutCompensationError::CompensationAndJournal { .. } => {
            "checkout.compensation_failed"
        }
    }
}

fn stage_rank(stage: &str) -> CheckoutCompensationResult<u8> {
    match stage {
        "created" => Ok(0),
        "cart_locked" => Ok(1),
        "inventory_reserved" => Ok(2),
        "order_created" => Ok(3),
        "payment_ready" => Ok(4),
        "payment_authorized" => Ok(5),
        "payment_captured" => Ok(6),
        "fulfillment_created" => Ok(7),
        "cart_completed" => Ok(8),
        "completed" => Ok(9),
        _ => Err(CheckoutCompensationError::Conflict(
            "checkout stage does not allow compensation".into(),
        )),
    }
}
