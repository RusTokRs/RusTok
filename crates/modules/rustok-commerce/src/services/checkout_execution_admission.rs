use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{PortCallPolicy, PortContext, PortError, PortErrorKind};
use rustok_payment_ports::{
    CheckoutExecutionAdmissionPort, CheckoutExecutionAdmissionRecord, ProviderExecutionAdmission,
    ReadCheckoutExecutionAdmissionRequest,
};
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter};
use uuid::Uuid;

use crate::entities::checkout_operation;

/// Commerce implementation of the payment-side checkout admission port.
///
/// The checkout journal owns the level and its generation; the payment claim
/// gate reads them through this port instead of keeping a derived copy that
/// could drift. The read is tenant-scoped and typed: a row with a level outside
/// the vocabulary is an invariant violation, not an admission the gate may
/// guess about.
pub struct CheckoutExecutionAdmissionReader {
    db: DatabaseConnection,
}

impl CheckoutExecutionAdmissionReader {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }
}

/// Builds the admission reader the payment claim gate fences on.
pub fn checkout_execution_admission_port(
    db: DatabaseConnection,
) -> Arc<dyn CheckoutExecutionAdmissionPort> {
    Arc::new(CheckoutExecutionAdmissionReader::new(db))
}

#[async_trait]
impl CheckoutExecutionAdmissionPort for CheckoutExecutionAdmissionReader {
    async fn read_checkout_execution_admission(
        &self,
        context: PortContext,
        request: ReadCheckoutExecutionAdmissionRequest,
    ) -> Result<Option<CheckoutExecutionAdmissionRecord>, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        let tenant_id = Uuid::parse_str(&context.tenant_id).map_err(|_| {
            PortError::validation(
                "commerce.checkout_admission_identity_invalid",
                "checkout admission requires a valid tenant",
            )
        })?;
        let checkout_operation_id = request.checkout_operation_id;
        if tenant_id.is_nil()
            || checkout_operation_id.is_nil()
            || context.causation_id.as_deref() != Some(checkout_operation_id.to_string().as_str())
        {
            return Err(PortError::validation(
                "commerce.checkout_admission_identity_invalid",
                "checkout admission read requires non-nil tenant and operation identifiers",
            ));
        }
        let row = checkout_operation::Entity::find_by_id(checkout_operation_id)
            .filter(checkout_operation::Column::TenantId.eq(tenant_id))
            .one(&self.db)
            .await
            .map_err(|_| {
                PortError::new(
                    PortErrorKind::Unavailable,
                    "commerce.checkout_admission_unavailable",
                    "checkout admission is temporarily unavailable",
                    true,
                )
            })?;
        let Some(row) = row else {
            // The payment collection points at an operation this tenant cannot
            // see: the claim gate fails closed on extending effects.
            return Ok(None);
        };
        let admission = ProviderExecutionAdmission::parse(row.execution_admission.as_str())
            .ok_or_else(|| {
                PortError::invariant_violation(
                    "commerce.checkout_admission_unknown_level",
                    "checkout operation carries an admission level outside the bounded vocabulary",
                )
            })?;
        let record = CheckoutExecutionAdmissionRecord {
            tenant_id: row.tenant_id,
            checkout_operation_id: row.id,
            admission,
            admission_epoch: row.admission_epoch,
        };
        rustok_payment_ports::validate_checkout_execution_admission_record(
            tenant_id, &request, &record,
        )?;
        Ok(Some(record))
    }
}
