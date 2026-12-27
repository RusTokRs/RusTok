use rustok_api::{PortActor, PortContext, PortError};
use rustok_fulfillment_ports::{
    PAID_LABEL_RECOVERY_ACTOR, PaidOrderLabelRecoveryPort, PendingCreateLabelOperation,
    validate_paid_label_operation,
};
use std::sync::Arc;
use uuid::Uuid;

use super::fulfillment_orchestration::{
    FulfillmentOrchestrationError, FulfillmentOrchestrationResult,
};

/// Paid-order workers use the same selected authority for discovery and retry.
/// The saved idempotency key remains exclusively inside the owner journal.
pub struct FulfillmentCreateLabelRecoveryService {
    port: Arc<dyn PaidOrderLabelRecoveryPort>,
}

pub(super) fn paid_label_context(tenant_id: Uuid, identity: Uuid) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::service(PAID_LABEL_RECOVERY_ACTOR),
        "und",
        format!("commerce-paid-order-label-recovery:{identity}"),
    )
    .with_deadline(std::time::Duration::from_secs(30))
}

impl FulfillmentCreateLabelRecoveryService {
    pub fn new(port: Arc<dyn PaidOrderLabelRecoveryPort>) -> Self {
        Self { port }
    }

    pub async fn retry(
        &self,
        operation: PendingCreateLabelOperation,
    ) -> FulfillmentOrchestrationResult<crate::dto::FulfillmentResponse> {
        validate_paid_label_operation(&operation).map_err(FulfillmentOrchestrationError::Owner)?;
        let context = paid_label_context(operation.tenant_id, operation.id);
        let expected = (
            operation.tenant_id,
            operation.order_id,
            operation.fulfillment_id,
        );
        let result = self
            .port
            .retry_pending_label(context, operation)
            .await
            .map_err(FulfillmentOrchestrationError::Owner)?;
        if (result.tenant_id, result.order_id, result.id) != expected {
            return Err(FulfillmentOrchestrationError::Owner(
                PortError::invariant_violation(
                    "fulfillment.paid_label_reply_unverified",
                    "paid label recovery returned an inconsistent identity",
                ),
            ));
        }
        Ok(result)
    }
}
