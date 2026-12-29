use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use rustok_events::{
    CHECKOUT_OPERATION_ADMISSION_CLOSED, CHECKOUT_OPERATION_ADMISSION_OPEN,
    CHECKOUT_OPERATION_ADMISSION_SETTLING,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Bounded provider execution admission level.
///
/// The vocabulary comes from `rustok-events`, the same schema the checkout
/// journal publishes in `checkout.operation.admission_changed`, so the level a
/// checkout writes and the level payment fences on cannot drift apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProviderExecutionAdmission {
    /// Extending provider execution is admitted for the current generation.
    Open,
    /// The checkout is compensating: extending effects are refused, unwinding
    /// effects stay admitted.
    Settling,
    /// The checkout reached a terminal status: no provider execution may extend
    /// the charge any more; unwinding effects stay admitted.
    Closed,
}

impl ProviderExecutionAdmission {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => CHECKOUT_OPERATION_ADMISSION_OPEN,
            Self::Settling => CHECKOUT_OPERATION_ADMISSION_SETTLING,
            Self::Closed => CHECKOUT_OPERATION_ADMISSION_CLOSED,
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            CHECKOUT_OPERATION_ADMISSION_OPEN => Some(Self::Open),
            CHECKOUT_OPERATION_ADMISSION_SETTLING => Some(Self::Settling),
            CHECKOUT_OPERATION_ADMISSION_CLOSED => Some(Self::Closed),
            _ => None,
        }
    }
}

/// The admission generation payment observed on a checkout operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckoutExecutionAdmissionRecord {
    pub tenant_id: Uuid,
    pub checkout_operation_id: Uuid,
    pub admission: ProviderExecutionAdmission,
    pub admission_epoch: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadCheckoutExecutionAdmissionRequest {
    pub checkout_operation_id: Uuid,
}

/// The owner must attest the actual tenant, operation and positive generation.
pub fn validate_checkout_execution_admission_record(
    tenant_id: Uuid,
    request: &ReadCheckoutExecutionAdmissionRequest,
    record: &CheckoutExecutionAdmissionRecord,
) -> Result<(), PortError> {
    if tenant_id.is_nil()
        || request.checkout_operation_id.is_nil()
        || record.tenant_id != tenant_id
        || record.checkout_operation_id != request.checkout_operation_id
        || record.admission_epoch <= 0
    {
        return Err(PortError::invariant_violation(
            "payment.checkout_admission_unverified",
            "Checkout admission scope or generation could not be verified",
        ));
    }
    Ok(())
}

/// Narrow owner port the checkout journal exposes to the payment claim gate.
///
/// Payment must not read `checkout_operations` directly: it asks the owner for
/// the two values the gate decides on. The port returns the *current* level and
/// generation, so payment never keeps a derived copy that could drift — the
/// failure mode the removed database trigger replaced by a hard coupling.
#[async_trait]
pub trait CheckoutExecutionAdmissionPort: Send + Sync {
    /// Reads the admission of one checkout operation.
    ///
    /// `Ok(None)` means the linked checkout operation does not exist (or is not
    /// visible to this tenant): the claim gate treats that as an unresolved
    /// admission and refuses extending effects instead of guessing.
    async fn read_checkout_execution_admission(
        &self,
        context: PortContext,
        request: ReadCheckoutExecutionAdmissionRequest,
    ) -> Result<Option<CheckoutExecutionAdmissionRecord>, PortError>;
}

/// Explicitly withheld admission does not authorize extending effects; the
/// claim gate still skips this reader entirely for unwinding operations.
pub struct UnavailableCheckoutExecutionAdmissionPort;

#[async_trait]
impl CheckoutExecutionAdmissionPort for UnavailableCheckoutExecutionAdmissionPort {
    async fn read_checkout_execution_admission(
        &self,
        _: PortContext,
        _: ReadCheckoutExecutionAdmissionRequest,
    ) -> Result<Option<CheckoutExecutionAdmissionRecord>, PortError> {
        Err(PortError::unavailable(
            "payment.checkout_admission_unavailable",
            "Checkout admission is temporarily unavailable",
        ))
    }
}

