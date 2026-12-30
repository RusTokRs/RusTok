use std::sync::Arc;
use std::time::Duration;

use rustok_api::{PortActor, PortContext, PortError};
use rustok_cart_ports::PreparedCartCheckoutSnapshot;
use rustok_core::events::TransactionalEventBus;
use rustok_inventory_ports::InventoryReservationIdentityPort;
use rustok_order_ports::OrderResponse;
use rustok_order_ports::{
    CheckoutOrderProjectionReadPort, ReadCheckoutOrderProjectionRequest,
    validate_checkout_order_projection_response,
};
use thiserror::Error;
use uuid::Uuid;

use super::checkout_order_owner_failure::CheckoutOrderBoundaryFailure;
use super::{
    CheckoutInventoryExecutionError, CheckoutInventoryReservationExecutor, CheckoutOperationError,
    CheckoutOperationJournal, CheckoutOperationStage, CheckoutOrderConfirmationError,
    CheckoutOrderConfirmationExecutor, CheckoutOrderCreationError, CheckoutOrderCreationExecutor,
    CheckoutOrderPlanError, CheckoutOrderPlanJournal, CheckoutOrderPlanPayload,
    CheckoutOrderPlanRecord, DEFAULT_CHECKOUT_LEASE_SECONDS,
};

/// Deadline carried by the order projection read that follows an owner
/// checkpoint. Same bounded budget as the order identity port refresh.
const CHECKOUT_ORDER_READ_DEADLINE_SECONDS: u64 = 3;
const CHECKOUT_ORDER_READ_OPERATION: &str = "read_checkout_order";
const CHECKOUT_ORDER_READ_STAGE: &str = "load_order";

#[derive(Clone, Debug)]
pub struct CheckoutPaymentReadyState {
    pub operation_id: Uuid,
    pub order: OrderResponse,
    pub plan: CheckoutOrderPlanRecord,
}

