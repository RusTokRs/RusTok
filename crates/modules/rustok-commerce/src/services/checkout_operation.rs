use std::sync::Arc;

use chrono::{DateTime, Duration, FixedOffset, Utc};
use rust_decimal::Decimal;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, ConnectionTrait, DatabaseConnection,
    DatabaseTransaction, EntityTrait, QueryFilter, QueryOrder, QuerySelect, Set, TransactionTrait,
    sea_query::Expr,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use rustok_api::{PLATFORM_FALLBACK_LOCALE, PortActor, PortContext, PortErrorKind};
use rustok_cart_ports::{
    CART_CHECKOUT_IDENTITY_READ_CLAIM, CartCheckoutIdentityReadPort,
    ReadCartCheckoutIdentityRequest,
};
use rustok_core::events::TransactionalEventBus;
use rustok_core::generate_id;
use rustok_events::{
    CHECKOUT_OPERATION_OUTCOME_COMPENSATION_REQUIRED as RECONCILED_OUTCOME_COMPENSATION_REQUIRED,
    CHECKOUT_OPERATION_PARK_REASON_ATTEMPTS_EXHAUSTED as PARK_REASON_ATTEMPTS_EXHAUSTED,
    CHECKOUT_OPERATION_PARK_REASON_MANUAL_RECONCILIATION as PARK_REASON_MANUAL_RECONCILIATION,
    CheckoutOperationEvent,
};
use rustok_order_ports::{CheckoutOrderIdentityPort, ReadCheckoutOrderIdentityByOperationRequest};
use rustok_payment_ports::ProviderExecutionAdmission;
use rustok_payment_ports::{
    CheckoutPaymentAdmissionFencePort, CheckoutPaymentIdentity, PaymentCollectionResponse,
    StampCheckoutPaymentAdmissionRequest, validate_checkout_payment_response,
    validate_stamped_checkout_payment_admission,
};

use crate::entities::{checkout_operation, checkout_reconciliation_action};

pub const DEFAULT_CHECKOUT_LEASE_SECONDS: i64 = 60;
pub const MAX_CHECKOUT_LEASE_SECONDS: i64 = 900;
pub const MAX_CHECKOUT_OPERATION_LIST_LIMIT: u64 = 200;

/// Upper bound on compensation claims for one operation before the journal
/// parks it for an operator instead of letting the sweep retry forever.
///
/// The counter is the row's `attempt_count`, which every claim increments
/// (`claim_execution`, `claim_compensation`). Eight attempts cover a provider
/// outage or a scripted retry, and the park makes the stuck cart visible in the
/// admin list and in `rustok_checkout_reconciliation_parked_total`.
pub const MAX_CHECKOUT_COMPENSATION_ATTEMPTS: i32 = 8;

/// Error code written by the compensation pipeline when the operation reached a
/// stage whose funds cannot be rolled back automatically. The journal parks the
/// operation in [`CheckoutOperationStatus::ReconciliationRequired`] the moment
/// this code is written, so the parking decision is owned by typed Rust code.
pub const CHECKOUT_COMPENSATION_MANUAL_RECONCILIATION_CODE: &str =
    "checkout.compensation_manual_reconciliation";

/// Error code recorded when an operator sends a parked operation back to the
/// compensation queue.
pub const CHECKOUT_RECONCILIATION_RETRY_REQUESTED_CODE: &str =
    "checkout.reconciliation_retry_requested";

/// Error code recorded when an operator closes a parked operation.
pub const CHECKOUT_RECONCILIATION_RESOLVED_CODE: &str = "checkout.reconciliation_resolved";

/// Error code recorded when the compensation sweep gives up on an operation
/// whose [`MAX_CHECKOUT_COMPENSATION_ATTEMPTS`] are exhausted. Like the manual
/// reconciliation code, it parks the operation so the cart is no longer retried
/// in the dark.
pub const CHECKOUT_COMPENSATION_ATTEMPTS_EXHAUSTED_CODE: &str =
    "checkout.compensation_attempts_exhausted";

/// Only an explicitly reopened operation gets an extra claim past the cap.
pub(super) fn compensation_attempts_exhausted(operation: &checkout_operation::Model) -> bool {
    operation.attempt_count == i32::MAX
        || (operation.attempt_count >= MAX_CHECKOUT_COMPENSATION_ATTEMPTS
            && !(operation.status == CheckoutOperationStatus::CompensationRequired.as_str()
                && operation.last_error_code.as_deref()
                    == Some(CHECKOUT_RECONCILIATION_RETRY_REQUESTED_CODE)))
}

fn pending_operator_compensation_retry() -> Condition {
    Condition::all()
        .add(
            checkout_operation::Column::Status
                .eq(CheckoutOperationStatus::CompensationRequired.as_str()),
        )
        .add(checkout_operation::Column::LastErrorCode.is_not_null())
        .add(
            checkout_operation::Column::LastErrorCode
                .eq(CHECKOUT_RECONCILIATION_RETRY_REQUESTED_CODE),
        )
}

// The bounded park labels (`PARK_REASON_*`) are imported from
// `rustok-events`: the metric label and the published `checkout.operation.parked`
// payload share one vocabulary, so a new reason cannot reach one without the other.

/// Status of a checkout operation journal row.
///
/// The state machine below is the single source of truth for legal status
/// transitions. It lives in typed Rust code (see `CheckedTransition`), not in
/// PL/pgSQL functions or SQLite triggers, because the repository contract
/// (`AGENTS.md`: "Multi-row domain rules, state transition validations,
/// workflow guards ... MUST be owned and validated by typed Rust domain
/// entities and services inside a transaction boundary") forbids business rules
/// inside constraint triggers. The database keeps only column-level `CHECK`
/// constraints and the `ux_checkout_operations_active_cart` uniqueness index.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum CheckoutOperationStatus {
    Pending,
    Executing,
    RetryableError,
    CompensationRequired,
    Compensating,
    /// Terminal parking state for manual compensation reconciliation or an unverifiable
    /// owner-command handoff. A false retry hint is not proof of a side-effect-free failure:
    /// the existing identity must be reconciled before the cart can start a new checkout.
    ReconciliationRequired,
    Completed,
    Compensated,
    Failed,
}

impl CheckoutOperationStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Executing => "executing",
            Self::RetryableError => "retryable_error",
            Self::CompensationRequired => "compensation_required",
            Self::Compensating => "compensating",
            Self::ReconciliationRequired => "reconciliation_required",
            Self::Completed => "completed",
            Self::Compensated => "compensated",
            Self::Failed => "failed",
        }
    }

    /// Statuses this one may move to. A write that changes the status of a
    /// journal row without listing the target here is a bug and is rejected by
    /// `CheckedTransition::new` before the row is touched.
    pub const fn allowed_transitions(self) -> &'static [Self] {
        match self {
            Self::Pending => &[Self::Executing],
            Self::Executing => &[
                Self::RetryableError,
                Self::CompensationRequired,
                Self::ReconciliationRequired,
                Self::Completed,
                Self::Failed,
            ],
            Self::RetryableError => &[Self::Executing],
            Self::CompensationRequired => &[Self::Compensating, Self::ReconciliationRequired],
            Self::Compensating => &[
                Self::CompensationRequired,
                Self::ReconciliationRequired,
                Self::Compensated,
                Self::Failed,
            ],
            // Operators may close a parked operation, or send it back to the
            // compensation queue after the blocking condition was removed.
            Self::ReconciliationRequired => {
                &[Self::Compensated, Self::Failed, Self::CompensationRequired]
            }
            Self::Completed | Self::Compensated | Self::Failed => &[],
        }
    }

    pub fn can_transition_to(self, next: Self) -> bool {
        self.allowed_transitions().contains(&next)
    }

    /// Statuses that must carry `completed_at` (mirrors the
    /// `ck_checkout_operations_completion` column-level constraint).
    pub const fn requires_completed_at(self) -> bool {
        matches!(
            self,
            Self::ReconciliationRequired | Self::Completed | Self::Compensated | Self::Failed
        )
    }

    /// Parked operations block the cart's active-checkout slot and wait for an
    /// operator decision instead of automation.
    pub const fn is_parked(self) -> bool {
        matches!(self, Self::ReconciliationRequired)
    }
}

/// Derive the shared admission level from the Commerce-owned status machine.
const fn checkout_execution_admission_for_status(
    status: CheckoutOperationStatus,
) -> ProviderExecutionAdmission {
    match status {
        CheckoutOperationStatus::Pending
        | CheckoutOperationStatus::Executing
        | CheckoutOperationStatus::RetryableError => ProviderExecutionAdmission::Open,
        CheckoutOperationStatus::CompensationRequired
        | CheckoutOperationStatus::Compensating
        | CheckoutOperationStatus::ReconciliationRequired => ProviderExecutionAdmission::Settling,
        CheckoutOperationStatus::Completed
        | CheckoutOperationStatus::Compensated
        | CheckoutOperationStatus::Failed => ProviderExecutionAdmission::Closed,
    }
}

/// Operator-selected outcome for closing an operation parked in
/// `reconciliation_required`.
///
/// The parked state means automation gave up: the checkout failed after funds may
/// have been captured and the compensation path refuses to continue. The operator
/// reconciles the money out of band (refund issued, or the charge written off) and
/// closes the journal row with one of these outcomes, which also releases the
/// cart's active-checkout slot (`ux_checkout_operations_active_cart`).
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CheckoutReconciliationOutcome {
    /// Funds were returned to the customer; the checkout closes as compensated.
    Compensated,
    /// The checkout is written off without returning funds.
    Failed,
}

impl CheckoutReconciliationOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Compensated => "compensated",
            Self::Failed => "failed",
        }
    }
}

/// The operator decision that closes a parked operation.
///
/// It is passed into [`CheckoutOperationJournal::resolve_reconciliation_required`]
/// and [`CheckoutOperationJournal::request_compensation_retry`] so the transition
/// and the append-only `checkout_reconciliation_actions` row are written by one
/// transaction: an operation can never leave `reconciliation_required` without
/// the row that says who decided what on which evidence, and a row can never
/// describe a decision for an operation that is still parked. A crash between
/// the two writes is therefore impossible, and a retry of the same operator
/// request finds the operation exactly as the failed attempt left it.
///
/// Every column is bounded by the owning service before it gets here (action
/// name, idempotency key, reason, evidence reference); the journal only adds the
/// fields that come from the row it is closing (`tenant_id`, operation id,
/// `cart_id`, resulting status) and from the payment owner's refund response.
#[derive(Clone, Debug)]
pub struct CheckoutReconciliationDecision {
    /// Operator action from the bounded registry vocabulary
    /// (`CheckoutReconciliationAction::as_str`).
    pub action: String,
    /// Operator who took the decision; also the actor of the event.
    pub operator_id: Uuid,
    /// Operator-supplied idempotency key of the request.
    pub idempotency_key: String,
    /// Fingerprint of the whole request, so a replayed key with a different
    /// payload is a conflict instead of a second decision.
    pub request_hash: String,
    /// The operator's own justification, recorded verbatim.
    pub reason: String,
    /// Evidence of an out-of-band reconciliation, when the action had one.
    pub evidence_ref: Option<String>,
    /// Second approver, for decisions that require one.
    pub approver_id: Option<Uuid>,
    /// Refunded amount for the money actions.
    pub amount: Option<Decimal>,
    /// Currency of `amount`.
    pub currency_code: Option<String>,
    /// Refund created through the payment owner, when the action issued one.
    pub refund_id: Option<Uuid>,
    /// Status the payment owner reported for the refund or the cancelled
    /// collection.
    pub refund_status: Option<String>,
}

