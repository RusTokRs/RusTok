use std::sync::Arc;

use rustok_cart_ports::CartCheckoutPort;
use rustok_cart_ports::PreparedCartCheckoutSnapshot;
use rustok_core::events::TransactionalEventBus;
use rustok_inventory_ports::InventoryReservationIdentityPort;
#[cfg(feature = "marketplace-financial")]
use rustok_marketplace_allocation_ports::MarketplaceAllocationCommandPort;
#[cfg(feature = "marketplace-financial")]
use rustok_marketplace_balance_ports::MarketplaceLedgerCommandPort;
#[cfg(feature = "marketplace-financial")]
use rustok_marketplace_commission_ports::MarketplaceCommissionCommandPort;
use rustok_payment_ports::CheckoutPaymentExecutionPort;
use thiserror::Error;
use uuid::Uuid;

use super::{
    CheckoutCompletedState, CheckoutFinalizationError, CheckoutFinalizationExecutor,
    CheckoutFulfillmentCreatedState, CheckoutFulfillmentStageError,
    CheckoutFulfillmentStageExecutor, CheckoutOperationError, CheckoutOperationJournal,
    CheckoutOperationStage, CheckoutOrderPlanError, CheckoutOrderPlanPayload,
    CheckoutOrderStageError, CheckoutOrderStageExecutor, CheckoutPaymentCapturedState,
    CheckoutPaymentReadyState, CheckoutPaymentStageError, CheckoutPaymentStageExecutor,
};
#[cfg(feature = "marketplace-financial")]
use super::{
    CheckoutMarketplaceAllocationError, CheckoutMarketplaceAllocationStage,
    CheckoutMarketplaceCommissionError, CheckoutMarketplaceCommissionStage,
    CheckoutMarketplaceEconomicsCheckpointError, CheckoutMarketplaceEconomicsCheckpointJournal,
    CheckoutMarketplaceFinancialError, CheckoutMarketplaceFinancialStage, CheckoutOperationStatus,
    RecordCheckoutMarketplaceEconomicsCheckpoint, build_marketplace_economics_evidence,
    validate_marketplace_economics_checkpoint,
};

