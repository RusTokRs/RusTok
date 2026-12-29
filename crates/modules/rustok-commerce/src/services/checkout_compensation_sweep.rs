use chrono::Utc;
use rustok_core::events::TransactionalEventBus;
use rustok_inventory_ports::InventoryReservationIdentityPort;
use sea_orm::{
    ColumnTrait, Condition, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder, QuerySelect,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;

use crate::entities::checkout_operation;

use super::{
    CheckoutCompensationError, CheckoutCompensationService, CheckoutOperationError,
    CheckoutOperationJournal, CheckoutOperationStatus,
    checkout_operation::compensation_attempts_exhausted,
};

const DEFAULT_SWEEP_LIMIT: u64 = 25;
const MAX_SWEEP_LIMIT: u64 = 100;

/// Bounded failure code recorded when the sweep cannot park an operation whose
/// compensation attempts are exhausted (a concurrent worker won the race, or the
/// row moved out of the compensation states).
const EXHAUSTION_PARK_FAILED_CODE: &str = "checkout.compensation_exhaustion_park_failed";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CheckoutCompensationSweepFailure {
    pub operation_id: Uuid,
    pub manual_reconciliation: bool,
    pub error_code: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CheckoutCompensationSweepReport {
    pub scanned: usize,
    pub compensated: usize,
    pub retryable: usize,
    pub manual_reconciliation: usize,
    /// Operations parked by this sweep because their compensation attempts were
    /// exhausted and no operator-authorized retry remained. They
    /// are counted apart from `manual_reconciliation` because the park decision
    /// was made by the sweep cap, not by a `ManualReconciliation` failure.
    pub exhausted: usize,
    pub failures: Vec<CheckoutCompensationSweepFailure>,
}

pub struct CheckoutCompensationSweepService {
    db: DatabaseConnection,
    compensation: CheckoutCompensationService,
    journal: CheckoutOperationJournal,
}

impl CheckoutCompensationSweepService {
    pub fn new(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        reservation_port: Arc<dyn InventoryReservationIdentityPort>,
        order_compensation_port: Arc<dyn rustok_order_ports::CheckoutOrderCompensationPort>,
        payment_compensation_port: Arc<dyn rustok_payment_ports::CheckoutPaymentCompensationPort>,
        payment_admission_fence: Option<crate::CheckoutPaymentAdmissionFence>,
        cart_transaction: Option<crate::CheckoutCartTransaction>,
    ) -> Self {
        Self {
            compensation: CheckoutCompensationService::new(
                db.clone(),
                event_bus.clone(),
                reservation_port,
                Some(order_compensation_port),
                Some(payment_compensation_port),
                payment_admission_fence.clone(),
                cart_transaction,
            ),
            journal: CheckoutOperationJournal::new(db.clone(), event_bus)
                .with_payment_admission_fence(payment_admission_fence),
            db,
        }
    }

    pub async fn run(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        worker_id: impl AsRef<str>,
        limit: Option<u64>,
    ) -> Result<CheckoutCompensationSweepReport, sea_orm::DbErr> {
        if tenant_id.is_nil() {
            return Ok(CheckoutCompensationSweepReport::default());
        }
        let worker_id = worker_id.as_ref().trim();
        tracing::debug!(
            tenant_id = %tenant_id,
            actor_id = %actor_id,
            worker_id = %worker_id,
            limit = ?limit,
            "CheckoutCompensationSweepService::run entry"
        );
        let limit = limit
            .unwrap_or(DEFAULT_SWEEP_LIMIT)
            .clamp(1, MAX_SWEEP_LIMIT);
        let now = Utc::now().fixed_offset();
        let claimable = Condition::any()
            .add(
                checkout_operation::Column::Status
                    .eq(CheckoutOperationStatus::CompensationRequired.as_str()),
            )
            .add(
                Condition::all()
                    .add(
                        checkout_operation::Column::Status
                            .eq(CheckoutOperationStatus::Compensating.as_str()),
                    )
                    .add(checkout_operation::Column::LeaseExpiresAt.lte(now)),
            );
        let candidates = checkout_operation::Entity::find()
            .filter(checkout_operation::Column::TenantId.eq(tenant_id))
            .filter(claimable)
            .order_by_asc(checkout_operation::Column::UpdatedAt)
            .limit(limit)
            .all(&self.db)
            .await?;

        let mut report = CheckoutCompensationSweepReport {
            scanned: candidates.len(),
            ..Default::default()
        };
        for operation in candidates {
            if compensation_attempts_exhausted(&operation) {
                // A cart must not stay in an endless retry loop: park the
                // operation for an operator instead of claiming it again. Both
                // compensation states are parkable, so a worker that died with
                // an expired lease is covered by the same decision.
                let reason = format!(
                    "checkout compensation sweep worker `{}` found attempt_count {} at or above the cap",
                    worker_id, operation.attempt_count
                );
                match self
                    .journal
                    .park_exhausted_compensation(tenant_id, operation.id, reason)
                    .await
                {
                    Ok(_) => report.exhausted += 1,
                    Err(error) => {
                        report.retryable += 1;
                        report.failures.push(CheckoutCompensationSweepFailure {
                            operation_id: operation.id,
                            manual_reconciliation: false,
                            error_code: EXHAUSTION_PARK_FAILED_CODE.to_string(),
                        });
                        tracing::error!(
                            operation_id = %operation.id,
                            error_code = EXHAUSTION_PARK_FAILED_CODE,
                            error_kind = operation_error_kind(&error),
                            "checkout compensation exhaustion park failed"
                        );
                    }
                }
                continue;
            }
            // The same administrator or worker can reclaim an expired row.
            // Its previous invocation must not settle or park the new claim.
            let lease_owner = format!("checkout-compensation:{}", Uuid::new_v4());
            match self
                .compensation
                .compensate(tenant_id, actor_id, operation.id, lease_owner)
                .await
            {
                Ok(_) => report.compensated += 1,
                Err(CheckoutCompensationError::ManualReconciliation(_)) => {
                    report.manual_reconciliation += 1;
                    report.failures.push(CheckoutCompensationSweepFailure {
                        operation_id: operation.id,
                        manual_reconciliation: true,
                        error_code: "checkout.compensation_manual_reconciliation".to_string(),
                    });
                }
                Err(error) => {
                    report.retryable += 1;
                    report.failures.push(CheckoutCompensationSweepFailure {
                        operation_id: operation.id,
                        manual_reconciliation: false,
                        error_code: safe_error_code(&error).to_string(),
                    });
                }
            }
        }
        Ok(report)
    }
}

/// Bounded error kind for a failed exhaustion park (`CheckoutOperationError`).
fn operation_error_kind(error: &CheckoutOperationError) -> &'static str {
    match error {
        CheckoutOperationError::Validation(_) => "validation",
        CheckoutOperationError::NotFound(_) => "not_found",
        CheckoutOperationError::Conflict(_) => "conflict",
        CheckoutOperationError::CartOwnerRead { .. } => "cart_owner_read",
        CheckoutOperationError::OrderOwnerRead { .. } => "order_owner_read",
        CheckoutOperationError::PaymentAdmissionFence { .. } => "payment_admission_fence",
        CheckoutOperationError::Database(_) => "database",
        CheckoutOperationError::Event(_) => "event",
    }
}

fn safe_error_code(error: &CheckoutCompensationError) -> &'static str {
    match error {
        CheckoutCompensationError::Boundary {
            stage: "compensate_payment",
            ..
        } => "checkout.compensation_payment_failed",
        CheckoutCompensationError::Boundary {
            stage: "compensate_order",
            ..
        } => "checkout.compensation_order_failed",
        CheckoutCompensationError::Boundary { .. } => "checkout.compensation_boundary_failed",
        CheckoutCompensationError::ReservationJournal(_) => {
            "checkout.compensation_inventory_failed"
        }
        CheckoutCompensationError::ManualReconciliation(_) => {
            "checkout.compensation_manual_reconciliation"
        }
        CheckoutCompensationError::Operation(_)
        | CheckoutCompensationError::Conflict(_)
        | CheckoutCompensationError::CompensationAndJournal { .. } => {
            "checkout.compensation_failed"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sweep_report_defaults() {
        let report = CheckoutCompensationSweepReport::default();
        assert_eq!(report.scanned, 0);
        assert_eq!(report.compensated, 0);
        assert_eq!(report.retryable, 0);
        assert_eq!(report.manual_reconciliation, 0);
        assert_eq!(report.exhausted, 0);
        assert!(report.failures.is_empty());
    }

    #[test]
    fn safe_error_code_mapping() {
        let boundary = CheckoutCompensationError::Boundary {
            stage: "compensate_payment",
            code: "ERR".to_string(),
            message: "msg".to_string(),
            retryable: false,
        };
        assert_eq!(
            safe_error_code(&boundary),
            "checkout.compensation_payment_failed"
        );

        let order_boundary = CheckoutCompensationError::Boundary {
            stage: "compensate_order",
            code: "ERR".to_string(),
            message: "msg".to_string(),
            retryable: false,
        };
        assert_eq!(
            safe_error_code(&order_boundary),
            "checkout.compensation_order_failed"
        );

        let manual = CheckoutCompensationError::ManualReconciliation("needs review".to_string());
        assert_eq!(
            safe_error_code(&manual),
            "checkout.compensation_manual_reconciliation"
        );
    }
}