/// Result of a reconciliation command: the closed operation and the decision row
/// the same transaction appended for it.
#[derive(Clone, Debug)]
pub struct ReconciliationResolution {
    /// The operation as it was committed by the command.
    pub operation: checkout_operation::Model,
    /// The append-only decision row written by the same transaction.
    pub decision: checkout_reconciliation_action::Model,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum CheckoutOperationStage {
    Created,
    CartLocked,
    OrderCreated,
    InventoryReserved,
    PaymentReady,
    PaymentAuthorized,
    PaymentCaptured,
    FulfillmentCreated,
    CartCompleted,
    Completed,
}

impl CheckoutOperationStage {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::CartLocked => "cart_locked",
            Self::OrderCreated => "order_created",
            Self::InventoryReserved => "inventory_reserved",
            Self::PaymentReady => "payment_ready",
            Self::PaymentAuthorized => "payment_authorized",
            Self::PaymentCaptured => "payment_captured",
            Self::FulfillmentCreated => "fulfillment_created",
            Self::CartCompleted => "cart_completed",
            Self::Completed => "completed",
        }
    }
}

#[derive(Debug, Error)]
pub enum CheckoutOperationError {
    #[error("validation failed: {0}")]
    Validation(String),
    #[error("checkout operation {0} not found")]
    NotFound(Uuid),
    #[error("checkout operation conflict: {0}")]
    Conflict(String),
    #[error("the Cart owner did not confirm the checkout cart")]
    CartOwnerRead { retryable: bool },
    #[error("the Order owner did not confirm the checkout identity")]
    OrderOwnerRead { retryable: bool },
    #[error("the Payment owner did not confirm the checkout admission fence")]
    PaymentAdmissionFence { retryable: bool },
    #[error(transparent)]
    Database(#[from] sea_orm::DbErr),
    /// The transition and the event that describes it are one unit of work: when
    /// the outbox write fails the status write is rolled back and the caller sees
    /// why. A published state that has no event, and an event for a state that
    /// was rolled back, are both impossible.
    #[error("checkout operation event publication failed: {0}")]
    Event(#[from] rustok_core::Error),
}

pub type CheckoutOperationResult<T> = Result<T, CheckoutOperationError>;

#[derive(Clone, Debug)]
pub struct BeginCheckoutOperation {
    pub tenant_id: Uuid,
    pub cart_id: Uuid,
    pub idempotency_key: String,
    pub request_hash: String,
    pub snapshot_hash: Option<String>,
}

#[derive(Clone, Debug)]
pub struct CheckoutOperationCheckpoint {
    pub tenant_id: Uuid,
    pub operation_id: Uuid,
    pub lease_owner: String,
    pub expected_stage: CheckoutOperationStage,
    pub next_stage: CheckoutOperationStage,
    pub snapshot_hash: Option<String>,
    pub order_id: Option<Uuid>,
    pub payment_collection_id: Option<Uuid>,
    pub lease_seconds: i64,
}

pub type CheckoutPaymentAdmissionFence =
    Arc<dyn CheckoutPaymentAdmissionFencePort<DatabaseTransaction>>;

/// Journal of checkout operations.
///
/// The journal owns the checkout state machine in typed Rust code:
/// [`CheckoutOperationStatus::allowed_transitions`] is enforced by
/// `CheckedTransition` on every status write, the parking decision lives in
/// `compensation_next_status`, the lease/completion shape follows from those
/// writers, identity columns are never part of an update, and the
/// tenant checks run before a new binding is written. The
/// database keeps the column-level `CHECK` constraints and the
/// `ux_checkout_operations_active_cart` uniqueness index only.
///
/// The journal is also the single publisher of the checkout operation money-path
/// events ([`CheckoutOperationEvent`]): the transition that parks or releases an
/// operation is written together with its event in one transaction, so a
/// consumer can never observe a parked operation without a `parked` event.
#[derive(Clone)]
pub struct CheckoutOperationJournal {
    db: DatabaseConnection,
    event_bus: TransactionalEventBus,
    cart_identity_reads: Option<Arc<dyn CartCheckoutIdentityReadPort>>,
    order_identity_reads: Option<Arc<dyn CheckoutOrderIdentityPort>>,
    payment_admission_fence: Option<CheckoutPaymentAdmissionFence>,
}

struct LeaseErrorTransition {
    lease_owner: String,
    expected_status: CheckoutOperationStatus,
    next_status: CheckoutOperationStatus,
    error_code: String,
    error_message: String,
}

struct TerminalTransition {
    lease_owner: String,
    expected_status: CheckoutOperationStatus,
    next_status: CheckoutOperationStatus,
    next_stage: Option<CheckoutOperationStage>,
    error_code: Option<String>,
    error_message: Option<String>,
}

/// Validated status transition. Every journal write that changes
/// `checkout_operations.status` builds one of these first, so the state machine
/// in [`CheckoutOperationStatus::allowed_transitions`] is enforced by the
/// service inside the transaction.
struct CheckedTransition {
    expected: CheckoutOperationStatus,
    next: CheckoutOperationStatus,
}

impl CheckedTransition {
    fn new(
        expected: CheckoutOperationStatus,
        next: CheckoutOperationStatus,
    ) -> CheckoutOperationResult<Self> {
        if !expected.can_transition_to(next) {
            return Err(CheckoutOperationError::Conflict(format!(
                "checkout operation cannot move from `{}` to `{}`; allowed targets: {}",
                expected.as_str(),
                next.as_str(),
                allowed_transition_targets(expected)
            )));
        }
        Ok(Self { expected, next })
    }
}

/// Admission columns of one status write.
///
/// `previous` is derived from the CAS-expected status: the conditional update
/// only lands while the row still carries that status, so the journal knows the
/// level it moves away from without a second read. The epoch moves exactly when
/// the level changes, so a write that stays inside one level keeps the
/// generation that in-flight provider operations were admitted under.
#[derive(Clone, Copy)]
struct AdmissionWrite {
    previous: ProviderExecutionAdmission,
    next: ProviderExecutionAdmission,
}

impl AdmissionWrite {
    fn between(expected: CheckoutOperationStatus, next: CheckoutOperationStatus) -> Self {
        Self {
            previous: checkout_execution_admission_for_status(expected),
            next: checkout_execution_admission_for_status(next),
        }
    }

    /// A write that re-asserts one level without moving the generation: the
    /// lease/claim writers keep the operation inside the level it already had.
    fn unchanged(level: ProviderExecutionAdmission) -> Self {
        Self {
            previous: level,
            next: level,
        }
    }

    fn changes_the_level(self) -> bool {
        self.previous != self.next
    }

    fn epoch_delta(self) -> i64 {
        if self.changes_the_level() { 1 } else { 0 }
    }
}

/// Status written by the compensation journal for a failed compensation step.
///
/// `ManualReconciliation` failures mean the funds cannot be rolled back by the
/// pipeline (captured money, or a payment/order owner that refuses the
/// compensation). Those park the operation so an operator sees it in the
/// reconciliation queue, instead of leaving it to be swept forever.
fn compensation_next_status(error_code: &str) -> CheckoutOperationStatus {
    if error_code == CHECKOUT_COMPENSATION_MANUAL_RECONCILIATION_CODE {
        CheckoutOperationStatus::ReconciliationRequired
    } else {
        CheckoutOperationStatus::CompensationRequired
    }
}

fn allowed_transition_targets(status: CheckoutOperationStatus) -> String {
    let targets: Vec<&'static str> = status
        .allowed_transitions()
        .iter()
        .map(|status| status.as_str())
        .collect();
    if targets.is_empty() {
        "none (terminal status)".to_string()
    } else {
        targets.join(", ")
    }
}

/// Lists checkout operations for the admin reconciliation surfaces, newest
/// update first, optionally filtered by exact status.
pub(crate) async fn list_checkout_operations_by_status(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    status: Option<&str>,
    limit: u64,
) -> CheckoutOperationResult<Vec<checkout_operation::Model>> {
    if tenant_id.is_nil() {
        return Err(CheckoutOperationError::Validation(
            "checkout operation listing requires a non-nil tenant identifier".to_string(),
        ));
    }
    if let Some(status) = status
        && !is_known_status(status)
    {
        return Err(CheckoutOperationError::Validation(format!(
            "unknown checkout operation status `{status}`"
        )));
    }
    let limit = limit.clamp(1, MAX_CHECKOUT_OPERATION_LIST_LIMIT);
    let mut query = checkout_operation::Entity::find()
        .filter(checkout_operation::Column::TenantId.eq(tenant_id));
    if let Some(status) = status {
        query = query.filter(checkout_operation::Column::Status.eq(status));
    }
    query
        .order_by_desc(checkout_operation::Column::UpdatedAt)
        .order_by_desc(checkout_operation::Column::Id)
        .limit(limit)
        .all(db)
        .await
        .map_err(Into::into)
}

impl CheckoutOperationJournal {
    pub fn new(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        Self {
            cart_identity_reads: None,
            order_identity_reads: None,
            payment_admission_fence: None,
            db,
            event_bus,
        }
    }

    pub fn with_payment_admission_fence(
        mut self,
        fence: Option<CheckoutPaymentAdmissionFence>,
    ) -> Self {
        self.payment_admission_fence = fence;
        self
    }

    pub(crate) fn require_payment_admission_fence(&self) -> CheckoutOperationResult<()> {
        self.payment_admission_fence
            .as_ref()
            .map(|_| ())
            .ok_or(CheckoutOperationError::PaymentAdmissionFence { retryable: true })
    }

    pub fn with_cart_identity_read_port(
        mut self,
        port: Arc<dyn CartCheckoutIdentityReadPort>,
    ) -> Self {
        self.cart_identity_reads = Some(port);
        self
    }

    pub fn with_order_identity_read_port(
        mut self,
        port: Arc<dyn CheckoutOrderIdentityPort>,
    ) -> Self {
        self.order_identity_reads = Some(port);
        self
    }

    /// Confirm the exact first Order binding with the selected owner.
    /// Reasserting a saved binding does not need a new owner lookup; the
    /// eventual journal update still fences the immutable column via CAS.
    pub(crate) async fn verify_order_binding(
        &self,
        operation: &checkout_operation::Model,
        order_id: Uuid,
    ) -> CheckoutOperationResult<()> {
        if let Some(bound) = operation.order_id {
            return if bound == order_id {
                Ok(())
            } else {
                Err(CheckoutOperationError::Conflict(
                    "checkout operation is already bound to another Order".into(),
                ))
            };
        }
        let port = self
            .order_identity_reads
            .as_deref()
            .ok_or(CheckoutOperationError::OrderOwnerRead { retryable: true })?;
        let snapshot_hash = operation
            .snapshot_hash
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| {
                CheckoutOperationError::Conflict(
                    "checkout operation has no immutable snapshot".into(),
                )
            })?;
        let context = PortContext::new(
            operation.tenant_id.to_string(),
            PortActor::service("rustok-commerce.checkout-journal"),
            PLATFORM_FALLBACK_LOCALE,
            format!("checkout-journal:{}:order-binding", operation.id),
        )
        .with_causation_id(operation.id.to_string())
        .with_deadline(std::time::Duration::from_secs(3));
        match port
            .read_by_operation(
                context,
                ReadCheckoutOrderIdentityByOperationRequest {
                    checkout_operation_id: operation.id,
                },
            )
            .await
        {
            Ok(Some(identity))
                if identity.tenant_id == operation.tenant_id
                    && identity.checkout_operation_id == operation.id
                    && identity.source_cart_id == Some(operation.cart_id)
                    && identity.order_id == order_id
                    && identity.snapshot_hash.as_deref() == Some(snapshot_hash)
                    && identity
                        .request_hash
                        .as_deref()
                        .is_some_and(|value| !value.trim().is_empty()) =>
            {
                Ok(())
            }
            Ok(_) => Err(CheckoutOperationError::OrderOwnerRead { retryable: false }),
            Err(error) => {
                tracing::warn!(owner = "rustok_order", operation = "read_checkout_order_identity",
                    boundary = "commerce_checkout_journal", error_kind = ?error.kind,
                    retryable = error.retryable, "Order owner did not confirm the checkout identity");
                Err(CheckoutOperationError::OrderOwnerRead {
                    retryable: error.retryable,
                })
            }
        }
    }

    async fn ensure_cart_tenant(
        &self,
        tenant_id: Uuid,
        cart_id: Uuid,
    ) -> CheckoutOperationResult<()> {
        let context = PortContext::new(
            tenant_id.to_string(),
            PortActor::service("rustok-commerce.checkout-journal"),
            PLATFORM_FALLBACK_LOCALE,
            format!("checkout-journal:begin:{cart_id}"),
        )
        .with_claim(CART_CHECKOUT_IDENTITY_READ_CLAIM)
        .with_deadline(std::time::Duration::from_secs(2));
        let port = self
            .cart_identity_reads
            .as_deref()
            .ok_or(CheckoutOperationError::CartOwnerRead { retryable: true })?;
        let result = tokio::time::timeout(
            std::time::Duration::from_millis(context.deadline_ms.unwrap_or_default()),
            port.read_cart_checkout_identity(context, ReadCartCheckoutIdentityRequest { cart_id }),
        )
        .await
        .map_err(|_| {
            rustok_api::PortError::timeout(
                "cart.checkout_identity_timeout",
                "Cart identity read deadline exceeded",
            )
        })
        .and_then(|result| result);
        match result {
            Ok(cart) if cart.tenant_id == tenant_id && cart.cart_id == cart_id => Ok(()),
            Ok(_) => Err(CheckoutOperationError::CartOwnerRead { retryable: false }),
            Err(error) if error.kind == PortErrorKind::NotFound => {
                Err(CheckoutOperationError::Validation(format!(
                    "checkout operation cannot bind cart {cart_id}: it does not belong to tenant {tenant_id}"
                )))
            }
            Err(error) => {
                tracing::warn!(
                    owner = "rustok_cart",
                    operation = "read_cart_checkout_identity",
                    boundary = "commerce_checkout_journal",
                    error_kind = ?error.kind,
                    retryable = error.retryable,
                    "Cart owner did not confirm the checkout cart"
                );
                Err(CheckoutOperationError::CartOwnerRead {
                    retryable: error.retryable,
                })
            }
        }
    }

    pub async fn begin(
        &self,
        input: BeginCheckoutOperation,
    ) -> CheckoutOperationResult<checkout_operation::Model> {
        let input = normalize_begin_input(input)?;
        tracing::debug!(
            tenant_id = %input.tenant_id,
            cart_id = %input.cart_id,
            idempotency_key = %input.idempotency_key,
            "begin checkout operation"
        );
        if let Some(existing) = self
            .find_by_key(
                input.tenant_id,
                input.cart_id,
                input.idempotency_key.as_str(),
            )
            .await?
        {
            ensure_same_request(&existing, &input)?;
            return Ok(existing);
        }
        if let Some(active) = self
            .find_active_by_cart(input.tenant_id, input.cart_id)
            .await?
        {
            return Err(active_cart_conflict(input.cart_id, active.id));
        }

        self.ensure_cart_tenant(input.tenant_id, input.cart_id)
            .await?;

        let id = generate_id();
        let now = Utc::now();
        let admission_epoch = self
            .next_admission_epoch(&self.db, input.tenant_id, input.cart_id)
            .await?;
        let txn = self.db.begin().await?;
        let insert = checkout_operation::ActiveModel {
            id: Set(id),
            tenant_id: Set(input.tenant_id),
            cart_id: Set(input.cart_id),
            idempotency_key: Set(input.idempotency_key.clone()),
            request_hash: Set(input.request_hash.clone()),
            snapshot_hash: Set(input.snapshot_hash.clone()),
            status: Set(CheckoutOperationStatus::Pending.as_str().to_string()),
            execution_admission: Set(ProviderExecutionAdmission::Open.as_str().to_string()),
            admission_epoch: Set(admission_epoch),
            stage: Set(CheckoutOperationStage::Created.as_str().to_string()),
            order_id: Set(None),
            payment_collection_id: Set(None),
            attempt_count: Set(0),
            lease_owner: Set(None),
            lease_expires_at: Set(None),
            last_error_code: Set(None),
            last_error_message: Set(None),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
            completed_at: Set(None),
            inventory_cancelled_at: Set(None),
        }
        .insert(&txn)
        .await;

        match insert {
            Ok(model) => {
                // The record of the fresh generation, its event and the
                // invalidation of the previous generation are one unit of work,
                // so no consumer can see the new checkout attempt while an
                // operation of the old one is still claimable.
                self.publish_admission_changed(&txn, &model, None).await?;
                txn.commit().await?;
                Ok(model)
            }
            Err(insert_error) => {
                txn.rollback().await?;
                if let Some(existing) = self
                    .find_by_key(
                        input.tenant_id,
                        input.cart_id,
                        input.idempotency_key.as_str(),
                    )
                    .await?
                {
                    ensure_same_request(&existing, &input)?;
                    return Ok(existing);
                }
                if let Some(active) = self
                    .find_active_by_cart(input.tenant_id, input.cart_id)
                    .await?
                {
                    return Err(active_cart_conflict(input.cart_id, active.id));
                }
                Err(insert_error.into())
            }
        }
    }

    pub async fn get(
        &self,
        tenant_id: Uuid,
        id: Uuid,
    ) -> CheckoutOperationResult<checkout_operation::Model> {
        self.get_in(&self.db, tenant_id, id).await
    }

    /// Reads the row through an explicit connection, so a writer that owns a
    /// transaction reads back exactly the state it wrote in that transaction.
    async fn get_in<C>(
        &self,
        db: &C,
        tenant_id: Uuid,
        id: Uuid,
    ) -> CheckoutOperationResult<checkout_operation::Model>
    where
        C: ConnectionTrait,
    {
        checkout_operation::Entity::find_by_id(id)
            .filter(checkout_operation::Column::TenantId.eq(tenant_id))
            .one(db)
            .await?
            .ok_or(CheckoutOperationError::NotFound(id))
    }

    /// Publishes `checkout.operation.parked` in the writer's transaction.
    ///
    /// The park decision is made by the state machine, not by a human, so the
    /// envelope carries no actor; the operation row records who held the lease
    /// and why the compensation stopped.
    async fn publish_parked(
        &self,
        txn: &DatabaseTransaction,
        operation: &checkout_operation::Model,
        reason: &'static str,
    ) -> CheckoutOperationResult<()> {
        self.event_bus
            .publish_contract_in_tx(
                txn,
                operation.tenant_id,
                None,
                CheckoutOperationEvent::Parked {
                    operation_id: operation.id,
                    cart_id: operation.cart_id,
                    reason: reason.to_string(),
                },
            )
            .await?;
        Ok(())
    }

    /// Publishes `checkout.operation.reconciled` in the writer's transaction.
    async fn publish_reconciled(
        &self,
        txn: &DatabaseTransaction,
        operation: &checkout_operation::Model,
        outcome: &'static str,
        operator_id: Uuid,
    ) -> CheckoutOperationResult<()> {
        self.event_bus
            .publish_contract_in_tx(
                txn,
                operation.tenant_id,
                Some(operator_id),
                CheckoutOperationEvent::Reconciled {
                    operation_id: operation.id,
                    cart_id: operation.cart_id,
                    outcome: outcome.to_string(),
                    operator_id,
                },
            )
            .await?;
        Ok(())
    }

    /// Publishes `checkout.operation.admission_changed` in the writer's transaction.
    ///
    /// The level, its generation, the event and the invalidation of the provider
    /// operations the previous generation admitted are one unit of work. The
    /// payment claim gate fences on the generation stored on the provider
    /// operation (`payment_provider_operations.admission_epoch`), so this write
    /// stamps the cart's non-terminal operations with the new generation before
    /// the new level becomes visible: a claim that was decided under the
    /// previous generation fails its own conditional write instead of racing the
    /// park, and a claim that already committed is ordered before it.
    async fn publish_admission_changed(
        &self,
        txn: &DatabaseTransaction,
        operation: &checkout_operation::Model,
        previous_admission: Option<ProviderExecutionAdmission>,
    ) -> CheckoutOperationResult<()> {
        let admission = ProviderExecutionAdmission::parse(operation.execution_admission.as_str())
            .ok_or_else(|| {
            CheckoutOperationError::Validation(format!(
                "checkout operation {} carries unknown admission level `{}`",
                operation.id, operation.execution_admission
            ))
        })?;
        self.invalidate_provider_execution_admitted_by(txn, operation)
            .await?;
        self.event_bus
            .publish_contract_in_tx(
                txn,
                operation.tenant_id,
                None,
                CheckoutOperationEvent::AdmissionChanged {
                    operation_id: operation.id,
                    cart_id: operation.cart_id,
                    previous_admission: previous_admission.map(|level| level.as_str().to_string()),
                    admission: admission.as_str().to_string(),
                    admission_epoch: operation.admission_epoch,
                    status: operation.status.clone(),
                },
            )
            .await?;
        Ok(())
    }

    /// Stamps the new generation on the provider operations that were admitted
    /// under the previous one, inside the writer's transaction.
    ///
    /// The scope is the cart, not `operation.payment_collection_id`: the binding
    /// column is a convenience the payment stage writes once it reaches
    /// `payment_authorized`, so a park that lands between the payment collection
    /// being created and that write would have nothing to stamp if this fence read
    /// the binding. `ux_checkout_operations_active_cart` allows one live operation
    /// per cart and every provider operation of this checkout belongs to a
    /// collection of that cart, so this scope stamps every claim the park must
    /// invalidate — and it also fences the previous generation's claims at
    /// `begin`, when the new row has no binding yet.
    ///
    /// A failure fails the whole admission transition: the journal must never
    /// publish a level that in-flight claims can still execute through.
    async fn invalidate_provider_execution_admitted_by(
        &self,
        txn: &DatabaseTransaction,
        operation: &checkout_operation::Model,
    ) -> CheckoutOperationResult<()> {
        let fence = self
            .payment_admission_fence
            .as_deref()
            .ok_or(CheckoutOperationError::PaymentAdmissionFence { retryable: true })?;
        let context = PortContext::new(
            operation.tenant_id.to_string(),
            PortActor::service("rustok-commerce.checkout-journal"),
            PLATFORM_FALLBACK_LOCALE,
            format!(
                "checkout:{}:admission-fence:{}",
                operation.id, operation.admission_epoch
            ),
        )
        .with_causation_id(operation.id.to_string())
        .with_idempotency_key(format!(
            "checkout:{}:admission-fence:{}",
            operation.id, operation.admission_epoch
        ))
        .with_deadline(std::time::Duration::from_secs(3));
        let request = StampCheckoutPaymentAdmissionRequest {
            checkout_operation_id: operation.id,
            cart_id: operation.cart_id,
            admission_epoch: operation.admission_epoch,
        };
        let result = fence.stamp_admission(txn, context, request).await.map_err(|error| {
            tracing::warn!(owner = "rustok_payment", operation = "stamp_checkout_admission", error_kind = ?error.kind, retryable = error.retryable, "Payment admission fence failed; checkout transition will roll back");
            CheckoutOperationError::PaymentAdmissionFence { retryable: error.retryable }
        })?;
        validate_stamped_checkout_payment_admission(operation.tenant_id, &request, &result)
            .map_err(|_| CheckoutOperationError::PaymentAdmissionFence { retryable: false })?;
        let stamped = result.stamped_provider_operations;
        if stamped > 0 {
            tracing::info!(
                operation_id = %operation.id,
                tenant_id_length = operation.tenant_id.to_string().chars().count(),
                admission = operation.execution_admission.as_str(),
                admission_epoch = operation.admission_epoch,
                stamped_provider_operations = stamped,
                "checkout admission transition invalidated in-flight provider claims"
            );
        }
        Ok(())
    }

    /// Next admission generation for a cart.
    ///
    /// Every journal row starts a new generation, so a provider operation created
    /// under an earlier checkout attempt can never be claimed against a later one
    /// even when the payment collection is reused for the new attempt. Two
    /// concurrent `begin` calls for one cart cannot both insert: the partial
    /// unique index `ux_checkout_operations_active_cart` admits a single active
    /// row, so the read-then-insert cannot publish two live generations.
    async fn next_admission_epoch<C>(
        &self,
        db: &C,
        tenant_id: Uuid,
        cart_id: Uuid,
    ) -> CheckoutOperationResult<i64>
    where
        C: ConnectionTrait,
    {
        let latest = checkout_operation::Entity::find()
            .filter(checkout_operation::Column::TenantId.eq(tenant_id))
            .filter(checkout_operation::Column::CartId.eq(cart_id))
            .order_by_desc(checkout_operation::Column::AdmissionEpoch)
            .one(db)
            .await?;
        Ok(latest.map(|row| row.admission_epoch).unwrap_or(0) + 1)
    }

    pub async fn find_by_key(
        &self,
        tenant_id: Uuid,
        cart_id: Uuid,
        idempotency_key: &str,
    ) -> CheckoutOperationResult<Option<checkout_operation::Model>> {
        checkout_operation::Entity::find()
            .filter(checkout_operation::Column::TenantId.eq(tenant_id))
            .filter(checkout_operation::Column::CartId.eq(cart_id))
            .filter(checkout_operation::Column::IdempotencyKey.eq(idempotency_key))
            .one(&self.db)
            .await
            .map_err(Into::into)
    }

    pub async fn find_latest_by_cart(
        &self,
        tenant_id: Uuid,
        cart_id: Uuid,
    ) -> CheckoutOperationResult<Option<checkout_operation::Model>> {
        checkout_operation::Entity::find()
            .filter(checkout_operation::Column::TenantId.eq(tenant_id))
            .filter(checkout_operation::Column::CartId.eq(cart_id))
            .order_by_desc(checkout_operation::Column::CreatedAt)
            .one(&self.db)
            .await
            .map_err(Into::into)
    }

    pub async fn find_active_by_cart(
        &self,
        tenant_id: Uuid,
        cart_id: Uuid,
    ) -> CheckoutOperationResult<Option<checkout_operation::Model>> {
        checkout_operation::Entity::find()
            .filter(checkout_operation::Column::TenantId.eq(tenant_id))
            .filter(checkout_operation::Column::CartId.eq(cart_id))
            .filter(checkout_operation::Column::Status.is_in(active_statuses()))
            .order_by_desc(checkout_operation::Column::CreatedAt)
            .one(&self.db)
            .await
            .map_err(Into::into)
    }

    pub async fn claim_execution(
        &self,
        tenant_id: Uuid,
        id: Uuid,
        lease_owner: impl Into<String>,
        lease_seconds: i64,
    ) -> CheckoutOperationResult<Option<checkout_operation::Model>> {
        let lease_owner = normalize_lease_owner(lease_owner.into())?;
        let lease_seconds = normalize_lease_seconds(lease_seconds)?;
        let admission = AdmissionWrite::unchanged(ProviderExecutionAdmission::Open);
        let now = Utc::now().fixed_offset();
        let lease_expires_at = now + Duration::seconds(lease_seconds);
        let claimable = Condition::any()
            .add(checkout_operation::Column::Status.is_in([
                CheckoutOperationStatus::Pending.as_str(),
                CheckoutOperationStatus::RetryableError.as_str(),
            ]))
            .add(
                Condition::all()
                    .add(
                        checkout_operation::Column::Status
                            .eq(CheckoutOperationStatus::Executing.as_str()),
                    )
                    .add(checkout_operation::Column::LeaseExpiresAt.lte(now)),
            );

        let update = checkout_operation::Entity::update_many()
            .col_expr(
                checkout_operation::Column::Status,
                Expr::value(CheckoutOperationStatus::Executing.as_str()),
            )
            .col_expr(
                checkout_operation::Column::ExecutionAdmission,
                Expr::value(admission.next.as_str()),
            )
            .col_expr(
                checkout_operation::Column::AdmissionEpoch,
                sea_orm::sea_query::ExprTrait::add(
                    Expr::col(checkout_operation::Column::AdmissionEpoch),
                    admission.epoch_delta(),
                ),
            )
            .col_expr(
                checkout_operation::Column::LeaseOwner,
                Expr::value(Some(lease_owner)),
            )
            .col_expr(
                checkout_operation::Column::LeaseExpiresAt,
                Expr::value(Some(lease_expires_at)),
            )
            .col_expr(
                checkout_operation::Column::AttemptCount,
                sea_orm::sea_query::ExprTrait::add(
                    Expr::col(checkout_operation::Column::AttemptCount),
                    1,
                ),
            )
            .col_expr(
                checkout_operation::Column::LastErrorCode,
                Expr::value(Option::<String>::None),
            )
            .col_expr(
                checkout_operation::Column::LastErrorMessage,
                Expr::value(Option::<String>::None),
            )
            .col_expr(
                checkout_operation::Column::UpdatedAt,
                Expr::current_timestamp(),
            )
            .filter(checkout_operation::Column::TenantId.eq(tenant_id))
            .filter(checkout_operation::Column::Id.eq(id))
            .filter(claimable)
            .exec(&self.db)
            .await?;

        if update.rows_affected == 0 {
            return Ok(None);
        }
        self.get(tenant_id, id).await.map(Some)
    }

    pub async fn renew_lease(
        &self,
        tenant_id: Uuid,
        id: Uuid,
        lease_owner: impl Into<String>,
        lease_seconds: i64,
    ) -> CheckoutOperationResult<checkout_operation::Model> {
        let lease_owner = normalize_lease_owner(lease_owner.into())?;
        let lease_seconds = normalize_lease_seconds(lease_seconds)?;
        let now = Utc::now().fixed_offset();
        let lease_expires_at = now + Duration::seconds(lease_seconds);

        let update = checkout_operation::Entity::update_many()
            .col_expr(
                checkout_operation::Column::LeaseExpiresAt,
                Expr::value(Some(lease_expires_at)),
            )
            .col_expr(
                checkout_operation::Column::UpdatedAt,
                Expr::current_timestamp(),
            )
            .filter(checkout_operation::Column::TenantId.eq(tenant_id))
            .filter(checkout_operation::Column::Id.eq(id))
            .filter(
                checkout_operation::Column::Status.eq(CheckoutOperationStatus::Executing.as_str()),
            )
            .filter(checkout_operation::Column::LeaseOwner.eq(lease_owner.clone()))
            .filter(checkout_operation::Column::LeaseExpiresAt.gt(now))
            .exec(&self.db)
            .await?;

        if update.rows_affected == 0 {
            return Err(CheckoutOperationError::Conflict(format!(
                "checkout operation {id} lease is no longer held by `{lease_owner}` or has expired"
            )));
        }
        self.get(tenant_id, id).await
    }

    pub async fn checkpoint(
        &self,
        input: CheckoutOperationCheckpoint,
    ) -> CheckoutOperationResult<checkout_operation::Model> {
        self.checkpoint_inner(input, None).await
    }

    /// First binding is owned by the canonical Payment authorization stage.
    /// Its selected public owner response is the proof; never rediscover the
    /// collection through native storage or accept a bare collection UUID.
    pub(super) async fn checkpoint_payment_authorized(
        &self,
        input: CheckoutOperationCheckpoint,
        identity: &CheckoutPaymentIdentity,
        authorized: &PaymentCollectionResponse,
    ) -> CheckoutOperationResult<checkout_operation::Model> {
        self.checkpoint_inner(input, Some((identity, authorized)))
            .await
    }

    async fn checkpoint_inner(
        &self,
        input: CheckoutOperationCheckpoint,
        payment_proof: Option<(&CheckoutPaymentIdentity, &PaymentCollectionResponse)>,
    ) -> CheckoutOperationResult<checkout_operation::Model> {
        if input.tenant_id.is_nil() {
            return Err(CheckoutOperationError::Validation(
                "tenant_id must not be nil UUID".to_string(),
            ));
        }
        if input.operation_id.is_nil() {
            return Err(CheckoutOperationError::Validation(
                "operation_id must not be nil UUID".to_string(),
            ));
        }
        if let Some(order_id) = input.order_id {
            if order_id.is_nil() {
                return Err(CheckoutOperationError::Validation(
                    "order_id must not be nil UUID".to_string(),
                ));
            }
        }
        if let Some(payment_collection_id) = input.payment_collection_id {
            if payment_collection_id.is_nil() {
                return Err(CheckoutOperationError::Validation(
                    "payment_collection_id must not be nil UUID".to_string(),
                ));
            }
        }
        if input.next_stage == CheckoutOperationStage::PaymentAuthorized
            && input.payment_collection_id.is_none()
        {
            return Err(CheckoutOperationError::Conflict(
                "payment_authorized checkpoint requires a Payment collection binding".into(),
            ));
        }
        let lease_owner = normalize_lease_owner(input.lease_owner)?;
        let lease_seconds = normalize_lease_seconds(input.lease_seconds)?;
        let changes_snapshot = input.snapshot_hash.is_some();
        let snapshot_hash = input.snapshot_hash.map(normalize_hash).transpose()?;
        tracing::debug!(
            tenant_id = %input.tenant_id,
            operation_id = %input.operation_id,
            expected_stage = input.expected_stage.as_str(),
            next_stage = input.next_stage.as_str(),
            lease_owner = %lease_owner,
            "checkpoint checkout operation"
        );
        let now = Utc::now().fixed_offset();
        let lease_expires_at = now + Duration::seconds(lease_seconds);

        let mut update = checkout_operation::Entity::update_many()
            .col_expr(
                checkout_operation::Column::Stage,
                Expr::value(input.next_stage.as_str()),
            )
            .col_expr(
                checkout_operation::Column::LeaseExpiresAt,
                Expr::value(Some(lease_expires_at)),
            )
            .col_expr(
                checkout_operation::Column::UpdatedAt,
                Expr::current_timestamp(),
            )
            .filter(checkout_operation::Column::TenantId.eq(input.tenant_id))
            .filter(checkout_operation::Column::Id.eq(input.operation_id))
            .filter(
                checkout_operation::Column::Status.eq(CheckoutOperationStatus::Executing.as_str()),
            )
            .filter(checkout_operation::Column::Stage.eq(input.expected_stage.as_str()))
            .filter(checkout_operation::Column::LeaseOwner.eq(lease_owner))
            .filter(checkout_operation::Column::LeaseExpiresAt.gt(now));

        if let Some(snapshot_hash) = snapshot_hash {
            update = update.col_expr(
                checkout_operation::Column::SnapshotHash,
                Expr::value(Some(snapshot_hash)),
            );
        }
        if let Some(order_id) = input.order_id {
            let current = self.get(input.tenant_id, input.operation_id).await?;
            if current.order_id.is_none()
                && (input.expected_stage != CheckoutOperationStage::InventoryReserved
                    || input.next_stage != CheckoutOperationStage::OrderCreated)
            {
                return Err(CheckoutOperationError::Conflict(
                    "checkout Order can only be first bound at Inventory adoption".into(),
                ));
            }
            self.verify_order_binding(&current, order_id).await?;
            let binding = checkout_operation::Column::OrderId;
            // A proven first bind may only fill an empty cell. A later
            // checkpoint may only reassert the already saved identity.
            update = if current.order_id.is_none() {
                update.filter(binding.is_null())
            } else {
                update.filter(binding.eq(order_id))
            };
            update = update.col_expr(binding, Expr::value(Some(order_id)));
        }
        if let Some(payment_collection_id) = input.payment_collection_id {
            let current = self.get(input.tenant_id, input.operation_id).await?;
            let binding = checkout_operation::Column::PaymentCollectionId;
            // The binding is write-once. Only the selected authorization
            // response may fill an empty cell; a later checkpoint can only
            // reassert the same saved ID, without another Payment lookup.
            update = match current.payment_collection_id {
                Some(bound) if bound == payment_collection_id => {
                    update.filter(binding.eq(payment_collection_id))
                }
                Some(_) => {
                    return Err(CheckoutOperationError::Conflict(
                        "checkout operation is already bound to payment collection; refusing rebind".into(),
                    ));
                }
                None => {
                    let (identity, authorized) = payment_proof.ok_or_else(|| {
                        CheckoutOperationError::Conflict(
                            "first Payment collection binding requires selected authorization proof".into(),
                        )
                    })?;
                    let invalid = || {
                        CheckoutOperationError::Conflict(
                            "Payment authorization proof does not match the checkout binding"
                                .into(),
                        )
                    };
                    if input.expected_stage != CheckoutOperationStage::PaymentReady
                        || input.next_stage != CheckoutOperationStage::PaymentAuthorized
                        || changes_snapshot
                        || current.stage != CheckoutOperationStage::PaymentReady.as_str()
                        || current.order_id != Some(identity.order_id)
                        || input.order_id != current.order_id
                        || current.id != identity.checkout_operation_id
                        || current.cart_id != identity.cart_id
                    {
                        return Err(invalid());
                    }
                    let plan = super::CheckoutOrderPlanJournal::new(self.db.clone())
                        .find_bound(
                            current.tenant_id,
                            current.id,
                            current.snapshot_hash.as_deref(),
                        )
                        .await
                        .map_err(|error| match error {
                            super::CheckoutOrderPlanError::Database(error) => {
                                CheckoutOperationError::Database(error)
                            }
                            _ => invalid(),
                        })?
                        .ok_or_else(invalid)?;
                    if plan.plan_hash != identity.order_plan_hash
                        || plan.payload.order_input.customer_id != identity.customer_id
                        || !plan
                            .payload
                            .order_input
                            .currency_code
                            .eq_ignore_ascii_case(&identity.currency_code)
                        || validate_checkout_payment_response(
                            current.tenant_id,
                            identity,
                            Some(payment_collection_id),
                            authorized,
                        )
                        .is_err()
                        || !authorized.status_kind().is_authorized_or_captured()
                        || authorized.authorized_amount != identity.amount
                    {
                        return Err(invalid());
                    }
                    update
                        .filter(binding.is_null())
                        .filter(checkout_operation::Column::OrderId.eq(identity.order_id))
                        .filter(checkout_operation::Column::SnapshotHash.eq(current.snapshot_hash))
                }
            };
            update = update.col_expr(binding, Expr::value(Some(payment_collection_id)));
        }

        let result = update.exec(&self.db).await?;
        if result.rows_affected == 0 {
            let current = self.get(input.tenant_id, input.operation_id).await?;
            if let (Some(bound), Some(requested)) = (current.order_id, input.order_id)
                && bound != requested
            {
                return Err(CheckoutOperationError::Conflict(
                    "checkout operation is already bound to another Order".into(),
                ));
            }
            match (current.payment_collection_id, input.payment_collection_id) {
                (Some(bound), Some(requested)) if bound != requested => {
                    return Err(CheckoutOperationError::Conflict(format!(
                        "checkout operation {} is already bound to payment collection {bound}; \
                         refusing to rebind it to {requested}",
                        input.operation_id
                    )));
                }
                _ => {}
            }
            return Err(self
                .cas_conflict(input.tenant_id, input.operation_id, "checkpoint")
                .await?);
        }
        self.get(input.tenant_id, input.operation_id).await
    }

    pub async fn mark_retryable_error(
        &self,
        tenant_id: Uuid,
        id: Uuid,
        lease_owner: impl Into<String>,
        error_code: impl Into<String>,
        error_message: impl Into<String>,
    ) -> CheckoutOperationResult<checkout_operation::Model> {
        self.release_lease_with_error(
            tenant_id,
            id,
            LeaseErrorTransition {
                lease_owner: lease_owner.into(),
                expected_status: CheckoutOperationStatus::Executing,
                next_status: CheckoutOperationStatus::RetryableError,
                error_code: error_code.into(),
                error_message: error_message.into(),
            },
        )
        .await
    }

    /// Parks an executing checkout whose owner-command outcome cannot be safely reconciled
    /// automatically. Retains the bounded original failure code; no compensation or new
    /// mutation identity is inferred from a false retry hint. Existing park/admission events
    /// and the lease-fenced transition commit together in release_lease_with_error.
    pub async fn mark_reconciliation_required(
        &self,
        tenant_id: Uuid,
        id: Uuid,
        lease_owner: impl Into<String>,
        error_code: impl Into<String>,
        error_message: impl Into<String>,
    ) -> CheckoutOperationResult<checkout_operation::Model> {
        self.release_lease_with_error(
            tenant_id,
            id,
            LeaseErrorTransition {
                lease_owner: lease_owner.into(),
                expected_status: CheckoutOperationStatus::Executing,
                next_status: CheckoutOperationStatus::ReconciliationRequired,
                error_code: error_code.into(),
                error_message: error_message.into(),
            },
        )
        .await
    }

    /// Records that a failed checkout step needs the compensation pipeline.
    ///
    /// When the failure code is
    /// `CHECKOUT_COMPENSATION_MANUAL_RECONCILIATION_CODE` the operation is
    /// parked in `reconciliation_required` immediately: the code means the
    /// pipeline cannot roll the money back on its own.
    pub async fn mark_compensation_required(
        &self,
        tenant_id: Uuid,
        id: Uuid,
        lease_owner: impl Into<String>,
        error_code: impl Into<String>,
        error_message: impl Into<String>,
    ) -> CheckoutOperationResult<checkout_operation::Model> {
        let error_code = error_code.into();
        let next_status = compensation_next_status(error_code.as_str());
        self.release_lease_with_error(
            tenant_id,
            id,
            LeaseErrorTransition {
                lease_owner: lease_owner.into(),
                expected_status: CheckoutOperationStatus::Executing,
                next_status,
                error_code,
                error_message: error_message.into(),
            },
        )
        .await
    }

    pub async fn claim_compensation(
        &self,
        tenant_id: Uuid,
        id: Uuid,
        lease_owner: impl Into<String>,
        lease_seconds: i64,
    ) -> CheckoutOperationResult<Option<checkout_operation::Model>> {
        let lease_owner = normalize_lease_owner(lease_owner.into())?;
        let lease_seconds = normalize_lease_seconds(lease_seconds)?;
        let admission = AdmissionWrite::unchanged(ProviderExecutionAdmission::Settling);
        let now = Utc::now().fixed_offset();
        let lease_expires_at = now + Duration::seconds(lease_seconds);
        let claimable = Condition::any()
            .add(
                checkout_operation::Column::Status
                    .eq(CheckoutOperationStatus::CompensationRequired.as_str()),
            )
            .add(
                Condition::all()
                    .add(
                        checkout_operation::Column::Status
                            .eq(CheckoutOperationStatus::Compensating.as_str()),
                    )
                    .add(checkout_operation::Column::LeaseExpiresAt.lte(now)),
            );
        let update = checkout_operation::Entity::update_many()
            .col_expr(
                checkout_operation::Column::Status,
                Expr::value(CheckoutOperationStatus::Compensating.as_str()),
            )
            .col_expr(
                checkout_operation::Column::ExecutionAdmission,
                Expr::value(admission.next.as_str()),
            )
            .col_expr(
                checkout_operation::Column::AdmissionEpoch,
                sea_orm::sea_query::ExprTrait::add(
                    Expr::col(checkout_operation::Column::AdmissionEpoch),
                    admission.epoch_delta(),
                ),
            )
            .col_expr(
                checkout_operation::Column::LeaseOwner,
                Expr::value(Some(lease_owner)),
            )
            .col_expr(
                checkout_operation::Column::LeaseExpiresAt,
                Expr::value(Some(lease_expires_at)),
            )
            .col_expr(
                checkout_operation::Column::AttemptCount,
                sea_orm::sea_query::ExprTrait::add(
                    Expr::col(checkout_operation::Column::AttemptCount),
                    1,
                ),
            )
            .col_expr(
                checkout_operation::Column::UpdatedAt,
                Expr::current_timestamp(),
            )
            .filter(checkout_operation::Column::TenantId.eq(tenant_id))
            .filter(checkout_operation::Column::Id.eq(id))
            .filter(claimable)
            .filter(checkout_operation::Column::AttemptCount.lt(i32::MAX))
            .filter(
                Condition::any()
                    .add(
                        checkout_operation::Column::AttemptCount
                            .lt(MAX_CHECKOUT_COMPENSATION_ATTEMPTS),
                    )
                    .add(pending_operator_compensation_retry()),
            )
            .exec(&self.db)
            .await?;
        if update.rows_affected == 0 {
            return Ok(None);
        }
        self.get(tenant_id, id).await.map(Some)
    }

    /// Releases the compensation lease after a failed compensation step.
    ///
    /// A `ManualReconciliation` failure parks the operation in
    /// `reconciliation_required` (with `completed_at` set) instead of returning
    /// it to `compensation_required`, so the sweep stops retrying a step that
    /// automation cannot finish.
    pub async fn mark_compensation_retryable(
        &self,
        tenant_id: Uuid,
        id: Uuid,
        lease_owner: impl Into<String>,
        error_code: impl Into<String>,
        error_message: impl Into<String>,
    ) -> CheckoutOperationResult<checkout_operation::Model> {
        let error_code = error_code.into();
        let next_status = compensation_next_status(error_code.as_str());
        self.release_lease_with_error(
            tenant_id,
            id,
            LeaseErrorTransition {
                lease_owner: lease_owner.into(),
                expected_status: CheckoutOperationStatus::Compensating,
                next_status,
                error_code,
                error_message: error_message.into(),
            },
        )
        .await
    }

    /// Parks a `compensation_required` operation whose compensation attempts are
    /// exhausted.
    ///
    /// The sweep calls this instead of claiming the operation again once
    /// `attempt_count` reached [`MAX_CHECKOUT_COMPENSATION_ATTEMPTS`]: a cart must
    /// not stay in an endless retry loop when a provider or an order keeps
    /// rejecting the same compensation step. The park is a legal
    /// `compensation_required -> reconciliation_required` transition, sets the
    /// completion timestamp, and hands the case to the operator action registry.
    pub async fn park_exhausted_compensation(
        &self,
        tenant_id: Uuid,
        id: Uuid,
        reason: impl Into<String>,
    ) -> CheckoutOperationResult<checkout_operation::Model> {
        if tenant_id.is_nil() || id.is_nil() {
            return Err(CheckoutOperationError::Validation(
                "parking an exhausted compensation requires non-nil tenant and operation identifiers"
                    .to_string(),
            ));
        }
        // Both compensation states are parkable, exactly like the sweep's
        // claim predicate: an unclaimed `compensation_required` row and a
        // `compensating` row whose worker died and whose lease expired.
        let now = Utc::now().fixed_offset();
        let from_required = CheckedTransition::new(
            CheckoutOperationStatus::CompensationRequired,
            CheckoutOperationStatus::ReconciliationRequired,
        )?;
        let from_compensating = CheckedTransition::new(
            CheckoutOperationStatus::Compensating,
            CheckoutOperationStatus::ReconciliationRequired,
        )?;
        let parkable = Condition::any()
            .add(checkout_operation::Column::Status.eq(from_required.expected.as_str()))
            .add(
                Condition::all()
                    .add(checkout_operation::Column::Status.eq(from_compensating.expected.as_str()))
                    .add(checkout_operation::Column::LeaseExpiresAt.lte(now)),
            );
        // Both compensation states already carry the `settling` admission level,
        // so the park re-asserts it without moving the generation.
        let admission = AdmissionWrite::between(
            CheckoutOperationStatus::CompensationRequired,
            CheckoutOperationStatus::ReconciliationRequired,
        );
        let reason = normalize_bounded("compensation_exhaustion_reason", reason.into(), 1500)?;
        let error_code =
            normalize_error_code(CHECKOUT_COMPENSATION_ATTEMPTS_EXHAUSTED_CODE.to_string())?;
        let error_message = normalize_error_message(format!(
            "checkout compensation attempts exhausted after {MAX_CHECKOUT_COMPENSATION_ATTEMPTS} attempts: {reason}"
        ))?;
        let txn = self.db.begin().await?;
        let result = checkout_operation::Entity::update_many()
            .col_expr(
                checkout_operation::Column::Status,
                Expr::value(from_required.next.as_str()),
            )
            .col_expr(
                checkout_operation::Column::ExecutionAdmission,
                Expr::value(admission.next.as_str()),
            )
            .col_expr(
                checkout_operation::Column::AdmissionEpoch,
                sea_orm::sea_query::ExprTrait::add(
                    Expr::col(checkout_operation::Column::AdmissionEpoch),
                    admission.epoch_delta(),
                ),
            )
            .col_expr(
                checkout_operation::Column::LeaseOwner,
                Expr::value(Option::<String>::None),
            )
            .col_expr(
                checkout_operation::Column::LeaseExpiresAt,
                Expr::value(Option::<DateTime<FixedOffset>>::None),
            )
            .col_expr(
                checkout_operation::Column::LastErrorCode,
                Expr::value(Some(error_code)),
            )
            .col_expr(
                checkout_operation::Column::LastErrorMessage,
                Expr::value(Some(error_message)),
            )
            .col_expr(
                checkout_operation::Column::CompletedAt,
                Expr::value(Some(now)),
            )
            .col_expr(
                checkout_operation::Column::UpdatedAt,
                Expr::current_timestamp(),
            )
            .filter(checkout_operation::Column::TenantId.eq(tenant_id))
            .filter(checkout_operation::Column::Id.eq(id))
            .filter(parkable)
            .filter(
                checkout_operation::Column::AttemptCount.gte(MAX_CHECKOUT_COMPENSATION_ATTEMPTS),
            )
            .filter(
                Condition::any()
                    .add(pending_operator_compensation_retry().not())
                    .add(checkout_operation::Column::AttemptCount.eq(i32::MAX)),
            )
            .exec(&txn)
            .await?;
        if result.rows_affected == 0 {
            txn.rollback().await?;
            return Err(self
                .cas_conflict(tenant_id, id, "park exhausted compensation")
                .await?);
        }
        let parked_operation = self.get_in(&txn, tenant_id, id).await?;
        self.publish_parked(&txn, &parked_operation, PARK_REASON_ATTEMPTS_EXHAUSTED)
            .await?;
        txn.commit().await?;
        rustok_telemetry::metrics::record_checkout_reconciliation_parked(
            PARK_REASON_ATTEMPTS_EXHAUSTED,
        );
        self.get(tenant_id, id).await
    }

    pub async fn mark_completed(
        &self,
        tenant_id: Uuid,
        id: Uuid,
        lease_owner: impl Into<String>,
    ) -> CheckoutOperationResult<checkout_operation::Model> {
        self.mark_terminal(
            tenant_id,
            id,
            TerminalTransition {
                lease_owner: lease_owner.into(),
                expected_status: CheckoutOperationStatus::Executing,
                next_status: CheckoutOperationStatus::Completed,
                next_stage: Some(CheckoutOperationStage::Completed),
                error_code: None,
                error_message: None,
            },
        )
        .await
    }

    /// The returned cart identity belongs to the leased checkout row whose
    /// settlement was written in this transaction. Commerce uses it to invoke
    /// Cart's embedded settlement contract before committing the transaction.
    pub(crate) async fn mark_compensated_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        id: Uuid,
        lease_owner: String,
    ) -> CheckoutOperationResult<checkout_operation::Model> {
        self.mark_terminal_in_tx(
            txn,
            tenant_id,
            id,
            TerminalTransition {
                lease_owner,
                expected_status: CheckoutOperationStatus::Compensating,
                next_status: CheckoutOperationStatus::Compensated,
                next_stage: None,
                error_code: None,
                error_message: None,
            },
        )
        .await
    }

