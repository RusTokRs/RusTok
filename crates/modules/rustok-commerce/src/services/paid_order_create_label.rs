use super::fulfillment_create_label_recovery::paid_label_context;
use async_trait::async_trait;
use rustok_core::events::{DomainEvent, EventEnvelope, EventHandler, HandlerResult};
use rustok_fulfillment_ports::{PaidOrderLabelRecoveryPort, validate_paid_order_label_queue};
use std::sync::Arc;
use uuid::Uuid;

use super::FulfillmentCreateLabelRecoveryService;

/// Executes durable checkout create-label operations only after the parent order is paid.
///
/// The database owns enqueueing and payment guards. This listener is only an execution trigger:
/// replayed order events skip committed operations, while unknown provider outcomes remain in the
/// reconciliation queue and are never invoked a second time automatically.
#[derive(Clone)]
pub(crate) struct PaidOrderCreateLabelHandler {
    port: Arc<dyn PaidOrderLabelRecoveryPort>,
}

impl PaidOrderCreateLabelHandler {
    pub(crate) fn new(port: Arc<dyn PaidOrderLabelRecoveryPort>) -> Self {
        Self { port }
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
        let operations = self
            .port
            .list_pending_for_order(paid_label_context(tenant_id, order_id), order_id)
            .await
            .map_err(|_| {
                rustok_core::Error::External(
                    "paid-order label queue temporarily unavailable".into(),
                )
            })?;
        validate_paid_order_label_queue(tenant_id, order_id, &operations).map_err(|_| {
            rustok_core::Error::External("paid-order label queue response is inconsistent".into())
        })?;
        if operations.is_empty() {
            return Ok(());
        }

        let recovery = FulfillmentCreateLabelRecoveryService::new(self.port.clone());
        let mut failures = 0_u64;
        for operation in operations {
            match recovery.retry(operation.clone()).await {
                Ok(_) => {
                    tracing::info!(
                        tenant_id = %tenant_id,
                        order_id = %order_id,
                        fulfillment_id = %operation.fulfillment_id,
                        operation_id = %operation.id,
                        "Checkout fulfillment label operation committed after payment"
                    );
                }
                Err(_error) => {
                    tracing::warn!(
                        tenant_id = %tenant_id,
                        order_id = %order_id,
                        fulfillment_id = %operation.fulfillment_id,
                        operation_id = %operation.id,
                        "Checkout fulfillment label operation requires retry or reconciliation"
                    );
                    failures += 1;
                }
            }
        }

        if failures == 0 {
            Ok(())
        } else {
            Err(rustok_core::Error::External(format!(
                "failed to dispatch {failures} paid-order create-label operations"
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

    struct QueueProbe {
        row: rustok_fulfillment_ports::PendingCreateLabelOperation,
        retries: std::sync::atomic::AtomicUsize,
    }
    #[async_trait]
    impl PaidOrderLabelRecoveryPort for QueueProbe {
        async fn list_pending_for_order(
            &self,
            _context: rustok_api::PortContext,
            _order: Uuid,
        ) -> Result<Vec<rustok_fulfillment_ports::PendingCreateLabelOperation>, rustok_api::PortError>
        {
            Ok(vec![self.row.clone()])
        }
        async fn list_pending_sweep_page(
            &self,
            _request: rustok_fulfillment_ports::PaidOrderLabelSweepRequest,
        ) -> Result<rustok_fulfillment_ports::PendingCreateLabelOperationsPage, rustok_api::PortError>
        {
            Err(rustok_api::PortError::unavailable(
                "test.unavailable",
                "unavailable",
            ))
        }
        async fn retry_pending_label(
            &self,
            _context: rustok_api::PortContext,
            _operation: rustok_fulfillment_ports::PendingCreateLabelOperation,
        ) -> Result<rustok_fulfillment_ports::FulfillmentResponse, rustok_api::PortError> {
            self.retries
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(rustok_api::PortError::unavailable(
                "test.unavailable",
                "unavailable",
            ))
        }
    }
    #[tokio::test]
    async fn selected_event_queue_cannot_dispatch_a_foreign_order() {
        let tenant = Uuid::new_v4();
        let order = Uuid::new_v4();
        let selected = Arc::new(QueueProbe {
            row: rustok_fulfillment_ports::PendingCreateLabelOperation {
                id: Uuid::new_v4(),
                tenant_id: tenant,
                fulfillment_id: Uuid::new_v4(),
                order_id: order,
                provider_id: "manual".into(),
                status: "pending".into(),
                created_at: chrono::Utc::now().fixed_offset(),
            },
            retries: std::sync::atomic::AtomicUsize::new(0),
        });
        let handler = PaidOrderCreateLabelHandler::new(selected.clone());
        assert!(
            handler
                .dispatch_order(tenant, Uuid::new_v4())
                .await
                .is_err()
        );
        assert_eq!(
            selected.retries.load(std::sync::atomic::Ordering::SeqCst),
            0
        );
        assert!(handler.dispatch_order(tenant, order).await.is_err());
        assert_eq!(
            selected.retries.load(std::sync::atomic::Ordering::SeqCst),
            1
        );
    }

    #[tokio::test]
    async fn handles_only_paid_order_status_transitions() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite should connect");
        let handler = PaidOrderCreateLabelHandler::new(
            rustok_fulfillment::in_process_paid_order_label_recovery_port(
                db,
                rustok_fulfillment::providers::FulfillmentProviderRegistry::with_manual_provider(),
            ),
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
