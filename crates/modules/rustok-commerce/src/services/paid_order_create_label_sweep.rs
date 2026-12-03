use std::collections::HashMap;

use rustok_fulfillment::providers::FulfillmentProviderRegistry;
use rustok_fulfillment::{
    FulfillmentError, FulfillmentProviderOperationJournal, PendingCreateLabelSweepEntry,
};
use rustok_order::{OrderError, OrderService};
use sea_orm::DatabaseConnection;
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
    fulfillment_provider_registry: FulfillmentProviderRegistry,
}

impl PaidOrderCreateLabelSweepService {
    pub fn new(
        db: DatabaseConnection,
        fulfillment_provider_registry: FulfillmentProviderRegistry,
    ) -> Self {
        Self {
            db,
            fulfillment_provider_registry,
        }
    }

    pub async fn process_pending_once(
        &self,
        limit: u64,
    ) -> Result<PaidOrderCreateLabelSweepReport, sea_orm::DbErr> {
        tracing::debug!(
            boundary = "commerce_paid_order_create_label_sweep",
            limit,
            "processing pending paid order create label operations"
        );
        let limit = limit.clamp(1, 500);
        let journal = FulfillmentProviderOperationJournal::new(self.db.clone());
        let recovery = FulfillmentCreateLabelRecoveryService::new(self.db.clone())
            .with_provider_registry(self.fulfillment_provider_registry.clone());

        let mut report = PaidOrderCreateLabelSweepReport::default();
        let mut cursor = None;

        while report.dispatched + report.failed < limit {
            let page = journal
                .list_pending_create_label_operations(cursor, 500)
                .await
                .map_err(|error| match error {
                    FulfillmentError::Database(db_error) => db_error,
                    other => sea_orm::DbErr::Custom(other.to_string()),
                })?;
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
                        .map_err(|error| match error {
                            OrderError::Database(db_error) => db_error,
                            other => sea_orm::DbErr::Custom(other.to_string()),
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

                match recovery.retry(operation.tenant_id, operation.id).await {
                    Ok(_) => report.dispatched += 1,
                    Err(error) => {
                        report.failed += 1;
                        tracing::warn!(
                            tenant_id = %operation.tenant_id,
                            order_id = %operation.order_id,
                            fulfillment_id = %operation.fulfillment_id,
                            operation_id = %operation.id,
                            provider_id = %operation.provider_id,
                            error = %error,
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
