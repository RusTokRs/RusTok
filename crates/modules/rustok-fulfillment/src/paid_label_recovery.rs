use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use rustok_api::{PortActorKind, PortContext, PortError};
use rustok_fulfillment_ports::{
    FulfillmentAdminCreateCommandPort, FulfillmentResponse, PAID_LABEL_RECOVERY_ACTOR,
    PAID_LABEL_SWEEP_PAGE_LIMIT, PaidOrderLabelRecoveryPort, PaidOrderLabelSweepRequest,
    PendingCreateLabelOperation, PendingCreateLabelOperationsPage, RetryCreateLabelRequest,
    validate_paid_label_operation, validate_paid_label_sweep_page, validate_paid_order_label_queue,
};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::error::map_fulfillment_error_without_context;
use crate::providers::FulfillmentProviderRegistry;
use crate::{
    FulfillmentProviderOperationJournal, FulfillmentService,
    in_process_fulfillment_admin_create_command_port,
};

struct InProcessPaidOrderLabelRecoveryPort {
    journal: FulfillmentProviderOperationJournal,
    service: FulfillmentService,
    commands: Arc<dyn FulfillmentAdminCreateCommandPort>,
}

/// The host chooses one native queue and its retained-key writer together.
/// This factory is intentionally not part of the portable package.
pub fn in_process_paid_order_label_recovery_port(
    db: DatabaseConnection,
    registry: FulfillmentProviderRegistry,
) -> Arc<dyn PaidOrderLabelRecoveryPort> {
    Arc::new(InProcessPaidOrderLabelRecoveryPort {
        journal: FulfillmentProviderOperationJournal::new(db.clone()),
        service: FulfillmentService::new(db.clone()),
        commands: in_process_fulfillment_admin_create_command_port(db, registry),
    })
}

fn read_timeout() -> PortError {
    PortError::timeout(
        "fulfillment.paid_label_read_timeout",
        "paid label recovery read exceeded its deadline",
    )
}
fn unverified() -> PortError {
    PortError::invariant_violation(
        "fulfillment.paid_label_identity_unverified",
        "paid label recovery identity could not be verified",
    )
}
fn worker_tenant(context: &PortContext) -> Result<(Uuid, Duration), PortError> {
    context.require_read_semantics()?;
    if context.actor.kind != PortActorKind::Service || context.actor.id != PAID_LABEL_RECOVERY_ACTOR
    {
        return Err(PortError::forbidden(
            "fulfillment.paid_label_worker_required",
            "paid label recovery requires its trusted service actor",
        ));
    }
    let tenant = Uuid::parse_str(&context.tenant_id)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(unverified)?;
    let deadline = context
        .deadline_ms
        .filter(|ms| *ms > 0)
        .ok_or_else(read_timeout)?;
    Ok((tenant, Duration::from_millis(deadline.min(30_000))))
}

#[async_trait]
impl PaidOrderLabelRecoveryPort for InProcessPaidOrderLabelRecoveryPort {
    async fn list_pending_for_order(
        &self,
        context: PortContext,
        order_id: Uuid,
    ) -> Result<Vec<PendingCreateLabelOperation>, PortError> {
        let (tenant, budget) = worker_tenant(&context)?;
        if order_id.is_nil() {
            return Err(unverified());
        }
        let rows = tokio::time::timeout(
            budget,
            self.journal
                .list_pending_create_label_for_order(tenant, order_id),
        )
        .await
        .map_err(|_| read_timeout())?
        .map_err(map_fulfillment_error_without_context)?;
        validate_paid_order_label_queue(tenant, order_id, &rows)?;
        Ok(rows)
    }

    async fn list_pending_sweep_page(
        &self,
        request: PaidOrderLabelSweepRequest,
    ) -> Result<PendingCreateLabelOperationsPage, PortError> {
        if request.limit == 0
            || request.limit > PAID_LABEL_SWEEP_PAGE_LIMIT
            || request.after.is_some_and(|(_, id)| id.is_nil())
        {
            return Err(PortError::validation(
                "fulfillment.paid_label_sweep_invalid",
                "paid label sweep request is invalid",
            ));
        }
        let page = tokio::time::timeout(
            Duration::from_secs(30),
            self.journal
                .list_pending_create_label_operations(request.after, request.limit),
        )
        .await
        .map_err(|_| read_timeout())?
        .map_err(map_fulfillment_error_without_context)?;
        validate_paid_label_sweep_page(&request, &page)?;
        Ok(page)
    }

    async fn retry_pending_label(
        &self,
        context: PortContext,
        operation: PendingCreateLabelOperation,
    ) -> Result<FulfillmentResponse, PortError> {
        let started = Instant::now();
        let (tenant, budget) = worker_tenant(&context)?;
        validate_paid_label_operation(&operation)?;
        if tenant != operation.tenant_id {
            return Err(unverified());
        }
        // Discovery is not authority to replay a changed operation. Recheck the
        // durable immutable identity and its actual parent before handing the
        // remaining budget to the existing owner receipt/admission boundary.
        tokio::time::timeout(budget, async {
            let saved = self
                .journal
                .get_snapshot(tenant, operation.id)
                .await
                .map_err(map_fulfillment_error_without_context)?;
            if saved.id != operation.id
                || saved.tenant_id != tenant
                || saved.fulfillment_id != operation.fulfillment_id
                || saved.operation != "create_label"
                || saved.provider_id != operation.provider_id
                || saved.created_at != operation.created_at
            {
                return Err(unverified());
            }
            let parent = self
                .service
                .get_fulfillment(tenant, operation.fulfillment_id)
                .await
                .map_err(map_fulfillment_error_without_context)?;
            if parent.id != operation.fulfillment_id
                || parent.tenant_id != tenant
                || parent.order_id != operation.order_id
            {
                return Err(unverified());
            }
            Ok(())
        })
        .await
        .map_err(|_| read_timeout())??;
        let context = crate::shipment_stock::remaining_stock_context(&context, started)?;
        self.commands
            .retry_create_label(
                context,
                RetryCreateLabelRequest {
                    operation_id: operation.id,
                },
            )
            .await
    }
}
