//! Embedded Order cancellation participant contracts. No database or runtime types.

use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde_json::Value;
use uuid::Uuid;

use crate::{CancelOrderRequest, CheckoutOrderCompensationRequest, OrderResponse, OrderStatusKind};

/// Saved Order facts captured by the owner under the cancellation lock.
/// This is not caller authorization or a portable transaction handle.
#[derive(Debug)]
pub struct OrderCancellationScope {
    pub order_id: Uuid,
    pub tenant_id: Uuid,
    pub actor_id: Uuid,
    pub metadata: Value,
    pub lines: Vec<OrderCancellationLine>,
}

#[derive(Debug)]
pub struct OrderCancellationLine {
    pub id: Uuid,
    pub variant_id: Option<Uuid>,
    pub quantity: i32,
    pub metadata: Value,
}

/// Host-selected embedded participant, invoked only after unpaid cancellation
/// admission under the Order lock. Use only this transaction; do not commit,
/// perform remote I/O, or coexist with a trigger repeating the same mutation.
#[async_trait]
pub trait LocalCheckoutOrderCompensationEffect<T: Sync + 'static>: Send + Sync {
    async fn apply(
        &self,
        txn: &T,
        context: &PortContext,
        request: &CheckoutOrderCompensationRequest,
        scope: &OrderCancellationScope,
    ) -> Result<(), PortError>;
}

/// Ordinary cancellation participant. The scope is supplied under the owner
/// lock. Any refusal rolls back this transaction, including owner status/events.
#[async_trait]
pub trait LocalOrderCancellationEffect<T: Sync + 'static>: Send + Sync {
    async fn apply(&self, txn: &T, scope: &OrderCancellationScope) -> Result<(), PortError>;
}

/// The selected embedded authority for Commerce cancellation. Admission and
/// the final transition must address the same owner. A caller-supplied effect
/// is local per-command state, not a remote SPI or alternate Order writer.
#[async_trait]
pub trait OrderCancellationTransactionPort<T: Sync + 'static>: Send + Sync {
    async fn read_for_cancellation(
        &self,
        context: PortContext,
        order_id: Uuid,
    ) -> Result<OrderResponse, PortError>;

    async fn cancel(
        &self,
        context: PortContext,
        request: CancelOrderRequest,
        effect: Option<&dyn LocalOrderCancellationEffect<T>>,
    ) -> Result<OrderResponse, PortError>;
}

/// Shared response proof at the producer and consumer boundaries.
pub fn validate_cancellation_order(
    tenant_id: Uuid,
    order_id: Uuid,
    response: &OrderResponse,
    require_cancelled: bool,
) -> Result<(), PortError> {
    if tenant_id.is_nil()
        || order_id.is_nil()
        || response.tenant_id != tenant_id
        || response.id != order_id
        || (require_cancelled && response.status_kind() != OrderStatusKind::Cancelled)
    {
        return Err(PortError::invariant_violation(
            "order.cancellation_response_invalid",
            "order cancellation response does not prove the requested scope and state",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    struct NonDatabaseTransaction;
    struct Effect;

    #[async_trait]
    impl LocalCheckoutOrderCompensationEffect<NonDatabaseTransaction> for Effect {
        async fn apply(
            &self,
            _txn: &NonDatabaseTransaction,
            _context: &PortContext,
            _request: &CheckoutOrderCompensationRequest,
            _scope: &OrderCancellationScope,
        ) -> Result<(), PortError> {
            Ok(())
        }
    }

    #[test]
    fn checkout_compensation_contract_has_no_native_database_type() {
        let _: std::sync::Arc<dyn LocalCheckoutOrderCompensationEffect<NonDatabaseTransaction>> =
            std::sync::Arc::new(Effect);
    }
}
