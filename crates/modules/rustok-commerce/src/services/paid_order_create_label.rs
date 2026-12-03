use async_trait::async_trait;
use rustok_core::events::{DomainEvent, EventEnvelope, EventHandler, HandlerResult};
use rustok_fulfillment::providers::FulfillmentProviderRegistry;
use rustok_fulfillment::{FulfillmentError, FulfillmentProviderOperationJournal};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use super::FulfillmentCreateLabelRecoveryService;

/// Executes durable checkout create-label operations only after the parent order is paid.
///
/// The database owns enqueueing and payment guards. This listener is only an execution trigger:
/// replayed order events skip committed operations, while unknown provider outcomes remain in the
/// reconciliation queue and are never invoked a second time automatically.
#[derive(Clone)]
pub(crate) struct PaidOrderCreateLabelHandler {
    db: DatabaseConnection,
    fulfillment_provider_registry: FulfillmentProviderRegistry,
}

impl PaidOrderCreateLabelHandler {
    pub(crate) fn new(
        db: DatabaseConnection,
        fulfillment_provider_registry: FulfillmentProviderRegistry,
    ) -> Self {
        Self {
            db,
            fulfillment_provider_registry,
        }
    }

    async fn dispatch_order(&self, tenant_id: Uuid, order_id: Uuid) -> HandlerResult {
        if tenant_id.is_nil() || order_id.is_nil() {
            return Ok(());
        }
        tracing::debug!(
            boundary = "commerce_paid_order_create_label",
            %tenant_id,
            %order_id,
            "dispatching paid order create label operations"
        );
        let operations = FulfillmentProviderOperationJournal::new(self.db.clone())
            .list_pending_create_label_for_order(tenant_id, order_id)
            .await
            .map_err(|error| match error {
                FulfillmentError::Database(db_error) => rustok_core::Error::Database(db_error),
                other => rustok_core::Error::External(other.to_string()),
            })?;
        if operations.is_empty() {
            return Ok(());
        }

        let recovery = FulfillmentCreateLabelRecoveryService::new(self.db.clone())
            .with_provider_registry(self.fulfillment_provider_registry.clone());
        let mut failures = Vec::new();
        for operation in operations {
            match recovery.retry(tenant_id, operation.id).await {
                Ok(_) => {
                    tracing::info!(
                        tenant_id = %tenant_id,
                        order_id = %order_id,
                        fulfillment_id = %operation.fulfillment_id,
                        operation_id = %operation.id,
                        provider_id = %operation.provider_id,
                        "Checkout fulfillment label operation committed after payment"
                    );
                }
                Err(error) => {
                    tracing::warn!(
                        tenant_id = %tenant_id,
                        order_id = %order_id,
                        fulfillment_id = %operation.fulfillment_id,
                        operation_id = %operation.id,
                        provider_id = %operation.provider_id,
                        error = %error,
                        "Checkout fulfillment label operation requires retry or reconciliation"
                    );
                    failures.push(format!("{}: {error}", operation.id));
                }
            }
        }

        if failures.is_empty() {
            Ok(())
        } else {
            Err(rustok_core::Error::External(format!(
                "failed to dispatch one or more paid-order create-label operations: {}",
                failures.join("; ")
            )))
        }
    }
}

#[async_trait]
impl EventHandler for PaidOrderCreateLabelHandler {
    fn name(&self) -> &'static str {
        "commerce_paid_order_create_label"
    }

    fn handles(&self, event: &DomainEvent) -> bool {
        matches!(
            event,
            DomainEvent::OrderStatusChanged { new_status, .. } if new_status == "paid"
        )
    }

    async fn handle(&self, envelope: &EventEnvelope) -> HandlerResult {
        let DomainEvent::OrderStatusChanged {
            order_id,
            new_status,
            ..
        } = &envelope.event
        else {
            return Ok(());
        };
        if new_status != "paid" {
            return Ok(());
        }

        self.dispatch_order(envelope.tenant_id, *order_id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::Database;

    #[tokio::test]
    async fn handles_only_paid_order_status_transitions() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite should connect");
        let handler = PaidOrderCreateLabelHandler::new(
            db,
            FulfillmentProviderRegistry::with_manual_provider(),
        );
        let order_id = Uuid::new_v4();

        assert!(handler.handles(&DomainEvent::OrderStatusChanged {
            order_id,
            old_status: "confirmed".to_string(),
            new_status: "paid".to_string(),
        }));
        assert!(!handler.handles(&DomainEvent::OrderStatusChanged {
            order_id,
            old_status: "paid".to_string(),
            new_status: "shipped".to_string(),
        }));
        assert!(!handler.handles(&DomainEvent::OrderPlaced {
            order_id,
            customer_id: None,
            total: 0,
            currency: "USD".to_string(),
        }));
    }
}
