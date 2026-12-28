use rustok_api::{PortActor, PortContext, PortError};
use rustok_core::events::TransactionalEventBus;
use rustok_order_ports::{
    CheckoutOrderLifecyclePort, CheckoutOrderProjectionReadPort, ConfirmCheckoutOrderRequest,
    OrderResponse, OrderStatusKind, ReadCheckoutOrderProjectionRequest,
    validate_checkout_order_confirmation_response, validate_checkout_order_projection_response,
};
use std::{sync::Arc, time::Duration};
use thiserror::Error;
use uuid::Uuid;

use super::checkout_order_owner_failure::CheckoutOrderBoundaryFailure;
use super::{
    CheckoutOperationCheckpoint, CheckoutOperationError, CheckoutOperationJournal,
    CheckoutOperationStage, CheckoutOperationStatus, DEFAULT_CHECKOUT_LEASE_SECONDS,
};

#[derive(Debug, Error)]
pub enum CheckoutOrderConfirmationError {
    /// Bounded projection of an Order owner failure. The owner code and
    /// retryability are preserved; the owner message never crosses the boundary.
    #[error(
        "checkout order confirmation owner boundary failed with `{code}` (retryable={retryable}): {message}"
    )]
    OrderBoundary {
        code: String,
        message: String,
        retryable: bool,
    },
    #[error(transparent)]
    Operation(#[from] CheckoutOperationError),
    #[error("checkout order confirmation conflict: {0}")]
    Conflict(String),
}

pub type CheckoutOrderConfirmationResult<T> = Result<T, CheckoutOrderConfirmationError>;

impl CheckoutOrderConfirmationError {
    /// The bounded code and retryability carried by a sanitized owner failure.
    pub fn bounded_failure(&self) -> Option<(&str, bool)> {
        match self {
            Self::OrderBoundary {
                code, retryable, ..
            } => Some((code.as_str(), *retryable)),
            _ => None,
        }
    }

    fn owner_failure(
        owner_operation: &'static str,
        context: &PortContext,
        error: PortError,
    ) -> Self {
        let failure = CheckoutOrderBoundaryFailure::from_port_error(error);
        failure.observe_port_error(context, owner_operation, "confirm_order");
        Self::OrderBoundary {
            code: failure.code,
            message: failure.message.to_string(),
            retryable: failure.retryable,
        }
    }
}

pub struct CheckoutOrderConfirmationExecutor {
    order_commands: Arc<dyn CheckoutOrderLifecyclePort>,
    order_projection: Arc<dyn CheckoutOrderProjectionReadPort>,
    operation_journal: CheckoutOperationJournal,
    lease_seconds: i64,
}

impl CheckoutOrderConfirmationExecutor {
    pub fn new(
        db: sea_orm::DatabaseConnection,
        event_bus: TransactionalEventBus,
        order_commands: Arc<dyn CheckoutOrderLifecyclePort>,
        order_projection: Arc<dyn CheckoutOrderProjectionReadPort>,
    ) -> Self {
        Self {
            order_commands,
            order_projection,
            operation_journal: CheckoutOperationJournal::new(db, event_bus),
            lease_seconds: DEFAULT_CHECKOUT_LEASE_SECONDS,
        }
    }

    pub fn with_lease_seconds(mut self, lease_seconds: i64) -> Self {
        self.lease_seconds = lease_seconds;
        self
    }

