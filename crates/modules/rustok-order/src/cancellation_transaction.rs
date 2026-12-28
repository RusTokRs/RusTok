//! Native Order implementation of the selected cancellation transaction contract.
use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use rustok_core::events::TransactionalEventBus;
use rustok_order_ports::{
    CancelOrderRequest, LocalOrderCancellationEffect, OrderCancellationScope,
    OrderCancellationTransactionPort, OrderResponse, OrderStatusKind, validate_cancellation_order,
};
use sea_orm::{DatabaseConnection, DatabaseTransaction};
use uuid::Uuid;

use crate::{
    OrderError, OrderService, OrderServiceRuntime, admin_command::require_admin_command_context,
    services::cancellation::NativeOrderCancellationEffect,
};

struct InProcessCancellationTransaction {
    order: OrderService,
}

pub fn in_process_order_cancellation_transaction_port(
    db: DatabaseConnection,
    events: TransactionalEventBus,
    runtime: Option<OrderServiceRuntime>,
) -> Arc<dyn OrderCancellationTransactionPort<DatabaseTransaction>> {
    Arc::new(InProcessCancellationTransaction {
        order: OrderService::new(db, events).with_native_runtime(runtime),
    })
}

enum CancellationFailure {
    Order(OrderError),
    Effect(PortError),
}
impl From<OrderError> for CancellationFailure {
    fn from(error: OrderError) -> Self {
        Self::Order(error)
    }
}

struct BoundEffect<'a>(&'a dyn LocalOrderCancellationEffect<DatabaseTransaction>);
#[async_trait]
impl NativeOrderCancellationEffect for BoundEffect<'_> {
    type Error = CancellationFailure;

    async fn apply(
        &self,
        txn: &DatabaseTransaction,
        scope: &OrderCancellationScope,
    ) -> Result<(), Self::Error> {
        self.0
            .apply(txn, scope)
            .await
            .map_err(CancellationFailure::Effect)
    }
}

fn map_order_error(error: OrderError) -> PortError {
    match error {
        OrderError::OrderNotFound(_) => {
            PortError::not_found("order.order_not_found", "order was not found")
        }
        OrderError::Validation(_) => {
            PortError::validation("order.validation", "order request is invalid")
        }
        OrderError::InvalidTransition { .. } => PortError::conflict(
            "order.invalid_transition",
            "order lifecycle transition conflicts with the current state",
        ),
        OrderError::IdempotencyConflict => PortError::conflict(
            "order.idempotency_conflict",
            "order command idempotency key conflicts with another request",
        ),
        _ => PortError::unavailable(
            "order.storage_unavailable",
            "order storage is temporarily unavailable",
        ),
    }
}

#[async_trait]
impl OrderCancellationTransactionPort<DatabaseTransaction> for InProcessCancellationTransaction {
    async fn read_for_cancellation(
        &self,
        context: PortContext,
        order_id: Uuid,
    ) -> Result<OrderResponse, PortError> {
        let (tenant_id, _) = require_admin_command_context(&context, "read_for_cancellation")?;
        if order_id.is_nil() {
            return Err(PortError::validation(
                "order.order_id_nil",
                "order_id must not be nil",
            ));
        }
        let result = self
            .order
            .get_order(tenant_id, order_id)
            .await
            .map_err(map_order_error)?;
        validate_cancellation_order(tenant_id, order_id, &result, false)?;
        Ok(result)
    }

    async fn cancel(
        &self,
        context: PortContext,
        request: CancelOrderRequest,
        effect: Option<&dyn LocalOrderCancellationEffect<DatabaseTransaction>>,
    ) -> Result<OrderResponse, PortError> {
        let (tenant_id, actor_id) = require_admin_command_context(&context, "cancel_transaction")?;
        let order_id = request.order_id;
        if order_id.is_nil() {
            return Err(PortError::validation(
                "order.order_id_nil",
                "order_id must not be nil",
            ));
        }
        let result = if let Some(effect) = effect {
            self.order
                .cancel_order_with_local_effect(
                    tenant_id,
                    actor_id,
                    order_id,
                    request.reason,
                    &BoundEffect(effect),
                )
                .await
        } else {
            self.order
                .cancel_order(tenant_id, actor_id, order_id, request.reason)
                .await
                .map_err(CancellationFailure::Order)
        };
        let response = match result {
            Ok(response) => response,
            Err(CancellationFailure::Order(OrderError::InvalidTransition { from, to }))
                if from == "cancelled" =>
            {
                // A concurrent cancellation won; only the exact cancelled owner projection proves replay.
                let current = self
                    .order
                    .get_order(tenant_id, order_id)
                    .await
                    .map_err(map_order_error)?;
                if current.status_kind() != OrderStatusKind::Cancelled {
                    return Err(map_order_error(OrderError::InvalidTransition { from, to }));
                }
                current
            }
            Err(CancellationFailure::Order(error)) => return Err(map_order_error(error)),
            Err(CancellationFailure::Effect(error)) => return Err(error),
        };
        validate_cancellation_order(tenant_id, order_id, &response, true)?;
        Ok(response)
    }
}
