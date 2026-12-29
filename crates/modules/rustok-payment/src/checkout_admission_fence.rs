//! Payment's local transaction participant. No provider SPI is called here.
use crate::{
    PROVIDER_OPERATION_ERROR, PROVIDER_OPERATION_PENDING,
    entities::{payment_collection, provider_operation},
};
use async_trait::async_trait;
use rustok_api::{PortCallPolicy, PortContext, PortError};
use rustok_payment_ports::{
    CheckoutPaymentAdmissionFencePort, StampCheckoutPaymentAdmissionRequest,
    StampedCheckoutPaymentAdmission,
};
use sea_orm::{
    ColumnTrait, DatabaseTransaction, EntityTrait, QueryFilter, QuerySelect, sea_query::Expr,
};
use std::sync::Arc;
use uuid::Uuid;

struct InProcessCheckoutPaymentAdmissionFencePort;

pub fn in_process_checkout_payment_admission_fence_port()
-> Arc<dyn CheckoutPaymentAdmissionFencePort<DatabaseTransaction>> {
    Arc::new(InProcessCheckoutPaymentAdmissionFencePort)
}

fn unavailable() -> PortError {
    PortError::unavailable(
        "payment.checkout_admission_fence_unavailable",
        "Payment admission fence is temporarily unavailable",
    )
}

#[async_trait]
impl CheckoutPaymentAdmissionFencePort<DatabaseTransaction>
    for InProcessCheckoutPaymentAdmissionFencePort
{
    async fn stamp_admission(
        &self,
        transaction: &DatabaseTransaction,
        context: PortContext,
        request: StampCheckoutPaymentAdmissionRequest,
    ) -> Result<StampedCheckoutPaymentAdmission, PortError> {
        context.require_policy(PortCallPolicy::write())?;
        context.require_write_semantics()?;
        let tenant_id = Uuid::parse_str(&context.tenant_id).map_err(|_| {
            PortError::validation(
                "payment.checkout_admission_fence_invalid",
                "Payment fence requires a valid tenant",
            )
        })?;
        if tenant_id.is_nil()
            || request.checkout_operation_id.is_nil()
            || request.cart_id.is_nil()
            || request.admission_epoch <= 0
            || context.causation_id.as_deref()
                != Some(request.checkout_operation_id.to_string().as_str())
        {
            return Err(PortError::validation(
                "payment.checkout_admission_fence_invalid",
                "Payment fence requires an exact checkout scope and positive epoch",
            ));
        }
        // Stamp all claimable operations of this tenant/cart, including the
        // window before the checkout journal has saved its collection binding.
        // A borrowed transaction fences the race with the checkout transition;
        // this participant neither starts nor commits a transaction.
        let collection_ids: Vec<Uuid> = payment_collection::Entity::find()
            .select_only()
            .column(payment_collection::Column::Id)
            .filter(payment_collection::Column::TenantId.eq(tenant_id))
            .filter(payment_collection::Column::CartId.eq(request.cart_id))
            .into_tuple::<Uuid>()
            .all(transaction)
            .await
            .map_err(|_| unavailable())?;
        if collection_ids.is_empty() {
            return Ok(StampedCheckoutPaymentAdmission {
                tenant_id,
                request,
                stamped_provider_operations: 0,
            });
        }
        let update = provider_operation::Entity::update_many()
            .col_expr(
                provider_operation::Column::AdmissionEpoch,
                Expr::value(request.admission_epoch),
            )
            .col_expr(
                provider_operation::Column::UpdatedAt,
                Expr::current_timestamp(),
            )
            .filter(provider_operation::Column::TenantId.eq(tenant_id))
            .filter(provider_operation::Column::PaymentCollectionId.is_in(collection_ids))
            .filter(
                provider_operation::Column::Status
                    .is_in([PROVIDER_OPERATION_PENDING, PROVIDER_OPERATION_ERROR]),
            )
            .exec(transaction)
            .await
            .map_err(|_| unavailable())?;
        Ok(StampedCheckoutPaymentAdmission {
            tenant_id,
            request,
            stamped_provider_operations: update.rows_affected,
        })
    }
}
