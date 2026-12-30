use crate::PaymentCollectionStatusSnapshot;
use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

#[async_trait]
pub trait CheckoutPaymentCompensationPort: Send + Sync {
    async fn compensate_checkout_payment(
        &self,
        context: PortContext,
        request: CheckoutPaymentCompensationRequest,
    ) -> Result<Option<PaymentCollectionStatusSnapshot>, PortError>;
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CheckoutPaymentCompensationRequest {
    pub checkout_operation_id: Uuid,
    /// The checkout cart, which scopes the lookup below when the journal has not
    /// recorded the collection binding yet.
    pub cart_id: Uuid,
    pub collection_id: Option<Uuid>,
    pub reason: Option<String>,
    pub metadata: Value,
}

/// Preserve only the defined compensation machine codes, never arbitrary provider text.
pub fn checkout_payment_compensation_error_code(code: &str) -> &'static str {
    match code {
        "payment.cart_id_nil" => "payment.cart_id_nil",
        "payment.checkout_compensation_causation_invalid" => {
            "payment.checkout_compensation_causation_invalid"
        }
        "payment.checkout_compensation_commit_checkpoint_failed" => {
            "payment.checkout_compensation_commit_checkpoint_failed"
        }
        "payment.checkout_compensation_encoding_failed" => {
            "payment.checkout_compensation_encoding_failed"
        }
        "payment.checkout_compensation_identity_invalid" => {
            "payment.checkout_compensation_identity_invalid"
        }
        "payment.checkout_compensation_manual_reconciliation" => {
            "payment.checkout_compensation_manual_reconciliation"
        }
        "payment.checkout_compensation_metadata_invalid" => {
            "payment.checkout_compensation_metadata_invalid"
        }
        "payment.checkout_compensation_provider_checkpoint_failed" => {
            "payment.checkout_compensation_provider_checkpoint_failed"
        }
        "payment.checkout_compensation_provider_failure_checkpoint_failed" => {
            "payment.checkout_compensation_provider_failure_checkpoint_failed"
        }
        "payment.checkout_compensation_provider_identity_conflict" => {
            "payment.checkout_compensation_provider_identity_conflict"
        }
        "payment.checkout_compensation_provider_result_encoding_failed" => {
            "payment.checkout_compensation_provider_result_encoding_failed"
        }
        "payment.checkout_compensation_provider_state_conflict" => {
            "payment.checkout_compensation_provider_state_conflict"
        }
        "payment.checkout_compensation_state_conflict" => {
            "payment.checkout_compensation_state_conflict"
        }
        "payment.checkout_compensation_validation" => "payment.checkout_compensation_validation",
        "payment.checkout_operation_id_nil" => "payment.checkout_operation_id_nil",
        "payment.collection_id_nil" => "payment.collection_id_nil",
        "payment.collection_not_found" => "payment.collection_not_found",
        "payment.database_unavailable" => "payment.database_unavailable",
        "payment.invalid_transition" => "payment.invalid_transition",
        "payment.payment_not_found" => "payment.payment_not_found",
        "payment.provider_invalid_response" => "payment.provider_invalid_response",
        "payment.provider_not_configured" => "payment.provider_not_configured",
        "payment.provider_outcome_unknown" => "payment.provider_outcome_unknown",
        "payment.provider_rejected" => "payment.provider_rejected",
        "payment.provider_unavailable" => "payment.provider_unavailable",
        "payment.refund_not_found" => "payment.refund_not_found",
        "payment.tenant_id_invalid" => "payment.tenant_id_invalid",
        "payment.tenant_id_nil" => "payment.tenant_id_nil",
        "payment.validation" => "payment.validation",
        "port.deadline_required" => "port.deadline_required",
        "port.idempotency_key_required" => "port.idempotency_key_required",
        _ => "payment.checkout_compensation_boundary_error",
    }
}