/// How a provider operation affects the money a checkout is holding.
///
/// *Extending* effects grow the charge (`authorize`, `capture`) and are fenced by
/// the admission level and generation. *Unwinding* effects (`cancel`, `refund`)
/// give money back and stay admitted while the checkout compensates — the
/// compensation itself needs the provider, which is exactly what the database
/// guard this contract replaces got wrong (ECOM-ADM-02).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderExecutionEffect {
    Extending,
    Unwinding,
}

impl ProviderExecutionEffect {
    /// Classifies a provider operation. `None` means the journal vocabulary is
    /// wider than this contract knows, which fails closed for a linked checkout.
    pub fn for_operation(operation: &str) -> Option<Self> {
        match operation {
            "authorize" | "capture" => Some(Self::Extending),
            "cancel" | "refund" => Some(Self::Unwinding),
            _ => None,
        }
    }

    /// Bounded metric label of the effect class.
    pub const fn refusal_metric_label(self) -> &'static str {
        match self {
            Self::Extending => "extending",
            Self::Unwinding => "unwinding",
        }
    }
}

/// Bounded `operation` label for the refusal metric.
///
/// The journal's `operation` column is written by the caller, so it must never
/// become a metric label verbatim: a value outside the four admitted operations
/// would create one time series per string, and the `EffectUnknown` case is by
/// definition outside that vocabulary. The label therefore carries the effect
/// class the gate decided on, and an operation the contract does not know
/// collapses into `unknown`, which is the vocabulary-drift signal an operator
/// can alert on. The raw string stays in the WARN log line next to the refusal.
pub fn refusal_metric_operation_label(operation: &str) -> &'static str {
    match ProviderExecutionEffect::for_operation(operation) {
        Some(effect) => effect.refusal_metric_label(),
        None => "unknown",
    }
}

/// Why the claim gate refused to start (or resume) provider execution.
///
/// The labels are the bounded `payment_provider_operations.admission_refusal_code`
/// vocabulary and the `reason` label of
/// `rustok_payment_provider_execution_admission_refused_total`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CheckoutAdmissionRefusal {
    /// The checkout is compensating: extending execution is refused.
    Settling,
    /// The checkout reached a terminal status: extending execution is refused.
    Closed,
    /// The linked checkout operation has no readable admission (missing row or a
    /// failing owner port); extending execution fails closed.
    Unavailable,
    /// The operation carries a generation the checkout has already left: an
    /// in-flight claim from an older incarnation must never execute.
    EpochMismatch,
    /// The operation string is outside the bounded journal vocabulary, so the
    /// effect cannot be classified.
    EffectUnknown,
}

impl CheckoutAdmissionRefusal {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Settling => "checkout_admission_settling",
            Self::Closed => "checkout_admission_closed",
            Self::Unavailable => "checkout_admission_unavailable",
            Self::EpochMismatch => "checkout_admission_epoch_mismatch",
            Self::EffectUnknown => "checkout_admission_effect_unknown",
        }
    }

    /// Every refusal, in contract order.
    pub const ALL: [Self; 5] = [
        Self::Settling,
        Self::Closed,
        Self::Unavailable,
        Self::EpochMismatch,
        Self::EffectUnknown,
    ];

    /// Parses a recorded refusal code. The code column is bounded by the
    /// migration's `CHECK` on PostgreSQL/MySQL and by the writer elsewhere. The
    /// vocabulary is read from [`Self::as_str`] so a new refusal cannot be added
    /// to one direction only.
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|refusal| refusal.as_str() == value)
    }

    /// Bounded owner error code surfaced to the caller of the claim gate.
    pub const fn error_code(self) -> &'static str {
        match self {
            Self::Settling => "payment.checkout_admission_settling",
            Self::Closed => "payment.checkout_admission_closed",
            Self::Unavailable => "payment.checkout_admission_unavailable",
            Self::EpochMismatch => "payment.checkout_admission_epoch_mismatch",
            Self::EffectUnknown => "payment.checkout_admission_effect_unknown",
        }
    }
}

