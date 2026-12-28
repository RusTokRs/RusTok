//! Narrow Order authority for recovery workers: paid Order IDs only.
use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use uuid::Uuid;

pub const PAID_ORDER_ADMISSION_BATCH_LIMIT: usize = 500;
pub const PAID_ORDER_ADMISSION_ACTOR: &str = "commerce-paid-order-label-recovery";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadPaidOrderAdmissionRequest {
    pub order_ids: Vec<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaidOrderAdmissionSnapshot {
    pub tenant_id: Uuid,
    /// Exactly the paid subset; absent identifiers are not admitted.
    pub paid_order_ids: Vec<Uuid>,
}

#[async_trait]
pub trait PaidOrderAdmissionReadPort: Send + Sync {
    async fn read_paid_order_admission(
        &self,
        context: PortContext,
        request: ReadPaidOrderAdmissionRequest,
    ) -> Result<PaidOrderAdmissionSnapshot, PortError>;
}

pub fn validate_paid_order_admission_request(
    tenant_id: Uuid,
    request: &ReadPaidOrderAdmissionRequest,
) -> Result<(), PortError> {
    let distinct: HashSet<_> = request.order_ids.iter().copied().collect();
    if tenant_id.is_nil()
        || request.order_ids.is_empty()
        || request.order_ids.len() > PAID_ORDER_ADMISSION_BATCH_LIMIT
        || distinct.len() != request.order_ids.len()
        || distinct.contains(&Uuid::nil())
    {
        return Err(PortError::validation(
            "order.paid_label_admission_invalid",
            "paid Order admission requires a bounded distinct tenant-scoped batch",
        ));
    }
    Ok(())
}

pub fn validate_paid_order_admission_snapshot(
    tenant_id: Uuid,
    request: &ReadPaidOrderAdmissionRequest,
    snapshot: &PaidOrderAdmissionSnapshot,
) -> Result<(), PortError> {
    validate_paid_order_admission_request(tenant_id, request)?;
    let requested: HashSet<_> = request.order_ids.iter().copied().collect();
    let paid: HashSet<_> = snapshot.paid_order_ids.iter().copied().collect();
    if snapshot.tenant_id != tenant_id
        || paid.len() != snapshot.paid_order_ids.len()
        || !paid.is_subset(&requested)
    {
        return Err(PortError::invariant_violation(
            "order.paid_label_admission_response_invalid",
            "paid Order admission response does not match the exact requested tenant and batch",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_paid_subset_refuses_substitution_and_duplicates() {
        let tenant = Uuid::new_v4();
        let id = Uuid::new_v4();
        let request = ReadPaidOrderAdmissionRequest {
            order_ids: vec![id, Uuid::new_v4()],
        };
        let valid = PaidOrderAdmissionSnapshot {
            tenant_id: tenant,
            paid_order_ids: vec![id],
        };
        validate_paid_order_admission_snapshot(tenant, &request, &valid).unwrap();
        for invalid in [
            PaidOrderAdmissionSnapshot {
                tenant_id: Uuid::new_v4(),
                ..valid.clone()
            },
            PaidOrderAdmissionSnapshot {
                paid_order_ids: vec![Uuid::new_v4()],
                ..valid.clone()
            },
            PaidOrderAdmissionSnapshot {
                paid_order_ids: vec![id, id],
                ..valid.clone()
            },
        ] {
            assert!(validate_paid_order_admission_snapshot(tenant, &request, &invalid).is_err());
        }
        assert!(
            validate_paid_order_admission_request(
                tenant,
                &ReadPaidOrderAdmissionRequest {
                    order_ids: vec![Uuid::nil()]
                }
            )
            .is_err()
        );
        assert!(
            validate_paid_order_admission_request(
                tenant,
                &ReadPaidOrderAdmissionRequest {
                    order_ids: vec![id, id]
                }
            )
            .is_err()
        );
    }
}
