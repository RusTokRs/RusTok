use rustok_api::{PortActor, PortContext};
use rustok_fulfillment::RetryCreateLabelRequest;
use rustok_fulfillment::in_process_fulfillment_admin_create_command_port;
use rustok_fulfillment::providers::FulfillmentProviderRegistry;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use super::fulfillment_orchestration::{
    FulfillmentOrchestrationError, FulfillmentOrchestrationResult,
};

/// Adapter for the paid-order workers that enumerate the embedded owner journal.
/// The mounted admin route uses the host-selected command port directly.
pub struct FulfillmentCreateLabelRecoveryService {
    db: DatabaseConnection,
    fulfillment_provider_registry: FulfillmentProviderRegistry,
}

impl FulfillmentCreateLabelRecoveryService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            fulfillment_provider_registry: FulfillmentProviderRegistry::with_manual_provider(),
        }
    }

    pub fn with_provider_registry(
        mut self,
        fulfillment_provider_registry: FulfillmentProviderRegistry,
    ) -> Self {
        self.fulfillment_provider_registry = fulfillment_provider_registry;
        self
    }

    pub async fn retry(
        &self,
        tenant_id: Uuid,
        operation_id: Uuid,
    ) -> FulfillmentOrchestrationResult<crate::dto::FulfillmentResponse> {
        let context = PortContext::new(
            tenant_id.to_string(),
            PortActor::service("commerce-paid-order-label-recovery"),
            "und",
            format!("commerce-paid-order-label-recovery:{operation_id}"),
        )
        .with_deadline(std::time::Duration::from_secs(30));
        in_process_fulfillment_admin_create_command_port(
            self.db.clone(),
            self.fulfillment_provider_registry.clone(),
        )
        .retry_create_label(context, RetryCreateLabelRequest { operation_id })
        .await
        .map_err(FulfillmentOrchestrationError::Owner)
    }
}
