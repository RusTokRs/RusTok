//! Local persistence recovery uses the host-selected Fulfillment owner.
//! The owner reads the retained journal and commits local progress, native stock,
//! and the provider checkpoint together. Commerce never reconstructs a fallback.
use super::fulfillment_orchestration::{
    FulfillmentOrchestrationError, FulfillmentOrchestrationResult,
};
use crate::dto::FulfillmentResponse;
use rustok_api::PortContext;
use rustok_fulfillment_ports::{
    FulfillmentAdminCommandPort, RetryLocalFulfillmentPersistenceRequest,
};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone)]
pub struct FulfillmentReconciliationService {
    commands: Arc<dyn FulfillmentAdminCommandPort>,
}

impl FulfillmentReconciliationService {
    pub fn new(commands: Arc<dyn FulfillmentAdminCommandPort>) -> Self {
        Self { commands }
    }

    /// Do not call the carrier or substitute local persistence if the owner refuses.
    pub async fn retry_local_persistence(
        &self,
        context: PortContext,
        operation_id: Uuid,
    ) -> FulfillmentOrchestrationResult<FulfillmentResponse> {
        if operation_id.is_nil() {
            return Err(FulfillmentOrchestrationError::Validation(
                "operation_id must not be nil".into(),
            ));
        }
        if Uuid::parse_str(context.tenant_id.trim())
            .ok()
            .is_none_or(|id| id.is_nil())
        {
            return Err(FulfillmentOrchestrationError::Validation(
                "tenant_id must be a non-nil UUID".into(),
            ));
        }
        self.commands
            .retry_local_persistence(
                context,
                RetryLocalFulfillmentPersistenceRequest { operation_id },
            )
            .await
            .map_err(FulfillmentOrchestrationError::Owner)
    }
}

#[cfg(test)]
mod tests;