    pub async fn mark_failed(
        &self,
        tenant_id: Uuid,
        id: Uuid,
        lease_owner: impl Into<String>,
        error_code: impl Into<String>,
        error_message: impl Into<String>,
    ) -> CheckoutOperationResult<checkout_operation::Model> {
        let current = self.get(tenant_id, id).await?;
        let expected_status = match current.status.as_str() {
            "executing" => CheckoutOperationStatus::Executing,
            "compensating" => CheckoutOperationStatus::Compensating,
            other => {
                return Err(CheckoutOperationError::Conflict(format!(
                    "checkout operation {id} cannot fail from status `{other}`"
                )));
            }
        };
        self.mark_terminal(
            tenant_id,
            id,
            TerminalTransition {
                lease_owner: lease_owner.into(),
                expected_status,
                next_status: CheckoutOperationStatus::Failed,
                next_stage: None,
                error_code: Some(error_code.into()),
                error_message: Some(error_message.into()),
            },
        )
        .await
    }

    /// Closes an operation parked in `reconciliation_required` with an explicit
    /// operator outcome and justification.
    ///
    /// This is the terminal writer behind the `attest_external` and `write_off`
    /// reconciliation actions
    /// ([`crate::CheckoutReconciliationService`]). It moves **no money**: the
    /// operator attests that the payment was reconciled out of band (refund
    /// issued or the charge written off), and the call records who closed the
    /// operation, how, and why, and frees the cart's active-checkout slot. The
    /// operation row keeps `completed_at` from the parking transition; the
    /// resolution moment is `updated_at`.
    /// Resolves a parked operation into a terminal settlement and records the
    /// operator decision that closed it.
    ///
    /// The status write, the events, the admission change, the stamping of the
    /// provider operations the previous generation admitted and the
    /// `checkout_reconciliation_actions` row are one transaction: either the
    /// operation is closed with the decision that explains it, or nothing
    /// happened and the operator retries.
    pub async fn resolve_reconciliation_required(
        &self,
        expected: &checkout_operation::Model,
        outcome: CheckoutReconciliationOutcome,
        reason: impl Into<String>,
        decision: CheckoutReconciliationDecision,
    ) -> CheckoutOperationResult<ReconciliationResolution> {
        let tenant_id = expected.tenant_id;
        let id = expected.id;
        let operator_id = decision.operator_id;
        if tenant_id.is_nil() || id.is_nil() || operator_id.is_nil() {
            return Err(CheckoutOperationError::Validation(
                "checkout reconciliation resolution requires non-nil tenant, operation and operator identifiers"
                    .to_string(),
            ));
        }
        let next_status = match outcome {
            CheckoutReconciliationOutcome::Compensated => CheckoutOperationStatus::Compensated,
            CheckoutReconciliationOutcome::Failed => CheckoutOperationStatus::Failed,
        };
        let checked =
            CheckedTransition::new(CheckoutOperationStatus::ReconciliationRequired, next_status)?;
        let park = observed_park_condition(expected)?;
        let admission = AdmissionWrite::between(checked.expected, checked.next);
        let reason = normalize_bounded("reconciliation_reason", reason.into(), 1500)?;
        let error_code = normalize_error_code(CHECKOUT_RECONCILIATION_RESOLVED_CODE.to_string())?;
        let error_message = normalize_error_message(format!(
            "checkout reconciliation resolved as `{}` by operator {operator_id}: {reason}",
            outcome.as_str()
        ))?;

        let txn = self.db.begin().await?;
        let result = checkout_operation::Entity::update_many()
            .col_expr(
                checkout_operation::Column::Status,
                Expr::value(checked.next.as_str()),
            )
            .col_expr(
                checkout_operation::Column::ExecutionAdmission,
                Expr::value(admission.next.as_str()),
            )
            .col_expr(
                checkout_operation::Column::AdmissionEpoch,
                sea_orm::sea_query::ExprTrait::add(
                    Expr::col(checkout_operation::Column::AdmissionEpoch),
                    admission.epoch_delta(),
                ),
            )
            .col_expr(
                checkout_operation::Column::LeaseOwner,
                Expr::value(Option::<String>::None),
            )
            .col_expr(
                checkout_operation::Column::LeaseExpiresAt,
                Expr::value(Option::<DateTime<FixedOffset>>::None),
            )
            .col_expr(
                checkout_operation::Column::LastErrorCode,
                Expr::value(Some(error_code)),
            )
            .col_expr(
                checkout_operation::Column::LastErrorMessage,
                Expr::value(Some(error_message)),
            )
            .col_expr(
                checkout_operation::Column::UpdatedAt,
                Expr::current_timestamp(),
            )
            .filter(checkout_operation::Column::TenantId.eq(tenant_id))
            .filter(checkout_operation::Column::Id.eq(id))
            .filter(park)
            .exec(&txn)
            .await?;
        if result.rows_affected == 0 {
            txn.rollback().await?;
            return Err(self.cas_conflict(tenant_id, id, "resolve").await?);
        }
        let reconciled = self.get_in(&txn, tenant_id, id).await?;
        let recorded = append_reconciliation_decision(&txn, &reconciled, decision).await?;
        self.publish_reconciled(&txn, &reconciled, outcome.as_str(), operator_id)
            .await?;
        if admission.changes_the_level() {
            self.publish_admission_changed(&txn, &reconciled, Some(admission.previous))
                .await?;
        }
        txn.commit().await?;
        Ok(ReconciliationResolution {
            operation: reconciled,
            decision: recorded,
        })
    }

