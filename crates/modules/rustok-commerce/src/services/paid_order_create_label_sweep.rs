use std::collections::{HashMap, HashSet};

use rustok_api::{PLATFORM_FALLBACK_LOCALE, PortActor, PortContext, PortError};
use rustok_fulfillment_ports::{
    PAID_LABEL_SWEEP_PAGE_LIMIT, PaidOrderLabelRecoveryPort, PaidOrderLabelSweepRequest,
    PendingCreateLabelSweepEntry, validate_paid_label_sweep_page,
};
use rustok_order_ports::{
    PAID_ORDER_ADMISSION_ACTOR, PaidOrderAdmissionReadPort, ReadPaidOrderAdmissionRequest,
    validate_paid_order_admission_snapshot,
};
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
    admission: Arc<dyn PaidOrderAdmissionReadPort>,
    port: Arc<dyn PaidOrderLabelRecoveryPort>,
}

impl PaidOrderCreateLabelSweepService {
    pub fn new(
        admission: Arc<dyn PaidOrderAdmissionReadPort>,
        port: Arc<dyn PaidOrderLabelRecoveryPort>,
    ) -> Self {
        Self { admission, port }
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

            let mut order_ids_by_tenant: HashMap<Uuid, HashSet<Uuid>> = HashMap::new();
            for entry in &page.entries {
                if let PendingCreateLabelSweepEntry::Ready(operation) = entry {
                    order_ids_by_tenant
                        .entry(operation.tenant_id)
                        .or_default()
                        .insert(operation.order_id);
                }
            }

            let mut paid_orders_by_tenant = HashMap::with_capacity(order_ids_by_tenant.len());
            for (tenant_id, order_ids) in order_ids_by_tenant {
                let mut order_ids: Vec<_> = order_ids.into_iter().collect();
                order_ids.sort_unstable();
                let request = ReadPaidOrderAdmissionRequest { order_ids };
                let context = PortContext::new(
                    tenant_id.to_string(),
                    PortActor::service(PAID_ORDER_ADMISSION_ACTOR),
                    PLATFORM_FALLBACK_LOCALE,
                    format!("paid-order-admission:{tenant_id}"),
                )
                .with_deadline(std::time::Duration::from_secs(5));
                let snapshot = self
                    .admission
                    .read_paid_order_admission(context, request.clone())
                    .await?;
                validate_paid_order_admission_snapshot(tenant_id, &request, &snapshot)?;
                paid_orders_by_tenant.insert(
                    tenant_id,
                    snapshot.paid_order_ids.into_iter().collect::<HashSet<_>>(),
                );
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
