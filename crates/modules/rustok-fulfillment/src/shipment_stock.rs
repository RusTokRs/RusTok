//! Owner-private correlated stock token for the native Fulfillment write.
use rustok_api::{PortContext, PortError};
use sea_orm::DatabaseTransaction;
use std::sync::Arc;

pub use rustok_fulfillment_ports::{
    MAX_SHIPMENT_STOCK_ITEMS, NoopShipmentStockPort, PreparedShipmentStock, ShipmentStockAction,
    ShipmentStockError, ShipmentStockItemScope, ShipmentStockPort, ShipmentStockRequest,
    ShipmentStockScope, UnconfiguredShipmentStockPort,
};

/// Opaque owner-correlated token: callers cannot manufacture scopes, change context or use a
/// plan for another fulfillment. Even an explicit no-stock plan must match the locked snapshot.
pub struct PreparedFulfillmentStock {
    pub(crate) context: PortContext,
    pub(crate) scope: ShipmentStockScope,
    pub(crate) plan: Option<Arc<dyn PreparedShipmentStock<DatabaseTransaction>>>,
    pub(crate) started: std::time::Instant,
}

impl PreparedFulfillmentStock {
    /// Remaining original per-call budget; never refresh the lease while a carrier runs.
    pub fn remaining_context(&self) -> Result<PortContext, PortError> {
        remaining_stock_context(&self.context, self.started)
    }
}

/// A deadline is a remaining call budget, never reset after local reads or admission locks.
pub(crate) fn remaining_stock_context(
    context: &PortContext,
    started: std::time::Instant,
) -> Result<PortContext, PortError> {
    let budget = context
        .deadline_ms
        .filter(|value| *value > 0)
        .ok_or_else(|| {
            PortError::timeout(
                "fulfillment.shipment_stock_deadline_expired",
                "shipment preparation requires a positive budget",
            )
        })?;
    let remaining = std::time::Duration::from_millis(budget.min(30_000))
        .checked_sub(started.elapsed())
        .filter(|value| value.as_millis() > 0)
        .ok_or_else(|| {
            PortError::timeout(
                "fulfillment.shipment_stock_deadline_expired",
                "shipment preparation budget has expired",
            )
        })?;
    Ok(context.clone().with_deadline(remaining))
}