    /// Append an authenticated approval without changing the parked checkout.
    pub(super) async fn record_write_off_approval(
        &self,
        expected: &checkout_operation::Model,
        decision: CheckoutReconciliationDecision,
    ) -> CheckoutOperationResult<checkout_reconciliation_action::Model> {
        let txn = self.db.begin().await?;
        let current = checkout_operation::Entity::update_many()
            .col_expr(
                checkout_operation::Column::AttemptCount,
                Expr::col(checkout_operation::Column::AttemptCount),
            )
            .filter(checkout_operation::Column::TenantId.eq(expected.tenant_id))
            .filter(checkout_operation::Column::Id.eq(expected.id))
            .filter(observed_park_condition(expected)?)
            .exec(&txn)
            .await?;
        if current.rows_affected != 1 {
            return Err(CheckoutOperationError::Conflict(
                "checkout park changed before the approval could be recorded".into(),
            ));
        }
        let approval = append_reconciliation_decision(&txn, expected, decision).await?;
        txn.commit().await?;
        Ok(approval)
    }

    /// Sends a parked operation back to `compensation_required` so the
    /// compensation sweep may try again.
    ///
    /// This is the non-money escape hatch behind the `retry_compensation`
    /// reconciliation action: an operator who removed the blocking condition
    /// (provider outage over, supporting document attached, wrong operation
    /// parked) can re-arm automation without touching the money. The operation
    /// loses `completed_at` again because it is no longer in a settled state.
    /// The decision grants one claim at the automatic limit without resetting
    /// the monotone attempt counter. A claimed or failed retry cannot reuse it.
    pub async fn request_compensation_retry(
        &self,
        expected: &checkout_operation::Model,
        reason: impl Into<String>,
        decision: CheckoutReconciliationDecision,
    ) -> CheckoutOperationResult<ReconciliationResolution> {
        let tenant_id = expected.tenant_id;
        let id = expected.id;
        let operator_id = decision.operator_id;
        if tenant_id.is_nil() || id.is_nil() || operator_id.is_nil() {
            return Err(CheckoutOperationError::Validation(
                "checkout reconciliation retry requires non-nil tenant, operation and operator identifiers"
                    .to_string(),
            ));
        }
        let checked = CheckedTransition::new(
            CheckoutOperationStatus::ReconciliationRequired,
            CheckoutOperationStatus::CompensationRequired,
        )?;
        let park = observed_park_condition(expected)?;
        let admission = AdmissionWrite::between(checked.expected, checked.next);
        let reason = normalize_bounded("reconciliation_retry_reason", reason.into(), 1500)?;
        let error_code =
            normalize_error_code(CHECKOUT_RECONCILIATION_RETRY_REQUESTED_CODE.to_string())?;
        let error_message = normalize_error_message(format!(
            "checkout reconciliation retry requested by operator {operator_id}: {reason}"
        ))?;

        let txn = self.db.begin().await?;
        let result = checkout_operation::Entity::update_many()
            .col_expr(
                checkout_operation::Column::Status,
                Expr::value(checked.next.as_str()),
            )
            .col_expr(
                checkout_operation::Column::ExecutionAdmission,
                Expr::value(admission.next.as_str()),
            )
            .col_expr(
                checkout_operation::Column::AdmissionEpoch,
                sea_orm::sea_query::ExprTrait::add(
                    Expr::col(checkout_operation::Column::AdmissionEpoch),
                    admission.epoch_delta(),
                ),
            )
            .col_expr(
                checkout_operation::Column::CompletedAt,
                Expr::value(Option::<DateTime<FixedOffset>>::None),
            )
            .col_expr(
                checkout_operation::Column::LastErrorCode,
                Expr::value(Some(error_code)),
            )
            .col_expr(
                checkout_operation::Column::LastErrorMessage,
                Expr::value(Some(error_message)),
            )
            .col_expr(
                checkout_operation::Column::UpdatedAt,
                Expr::current_timestamp(),
            )
            .filter(checkout_operation::Column::TenantId.eq(tenant_id))
            .filter(checkout_operation::Column::Id.eq(id))
            .filter(park)
            .exec(&txn)
            .await?;
        if result.rows_affected == 0 {
            txn.rollback().await?;
            return Err(self
                .cas_conflict(tenant_id, id, "request_compensation_retry")
                .await?);
        }
        let rearmed = self.get_in(&txn, tenant_id, id).await?;
        let recorded = append_reconciliation_decision(&txn, &rearmed, decision).await?;
        self.publish_reconciled(
            &txn,
            &rearmed,
            RECONCILED_OUTCOME_COMPENSATION_REQUIRED,
            operator_id,
        )
        .await?;
        txn.commit().await?;
        Ok(ReconciliationResolution {
            operation: rearmed,
            decision: recorded,
        })
    }