#[derive(Debug, Error)]
pub enum CheckoutOrderStageError {
    #[error(transparent)]
    Operation(#[from] CheckoutOperationError),
    #[error(transparent)]
    Plan(#[from] CheckoutOrderPlanError),
    #[error(transparent)]
    Inventory(#[from] CheckoutInventoryExecutionError),
    #[error(transparent)]
    Creation(#[from] CheckoutOrderCreationError),
    #[error(transparent)]
    Confirmation(#[from] CheckoutOrderConfirmationError),
    #[error(
        "checkout order boundary failed at `{stage}` with `{code}` (retryable={retryable}): {message}"
    )]
    Boundary {
        stage: &'static str,
        code: String,
        message: String,
        retryable: bool,
    },
    #[error("checkout order stage conflict: {0}")]
    Conflict(String),
}

pub type CheckoutOrderStageResult<T> = Result<T, CheckoutOrderStageError>;

impl CheckoutOrderStageError {
    /// The bounded code and retryability carried by a sanitized owner failure.
    ///
    /// Only sanitized variants answer: anything else is Commerce-internal and
    /// keeps the pipeline's generic code and fail-closed disposition.
    pub fn bounded_failure(&self) -> Option<(&str, bool)> {
        match self {
            Self::Boundary {
                code, retryable, ..
            } => Some((code.as_str(), *retryable)),
            Self::Inventory(CheckoutInventoryExecutionError::ChannelAdmission {
                code,
                retryable,
            }) => Some((code.as_str(), *retryable)),
            Self::Inventory(CheckoutInventoryExecutionError::ReservationJournal(
                super::CheckoutInventoryReservationError::CartOwner { retryable },
            )) => Some(("cart.checkout_line_binding_unverified", *retryable)),
            Self::Creation(error) => error.bounded_failure(),
            Self::Confirmation(error) => error.bounded_failure(),
            _ => None,
        }
    }

    /// Projects an order-owned port rejection onto the bounded stage boundary.
    fn owner_read_failure(
        stage: &'static str,
        owner_operation: &'static str,
        context: &PortContext,
        error: PortError,
    ) -> Self {
        let failure = CheckoutOrderBoundaryFailure::from_port_error(error);
        failure.observe_port_error(context, owner_operation, stage);
        Self::Boundary {
            stage,
            code: failure.code,
            message: failure.message.to_string(),
            retryable: failure.retryable,
        }
    }
}

pub struct CheckoutOrderStageExecutor {
    operation_journal: CheckoutOperationJournal,
    plan_journal: CheckoutOrderPlanJournal,
    inventory_executor: CheckoutInventoryReservationExecutor,
    order_creation: CheckoutOrderCreationExecutor,
    order_confirmation: CheckoutOrderConfirmationExecutor,
    order_projection: Arc<dyn CheckoutOrderProjectionReadPort>,
    lease_seconds: i64,
}

impl CheckoutOrderStageExecutor {
    pub fn new(
        db: sea_orm::DatabaseConnection,
        event_bus: TransactionalEventBus,
        inventory_port: Arc<dyn InventoryReservationIdentityPort>,
        order_projection: Arc<dyn CheckoutOrderProjectionReadPort>,
        lifecycle: rustok_order_ports::CheckoutOrderLifecycleBinding,
        cart_transaction: Option<crate::CheckoutCartTransaction>,
    ) -> Self {
        Self {
            operation_journal: CheckoutOperationJournal::new(db.clone(), event_bus.clone()),
            plan_journal: CheckoutOrderPlanJournal::new(db.clone()),
            inventory_executor: CheckoutInventoryReservationExecutor::new(
                db.clone(),
                event_bus.clone(),
                inventory_port.clone(),
                cart_transaction,
            ),
            order_creation: CheckoutOrderCreationExecutor::new(
                db.clone(),
                event_bus.clone(),
                inventory_port,
                lifecycle.clone(),
                order_projection.clone(),
            ),
            order_confirmation: CheckoutOrderConfirmationExecutor::new(
                db.clone(),
                event_bus.clone(),
                lifecycle.commands(),
                order_projection.clone(),
            ),
            order_projection,
            lease_seconds: DEFAULT_CHECKOUT_LEASE_SECONDS,
        }
    }

    pub fn with_stored_channel_admission(
        mut self,
        owner: Option<Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort>>,
    ) -> Self {
        self.inventory_executor = self
            .inventory_executor
            .with_stored_channel_admission(owner.clone());
        self.order_creation = self.order_creation.with_stored_channel_admission(owner);
        self
    }

    pub fn with_lease_seconds(mut self, lease_seconds: i64) -> Self {
        self.lease_seconds = lease_seconds;
        self.order_confirmation = self.order_confirmation.with_lease_seconds(lease_seconds);
        self
    }

    pub(crate) async fn has_bound_plan(
        &self,
        tenant_id: Uuid,
        operation_id: Uuid,
        snapshot_hash: &str,
    ) -> CheckoutOrderStageResult<bool> {
        Ok(self
            .plan_journal
            .find_bound(tenant_id, operation_id, Some(snapshot_hash))
            .await?
            .is_some())
    }

    /// Advances an already claimed and cart-locked checkout operation through
    /// inventory reservation, order creation & inventory adoption, and order
    /// confirmation to `payment_ready`.
    ///
    /// Sequence strictly aligns with database lifecycle guards:
    /// `cart_locked -> inventory_reserved -> order_created (with adopted lines) -> payment_ready (confirmed order)`
    pub async fn advance_to_payment_ready(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        operation_id: Uuid,
        lease_owner: impl Into<String>,
        snapshot: &PreparedCartCheckoutSnapshot,
        initial_plan: Option<CheckoutOrderPlanPayload>,
    ) -> CheckoutOrderStageResult<CheckoutPaymentReadyState> {
        let lease_owner = lease_owner.into();
        let mut supplied_plan = initial_plan;

        for _ in 0..4 {
            let operation = self.operation_journal.get(tenant_id, operation_id).await?;
            match operation.stage.as_str() {
                stage if stage == CheckoutOperationStage::CartLocked.as_str() => {
                    if operation.snapshot_hash.as_deref() != Some(snapshot.snapshot_hash.as_str())
                        || operation.cart_id != snapshot.cart.id
                    {
                        return Err(CheckoutOrderStageError::Conflict(format!(
                            "checkout operation {} does not match the prepared cart snapshot",
                            operation.id
                        )));
                    }
                    if let Some(payload) = supplied_plan.take() {
                        self.plan_journal
                            .persist(
                                tenant_id,
                                operation_id,
                                snapshot.snapshot_hash.clone(),
                                payload,
                            )
                            .await?;
                    } else if !self
                        .has_bound_plan(tenant_id, operation_id, &snapshot.snapshot_hash)
                        .await?
                    {
                        return Err(CheckoutOrderStageError::Plan(
                            CheckoutOrderPlanError::NotFound(operation.id),
                        ));
                    }
                    self.inventory_executor
                        .reserve_and_checkpoint(
                            tenant_id,
                            super::checkout_catalog::checkout_actor(actor_id),
                            operation_id,
                            lease_owner.clone(),
                            snapshot,
                        )
                        .await?;
                }
                stage if stage == CheckoutOperationStage::InventoryReserved.as_str() => {
                    let plan = self
                        .plan_journal
                        .find_bound(tenant_id, operation_id, operation.snapshot_hash.as_deref())
                        .await?
                        .ok_or(CheckoutOrderPlanError::NotFound(operation_id))?;
                    self.order_creation
                        .create_pending_and_adopt(
                            tenant_id,
                            actor_id,
                            operation_id,
                            lease_owner.clone(),
                            plan.payload.order_input.clone(),
                            plan.payload.channel_id,
                            plan.payload.channel_slug.clone(),
                            plan.payload.context.locale.as_str(),
                            Some(plan.payload.context.default_locale.as_str()),
                        )
                        .await?;
                }
                stage if stage == CheckoutOperationStage::OrderCreated.as_str() => {
                    let plan = self.plan_journal.get(tenant_id, operation_id).await?;
                    self.order_confirmation
                        .confirm_and_checkpoint(
                            tenant_id,
                            actor_id,
                            operation_id,
                            lease_owner.clone(),
                            plan.payload.context.locale.as_str(),
                            Some(plan.payload.context.default_locale.as_str()),
                        )
                        .await?;
                }
                stage if stage == CheckoutOperationStage::PaymentReady.as_str() => {
                    return self.load_payment_ready_state(tenant_id, operation_id).await;
                }
                stage => {
                    return Err(CheckoutOrderStageError::Conflict(format!(
                        "checkout operation {} cannot enter order stages from `{stage}`",
                        operation.id
                    )));
                }
            }
        }

        Err(CheckoutOrderStageError::Conflict(format!(
            "checkout operation {operation_id} did not reach payment_ready within the bounded stage loop"
        )))
    }

    pub async fn load_payment_ready_state(
        &self,
        tenant_id: Uuid,
        operation_id: Uuid,
    ) -> CheckoutOrderStageResult<CheckoutPaymentReadyState> {
        read_checkout_payment_ready_state(
            &self.operation_journal,
            &self.plan_journal,
            self.order_projection.as_ref(),
            tenant_id,
            operation_id,
        )
        .await
    }

    pub fn plan_journal(&self) -> &CheckoutOrderPlanJournal {
        &self.plan_journal
    }
}

/// Reads the order projection without constructing a reservation executor.
pub(crate) async fn read_checkout_payment_ready_state(
    journal: &CheckoutOperationJournal,
    plans: &CheckoutOrderPlanJournal,
    order_projection: &dyn CheckoutOrderProjectionReadPort,
    tenant_id: Uuid,
    operation_id: Uuid,
) -> CheckoutOrderStageResult<CheckoutPaymentReadyState> {
    let operation = journal.get(tenant_id, operation_id).await?;
    let plan = plans.get(tenant_id, operation_id).await?;
    let order_id = operation.order_id.ok_or_else(|| {
        CheckoutOrderStageError::Conflict(format!(
            "checkout operation {} has no persisted order id",
            operation.id
        ))
    })?;
    let context = order_read_context(
        tenant_id,
        operation_id,
        plan.payload.context.locale.as_str(),
    );
    let request = ReadCheckoutOrderProjectionRequest {
        checkout_operation_id: operation_id,
        expected_order_id: order_id,
        expected_cart_id: operation.cart_id,
        locale: Some(plan.payload.context.locale.clone()),
        fallback_locale: Some(plan.payload.context.default_locale.clone()),
    };
    let order = order_projection
        .read_checkout_order(context.clone(), request.clone())
        .await
        .map_err(|error| {
            CheckoutOrderStageError::owner_read_failure(
                CHECKOUT_ORDER_READ_STAGE,
                CHECKOUT_ORDER_READ_OPERATION,
                &context,
                error,
            )
        })?;
    validate_checkout_order_projection_response(tenant_id, &request, &order).map_err(|error| {
        CheckoutOrderStageError::owner_read_failure(
            CHECKOUT_ORDER_READ_STAGE,
            CHECKOUT_ORDER_READ_OPERATION,
            &context,
            error,
        )
    })?;
    Ok(CheckoutPaymentReadyState {
        operation_id,
        order,
        plan,
    })
}

/// Builds the bounded port context for the order projection read.
///
/// The read continues an operation that the caller already authorized: the owner
/// port enforces tenant and deadline semantics, and the read decision does not
/// depend on the caller actor, so the context carries the platform system actor
/// instead of inventing a user identity.
fn order_read_context(tenant_id: Uuid, operation_id: Uuid, locale: &str) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::system(),
        locale,
        format!("checkout:{operation_id}:order:read"),
    )
    .with_causation_id(operation_id.to_string())
    .with_deadline(Duration::from_secs(CHECKOUT_ORDER_READ_DEADLINE_SECONDS))
}