    /// Confirms the adopted pending order and checkpoints
    /// `order_created -> payment_ready`.
    ///
    /// If the process dies after the owner transition but before the checkout
    /// checkpoint, a replay adopts the already confirmed order and advances the
    /// same operation without repeating the lifecycle mutation.
    pub async fn confirm_and_checkpoint(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        operation_id: Uuid,
        lease_owner: impl Into<String>,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> CheckoutOrderConfirmationResult<OrderResponse> {
        let lease_owner = lease_owner.into();
        let operation = self
            .operation_journal
            .renew_lease(
                tenant_id,
                operation_id,
                lease_owner.as_str(),
                self.lease_seconds,
            )
            .await?;
        if operation.status != CheckoutOperationStatus::Executing.as_str() {
            return Err(CheckoutOrderConfirmationError::Conflict(format!(
                "checkout operation {} must be executing, not `{}`",
                operation.id, operation.status
            )));
        }
        let order_id = operation.order_id.ok_or_else(|| {
            CheckoutOrderConfirmationError::Conflict(format!(
                "checkout operation {} has no persisted order id",
                operation.id
            ))
        })?;
        let context = PortContext::new(
            tenant_id.to_string(),
            PortActor::user(actor_id.to_string()),
            locale,
            format!("checkout:{operation_id}:order:confirm"),
        )
        .with_causation_id(operation_id.to_string())
        .with_deadline(Duration::from_secs(3));
        let projection = ReadCheckoutOrderProjectionRequest {
            checkout_operation_id: operation_id,
            expected_order_id: order_id,
            expected_cart_id: operation.cart_id,
            locale: Some(locale.into()),
            fallback_locale: fallback_locale.map(str::to_owned),
        };
        let order = self
            .order_projection
            .read_checkout_order(context.clone(), projection.clone())
            .await
            .map_err(|error| {
                CheckoutOrderConfirmationError::owner_failure(
                    "get_order_before_confirmation",
                    &context,
                    error,
                )
            })?;
        validate_checkout_order_projection_response(tenant_id, &projection, &order).map_err(
            |error| {
                CheckoutOrderConfirmationError::owner_failure(
                    "validate_order_before_confirmation",
                    &context,
                    error,
                )
            },
        )?;

        if operation.stage == CheckoutOperationStage::PaymentReady.as_str() {
            if !matches!(
                order.status_kind(),
                OrderStatusKind::Confirmed
                    | OrderStatusKind::Paid
                    | OrderStatusKind::Shipped
                    | OrderStatusKind::Delivered
            ) {
                return Err(CheckoutOrderConfirmationError::Conflict(format!(
                    "checkout operation {} is payment_ready but order {} is `{}`",
                    operation.id, order.id, order.status
                )));
            }
            return Ok(order);
        }
        if operation.stage != CheckoutOperationStage::OrderCreated.as_str() {
            return Err(CheckoutOrderConfirmationError::Conflict(format!(
                "checkout operation {} cannot confirm an order from stage `{}`",
                operation.id, operation.stage
            )));
        }

        let expected_economics = (
            order.customer_id,
            order.channel_id,
            order.channel_slug.clone(),
            order.currency_code.clone(),
            order.subtotal_amount,
            order.adjustment_total,
            order.shipping_total,
            order.total_amount,
            order.tax_total,
            order.tax_included,
        );
        let request = ConfirmCheckoutOrderRequest { projection };
        let order = match order.status_kind() {
            OrderStatusKind::Pending => {
                let write_context = context
                    .clone()
                    .with_idempotency_key(format!("checkout:{operation_id}:order:confirm"));
                self.order_commands
                    .confirm_checkout_order(write_context.clone(), request.clone())
                    .await
                    .map_err(|error| {
                        CheckoutOrderConfirmationError::owner_failure(
                            "confirm_order",
                            &write_context,
                            error,
                        )
                    })?
            }
            OrderStatusKind::Confirmed => order,
            _ => {
                return Err(CheckoutOrderConfirmationError::Conflict(
                    "checkout Order cannot be adopted into payment_ready from current status"
                        .into(),
                ));
            }
        };
        validate_checkout_order_confirmation_response(tenant_id, &request, &order).map_err(
            |error| {
                CheckoutOrderConfirmationError::owner_failure(
                    "validate_confirmed_order",
                    &context,
                    error,
                )
            },
        )?;

        if expected_economics
            != (
                order.customer_id,
                order.channel_id,
                order.channel_slug.clone(),
                order.currency_code.clone(),
                order.subtotal_amount,
                order.adjustment_total,
                order.shipping_total,
                order.total_amount,
                order.tax_total,
                order.tax_included,
            )
        {
            return Err(CheckoutOrderConfirmationError::Conflict(
                "checkout Order confirmation changed the frozen economics or scope".into(),
            ));
        }

        self.operation_journal
            .checkpoint(CheckoutOperationCheckpoint {
                tenant_id,
                operation_id,
                lease_owner,
                expected_stage: CheckoutOperationStage::OrderCreated,
                next_stage: CheckoutOperationStage::PaymentReady,
                snapshot_hash: None,
                order_id: Some(order_id),
                payment_collection_id: operation.payment_collection_id,
                lease_seconds: self.lease_seconds,
            })
            .await?;

        Ok(order)
    }
}