    async fn release_lease_with_error(
        &self,
        tenant_id: Uuid,
        id: Uuid,
        transition: LeaseErrorTransition,
    ) -> CheckoutOperationResult<checkout_operation::Model> {
        let checked = CheckedTransition::new(transition.expected_status, transition.next_status)?;
        let admission = AdmissionWrite::between(checked.expected, checked.next);
        let lease_owner = normalize_lease_owner(transition.lease_owner)?;
        let error_code = normalize_error_code(transition.error_code)?;
        let error_message = normalize_error_message(transition.error_message)?;
        let now = Utc::now().fixed_offset();
        let completed_at = if checked.next.requires_completed_at() {
            Some(now)
        } else {
            None
        };
        let txn = self.db.begin().await?;
        let update = checkout_operation::Entity::update_many()
            .col_expr(
                checkout_operation::Column::Status,
                Expr::value(checked.next.as_str()),
            )
            .col_expr(
                checkout_operation::Column::ExecutionAdmission,
                Expr::value(admission.next.as_str()),
            )
            .col_expr(
                checkout_operation::Column::AdmissionEpoch,
                sea_orm::sea_query::ExprTrait::add(
                    Expr::col(checkout_operation::Column::AdmissionEpoch),
                    admission.epoch_delta(),
                ),
            )
            .col_expr(
                checkout_operation::Column::LeaseOwner,
                Expr::value(Option::<String>::None),
            )
            .col_expr(
                checkout_operation::Column::LeaseExpiresAt,
                Expr::value(Option::<DateTime<FixedOffset>>::None),
            )
            .col_expr(
                checkout_operation::Column::LastErrorCode,
                Expr::value(Some(error_code)),
            )
            .col_expr(
                checkout_operation::Column::LastErrorMessage,
                Expr::value(Some(error_message)),
            )
            .col_expr(
                checkout_operation::Column::CompletedAt,
                Expr::value(completed_at),
            )
            .col_expr(
                checkout_operation::Column::UpdatedAt,
                Expr::current_timestamp(),
            )
            .filter(checkout_operation::Column::TenantId.eq(tenant_id))
            .filter(checkout_operation::Column::Id.eq(id))
            .filter(checkout_operation::Column::Status.eq(checked.expected.as_str()))
            .filter(checkout_operation::Column::LeaseOwner.eq(lease_owner))
            .filter(checkout_operation::Column::LeaseExpiresAt.gt(now))
            .exec(&txn)
            .await?;
        if update.rows_affected == 0 {
            txn.rollback().await?;
            return Err(self
                .cas_conflict(tenant_id, id, checked.next.as_str())
                .await?);
        }
        // The parking decision, the admission change and their events are one
        // unit of work; the metric is recorded only after the transaction that
        // carries them is durable.
        let parked = checked.next == CheckoutOperationStatus::ReconciliationRequired;
        if parked || admission.changes_the_level() {
            let operation = self.get_in(&txn, tenant_id, id).await?;
            if parked {
                self.publish_parked(&txn, &operation, PARK_REASON_MANUAL_RECONCILIATION)
                    .await?;
            }
            if admission.changes_the_level() {
                self.publish_admission_changed(&txn, &operation, Some(admission.previous))
                    .await?;
            }
        }
        txn.commit().await?;
        if parked {
            rustok_telemetry::metrics::record_checkout_reconciliation_parked(
                PARK_REASON_MANUAL_RECONCILIATION,
            );
        }
        self.get(tenant_id, id).await
    }

