use rustok_api::{PortError, PortErrorKind};
use rustok_cart_ports::CartCheckoutIdentityReadPort;
use rustok_cart_ports::{AtomicCartCheckoutHandle, validate_atomic_checkout_snapshot};
use rustok_core::events::TransactionalEventBus;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc};
use thiserror::Error;
use uuid::Uuid;

use crate::dto::{CompleteCheckoutInput, CompleteCheckoutResponse};

use super::{
    BeginCheckoutOperation, CheckoutCompletedState, CheckoutError, CheckoutFulfillmentStageError,
    CheckoutOperationCheckpoint, CheckoutOperationError, CheckoutOperationJournal,
    CheckoutOperationStage, CheckoutOperationStatus, CheckoutPaymentStageError,
    CheckoutPlanBuilder, CheckoutStagePipeline, CheckoutStagePipelineError,
    DEFAULT_CHECKOUT_LEASE_SECONDS,
};
#[cfg(feature = "marketplace-financial")]
use super::{
    CheckoutMarketplaceAllocationError, CheckoutMarketplaceCommissionError,
    CheckoutMarketplaceEconomicsCheckpointError,
};

#[derive(Debug, Error)]
pub enum StagedCheckoutError {
    #[error(transparent)]
    Checkout(#[from] CheckoutError),
    #[error(transparent)]
    Operation(#[from] CheckoutOperationError),
    #[error(transparent)]
    Pipeline(#[from] CheckoutStagePipelineError),
    #[error("checkout failed: {checkout}; checkout journal update failed: {journal}")]
    CheckoutAndJournal {
        checkout: Box<CheckoutError>,
        journal: CheckoutOperationError,
    },
    #[error("checkout pipeline failed: {pipeline}; checkout journal update failed: {journal}")]
    PipelineAndJournal {
        pipeline: Box<CheckoutStagePipelineError>,
        journal: CheckoutOperationError,
    },
}

impl StagedCheckoutError {
    pub(crate) fn inventory_adoption_failure(
        &self,
    ) -> Option<&super::CheckoutInventoryOrderAdoptionError> {
        match self {
            Self::Pipeline(error) => error.inventory_adoption_failure(),
            Self::PipelineAndJournal { pipeline, .. } => pipeline.inventory_adoption_failure(),
            _ => None,
        }
    }
}

pub type StagedCheckoutResult<T> = Result<T, StagedCheckoutError>;

pub struct StagedCheckoutService {
    plan_builder: CheckoutPlanBuilder,
    pipeline: CheckoutStagePipeline,
    atomic_cart_checkout: Arc<dyn AtomicCartCheckoutHandle>,
    journal: CheckoutOperationJournal,
    lease_seconds: i64,
}

impl StagedCheckoutService {
    pub fn new(
        plan_builder: CheckoutPlanBuilder,
        pipeline: CheckoutStagePipeline,
        atomic_cart_checkout: Arc<dyn AtomicCartCheckoutHandle>,
        db: sea_orm::DatabaseConnection,
        event_bus: TransactionalEventBus,
    ) -> Self {
        let fence = pipeline.selected_payment_admission_fence();
        Self {
            plan_builder,
            pipeline,
            atomic_cart_checkout,
            journal: CheckoutOperationJournal::new(db, event_bus)
                .with_payment_admission_fence(fence),
            lease_seconds: DEFAULT_CHECKOUT_LEASE_SECONDS,
        }
    }

    pub fn with_cart_identity_read_port(
        mut self,
        port: Arc<dyn CartCheckoutIdentityReadPort>,
    ) -> Self {
        self.journal = self.journal.with_cart_identity_read_port(port);
        self
    }

    pub fn with_lease_seconds(mut self, lease_seconds: i64) -> Self {
        self.lease_seconds = lease_seconds;
        self
    }

    pub async fn complete_checkout(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        idempotency_key: impl Into<String>,
        input: CompleteCheckoutInput,
    ) -> StagedCheckoutResult<CompleteCheckoutResponse> {
        if tenant_id.is_nil() {
            return Err(CheckoutOperationError::Validation(
                "tenant_id must not be nil".to_string(),
            )
            .into());
        }
        if input.cart_id.is_nil() {
            return Err(
                CheckoutOperationError::Validation("cart_id must not be nil".to_string()).into(),
            );
        }
        if self.atomic_cart_checkout.cart_id() != input.cart_id {
            return Err(CheckoutOperationError::Validation(format!(
                "atomic cart checkout is bound to cart {}, not {}",
                self.atomic_cart_checkout.cart_id(),
                input.cart_id
            ))
            .into());
        }
        let request_hash = checkout_request_hash(tenant_id, &input)?;
        let operation = self
            .journal
            .begin(BeginCheckoutOperation {
                tenant_id,
                cart_id: input.cart_id,
                idempotency_key: idempotency_key.into(),
                request_hash,
                snapshot_hash: None,
            })
            .await?;

        if operation.status == CheckoutOperationStatus::Completed.as_str() {
            return self
                .load_completed_response(tenant_id, actor_id, operation.id)
                .await;
        }
        if matches!(operation.status.as_str(), "compensated" | "failed") {
            return Err(CheckoutOperationError::Conflict(format!(
                "checkout operation {} is terminal with status `{}`",
                operation.id, operation.status
            ))
            .into());
        }
        if matches!(
            operation.status.as_str(),
            "compensation_required" | "compensating"
        ) {
            return Err(CheckoutOperationError::Conflict(format!(
                "checkout operation {} requires compensation before it can resume",
                operation.id
            ))
            .into());
        }

        let lease_owner = format!("checkout:{actor_id}:{}", Uuid::new_v4());
        let Some(mut claimed) = self
            .journal
            .claim_execution(
                tenant_id,
                operation.id,
                lease_owner.as_str(),
                self.lease_seconds,
            )
            .await?
        else {
            let current = self.journal.get(tenant_id, operation.id).await?;
            if current.status == CheckoutOperationStatus::Completed.as_str() {
                return self
                    .load_completed_response(tenant_id, actor_id, current.id)
                    .await;
            }
            return Err(CheckoutOperationError::Conflict(format!(
                "checkout operation {} is owned by another execution; status={}, stage={}, lease_owner={}",
                current.id,
                current.status,
                current.stage,
                current.lease_owner.as_deref().unwrap_or("none")
            ))
            .into());
        };

        let prepared = match self
            .atomic_cart_checkout
            .prepare(
                tenant_id,
                claimed.stage != CheckoutOperationStage::Created.as_str()
                    || claimed.attempt_count > 1,
            )
            .await
        {
            Ok(prepared) => {
                if let Err(error) =
                    validate_atomic_checkout_snapshot(&prepared, tenant_id, claimed.cart_id)
                {
                    return Err(self
                        .persist_checkout_failure(
                            tenant_id,
                            claimed.id,
                            lease_owner,
                            checkout_port_error("prepare_atomic_cart_checkout", error),
                        )
                        .await);
                }
                prepared
            }
            Err(error) => {
                let no_lock_acquired = claimed.stage == CheckoutOperationStage::Created.as_str()
                    && claimed.attempt_count == 1
                    && error.kind == PortErrorKind::Conflict
                    && error.code == "cart.invalid_transition"
                    && !error.retryable;
                let checkout = checkout_port_error("prepare_atomic_cart_checkout", error);
                if no_lock_acquired {
                    // A first-attempt lifecycle refusal is not authority to release a
                    // Cart already locked by another execution or already completed.
                    return Err(
                        match self
                            .journal
                            .mark_failed(
                                tenant_id,
                                claimed.id,
                                lease_owner,
                                checkout_error_code(&checkout),
                                checkout.to_string(),
                            )
                            .await
                        {
                            Ok(_) => checkout.into(),
                            Err(journal) => StagedCheckoutError::CheckoutAndJournal {
                                checkout: Box::new(checkout),
                                journal,
                            },
                        },
                    );
                }
                return Err(self
                    .persist_checkout_failure(tenant_id, claimed.id, lease_owner, checkout)
                    .await);
            }
        };

        if claimed.stage == CheckoutOperationStage::Created.as_str() {
            claimed = self
                .journal
                .checkpoint(CheckoutOperationCheckpoint {
                    tenant_id,
                    operation_id: claimed.id,
                    lease_owner: lease_owner.clone(),
                    expected_stage: CheckoutOperationStage::Created,
                    next_stage: CheckoutOperationStage::CartLocked,
                    snapshot_hash: Some(prepared.snapshot_hash.clone()),
                    order_id: None,
                    payment_collection_id: None,
                    lease_seconds: self.lease_seconds,
                })
                .await?;
        } else if claimed.snapshot_hash.as_deref() != Some(prepared.snapshot_hash.as_str()) {
            let checkout = CheckoutError::Validation(
                "prepared cart snapshot changed after checkout lock".to_string(),
            );
            return Err(self
                .persist_checkout_failure(tenant_id, claimed.id, lease_owner, checkout)
                .await);
        }

        let initial_plan = if claimed.stage == CheckoutOperationStage::CartLocked.as_str() {
            match self
                .pipeline
                .has_bound_order_plan(tenant_id, claimed.id, &prepared.snapshot_hash)
                .await
            {
                Ok(true) => None, // A prior attempt already committed the plan before reserving.
                Ok(false) => match self
                    .plan_builder
                    .build(tenant_id, actor_id, claimed.id, &input, &prepared)
                    .await
                {
                    Ok(plan) => Some(plan),
                    Err(checkout) => {
                        return Err(self
                            .persist_checkout_failure(tenant_id, claimed.id, lease_owner, checkout)
                            .await);
                    }
                },
                Err(pipeline) => {
                    return Err(self
                        .persist_pipeline_failure(tenant_id, claimed.id, lease_owner, pipeline)
                        .await);
                }
            }
        } else {
            None
        };

        match self
            .pipeline
            .advance_to_completed(
                tenant_id,
                actor_id,
                claimed.id,
                lease_owner.clone(),
                &prepared,
                initial_plan,
            )
            .await
        {
            Ok(completed) => Ok(completed_response(completed)),
            Err(pipeline) => Err(self
                .persist_pipeline_failure(tenant_id, claimed.id, lease_owner, pipeline)
                .await),
        }
    }

    pub fn operation_journal(&self) -> &CheckoutOperationJournal {
        &self.journal
    }

    async fn load_completed_response(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        operation_id: Uuid,
    ) -> StagedCheckoutResult<CompleteCheckoutResponse> {
        let prepared = self
            .atomic_cart_checkout
            .read_snapshot(tenant_id)
            .await
            .map_err(|error| checkout_port_error("read_completed_cart_checkout", error))?;
        let operation = self.journal.get(tenant_id, operation_id).await?;
        validate_atomic_checkout_snapshot(&prepared, tenant_id, operation.cart_id)
            .map_err(|error| checkout_port_error("read_completed_cart_checkout", error))?;
        if operation.snapshot_hash.as_deref() != Some(prepared.snapshot_hash.as_str()) {
            return Err(CheckoutOperationError::Conflict(format!(
                "completed checkout operation {} no longer matches the cart snapshot",
                operation.id
            ))
            .into());
        }
        let completed = self
            .pipeline
            .advance_to_completed(
                tenant_id,
                actor_id,
                operation_id,
                format!("checkout:{operation_id}:completed-read"),
                &prepared,
                None,
            )
            .await?;
        Ok(completed_response(completed))
    }

    async fn persist_checkout_failure(
        &self,
        tenant_id: Uuid,
        operation_id: Uuid,
        lease_owner: String,
        checkout: CheckoutError,
    ) -> StagedCheckoutError {
        let journal_result = match checkout_failure_disposition(&checkout) {
            FailureDisposition::Retryable => {
                self.journal
                    .mark_retryable_error(
                        tenant_id,
                        operation_id,
                        lease_owner,
                        checkout_error_code(&checkout),
                        checkout.to_string(),
                    )
                    .await
            }
            FailureDisposition::ReconciliationRequired => {
                self.journal
                    .mark_reconciliation_required(
                        tenant_id,
                        operation_id,
                        lease_owner,
                        checkout_error_code(&checkout),
                        checkout.to_string(),
                    )
                    .await
            }
            FailureDisposition::CompensationRequired => {
                self.journal
                    .mark_compensation_required(
                        tenant_id,
                        operation_id,
                        lease_owner,
                        checkout_error_code(&checkout),
                        checkout.to_string(),
                    )
                    .await
            }
        };
        match journal_result {
            Ok(_) => checkout.into(),
            Err(journal) => StagedCheckoutError::CheckoutAndJournal {
                checkout: Box::new(checkout),
                journal,
            },
        }
    }

    async fn persist_pipeline_failure(
        &self,
        tenant_id: Uuid,
        operation_id: Uuid,
        lease_owner: String,
        pipeline: CheckoutStagePipelineError,
    ) -> StagedCheckoutError {
        let journal_result = match pipeline_failure_disposition(&pipeline) {
            FailureDisposition::Retryable => {
                self.journal
                    .mark_retryable_error(
                        tenant_id,
                        operation_id,
                        lease_owner,
                        pipeline_error_code(&pipeline),
                        pipeline_failure_message(&pipeline),
                    )
                    .await
            }
            FailureDisposition::ReconciliationRequired => {
                self.journal
                    .mark_reconciliation_required(
                        tenant_id,
                        operation_id,
                        lease_owner,
                        pipeline_error_code(&pipeline),
                        pipeline_failure_message(&pipeline),
                    )
                    .await
            }
            FailureDisposition::CompensationRequired => {
                self.journal
                    .mark_compensation_required(
                        tenant_id,
                        operation_id,
                        lease_owner,
                        pipeline_error_code(&pipeline),
                        pipeline_failure_message(&pipeline),
                    )
                    .await
            }
        };
        match journal_result {
            Ok(_) => pipeline.into(),
            Err(journal) => StagedCheckoutError::PipelineAndJournal {
                pipeline: Box::new(pipeline),
                journal,
            },
        }
    }
}

#[derive(Clone, Copy)]
enum FailureDisposition {
    Retryable,
    CompensationRequired,
    ReconciliationRequired,
}

fn checkout_failure_disposition(error: &CheckoutError) -> FailureDisposition {
    match error {
        CheckoutError::BoundaryFailure { code, .. }
            if code == "cart.atomic_checkout_snapshot_mismatch" =>
        {
            FailureDisposition::ReconciliationRequired
        }
        CheckoutError::BoundaryFailure {
            retryable: true, ..
        } => FailureDisposition::Retryable,
        CheckoutError::Validation(_)
        | CheckoutError::CartNotReady(_)
        | CheckoutError::EmptyCart(_)
        | CheckoutError::BoundaryFailure { .. }
        | CheckoutError::StageFailure { .. } => FailureDisposition::CompensationRequired,
    }
}

fn pipeline_failure_disposition(error: &CheckoutStagePipelineError) -> FailureDisposition {
    if let Some((_, retryable)) = error
        .inventory_adoption_failure()
        .and_then(super::CheckoutInventoryOrderAdoptionError::bounded_failure)
    {
        // Advice is not an outcome: false never authorizes cancelling an Order or releasing
        // reservations that may already have been adopted. Keep exact identities for recovery.
        return if retryable {
            FailureDisposition::Retryable
        } else {
            FailureDisposition::ReconciliationRequired
        };
    }
    // A planned reservation can survive a prior owner commit whose response
    // was lost. Channel refusal is not proof that Inventory has no effect.
    // Preserve the exact identity and require reconciliation on permanent
    // refusal; transient admission errors can retry the same operation.
    if let CheckoutStagePipelineError::OrderStage(stage) = error {
        if let super::CheckoutOrderStageError::Inventory(
            super::CheckoutInventoryExecutionError::ChannelAdmission { retryable, .. }
            | super::CheckoutInventoryExecutionError::ReservationJournal(
                super::CheckoutInventoryReservationError::CartOwner { retryable },
            ),
        ) = stage.as_ref()
        {
            return if *retryable {
                FailureDisposition::Retryable
            } else {
                FailureDisposition::ReconciliationRequired
            };
        }
    }
    if let CheckoutStagePipelineError::OrderStage(stage) = error
        && let super::CheckoutOrderStageError::Plan(plan) = stage.as_ref()
    {
        // A stored plan may already have authorized reservations. A read
        // failure or conflicting snapshot is not proof that none exist.
        return match plan {
            super::CheckoutOrderPlanError::Database(_) => FailureDisposition::Retryable,
            _ => FailureDisposition::ReconciliationRequired,
        };
    }
    match error {
        CheckoutStagePipelineError::Finalization(super::CheckoutFinalizationError::Operation(
            CheckoutOperationError::PaymentAdmissionFence { retryable },
        ))
        | CheckoutStagePipelineError::Operation(CheckoutOperationError::PaymentAdmissionFence {
            retryable,
        }) => {
            if *retryable {
                FailureDisposition::Retryable
            } else {
                FailureDisposition::ReconciliationRequired
            }
        }
        // A malformed response may follow a committed ensure; it is not proof
        // that the fulfillment set or carrier effects were never created.
        CheckoutStagePipelineError::FulfillmentStage(CheckoutFulfillmentStageError::Boundary {
            code,
            ..
        }) if code == rustok_fulfillment_ports::CHECKOUT_FULFILLMENT_MANUAL_RECONCILIATION_CODE => {
            FailureDisposition::ReconciliationRequired
        }
        CheckoutStagePipelineError::PaymentStage(CheckoutPaymentStageError::Boundary {
            code,
            ..
        }) if code == rustok_payment_ports::CHECKOUT_PAYMENT_MANUAL_RECONCILIATION_CODE => {
            FailureDisposition::ReconciliationRequired
        }
        CheckoutStagePipelineError::FulfillmentStage(CheckoutFulfillmentStageError::Boundary {
            retryable: true,
            ..
        })
        | CheckoutStagePipelineError::PaymentStage(CheckoutPaymentStageError::Boundary {
            retryable: true,
            ..
        }) => FailureDisposition::Retryable,
        CheckoutStagePipelineError::OrderStage(error)
            if error
                .bounded_failure()
                .map(|(_, retryable)| retryable)
                .unwrap_or(false) =>
        {
            FailureDisposition::Retryable
        }
        #[cfg(feature = "marketplace-financial")]
        CheckoutStagePipelineError::MarketplaceAllocation(
            CheckoutMarketplaceAllocationError::Boundary {
                retryable: true, ..
            },
        ) => FailureDisposition::Retryable,
        #[cfg(feature = "marketplace-financial")]
        CheckoutStagePipelineError::MarketplaceCommission(
            CheckoutMarketplaceCommissionError::Boundary {
                retryable: true, ..
            },
        ) => FailureDisposition::Retryable,
        #[cfg(feature = "marketplace-financial")]
        CheckoutStagePipelineError::MarketplaceEconomicsCheckpoint(
            CheckoutMarketplaceEconomicsCheckpointError::Database(_),
        ) => FailureDisposition::Retryable,
        #[cfg(feature = "marketplace-financial")]
        CheckoutStagePipelineError::MarketplaceFinancial(error) if error.retryable() => {
            FailureDisposition::Retryable
        }
        _ => FailureDisposition::CompensationRequired,
    }
}

fn checkout_error_code(error: &CheckoutError) -> String {
    match error {
        CheckoutError::Validation(_) => "checkout.validation",
        CheckoutError::CartNotReady(_) => "checkout.cart_not_ready",
        CheckoutError::EmptyCart(_) => "checkout.empty_cart",
        CheckoutError::BoundaryFailure { code, .. } => code.as_str(),
        CheckoutError::StageFailure { stage, .. } => stage,
    }
    .to_string()
}

fn pipeline_error_code(error: &CheckoutStagePipelineError) -> String {
    match error {
        #[cfg(feature = "marketplace-financial")]
        CheckoutStagePipelineError::MarketplaceAllocation(
            CheckoutMarketplaceAllocationError::Boundary { code, .. },
        ) => code.clone(),
        #[cfg(feature = "marketplace-financial")]
        CheckoutStagePipelineError::MarketplaceCommission(
            CheckoutMarketplaceCommissionError::Boundary { code, .. },
        ) => code.clone(),
        #[cfg(feature = "marketplace-financial")]
        CheckoutStagePipelineError::MarketplaceEconomicsCheckpoint(
            CheckoutMarketplaceEconomicsCheckpointError::Database(_),
        ) => "checkout.marketplace_economics_checkpoint_unavailable".to_string(),
        #[cfg(feature = "marketplace-financial")]
        CheckoutStagePipelineError::MarketplaceEconomicsCheckpoint(_) => {
            "checkout.marketplace_economics_checkpoint_conflict".to_string()
        }
        #[cfg(feature = "marketplace-financial")]
        CheckoutStagePipelineError::MarketplaceFinancial(error) if error.retryable() => {
            "checkout.marketplace_financial_retryable".to_string()
        }
        #[cfg(feature = "marketplace-financial")]
        CheckoutStagePipelineError::MarketplaceFinancial(_) => {
            "checkout.marketplace_financial_operator_review".to_string()
        }
        CheckoutStagePipelineError::FulfillmentStage(CheckoutFulfillmentStageError::Boundary {
            code,
            ..
        }) if code == rustok_fulfillment_ports::CHECKOUT_FULFILLMENT_MANUAL_RECONCILIATION_CODE => {
            code.clone()
        }
        CheckoutStagePipelineError::PaymentStage(CheckoutPaymentStageError::Boundary {
            code,
            ..
        }) if code == rustok_payment_ports::CHECKOUT_PAYMENT_MANUAL_RECONCILIATION_CODE
            || code == super::checkout_payment_stages::PAYMENT_AUTHORIZATION_CHECKPOINT_FAILED =>
        {
            code.clone()
        }
        CheckoutStagePipelineError::OrderStage(error) => error
            .bounded_failure()
            .map(|(code, _)| code.to_string())
            .unwrap_or_else(|| "checkout.order_stage_failed".to_string()),
        _ => "checkout.pipeline_failed".to_string(),
    }
}

/// Stage label used when a failure has no bounded Commerce text of its own.
fn pipeline_failure_stage(error: &CheckoutStagePipelineError) -> &'static str {
    match error {
        CheckoutStagePipelineError::Operation(_) => "operation",
        CheckoutStagePipelineError::Plan(_) => "order_plan",
        CheckoutStagePipelineError::OrderStage(_) => "order",
        #[cfg(feature = "marketplace-financial")]
        CheckoutStagePipelineError::MarketplaceAllocation(_)
        | CheckoutStagePipelineError::MarketplaceCommission(_)
        | CheckoutStagePipelineError::MarketplaceEconomicsCheckpoint(_)
        | CheckoutStagePipelineError::MarketplaceFinancial(_) => "marketplace_financial",
        CheckoutStagePipelineError::PaymentStage(_) => "payment",
        CheckoutStagePipelineError::FulfillmentStage(_) => "fulfillment",
        CheckoutStagePipelineError::Finalization(_) => "finalization",
        CheckoutStagePipelineError::Conflict(_) => "conflict",
    }
}

/// Text persisted to the checkout operation journal, and therefore returned by
/// the operation status API.
///
/// Only Commerce-authored text qualifies: a sanitized stage boundary such as
/// `CheckoutOrderStageError::Boundary` or `CheckoutPaymentStageError::Boundary`.
/// Every owner, database, or event payload falls back to a static sentence so
/// the journal can never store third-party error text. The stable code travels
/// in its own column and remains the machine-readable signal.
fn pipeline_failure_message(error: &CheckoutStagePipelineError) -> String {
    if let Some((code, retryable)) = error
        .inventory_adoption_failure()
        .and_then(super::CheckoutInventoryOrderAdoptionError::bounded_failure)
    {
        // Even a pre-call local failure may follow a previous committed owner attempt. Its
        // raw source can contain storage/private provenance text; persist only bounded facts.
        return format!(
            "Inventory adoption requires same-identity recovery (code={code}, retryable={retryable})"
        );
    }
    match error {
        CheckoutStagePipelineError::OrderStage(error) if error.bounded_failure().is_some() => {
            error.to_string()
        }
        CheckoutStagePipelineError::PaymentStage(CheckoutPaymentStageError::Boundary {
            ..
        })
        | CheckoutStagePipelineError::FulfillmentStage(CheckoutFulfillmentStageError::Boundary {
            ..
        }) => error.to_string(),
        #[cfg(feature = "marketplace-financial")]
        CheckoutStagePipelineError::MarketplaceAllocation(
            CheckoutMarketplaceAllocationError::Boundary { .. },
        )
        | CheckoutStagePipelineError::MarketplaceCommission(
            CheckoutMarketplaceCommissionError::Boundary { .. },
        ) => error.to_string(),
        _ => format!(
            "checkout pipeline failed at stage `{}`",
            pipeline_failure_stage(error)
        ),
    }
}

fn checkout_request_hash(
    tenant_id: Uuid,
    input: &CompleteCheckoutInput,
) -> Result<String, CheckoutOperationError> {
    let value = serde_json::to_value(input).map_err(|error| {
        CheckoutOperationError::Validation(format!(
            "failed to serialize checkout request for hashing: {error}"
        ))
    })?;
    let canonical = canonicalize_json(value);
    let payload = serde_json::to_vec(&(tenant_id, canonical)).map_err(|error| {
        CheckoutOperationError::Validation(format!(
            "failed to encode checkout request hash payload: {error}"
        ))
    })?;
    Ok(Sha256::digest(payload)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn canonicalize_json(value: Value) -> Value {
    match value {
        Value::Object(values) => {
            let ordered = values
                .into_iter()
                .map(|(key, value)| (key, canonicalize_json(value)))
                .collect::<BTreeMap<_, _>>();
            Value::Object(ordered.into_iter().collect())
        }
        Value::Array(values) => Value::Array(values.into_iter().map(canonicalize_json).collect()),
        value => value,
    }
}

fn checkout_port_error(stage: &'static str, error: PortError) -> CheckoutError {
    CheckoutError::BoundaryFailure {
        stage,
        kind: error.kind,
        code: error.code,
        message: error.message,
        retryable: error.retryable,
    }
}

/// An admitted Cart may read its completed checkout without Product or Inventory bindings.
pub(crate) async fn read_completed_checkout(
    db: sea_orm::DatabaseConnection,
    events: TransactionalEventBus,
    order_projection: Arc<dyn rustok_order_ports::CheckoutOrderProjectionReadPort>,
    fulfillment_port: Arc<dyn rustok_fulfillment_ports::CheckoutFulfillmentExecutionPort>,
    payment_execution: Arc<dyn rustok_payment_ports::CheckoutPaymentExecutionPort>,
    atomic_cart: Arc<dyn AtomicCartCheckoutHandle>,
    cart_port: Arc<dyn rustok_cart_ports::CartCheckoutPort>,
    tenant_id: Uuid,
    actor_id: Uuid,
    idempotency_key: &str,
    input: &CompleteCheckoutInput,
) -> StagedCheckoutResult<Option<CompleteCheckoutResponse>> {
    let journal = CheckoutOperationJournal::new(db.clone(), events.clone());
    let Some(operation) = journal
        .find_by_key(tenant_id, input.cart_id, idempotency_key)
        .await?
    else {
        return Ok(None);
    };
    if operation.status != CheckoutOperationStatus::Completed.as_str() {
        return Ok(None);
    }
    if operation.stage != CheckoutOperationStage::Completed.as_str()
        || operation.request_hash != checkout_request_hash(tenant_id, input)?
    {
        return Err(CheckoutOperationError::Conflict(
            "completed checkout does not match the checkout request".into(),
        )
        .into());
    }
    let snapshot = atomic_cart
        .read_snapshot(tenant_id)
        .await
        .map_err(|error| checkout_port_error("read_completed_cart_checkout", error))?;
    validate_atomic_checkout_snapshot(&snapshot, tenant_id, input.cart_id)
        .map_err(|error| checkout_port_error("read_completed_cart_checkout", error))?;
    if operation.snapshot_hash.as_deref() != Some(snapshot.snapshot_hash.as_str()) {
        return Err(CheckoutOperationError::Conflict(
            "completed checkout no longer matches the Cart snapshot".into(),
        )
        .into());
    }

    let plans = super::CheckoutOrderPlanJournal::new(db.clone());
    let ready = super::checkout_order_stages::read_checkout_payment_ready_state(
        &journal,
        &plans,
        order_projection.as_ref(),
        tenant_id,
        operation.id,
    )
    .await
    .map_err(CheckoutStagePipelineError::from)?;
    if ready.plan.snapshot_hash != snapshot.snapshot_hash {
        return Err(CheckoutOperationError::Conflict(
            "completed checkout plan does not match the Cart snapshot".into(),
        )
        .into());
    }
    let captured =
        super::CheckoutPaymentStageExecutor::new(db.clone(), events.clone(), payment_execution)
            .load_payment_captured_state(tenant_id, operation.id, ready.order, ready.plan)
            .await
            .map_err(CheckoutStagePipelineError::from)?;
    let fulfilled = super::CheckoutFulfillmentStageExecutor::new(
        db.clone(),
        events.clone(),
        fulfillment_port,
        None,
    )
    .read_completed_fulfillment_state(tenant_id, captured)
    .await
    .map_err(CheckoutStagePipelineError::from)?;
    let completed = super::CheckoutFinalizationExecutor::new(db, events, cart_port, None)
        .read_completed(tenant_id, actor_id, fulfilled)
        .await
        .map_err(CheckoutStagePipelineError::from)?;
    Ok(Some(completed_response(completed)))
}

fn completed_response(completed: CheckoutCompletedState) -> CompleteCheckoutResponse {
    let checkout = completed.checkout;
    let fulfillment = if checkout.fulfillments.len() == 1 {
        checkout.fulfillments.first().cloned()
    } else {
        None
    };
    CompleteCheckoutResponse {
        cart: completed.cart,
        order: checkout.order,
        payment_collection: checkout.payment_collection,
        fulfillment,
        fulfillments: checkout.fulfillments,
        context: checkout.plan.payload.context,
    }
}

#[cfg(test)]
mod tests {
    use super::super::CheckoutOrderStageError;
    use super::*;

    #[test]
    fn request_hash_is_independent_of_metadata_key_order() {
        let tenant_id = Uuid::parse_str("11111111-1111-4111-8111-111111111111").unwrap();
        let cart_id = Uuid::parse_str("22222222-2222-4222-8222-222222222222").unwrap();
        let input = |metadata| CompleteCheckoutInput {
            cart_id,
            shipping_option_id: None,
            shipping_selections: None,
            region_id: None,
            country_code: None,
            locale: None,
            create_fulfillment: false,
            metadata,
        };
        assert_eq!(
            checkout_request_hash(tenant_id, &input(serde_json::json!({"b": 2, "a": 1}))).unwrap(),
            checkout_request_hash(tenant_id, &input(serde_json::json!({"a": 1, "b": 2}))).unwrap()
        );
    }

    #[test]
    fn retryable_boundary_errors_do_not_force_compensation() {
        let error = CheckoutError::BoundaryFailure {
            stage: "inventory",
            kind: PortErrorKind::Unavailable,
            code: "inventory.unavailable".to_string(),
            message: "inventory unavailable".to_string(),
            retryable: true,
        };
        assert!(matches!(
            checkout_failure_disposition(&error),
            FailureDisposition::Retryable
        ));
    }

    #[test]
    fn retryable_payment_stage_boundary_does_not_force_compensation() {
        let error = CheckoutStagePipelineError::PaymentStage(CheckoutPaymentStageError::Boundary {
            stage: "capture",
            code: "payment.provider_timeout".to_string(),
            message: "Checkout payment service is temporarily unavailable".to_string(),
            retryable: true,
        });
        assert!(matches!(
            pipeline_failure_disposition(&error),
            FailureDisposition::Retryable
        ));
    }

    #[test]
    fn inventory_adoption_advice_never_becomes_permission_for_automatic_compensation() {
        use super::super::{CheckoutInventoryOrderAdoptionError, CheckoutOrderCreationError};
        for retryable in [false, true] {
            let error = CheckoutStagePipelineError::OrderStage(Box::new(
                CheckoutOrderStageError::Creation(CheckoutOrderCreationError::Adoption(
                    CheckoutInventoryOrderAdoptionError::Boundary {
                        code: "inventory.adoption_unverified".to_string(),
                        message: "Inventory adoption requires same-identity recovery",
                        retryable,
                    },
                )),
            ));
            assert_eq!(pipeline_error_code(&error), "inventory.adoption_unverified");
            assert!(pipeline_failure_message(&error).contains("same-identity recovery"));
            if retryable {
                assert!(matches!(
                    pipeline_failure_disposition(&error),
                    FailureDisposition::Retryable
                ));
            } else {
                assert!(matches!(
                    pipeline_failure_disposition(&error),
                    FailureDisposition::ReconciliationRequired
                ));
            }
        }
    }

    #[test]
    fn inventory_adoption_post_commit_failure_remains_in_explicit_recovery() {
        use super::super::{CheckoutInventoryOrderAdoptionError, CheckoutOrderCreationError};
        let error = CheckoutStagePipelineError::OrderStage(Box::new(
            CheckoutOrderStageError::Creation(CheckoutOrderCreationError::Adoption(
                CheckoutInventoryOrderAdoptionError::AfterOwnerCommit {
                    code: "checkout.inventory_adoption_handoff_unverified",
                    retryable: false,
                    cause: Box::new(CheckoutInventoryOrderAdoptionError::Conflict(
                        "private-journal-cause".to_string(),
                    )),
                },
            )),
        ));
        assert!(matches!(
            pipeline_failure_disposition(&error),
            FailureDisposition::ReconciliationRequired
        ));
        assert!(!pipeline_failure_message(&error).contains("private-journal-cause"));
    }

    #[test]
    fn adoption_local_read_and_provenance_failures_cannot_prove_a_prior_attempt_had_no_effect() {
        use super::super::{CheckoutInventoryOrderAdoptionError, CheckoutOrderCreationError};
        for (adoption, retryable, code) in [
            (
                CheckoutInventoryOrderAdoptionError::Database(sea_orm::DbErr::Custom(
                    "private-before-replay-storage".to_string(),
                )),
                true,
                "checkout.inventory_adoption_journal_unavailable",
            ),
            (
                CheckoutInventoryOrderAdoptionError::Conflict(
                    "private-before-replay-provenance".to_string(),
                ),
                false,
                "checkout.inventory_adoption_handoff_unverified",
            ),
        ] {
            let error = CheckoutStagePipelineError::OrderStage(Box::new(
                CheckoutOrderStageError::Creation(CheckoutOrderCreationError::Adoption(adoption)),
            ));
            assert_eq!(pipeline_error_code(&error), code);
            let disposition = pipeline_failure_disposition(&error);
            if retryable {
                assert!(matches!(disposition, FailureDisposition::Retryable));
            } else {
                assert!(matches!(
                    disposition,
                    FailureDisposition::ReconciliationRequired
                ));
            }
            assert!(!pipeline_failure_message(&error).contains("private-before-replay"));
        }
    }

    #[test]
    fn inventory_channel_admission_preserves_planned_reservation_identity() {
        use super::super::CheckoutInventoryExecutionError;
        for (code, retryable) in [
            ("commerce.checkout_channel_timeout", true),
            ("channel.not_found", false),
            ("commerce.checkout_channel_module_disabled", false),
        ] {
            let error = CheckoutStagePipelineError::OrderStage(Box::new(
                CheckoutOrderStageError::Inventory(
                    CheckoutInventoryExecutionError::ChannelAdmission {
                        code: code.to_owned(),
                        retryable,
                    },
                ),
            ));
            assert_eq!(pipeline_error_code(&error), code);
            assert!(pipeline_failure_message(&error).contains("channel admission"));
            if retryable {
                assert!(matches!(
                    pipeline_failure_disposition(&error),
                    FailureDisposition::Retryable
                ));
            } else {
                assert!(matches!(
                    pipeline_failure_disposition(&error),
                    FailureDisposition::ReconciliationRequired
                ));
            }
        }
    }

    #[test]
    fn retryable_order_stage_boundary_does_not_force_compensation() {
        let error =
            CheckoutStagePipelineError::OrderStage(Box::new(CheckoutOrderStageError::Boundary {
                stage: "load_order",
                code: "checkout.order_temporarily_unavailable".to_string(),
                message: "Checkout order service is temporarily unavailable".to_string(),
                retryable: true,
            }));
        assert!(matches!(
            pipeline_failure_disposition(&error),
            FailureDisposition::Retryable
        ));
    }

    #[test]
    fn non_retryable_order_stage_boundary_requires_compensation() {
        let error =
            CheckoutStagePipelineError::OrderStage(Box::new(CheckoutOrderStageError::Boundary {
                stage: "load_order",
                code: "checkout.order_resource_not_found".to_string(),
                message: "Checkout order resource was not found".to_string(),
                retryable: false,
            }));
        assert!(matches!(
            pipeline_failure_disposition(&error),
            FailureDisposition::CompensationRequired
        ));
    }

    #[test]
    fn bounded_order_stage_failure_keeps_its_code_and_message() {
        let error =
            CheckoutStagePipelineError::OrderStage(Box::new(CheckoutOrderStageError::Boundary {
                stage: "load_order",
                code: "checkout.order_resource_not_found".to_string(),
                message: "Checkout order resource was not found".to_string(),
                retryable: false,
            }));
        assert_eq!(
            pipeline_error_code(&error),
            "checkout.order_resource_not_found"
        );
        assert_eq!(
            pipeline_failure_message(&error),
            "checkout order boundary failed at `load_order` with `checkout.order_resource_not_found` (retryable=false): Checkout order resource was not found"
        );
    }

    #[test]
    fn unbounded_pipeline_failure_persists_a_static_stage_sentence() {
        let error = CheckoutStagePipelineError::Operation(CheckoutOperationError::Database(
            sea_orm::DbErr::Custom("connection reset by peer".to_string()),
        ));
        assert_eq!(pipeline_error_code(&error), "checkout.pipeline_failed");
        assert_eq!(
            pipeline_failure_message(&error),
            "checkout pipeline failed at stage `operation`"
        );
    }

    #[test]
    fn non_retryable_payment_stage_boundary_requires_compensation() {
        let error = CheckoutStagePipelineError::PaymentStage(CheckoutPaymentStageError::Boundary {
            stage: "capture",
            code: "payment.capture_conflict".to_string(),
            message: "Checkout payment state conflicts with the requested operation".to_string(),
            retryable: false,
        });
        assert!(matches!(
            pipeline_failure_disposition(&error),
            FailureDisposition::CompensationRequired
        ));
    }

    #[test]
    fn retryable_fulfillment_stage_boundary_does_not_force_compensation() {
        let error =
            CheckoutStagePipelineError::FulfillmentStage(CheckoutFulfillmentStageError::Boundary {
                stage: "ensure_fulfillments",
                code: "fulfillment.storage_unavailable".to_string(),
                message: "fulfillment service is temporarily unavailable".to_string(),
                retryable: true,
            });
        assert!(matches!(
            pipeline_failure_disposition(&error),
            FailureDisposition::Retryable
        ));
    }

    #[test]
    fn retryable_order_settlement_boundary_does_not_force_compensation() {
        let error =
            CheckoutStagePipelineError::FulfillmentStage(CheckoutFulfillmentStageError::Boundary {
                stage: "settle_order_payment",
                code: "order.storage_unavailable".to_string(),
                message: "order service is temporarily unavailable".to_string(),
                retryable: true,
            });
        assert!(matches!(
            pipeline_failure_disposition(&error),
            FailureDisposition::Retryable
        ));
    }

    #[test]
    fn mismatched_payment_reply_preserves_existing_checkout_for_reconciliation() {
        let error = CheckoutStagePipelineError::PaymentStage(CheckoutPaymentStageError::Boundary {
            stage: "verify_payment_response",
            code: rustok_payment_ports::CHECKOUT_PAYMENT_MANUAL_RECONCILIATION_CODE.into(),
            message: "Checkout Payment response does not prove the requested effect".into(),
            retryable: false,
        });
        assert!(matches!(
            pipeline_failure_disposition(&error),
            FailureDisposition::ReconciliationRequired
        ));
        assert_eq!(
            pipeline_error_code(&error),
            rustok_payment_ports::CHECKOUT_PAYMENT_MANUAL_RECONCILIATION_CODE
        );
    }

    #[test]
    fn mismatched_fulfillment_reply_preserves_existing_checkout_for_reconciliation() {
        let code = rustok_fulfillment_ports::CHECKOUT_FULFILLMENT_MANUAL_RECONCILIATION_CODE;
        for stage in ["ensure_fulfillments", "read_fulfillments"] {
            let error = CheckoutStagePipelineError::FulfillmentStage(
                CheckoutFulfillmentStageError::Boundary {
                    stage,
                    code: code.to_string(),
                    message: "checkout requires reconciliation".into(),
                    retryable: false,
                },
            );
            assert!(matches!(
                pipeline_failure_disposition(&error),
                FailureDisposition::ReconciliationRequired
            ));
            assert_eq!(pipeline_error_code(&error), code);
        }
    }

    #[test]
    fn non_retryable_fulfillment_stage_boundary_requires_compensation() {
        let error =
            CheckoutStagePipelineError::FulfillmentStage(CheckoutFulfillmentStageError::Boundary {
                stage: "read_fulfillments",
                code: "fulfillment.state_conflict".to_string(),
                message: "fulfillment state conflicts with checkout".to_string(),
                retryable: false,
            });
        assert!(matches!(
            pipeline_failure_disposition(&error),
            FailureDisposition::CompensationRequired
        ));
    }

    #[test]
    #[cfg(feature = "marketplace-financial")]
    fn retryable_marketplace_boundary_does_not_force_compensation() {
        let error = CheckoutStagePipelineError::MarketplaceCommission(
            CheckoutMarketplaceCommissionError::Boundary {
                code: "marketplace_commission.storage_unavailable".to_string(),
                message: "temporarily unavailable".to_string(),
                retryable: true,
            },
        );
        assert!(matches!(
            pipeline_failure_disposition(&error),
            FailureDisposition::Retryable
        ));
    }
}