/// Projected admission of one checkout operation as payment sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckoutAdmissionLinkState {
    /// The payment collection carries no checkout operation: the claim is not
    /// fenced at all (parity with the database guard this contract replaces).
    Unlinked,
    /// The operation is linked and its admission was read from the owner.
    Resolved(CheckoutExecutionAdmissionRecord),
    /// The operation is linked but its admission is not readable (drift).
    Unavailable,
}

/// Outcome of the claim decision, computed by a pure function so the rule is
/// testable without a database and has exactly one implementation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckoutAdmissionDecision {
    /// No generation check is required: the collection is unlinked, or the claim
    /// is an unwinding effect, which must stay able to give money back.
    Unfenced,
    /// Admitted extending execution under `epoch`; `adopt_unobserved_epoch` marks a row
    /// with no observed generation (`0`) and is stamped on success.
    Admitted {
        epoch: i64,
        adopt_unobserved_epoch: bool,
    },
    /// Refused; the caller records the bounded reason and increments the metric.
    Refused(CheckoutAdmissionRefusal),
}

/// Decides whether a provider operation may be claimed for execution.
///
/// * A row with an unobserved generation (`stored_epoch == 0`) is
///   adopted into the generation the owner reports, but only while the level is
///   `open` ; zero is not permission without a current, proven open admission.
/// * A stored generation the checkout has left means the operation belongs to an
///   older incarnation: it is refused instead of racing the park that replaced
///   it (`checkout_admission_epoch_mismatch`).
/// * Unwinding effects skip the fence entirely: `settling`, `closed`,
///   `Unavailable` and a stale generation must never be able to trap money that
///   has to move back.
pub fn decide_checkout_admission_claim(
    link: CheckoutAdmissionLinkState,
    effect: Option<ProviderExecutionEffect>,
    stored_epoch: i64,
) -> CheckoutAdmissionDecision {
    match effect {
        None => match link {
            // An unlinked collection is outside the contract, so an unknown
            // operation string is not a link violation.
            CheckoutAdmissionLinkState::Unlinked => CheckoutAdmissionDecision::Unfenced,
            _ => CheckoutAdmissionDecision::Refused(CheckoutAdmissionRefusal::EffectUnknown),
        },
        Some(ProviderExecutionEffect::Unwinding) => CheckoutAdmissionDecision::Unfenced,
        Some(ProviderExecutionEffect::Extending) => match link {
            CheckoutAdmissionLinkState::Unlinked => CheckoutAdmissionDecision::Unfenced,
            CheckoutAdmissionLinkState::Unavailable => {
                CheckoutAdmissionDecision::Refused(CheckoutAdmissionRefusal::Unavailable)
            }
            CheckoutAdmissionLinkState::Resolved(record) if record.admission_epoch <= 0 => {
                CheckoutAdmissionDecision::Refused(CheckoutAdmissionRefusal::Unavailable)
            }
            CheckoutAdmissionLinkState::Resolved(record) => match record.admission {
                ProviderExecutionAdmission::Settling => {
                    CheckoutAdmissionDecision::Refused(CheckoutAdmissionRefusal::Settling)
                }
                ProviderExecutionAdmission::Closed => {
                    CheckoutAdmissionDecision::Refused(CheckoutAdmissionRefusal::Closed)
                }
                ProviderExecutionAdmission::Open => {
                    if stored_epoch == 0 {
                        CheckoutAdmissionDecision::Admitted {
                            epoch: record.admission_epoch,
                            adopt_unobserved_epoch: true,
                        }
                    } else if stored_epoch == record.admission_epoch {
                        CheckoutAdmissionDecision::Admitted {
                            epoch: record.admission_epoch,
                            adopt_unobserved_epoch: false,
                        }
                    } else {
                        CheckoutAdmissionDecision::Refused(CheckoutAdmissionRefusal::EpochMismatch)
                    }
                }
            },
        },
    }
}