    async fn mark_terminal(
        &self,
        tenant_id: Uuid,
        id: Uuid,
        transition: TerminalTransition,
    ) -> CheckoutOperationResult<checkout_operation::Model> {
        let txn = self.db.begin().await?;
        let operation = self
            .mark_terminal_in_tx(&txn, tenant_id, id, transition)
            .await?;
        txn.commit().await?;
        Ok(operation)
    }

    async fn mark_terminal_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        id: Uuid,
        transition: TerminalTransition,
    ) -> CheckoutOperationResult<checkout_operation::Model> {
        let checked = CheckedTransition::new(transition.expected_status, transition.next_status)?;
        let admission = AdmissionWrite::between(checked.expected, checked.next);
        let lease_owner = normalize_lease_owner(transition.lease_owner)?;
        let error_code = transition
            .error_code
            .map(normalize_error_code)
            .transpose()?;
        let error_message = transition
            .error_message
            .map(normalize_error_message)
            .transpose()?;
        let now = Utc::now().fixed_offset();
        let mut update = checkout_operation::Entity::update_many()
            .col_expr(
                checkout_operation::Column::Status,
                Expr::value(checked.next.as_str()),
            )
            .col_expr(
                checkout_operation::Column::ExecutionAdmission,
                Expr::value(admission.next.as_str()),
            )
            .col_expr(
                checkout_operation::Column::AdmissionEpoch,
                sea_orm::sea_query::ExprTrait::add(
                    Expr::col(checkout_operation::Column::AdmissionEpoch),
                    admission.epoch_delta(),
                ),
            )
            .col_expr(
                checkout_operation::Column::LeaseOwner,
                Expr::value(Option::<String>::None),
            )
            .col_expr(
                checkout_operation::Column::LeaseExpiresAt,
                Expr::value(Option::<DateTime<FixedOffset>>::None),
            )
            .col_expr(
                checkout_operation::Column::LastErrorCode,
                Expr::value(error_code),
            )
            .col_expr(
                checkout_operation::Column::LastErrorMessage,
                Expr::value(error_message),
            )
            .col_expr(
                checkout_operation::Column::CompletedAt,
                Expr::value(Some(now)),
            )
            .col_expr(
                checkout_operation::Column::UpdatedAt,
                Expr::current_timestamp(),
            )
            .filter(checkout_operation::Column::TenantId.eq(tenant_id))
            .filter(checkout_operation::Column::Id.eq(id))
            .filter(checkout_operation::Column::Status.eq(checked.expected.as_str()))
            .filter(checkout_operation::Column::LeaseOwner.eq(lease_owner))
            .filter(checkout_operation::Column::LeaseExpiresAt.gt(now));
        if let Some(next_stage) = transition.next_stage {
            update = update.col_expr(
                checkout_operation::Column::Stage,
                Expr::value(next_stage.as_str()),
            );
        }
        // The terminal status, the closed admission level and their events are
        // one unit of work: a consumer can never see a completed checkout whose
        // admission still admits extending provider execution.
        let result = update.exec(txn).await?;
        if result.rows_affected == 0 {
            let current = self.get_in(txn, tenant_id, id).await?;
            return Err(CheckoutOperationError::Conflict(format!(
                "cannot {} checkout operation {id}; current status={}, stage={}, lease_owner={}",
                checked.next.as_str(),
                current.status,
                current.stage,
                current.lease_owner.as_deref().unwrap_or("none")
            )));
        }
        let operation = self.get_in(txn, tenant_id, id).await?;
        if admission.changes_the_level() {
            self.publish_admission_changed(txn, &operation, Some(admission.previous))
                .await?;
        }
        Ok(operation)
    }

    async fn cas_conflict(
        &self,
        tenant_id: Uuid,
        id: Uuid,
        action: &str,
    ) -> CheckoutOperationResult<CheckoutOperationError> {
        let current = self.get(tenant_id, id).await?;
        Ok(CheckoutOperationError::Conflict(format!(
            "cannot {action} checkout operation {id}; current status={}, stage={}, lease_owner={}",
            current.status,
            current.stage,
            current.lease_owner.as_deref().unwrap_or("none")
        )))
    }
}

