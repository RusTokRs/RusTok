use async_trait::async_trait;
use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError};
use rustok_order_ports::{
    PAID_ORDER_ADMISSION_ACTOR, PaidOrderAdmissionReadPort, PaidOrderAdmissionSnapshot,
    ReadPaidOrderAdmissionRequest, validate_paid_order_admission_request,
    validate_paid_order_admission_snapshot,
};
use sea_orm::DatabaseConnection;
use std::sync::Arc;
use uuid::Uuid;

struct InProcessPaidOrderAdmissionReadPort {
    db: DatabaseConnection,
}

pub fn in_process_paid_order_admission_read_port(
    db: DatabaseConnection,
) -> Arc<dyn PaidOrderAdmissionReadPort> {
    Arc::new(InProcessPaidOrderAdmissionReadPort { db })
}

#[async_trait]
impl PaidOrderAdmissionReadPort for InProcessPaidOrderAdmissionReadPort {
    async fn read_paid_order_admission(
        &self,
        context: PortContext,
        request: ReadPaidOrderAdmissionRequest,
    ) -> Result<PaidOrderAdmissionSnapshot, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        if context.actor.kind != PortActorKind::Service
            || context.actor.id != PAID_ORDER_ADMISSION_ACTOR
        {
            return Err(PortError::forbidden(
                "order.paid_label_admission_forbidden",
                "paid Order admission requires the selected recovery service actor",
            ));
        }
        let tenant_id = Uuid::parse_str(&context.tenant_id).map_err(|_| {
            PortError::validation(
                "order.paid_label_admission_invalid",
                "paid Order admission requires a valid tenant",
            )
        })?;
        validate_paid_order_admission_request(tenant_id, &request)?;
        // Reuse the native owner's exact status=paid query; never widen to shipped/delivered.
        let paid = crate::OrderService::filter_paid_order_ids_with_db(
            &self.db,
            tenant_id,
            &request.order_ids,
        )
        .await
        .map_err(|_| {
            PortError::unavailable(
                "order.paid_label_admission_unavailable",
                "order payment admission is temporarily unavailable",
            )
        })?;
        let mut paid_order_ids: Vec<_> = paid.into_iter().collect();
        paid_order_ids.sort_unstable();
        let snapshot = PaidOrderAdmissionSnapshot {
            tenant_id,
            paid_order_ids,
        };
        validate_paid_order_admission_snapshot(tenant_id, &request, &snapshot)?;
        Ok(snapshot)
    }
}