/// Checkout operation a payment collection is linked to, if any.
///
/// This is the same `payment_collections.metadata -> checkout.operation_id`
/// link the database guard read before the claim gate replaced it, so the two
/// implementations cannot disagree about which checkout fences a collection.
pub fn checkout_operation_id_from_metadata(metadata: &serde_json::Value) -> Option<Uuid> {
    metadata
        .get("checkout")
        .and_then(|checkout| checkout.get("operation_id"))
        .and_then(|operation_id| operation_id.as_str())
        .and_then(|operation_id| Uuid::parse_str(operation_id.trim()).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admission_reply_must_bind_exact_tenant_operation_and_positive_epoch() {
        let tenant_id = Uuid::new_v4();
        let checkout_operation_id = Uuid::new_v4();
        let request = ReadCheckoutExecutionAdmissionRequest {
            checkout_operation_id,
        };
        let mut response = CheckoutExecutionAdmissionRecord {
            tenant_id,
            checkout_operation_id,
            admission: ProviderExecutionAdmission::Open,
            admission_epoch: 7,
        };
        assert!(
            validate_checkout_execution_admission_record(tenant_id, &request, &response).is_ok()
        );
        response.tenant_id = Uuid::new_v4();
        assert!(
            validate_checkout_execution_admission_record(tenant_id, &request, &response).is_err()
        );
        response.tenant_id = tenant_id;
        response.checkout_operation_id = Uuid::new_v4();
        assert!(
            validate_checkout_execution_admission_record(tenant_id, &request, &response).is_err()
        );
        response.checkout_operation_id = checkout_operation_id;
        response.admission_epoch = 0;
        assert!(
            validate_checkout_execution_admission_record(tenant_id, &request, &response).is_err()
        );
        assert_eq!(
            decide_checkout_admission_claim(
                CheckoutAdmissionLinkState::Resolved(response),
                Some(ProviderExecutionEffect::Extending),
                0
            ),
            CheckoutAdmissionDecision::Refused(CheckoutAdmissionRefusal::Unavailable)
        );
    }
}

/// A native transaction participant for the checkout journal's admission fence.
/// `T` is an opaque borrowed transaction owned by the caller; the portable
/// contract cannot open or commit a separate transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StampCheckoutPaymentAdmissionRequest {
    pub checkout_operation_id: Uuid,
    pub cart_id: Uuid,
    pub admission_epoch: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StampedCheckoutPaymentAdmission {
    pub tenant_id: Uuid,
    pub request: StampCheckoutPaymentAdmissionRequest,
    pub stamped_provider_operations: u64,
}

#[async_trait]
pub trait CheckoutPaymentAdmissionFencePort<T: Send + Sync>: Send + Sync {
    async fn stamp_admission(
        &self,
        transaction: &T,
        context: PortContext,
        request: StampCheckoutPaymentAdmissionRequest,
    ) -> Result<StampedCheckoutPaymentAdmission, PortError>;
}

pub fn validate_stamped_checkout_payment_admission(
    tenant_id: Uuid,
    request: &StampCheckoutPaymentAdmissionRequest,
    result: &StampedCheckoutPaymentAdmission,
) -> Result<(), PortError> {
    if tenant_id.is_nil()
        || request.checkout_operation_id.is_nil()
        || request.cart_id.is_nil()
        || request.admission_epoch <= 0
        || result.tenant_id != tenant_id
        || result.request != *request
    {
        return Err(PortError::invariant_violation(
            "payment.checkout_admission_fence_unverified",
            "Payment did not confirm the exact checkout admission fence",
        ));
    }
    Ok(())
}