/// Match the precise park disposition the operator service observed. The
/// same status can recur after another attempt; status alone cannot close it.
fn observed_park_condition(
    expected: &checkout_operation::Model,
) -> CheckoutOperationResult<Condition> {
    let parked = CheckoutOperationStatus::ReconciliationRequired.as_str();
    let parked_at = expected
        .completed_at
        .filter(|_| expected.status == parked)
        .ok_or_else(|| {
            CheckoutOperationError::Conflict(
                "checkout reconciliation requires a recorded park disposition".into(),
            )
        })?;
    Ok(Condition::all()
        .add(checkout_operation::Column::Status.eq(parked))
        .add(checkout_operation::Column::AttemptCount.eq(expected.attempt_count))
        .add(checkout_operation::Column::CompletedAt.eq(parked_at)))
}

/// Appends the operator decision that closed a parked operation.
///
/// Runs inside the writer's transaction, after the compare-and-set that moved the
/// operation out of `reconciliation_required` and before the commit, so the row
/// records the status the same transaction wrote (`operation.status`). The row
/// carries the tenant and cart of the operation it closes instead of a copy of
/// the request, which is what makes the decision attributable to exactly one
/// operation of exactly one tenant.
async fn append_reconciliation_decision<C>(
    txn: &C,
    operation: &checkout_operation::Model,
    decision: CheckoutReconciliationDecision,
) -> CheckoutOperationResult<checkout_reconciliation_action::Model>
where
    C: ConnectionTrait,
{
    checkout_reconciliation_action::ActiveModel {
        id: Set(generate_id()),
        tenant_id: Set(operation.tenant_id),
        checkout_operation_id: Set(operation.id),
        cart_id: Set(operation.cart_id),
        action: Set(decision.action),
        result_status: Set(operation.status.clone()),
        amount: Set(decision.amount),
        currency_code: Set(decision.currency_code),
        reason: Set(decision.reason),
        evidence_ref: Set(decision.evidence_ref),
        operator_id: Set(decision.operator_id),
        approver_id: Set(decision.approver_id),
        idempotency_key: Set(decision.idempotency_key),
        request_hash: Set(decision.request_hash),
        refund_id: Set(decision.refund_id),
        refund_status: Set(decision.refund_status),
        created_at: Set(Utc::now().fixed_offset()),
    }
    .insert(txn)
    .await
    .map_err(Into::into)
}