#[derive(Debug, Error)]
pub enum CheckoutStagePipelineError {
    #[error(transparent)]
    Operation(#[from] CheckoutOperationError),
    #[error(transparent)]
    Plan(#[from] CheckoutOrderPlanError),
    #[error(transparent)]
    OrderStage(Box<CheckoutOrderStageError>),
    #[cfg(feature = "marketplace-financial")]
    #[error(transparent)]
    MarketplaceAllocation(#[from] CheckoutMarketplaceAllocationError),
    #[cfg(feature = "marketplace-financial")]
    #[error(transparent)]
    MarketplaceCommission(#[from] CheckoutMarketplaceCommissionError),
    #[cfg(feature = "marketplace-financial")]
    #[error(transparent)]
    MarketplaceEconomicsCheckpoint(#[from] CheckoutMarketplaceEconomicsCheckpointError),
    #[cfg(feature = "marketplace-financial")]
    #[error(transparent)]
    MarketplaceFinancial(#[from] CheckoutMarketplaceFinancialError),
    #[error(transparent)]
    PaymentStage(#[from] CheckoutPaymentStageError),
    #[error(transparent)]
    FulfillmentStage(#[from] CheckoutFulfillmentStageError),
    #[error(transparent)]
    Finalization(#[from] CheckoutFinalizationError),
    #[error("checkout stage pipeline conflict: {0}")]
    Conflict(String),
}

impl CheckoutStagePipelineError {
    pub(crate) fn inventory_adoption_failure(
        &self,
    ) -> Option<&super::CheckoutInventoryOrderAdoptionError> {
        match self {
            Self::OrderStage(stage) => match stage.as_ref() {
                super::CheckoutOrderStageError::Creation(
                    super::CheckoutOrderCreationError::Adoption(error),
                ) => Some(error),
                _ => None,
            },
            _ => None,
        }
    }
}

pub type CheckoutStagePipelineResult<T> = Result<T, CheckoutStagePipelineError>;

impl From<CheckoutOrderStageError> for CheckoutStagePipelineError {
    fn from(error: CheckoutOrderStageError) -> Self {
        Self::OrderStage(Box::new(error))
    }
}

pub struct CheckoutStagePipeline {
    #[cfg(feature = "marketplace-financial")]
    db: sea_orm::DatabaseConnection,
    operation_journal: CheckoutOperationJournal,
    payment_admission_fence: Option<crate::CheckoutPaymentAdmissionFence>,
    order_stage: CheckoutOrderStageExecutor,
    #[cfg(feature = "marketplace-financial")]
    marketplace_allocation_stage: Option<CheckoutMarketplaceAllocationStage>,
    #[cfg(feature = "marketplace-financial")]
    marketplace_commission_stage: Option<CheckoutMarketplaceCommissionStage>,
    #[cfg(feature = "marketplace-financial")]
    marketplace_economics_checkpoint_journal: CheckoutMarketplaceEconomicsCheckpointJournal,
    #[cfg(feature = "marketplace-financial")]
    marketplace_financial_stage: Option<CheckoutMarketplaceFinancialStage>,
    payment_stage: CheckoutPaymentStageExecutor,
    fulfillment_stage: CheckoutFulfillmentStageExecutor,
    finalization: CheckoutFinalizationExecutor,
}

impl CheckoutStagePipeline {
    pub fn new(
        db: sea_orm::DatabaseConnection,
        event_bus: TransactionalEventBus,
        inventory_port: Arc<dyn InventoryReservationIdentityPort>,
        cart_checkout_port: Arc<dyn CartCheckoutPort>,
        fulfillment_port: Arc<dyn rustok_fulfillment_ports::CheckoutFulfillmentExecutionPort>,
        settlement: Arc<dyn rustok_order_ports::CheckoutOrderPaymentSettlementPort>,
        order_projection: Arc<dyn rustok_order_ports::CheckoutOrderProjectionReadPort>,
        lifecycle: rustok_order_ports::CheckoutOrderLifecycleBinding,
        payment_execution: Arc<dyn CheckoutPaymentExecutionPort>,
        payment_admission_fence: Option<crate::CheckoutPaymentAdmissionFence>,
        cart_transaction: Option<crate::CheckoutCartTransaction>,
    ) -> Self {
        Self {
            #[cfg(feature = "marketplace-financial")]
            db: db.clone(),
            operation_journal: CheckoutOperationJournal::new(db.clone(), event_bus.clone())
                .with_payment_admission_fence(payment_admission_fence.clone()),
            order_stage: CheckoutOrderStageExecutor::new(
                db.clone(),
                event_bus.clone(),
                inventory_port,
                order_projection,
                lifecycle,
                cart_transaction,
            ),
            #[cfg(feature = "marketplace-financial")]
            marketplace_allocation_stage: None,
            #[cfg(feature = "marketplace-financial")]
            marketplace_commission_stage: None,
            #[cfg(feature = "marketplace-financial")]
            marketplace_economics_checkpoint_journal:
                CheckoutMarketplaceEconomicsCheckpointJournal::new(db.clone()),
            #[cfg(feature = "marketplace-financial")]
            marketplace_financial_stage: None,
            payment_stage: CheckoutPaymentStageExecutor::new(
                db.clone(),
                event_bus.clone(),
                payment_execution,
            ),
            fulfillment_stage: CheckoutFulfillmentStageExecutor::new(
                db.clone(),
                event_bus.clone(),
                fulfillment_port,
                Some(settlement),
            ),
            finalization: CheckoutFinalizationExecutor::new(
                db,
                event_bus,
                cart_checkout_port,
                payment_admission_fence.clone(),
            ),
            payment_admission_fence,
        }
    }

    pub(crate) fn selected_payment_admission_fence(
        &self,
    ) -> Option<crate::CheckoutPaymentAdmissionFence> {
        self.payment_admission_fence.clone()
    }

    #[cfg(feature = "marketplace-financial")]
    pub fn with_marketplace_allocation_port(
        mut self,
        marketplace_allocation_port: Arc<dyn MarketplaceAllocationCommandPort>,
    ) -> Self {
        self.marketplace_allocation_stage = Some(CheckoutMarketplaceAllocationStage::new(
            marketplace_allocation_port,
        ));
        self
    }

    #[cfg(feature = "marketplace-financial")]
    pub fn with_marketplace_commission_port(
        mut self,
        marketplace_commission_port: Arc<dyn MarketplaceCommissionCommandPort>,
    ) -> Self {
        self.marketplace_commission_stage = Some(CheckoutMarketplaceCommissionStage::new(
            marketplace_commission_port,
        ));
        self
    }

    #[cfg(feature = "marketplace-financial")]
    pub fn with_marketplace_ledger_port(
        mut self,
        marketplace_ledger_port: Arc<dyn MarketplaceLedgerCommandPort>,
    ) -> Self {
        self.marketplace_financial_stage = Some(CheckoutMarketplaceFinancialStage::new(
            self.db.clone(),
            marketplace_ledger_port,
        ));
        self
    }

    pub fn with_stored_channel_admission(
        mut self,
        owner: Option<Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort>>,
    ) -> Self {
        self.order_stage = self.order_stage.with_stored_channel_admission(owner);
        self
    }

    pub(crate) async fn has_bound_order_plan(
        &self,
        tenant_id: Uuid,
        operation_id: Uuid,
        snapshot_hash: &str,
    ) -> CheckoutStagePipelineResult<bool> {
        Ok(self
            .order_stage
            .has_bound_plan(tenant_id, operation_id, snapshot_hash)
            .await?)
    }

    /// Advances an already claimed and cart-locked checkout operation through
    /// all durable stages to `completed` using owner ports for every staged
    /// order, payment, and fulfillment read/write.
    pub async fn advance_to_completed(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        operation_id: Uuid,
        lease_owner: impl Into<String>,
        snapshot: &PreparedCartCheckoutSnapshot,
        initial_plan: Option<CheckoutOrderPlanPayload>,
    ) -> CheckoutStagePipelineResult<CheckoutCompletedState> {
        if tenant_id.is_nil() {
            return Err(CheckoutOperationError::Validation(
                "tenant_id must not be nil UUID".to_string(),
            )
            .into());
        }
        if operation_id.is_nil() {
            return Err(CheckoutOperationError::Validation(
                "operation_id must not be nil UUID".to_string(),
            )
            .into());
        }
        let lease_owner = lease_owner.into();
        tracing::debug!(
            tenant_id = %tenant_id,
            actor_id = %actor_id,
            operation_id = %operation_id,
            lease_owner = %lease_owner,
            "advance_to_completed (owner ports) entry"
        );
        let payment_ready_rank = stage_rank(CheckoutOperationStage::PaymentReady.as_str())?;
        let payment_captured_rank = stage_rank(CheckoutOperationStage::PaymentCaptured.as_str())?;
        let fulfillment_created_rank =
            stage_rank(CheckoutOperationStage::FulfillmentCreated.as_str())?;

        let operation = self.operation_journal.get(tenant_id, operation_id).await?;
        let payment_ready = if stage_rank(operation.stage.as_str())? <= payment_ready_rank {
            self.order_stage
                .advance_to_payment_ready(
                    tenant_id,
                    actor_id,
                    operation_id,
                    lease_owner.clone(),
                    snapshot,
                    initial_plan,
                )
                .await?
        } else {
            self.load_payment_ready_state(tenant_id, operation_id)
                .await?
        };

        self.ensure_marketplace_economics_before_capture(
            tenant_id,
            actor_id,
            operation_id,
            lease_owner.as_str(),
            &payment_ready,
        )
        .await?;

        let operation = self.operation_journal.get(tenant_id, operation_id).await?;
        let payment_captured = if stage_rank(operation.stage.as_str())? <= payment_captured_rank {
            self.payment_stage
                .advance_to_payment_captured(
                    tenant_id,
                    operation_id,
                    lease_owner.clone(),
                    payment_ready.order,
                    payment_ready.plan,
                )
                .await?
        } else {
            self.load_payment_captured_state(tenant_id, operation_id)
                .await?
        };

        self.ensure_marketplace_financial_after_capture(
            tenant_id,
            actor_id,
            lease_owner.as_str(),
            &payment_captured,
        )
        .await?;

        let operation = self.operation_journal.get(tenant_id, operation_id).await?;
        let fulfillment_created =
            if stage_rank(operation.stage.as_str())? <= fulfillment_created_rank {
                self.fulfillment_stage
                    .advance_to_fulfillment_created(
                        tenant_id,
                        actor_id,
                        lease_owner.clone(),
                        payment_captured,
                    )
                    .await?
            } else {
                self.load_fulfillment_created_state(tenant_id, actor_id, operation_id)
                    .await?
            };

        self.finalization
            .complete(tenant_id, actor_id, lease_owner, fulfillment_created)
            .await
            .map_err(Into::into)
    }

    #[cfg(feature = "marketplace-financial")]
    async fn ensure_marketplace_economics_before_capture(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        operation_id: Uuid,
        lease_owner: &str,
        payment_ready: &CheckoutPaymentReadyState,
    ) -> CheckoutStagePipelineResult<()> {
        let marketplace_line_count = payment_ready.plan.payload.marketplace_lines.len();
        if marketplace_line_count == 0 {
            return Ok(());
        }

        if let Some(checkpoint) = self
            .marketplace_economics_checkpoint_journal
            .get(tenant_id, operation_id)
            .await?
        {
            validate_marketplace_economics_checkpoint(
                &checkpoint,
                tenant_id,
                operation_id,
                payment_ready.order.id,
                payment_ready.plan.plan_hash.as_str(),
                payment_ready.order.currency_code.as_str(),
                marketplace_line_count,
            )?;
            return Ok(());
        }

        let operation = self.operation_journal.get(tenant_id, operation_id).await?;
        if operation.status != CheckoutOperationStatus::Executing.as_str()
            || operation.stage != CheckoutOperationStage::PaymentReady.as_str()
        {
            return Err(CheckoutStagePipelineError::Conflict(format!(
                "checkout operation {operation_id} advanced beyond payment_ready without a marketplace economics checkpoint"
            )));
        }

        let allocation_stage = self.marketplace_allocation_stage.as_ref().ok_or_else(|| {
            CheckoutStagePipelineError::Conflict(
                "marketplace checkout lines require a composed allocation command port".to_string(),
            )
        })?;
        let commission_stage = self.marketplace_commission_stage.as_ref().ok_or_else(|| {
            CheckoutStagePipelineError::Conflict(
                "marketplace checkout lines require a composed commission command port".to_string(),
            )
        })?;

        let allocation = allocation_stage
            .allocate_if_present(
                tenant_id,
                actor_id,
                operation_id,
                &payment_ready.plan.payload,
                &payment_ready.order,
            )
            .await?
            .ok_or_else(|| {
                CheckoutStagePipelineError::Conflict(
                    "marketplace checkout plan did not produce an allocation result".to_string(),
                )
            })?;
        let commission = commission_stage
            .assess_if_present(
                tenant_id,
                actor_id,
                operation_id,
                &payment_ready.plan.payload,
                &payment_ready.order,
            )
            .await?
            .ok_or_else(|| {
                CheckoutStagePipelineError::Conflict(
                    "marketplace checkout plan did not produce a commission result".to_string(),
                )
            })?;
        let evidence = build_marketplace_economics_evidence(
            tenant_id,
            payment_ready.plan.plan_hash.as_str(),
            &allocation,
            &commission,
        )?;
        let checkpoint = self
            .marketplace_economics_checkpoint_journal
            .record(RecordCheckoutMarketplaceEconomicsCheckpoint {
                tenant_id,
                checkout_operation_id: operation_id,
                lease_owner: lease_owner.to_string(),
                evidence,
            })
            .await?;
        validate_marketplace_economics_checkpoint(
            &checkpoint,
            tenant_id,
            operation_id,
            payment_ready.order.id,
            payment_ready.plan.plan_hash.as_str(),
            payment_ready.order.currency_code.as_str(),
            marketplace_line_count,
        )?;
        Ok(())
    }

    #[cfg(not(feature = "marketplace-financial"))]
    async fn ensure_marketplace_economics_before_capture(
        &self,
        _tenant_id: Uuid,
        _actor_id: Uuid,
        _operation_id: Uuid,
        _lease_owner: &str,
        payment_ready: &CheckoutPaymentReadyState,
    ) -> CheckoutStagePipelineResult<()> {
        if payment_ready.plan.payload.marketplace_lines.is_empty() {
            Ok(())
        } else {
            Err(CheckoutStagePipelineError::Conflict(
                "marketplace checkout lines require the `marketplace-financial` Commerce capability"
                    .to_string(),
            ))
        }
    }

    #[cfg(feature = "marketplace-financial")]
    async fn ensure_marketplace_financial_after_capture(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        lease_owner: &str,
        payment_captured: &CheckoutPaymentCapturedState,
    ) -> CheckoutStagePipelineResult<()> {
        if payment_captured.plan.payload.marketplace_lines.is_empty() {
            return Ok(());
        }
        let stage = self.marketplace_financial_stage.as_ref().ok_or_else(|| {
            CheckoutStagePipelineError::Conflict(
                "marketplace checkout lines require a composed ledger command port".to_string(),
            )
        })?;
        stage
            .post_after_capture_if_present(tenant_id, actor_id, lease_owner, payment_captured)
            .await?;
        Ok(())
    }

    #[cfg(not(feature = "marketplace-financial"))]
    async fn ensure_marketplace_financial_after_capture(
        &self,
        _tenant_id: Uuid,
        _actor_id: Uuid,
        _lease_owner: &str,
        payment_captured: &CheckoutPaymentCapturedState,
    ) -> CheckoutStagePipelineResult<()> {
        if payment_captured.plan.payload.marketplace_lines.is_empty() {
            Ok(())
        } else {
            Err(CheckoutStagePipelineError::Conflict(
                "marketplace checkout lines require the `marketplace-financial` Commerce capability"
                    .to_string(),
            ))
        }
    }

    async fn load_payment_ready_state(
        &self,
        tenant_id: Uuid,
        operation_id: Uuid,
    ) -> CheckoutStagePipelineResult<CheckoutPaymentReadyState> {
        self.order_stage
            .load_payment_ready_state(tenant_id, operation_id)
            .await
            .map_err(Into::into)
    }

    async fn load_payment_captured_state(
        &self,
        tenant_id: Uuid,
        operation_id: Uuid,
    ) -> CheckoutStagePipelineResult<CheckoutPaymentCapturedState> {
        let ready = self
            .load_payment_ready_state(tenant_id, operation_id)
            .await?;
        self.payment_stage
            .load_payment_captured_state(tenant_id, operation_id, ready.order, ready.plan)
            .await
            .map_err(Into::into)
    }

    async fn load_fulfillment_created_state(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        operation_id: Uuid,
    ) -> CheckoutStagePipelineResult<CheckoutFulfillmentCreatedState> {
        let captured = self
            .load_payment_captured_state(tenant_id, operation_id)
            .await?;
        self.fulfillment_stage
            .load_fulfillment_created_state(tenant_id, actor_id, captured)
            .await
            .map_err(Into::into)
    }
}

fn stage_rank(stage: &str) -> CheckoutStagePipelineResult<u8> {
    match stage {
        "cart_locked" => Ok(1),
        "inventory_reserved" => Ok(2),
        "order_created" => Ok(3),
        "payment_ready" => Ok(4),
        "payment_authorized" => Ok(5),
        "payment_captured" => Ok(6),
        "fulfillment_created" => Ok(7),
        "cart_completed" => Ok(8),
        "completed" => Ok(9),
        other => Err(CheckoutStagePipelineError::Conflict(format!(
            "checkout stage pipeline cannot resume from `{other}`"
        ))),
    }
}
