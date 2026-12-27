use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, FixedOffset};
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::FulfillmentResponse;

pub const PAID_LABEL_SWEEP_PAGE_LIMIT: u64 = 500;
pub const PAID_LABEL_RECOVERY_ACTOR: &str = "commerce-paid-order-label-recovery";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingCreateLabelOperation {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub fulfillment_id: Uuid,
    pub order_id: Uuid,
    pub provider_id: String,
    pub status: String,
    pub created_at: DateTime<FixedOffset>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PendingCreateLabelSweepEntry {
    Ready(PendingCreateLabelOperation),
    Orphan {
        id: Uuid,
        tenant_id: Uuid,
        fulfillment_id: Uuid,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingCreateLabelOperationsPage {
    pub entries: Vec<PendingCreateLabelSweepEntry>,
    pub next_cursor: Option<(DateTime<FixedOffset>, Uuid)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaidOrderLabelSweepRequest {
    pub after: Option<(DateTime<FixedOffset>, Uuid)>,
    pub limit: u64,
}

/// Trusted native host-worker capability. The selected authority owns both
/// the projected discovery queue and retained-key retry; it never exports raw
/// provider requests/results or journal keys. The cross-tenant sweep operation
/// is a worker-only capability, not a tenant port or brokered/remote endpoint.
#[async_trait]
pub trait PaidOrderLabelRecoveryPort: Send + Sync {
    async fn list_pending_for_order(
        &self,
        context: PortContext,
        order_id: Uuid,
    ) -> Result<Vec<PendingCreateLabelOperation>, PortError>;
    async fn list_pending_sweep_page(
        &self,
        request: PaidOrderLabelSweepRequest,
    ) -> Result<PendingCreateLabelOperationsPage, PortError>;
    /// Recheck immutable operation, tenant, fulfillment and parent order at the
    /// owner before retrying under the saved key. Concurrent committed replay
    /// is allowed; a new carrier invocation is not authorized by discovery.
    async fn retry_pending_label(
        &self,
        context: PortContext,
        operation: PendingCreateLabelOperation,
    ) -> Result<FulfillmentResponse, PortError>;
}

#[derive(Clone, Default)]
pub struct PaidOrderLabelRecoveryBinding {
    port: Option<Arc<dyn PaidOrderLabelRecoveryPort>>,
}
impl PaidOrderLabelRecoveryBinding {
    pub fn register(&mut self, port: Arc<dyn PaidOrderLabelRecoveryPort>) -> Result<(), PortError> {
        if self.port.is_some() {
            return Err(PortError::conflict(
                "fulfillment.paid_label_recovery_already_registered",
                "paid label recovery authority is already registered",
            ));
        }
        self.port = Some(port);
        Ok(())
    }
    pub fn port(&self) -> Option<Arc<dyn PaidOrderLabelRecoveryPort>> {
        self.port.clone()
    }
}

fn inconsistent_queue() -> PortError {
    PortError::invariant_violation(
        "fulfillment.paid_label_queue_unverified",
        "paid label queue response is inconsistent",
    )
}

pub fn validate_paid_label_operation(
    operation: &PendingCreateLabelOperation,
) -> Result<(), PortError> {
    if operation.id.is_nil()
        || operation.tenant_id.is_nil()
        || operation.fulfillment_id.is_nil()
        || operation.order_id.is_nil()
        || operation.provider_id.trim().is_empty()
        || !matches!(operation.status.as_str(), "pending" | "provider_error")
    {
        return Err(inconsistent_queue());
    }
    Ok(())
}

pub fn validate_paid_order_label_queue(
    tenant_id: Uuid,
    order_id: Uuid,
    rows: &[PendingCreateLabelOperation],
) -> Result<(), PortError> {
    let mut ids = HashSet::new();
    let mut previous = None;
    for row in rows {
        validate_paid_label_operation(row)?;
        let key = (row.created_at, row.id);
        if row.tenant_id != tenant_id
            || row.order_id != order_id
            || !ids.insert(row.id)
            || previous.is_some_and(|old| key <= old)
        {
            return Err(inconsistent_queue());
        }
        previous = Some(key);
    }
    Ok(())
}

/// Validate the complete bounded page before scheduling any carrier effect.
/// Orphan rows retain only diagnostic identity, never an executable order.
pub fn validate_paid_label_sweep_page(
    request: &PaidOrderLabelSweepRequest,
    page: &PendingCreateLabelOperationsPage,
) -> Result<(), PortError> {
    if request.limit == 0
        || request.limit > PAID_LABEL_SWEEP_PAGE_LIMIT
        || page.entries.len() as u64 > request.limit
    {
        return Err(inconsistent_queue());
    }
    let mut ids = HashSet::new();
    let mut previous = request.after;
    let mut last_id = None;
    for entry in &page.entries {
        let id = match entry {
            PendingCreateLabelSweepEntry::Ready(row) => {
                validate_paid_label_operation(row)?;
                let key = (row.created_at, row.id);
                if previous.is_some_and(|old| key <= old) {
                    return Err(inconsistent_queue());
                }
                previous = Some(key);
                row.id
            }
            PendingCreateLabelSweepEntry::Orphan {
                id,
                tenant_id,
                fulfillment_id,
            } => {
                if id.is_nil() || tenant_id.is_nil() || fulfillment_id.is_nil() {
                    return Err(inconsistent_queue());
                }
                *id
            }
        };
        if !ids.insert(id) || request.after.is_some_and(|(_, old)| old == id) {
            return Err(inconsistent_queue());
        }
        last_id = Some(id);
    }
    if let Some(next) = page.next_cursor {
        if page.entries.len() as u64 != request.limit
            || last_id != Some(next.1)
            || request.after.is_some_and(|old| next <= old)
            || previous.is_some_and(|old| next < old)
            || matches!(page.entries.last(), Some(PendingCreateLabelSweepEntry::Ready(row)) if next != (row.created_at, row.id))
        {
            return Err(inconsistent_queue());
        }
    } else if page.entries.len() as u64 == request.limit {
        // Native keyset scanning always returns a next cursor for a full page.
        return Err(inconsistent_queue());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(tenant: Uuid, order: Uuid, at: DateTime<FixedOffset>) -> PendingCreateLabelOperation {
        PendingCreateLabelOperation {
            id: Uuid::new_v4(),
            tenant_id: tenant,
            fulfillment_id: Uuid::new_v4(),
            order_id: order,
            provider_id: "manual".into(),
            status: "pending".into(),
            created_at: at,
        }
    }
    #[test]
    fn scoped_queue_and_sweep_reject_wrong_scope_duplicates_and_nonprogress() {
        let tenant = Uuid::new_v4();
        let order = Uuid::new_v4();
        let at = chrono::Utc::now().fixed_offset();
        let first = row(tenant, order, at);
        let second = row(tenant, order, at + chrono::Duration::seconds(1));
        assert!(
            validate_paid_order_label_queue(tenant, order, &[first.clone(), second.clone()])
                .is_ok()
        );
        assert!(
            validate_paid_order_label_queue(tenant, Uuid::new_v4(), std::slice::from_ref(&first))
                .is_err()
        );
        assert!(
            validate_paid_order_label_queue(tenant, order, &[first.clone(), first.clone()])
                .is_err()
        );
        assert!(
            validate_paid_order_label_queue(tenant, order, &[second.clone(), first.clone()])
                .is_err()
        );
        let request = PaidOrderLabelSweepRequest {
            after: None,
            limit: 2,
        };
        let valid = PendingCreateLabelOperationsPage {
            entries: vec![
                PendingCreateLabelSweepEntry::Ready(first.clone()),
                PendingCreateLabelSweepEntry::Ready(second.clone()),
            ],
            next_cursor: Some((second.created_at, second.id)),
        };
        assert!(validate_paid_label_sweep_page(&request, &valid).is_ok());
        let mut changed = valid.clone();
        changed.next_cursor = Some((first.created_at, first.id));
        assert!(validate_paid_label_sweep_page(&request, &changed).is_err());
        let mut changed = valid.clone();
        changed.next_cursor = None;
        assert!(validate_paid_label_sweep_page(&request, &changed).is_err());
        let repeated = PaidOrderLabelSweepRequest {
            after: valid.next_cursor,
            limit: 2,
        };
        assert!(validate_paid_label_sweep_page(&repeated, &valid).is_err());
        let mut changed = valid;
        changed.entries[1] = PendingCreateLabelSweepEntry::Ready(first);
        assert!(validate_paid_label_sweep_page(&request, &changed).is_err());
    }
}