/// Tenant check for the still-native Payment binding.
/// Statuses that keep the cart's partial unique index
/// (`ux_checkout_operations_active_cart`) occupied. Must stay in sync with the
/// `WHERE status IN (...)` predicate of that index in
/// `m20260713_000009`/`m20260713_000017`.
fn active_statuses() -> [&'static str; 6] {
    [
        CheckoutOperationStatus::Pending.as_str(),
        CheckoutOperationStatus::Executing.as_str(),
        CheckoutOperationStatus::RetryableError.as_str(),
        CheckoutOperationStatus::CompensationRequired.as_str(),
        CheckoutOperationStatus::Compensating.as_str(),
        CheckoutOperationStatus::ReconciliationRequired.as_str(),
    ]
}

/// Every status accepted by the `checkout_operations.status` column-level check
/// constraint. Keep in sync with `CheckoutOperationStatus` and with the
/// constraint in the checkout migrations.
fn known_statuses() -> [&'static str; 9] {
    [
        CheckoutOperationStatus::Pending.as_str(),
        CheckoutOperationStatus::Executing.as_str(),
        CheckoutOperationStatus::RetryableError.as_str(),
        CheckoutOperationStatus::CompensationRequired.as_str(),
        CheckoutOperationStatus::Compensating.as_str(),
        CheckoutOperationStatus::ReconciliationRequired.as_str(),
        CheckoutOperationStatus::Completed.as_str(),
        CheckoutOperationStatus::Compensated.as_str(),
        CheckoutOperationStatus::Failed.as_str(),
    ]
}

fn is_known_status(value: &str) -> bool {
    known_statuses().contains(&value)
}

fn active_cart_conflict(cart_id: Uuid, operation_id: Uuid) -> CheckoutOperationError {
    CheckoutOperationError::Conflict(format!(
        "cart {cart_id} already has active checkout operation {operation_id}"
    ))
}

fn normalize_begin_input(
    mut input: BeginCheckoutOperation,
) -> CheckoutOperationResult<BeginCheckoutOperation> {
    if input.tenant_id.is_nil() {
        return Err(CheckoutOperationError::Validation(
            "tenant_id must not be nil UUID".to_string(),
        ));
    }
    if input.cart_id.is_nil() {
        return Err(CheckoutOperationError::Validation(
            "cart_id must not be nil UUID".to_string(),
        ));
    }
    input.idempotency_key = normalize_bounded("idempotency_key", input.idempotency_key, 191)?;
    input.request_hash = normalize_hash(input.request_hash)?;
    input.snapshot_hash = input.snapshot_hash.map(normalize_hash).transpose()?;
    Ok(input)
}

fn ensure_same_request(
    existing: &checkout_operation::Model,
    input: &BeginCheckoutOperation,
) -> CheckoutOperationResult<()> {
    let snapshot_hash_mismatch = match (&existing.snapshot_hash, &input.snapshot_hash) {
        (Some(existing_hash), Some(input_hash)) => existing_hash != input_hash,
        (None, Some(_)) => true,
        (_, None) => false,
    };
    if existing.request_hash != input.request_hash || snapshot_hash_mismatch {
        return Err(CheckoutOperationError::Conflict(format!(
            "idempotency key `{}` is already bound to a different checkout request",
            input.idempotency_key
        )));
    }
    Ok(())
}

fn normalize_hash(value: String) -> CheckoutOperationResult<String> {
    let value = normalize_bounded("hash", value, 128)?;
    if !value.chars().all(|character| character.is_ascii_hexdigit()) {
        return Err(CheckoutOperationError::Validation(
            "checkout hashes must contain only hexadecimal characters".to_string(),
        ));
    }
    Ok(value.to_ascii_lowercase())
}

fn normalize_lease_owner(value: String) -> CheckoutOperationResult<String> {
    normalize_bounded("lease_owner", value, 191)
}

fn normalize_lease_seconds(value: i64) -> CheckoutOperationResult<i64> {
    if (1..=MAX_CHECKOUT_LEASE_SECONDS).contains(&value) {
        Ok(value)
    } else {
        Err(CheckoutOperationError::Validation(format!(
            "lease_seconds must be between 1 and {MAX_CHECKOUT_LEASE_SECONDS}"
        )))
    }
}

fn normalize_error_code(value: String) -> CheckoutOperationResult<String> {
    normalize_bounded("error_code", value, 100)
}

fn normalize_error_message(value: String) -> CheckoutOperationResult<String> {
    normalize_bounded("error_message", value, 2000)
}

fn normalize_bounded(
    field: &str,
    value: String,
    maximum_length: usize,
) -> CheckoutOperationResult<String> {
    let value = value.trim().to_string();
    if value.is_empty() || value.chars().count() > maximum_length {
        return Err(CheckoutOperationError::Validation(format!(
            "{field} must contain 1 to {maximum_length} characters"
        )));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkout_hashes_are_normalized_and_fail_closed() {
        assert_eq!(
            normalize_hash("A0ff".to_string()).expect("hex hash"),
            "a0ff"
        );
        assert!(normalize_hash("not-a-hash".to_string()).is_err());
        assert!(normalize_hash(String::new()).is_err());
    }

    #[test]
    fn checkout_lease_duration_is_bounded() {
        assert!(normalize_lease_seconds(1).is_ok());
        assert!(normalize_lease_seconds(MAX_CHECKOUT_LEASE_SECONDS).is_ok());
        assert!(normalize_lease_seconds(0).is_err());
        assert!(normalize_lease_seconds(MAX_CHECKOUT_LEASE_SECONDS + 1).is_err());
    }

    #[test]
    fn checkout_state_machine_rejects_unlisted_transitions() {
        use CheckoutOperationStatus::*;

        assert!(Pending.can_transition_to(Executing));
        assert!(Compensating.can_transition_to(Compensated));
        assert!(ReconciliationRequired.can_transition_to(Compensated));
        assert!(ReconciliationRequired.can_transition_to(CompensationRequired));
        assert!(!ReconciliationRequired.can_transition_to(Executing));
        assert!(!Compensated.can_transition_to(CompensationRequired));
        assert!(!Executing.can_transition_to(Pending));

        assert!(CheckedTransition::new(Pending, Executing).is_ok());
        assert!(CheckedTransition::new(Executing, Compensated).is_err());
        assert!(CheckedTransition::new(Completed, Failed).is_err());
    }

    #[test]
    fn admission_level_follows_the_status_and_never_moves_backwards() {
        use CheckoutOperationStatus::*;

        let levels = [
            (Pending, ProviderExecutionAdmission::Open),
            (Executing, ProviderExecutionAdmission::Open),
            (RetryableError, ProviderExecutionAdmission::Open),
            (CompensationRequired, ProviderExecutionAdmission::Settling),
            (Compensating, ProviderExecutionAdmission::Settling),
            (ReconciliationRequired, ProviderExecutionAdmission::Settling),
            (Completed, ProviderExecutionAdmission::Closed),
            (Compensated, ProviderExecutionAdmission::Closed),
            (Failed, ProviderExecutionAdmission::Closed),
        ];
        let rank = |level: ProviderExecutionAdmission| match level {
            ProviderExecutionAdmission::Open => 0,
            ProviderExecutionAdmission::Settling => 1,
            ProviderExecutionAdmission::Closed => 2,
        };

        for (status, level) in levels {
            assert_eq!(checkout_execution_admission_for_status(status), level);
            assert_eq!(
                ProviderExecutionAdmission::parse(level.as_str()),
                Some(level)
            );
            for next in status.allowed_transitions() {
                let next_level = checkout_execution_admission_for_status(*next);
                assert!(
                    rank(next_level) >= rank(level),
                    "{status:?} -> {next:?} must not lower the admission level"
                );
                // The epoch moves exactly when the level moves, so a write that
                // stays inside one level keeps the generation in-flight provider
                // operations were admitted under.
                let write = AdmissionWrite::between(status, *next);
                assert_eq!(
                    write.changes_the_level(),
                    rank(next_level) > rank(level),
                    "{status:?} -> {next:?} admission epoch delta"
                );
                let expected_delta = i64::from(write.changes_the_level());
                assert_eq!(write.epoch_delta(), expected_delta);
                assert_eq!(write.next, next_level);
            }
        }

        assert_eq!(
            AdmissionWrite::unchanged(ProviderExecutionAdmission::Open).epoch_delta(),
            0
        );
        assert_eq!(
            AdmissionWrite::between(Executing, Completed).previous,
            ProviderExecutionAdmission::Open
        );
        assert_eq!(
            AdmissionWrite::between(Executing, Completed).next,
            ProviderExecutionAdmission::Closed
        );
    }

    #[test]
    fn manual_reconciliation_codes_park_the_operation() {
        assert_eq!(
            compensation_next_status(CHECKOUT_COMPENSATION_MANUAL_RECONCILIATION_CODE),
            CheckoutOperationStatus::ReconciliationRequired
        );
        assert_eq!(
            compensation_next_status("checkout.compensation_boundary_failed"),
            CheckoutOperationStatus::CompensationRequired
        );
        assert!(CheckoutOperationStatus::ReconciliationRequired.requires_completed_at());
        assert!(CheckoutOperationStatus::ReconciliationRequired.is_parked());
        assert!(!CheckoutOperationStatus::Compensating.is_parked());
        assert!(!CheckoutOperationStatus::CompensationRequired.requires_completed_at());
    }

    #[test]
    fn begin_checkout_operation_rejects_nil_uuids() {
        let valid = BeginCheckoutOperation {
            tenant_id: Uuid::new_v4(),
            cart_id: Uuid::new_v4(),
            idempotency_key: "idem-key-1".to_string(),
            request_hash: "a1b2c3d4".to_string(),
            snapshot_hash: None,
        };
        assert!(normalize_begin_input(valid).is_ok());

        let nil_tenant = BeginCheckoutOperation {
            tenant_id: Uuid::nil(),
            cart_id: Uuid::new_v4(),
            idempotency_key: "idem-key-1".to_string(),
            request_hash: "a1b2c3d4".to_string(),
            snapshot_hash: None,
        };
        assert!(normalize_begin_input(nil_tenant).is_err());

        let nil_cart = BeginCheckoutOperation {
            tenant_id: Uuid::new_v4(),
            cart_id: Uuid::nil(),
            idempotency_key: "idem-key-1".to_string(),
            request_hash: "a1b2c3d4".to_string(),
            snapshot_hash: None,
        };
        assert!(normalize_begin_input(nil_cart).is_err());
    }
}
