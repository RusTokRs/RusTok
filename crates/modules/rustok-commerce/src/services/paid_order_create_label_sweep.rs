use std::collections::HashMap;

use rustok_api::PortError;
use rustok_fulfillment_ports::{
    PAID_LABEL_SWEEP_PAGE_LIMIT, PaidOrderLabelRecoveryPort, PaidOrderLabelSweepRequest,
    PendingCreateLabelSweepEntry, validate_paid_label_sweep_page,
};
use rustok_order::OrderService;
use sea_orm::DatabaseConnection;
use std::sync::Arc;
use uuid::Uuid;

use super::FulfillmentCreateLabelRecoveryService;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PaidOrderCreateLabelSweepReport {
    pub examined: u64,
    pub dispatched: u64,
    pub skipped_unpaid: u64,
    pub failed: u64,
}

/// Bounded recovery sweep for durable create-label operations whose paid-order
/// event was delayed, dropped by an in-memory transport, or delivered while the
/// listener was unavailable.
#[derive(Clone)]
pub struct PaidOrderCreateLabelSweepService {
    db: DatabaseConnection,
    port: Arc<dyn PaidOrderLabelRecoveryPort>,
}

impl PaidOrderCreateLabelSweepService {
    pub fn new(db: DatabaseConnection, port: Arc<dyn PaidOrderLabelRecoveryPort>) -> Self {
        Self { db, port }
    }

    pub async fn process_pending_once(
        &self,
        limit: u64,
    ) -> Result<PaidOrderCreateLabelSweepReport, PortError> {
        tracing::debug!(
            boundary = "commerce_paid_order_create_label_sweep",
            limit,
            "processing pending paid order create label operations"
        );
        let limit = limit.clamp(1, 500);
        let recovery = FulfillmentCreateLabelRecoveryService::new(self.port.clone());

        let mut report = PaidOrderCreateLabelSweepReport::default();
        let mut cursor = None;

        while report.dispatched + report.failed < limit {
            let request = PaidOrderLabelSweepRequest {
                after: cursor,
                limit: PAID_LABEL_SWEEP_PAGE_LIMIT,
            };
            let page = self.port.list_pending_sweep_page(request.clone()).await?;
            validate_paid_label_sweep_page(&request, &page)?;
            if page.entries.is_empty() {
                break;
            }

            let mut order_ids_by_tenant: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
            for entry in &page.entries {
                if let PendingCreateLabelSweepEntry::Ready(operation) = entry {
                    order_ids_by_tenant
                        .entry(operation.tenant_id)
                        .or_default()
                        .push(operation.order_id);
                }
            }

            let mut paid_orders_by_tenant = HashMap::with_capacity(order_ids_by_tenant.len());
            for (tenant_id, order_ids) in order_ids_by_tenant {
                let paid_ids =
                    OrderService::filter_paid_order_ids_with_db(&self.db, tenant_id, &order_ids)
                        .await
                        .map_err(|_| {
                            PortError::unavailable(
                                "order.paid_label_admission_unavailable",
                                "order payment admission is temporarily unavailable",
                            )
                        })?;
                paid_orders_by_tenant.insert(tenant_id, paid_ids);
            }

            for entry in page.entries {
                if report.dispatched + report.failed >= limit {
                    break;
                }
                report.examined += 1;
                let operation = match entry {
                    PendingCreateLabelSweepEntry::Orphan {
                        id,
                        tenant_id,
                        fulfillment_id,
                    } => {
                        report.failed += 1;
                        tracing::error!(
                            tenant_id = %tenant_id,
                            fulfillment_id = %fulfillment_id,
                            operation_id = %id,
                            "Create-label operation references a missing tenant-scoped fulfillment"
                        );
                        continue;
                    }
                    PendingCreateLabelSweepEntry::Ready(operation) => operation,
                };
                let is_paid = paid_orders_by_tenant
                    .get(&operation.tenant_id)
                    .is_some_and(|paid_ids| paid_ids.contains(&operation.order_id));
                if !is_paid {
                    report.skipped_unpaid += 1;
                    continue;
                }

                match recovery.retry(operation.clone()).await {
                    Ok(_) => report.dispatched += 1,
                    Err(_error) => {
                        report.failed += 1;
                        tracing::warn!(
                            tenant_id = %operation.tenant_id,
                            order_id = %operation.order_id,
                            fulfillment_id = %operation.fulfillment_id,
                            operation_id = %operation.id,
                            "Paid-order create-label recovery sweep could not dispatch operation"
                        );
                    }
                }
            }

            let Some(next_cursor) = page.next_cursor else {
                break;
            };
            cursor = Some(next_cursor);
        }

        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_defaults_to_zero() {
        assert_eq!(
            PaidOrderCreateLabelSweepReport::default(),
            PaidOrderCreateLabelSweepReport {
                examined: 0,
                dispatched: 0,
                skipped_unpaid: 0,
                failed: 0,
            }
        );
    }

    #[test]
    fn limit_is_bounded_by_service_contract() {
        assert_eq!(0_u64.clamp(1, 500), 1);
        assert_eq!(10_000_u64.clamp(1, 500), 500);
    }
}
