//! Fulfillment-owned consumer contract. Peer preparation is outside the owner transaction;
//! a prepared plan is per-call state, never authorization, a receipt or external-outcome proof.

use async_trait::async_trait;
use chrono::{DateTime, FixedOffset};
use rustok_api::{PortContext, PortError};
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShipmentStockAction {
    Ship,
    Restore,
    Reconsume,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShipmentStockItemScope {
    pub fulfillment_item_id: Uuid,
    pub order_line_item_id: Uuid,
    pub quantity: i32,
    pub shipped_quantity: i32,
    pub delivered_quantity: i32,
    pub movement_quantity: i32,
}

/// Stock-relevant saved owner facts; no prices, publication eligibility or caller metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShipmentStockScope {
    pub tenant_id: Uuid,
    pub order_id: Uuid,
    pub fulfillment_id: Uuid,
    pub status: String,
    pub updated_at: DateTime<FixedOffset>,
    pub action: ShipmentStockAction,
    pub items: Vec<ShipmentStockItemScope>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShipmentStockRequest {
    pub fulfillment_item_id: Uuid,
    pub order_line_item_id: Uuid,
    pub quantity: i32,
}

#[derive(Debug, Error)]
pub enum ShipmentStockError {
    #[error("shipment stock port is not configured")]
    NotConfigured,
    #[error("shipment stock operation was rejected")]
    Rejected(String),
    #[error("shipment stock owner refused the operation")]
    Owner(PortError),
    #[error("shipment stock storage is unavailable")]
    Database,
}

#[async_trait]
pub trait PreparedShipmentStock<T: Sync + 'static>: Send + Sync {
    /// One complete deterministic batch. Native implementations use only this transaction,
    /// not a peer connection, and must not commit it. Consumer rolls back on every error.
    async fn apply(
        &self,
        txn: &T,
        requests: &[ShipmentStockRequest],
    ) -> Result<(), ShipmentStockError>;
}

#[async_trait]
pub trait ShipmentStockPort<T: Sync + 'static>: Send + Sync {
    /// Called before opening the Fulfillment write transaction or executing a fresh carrier
    /// effect. Preserve the canonical actor/claims/scope/deadline and immutable recovery key.
    async fn prepare(
        &self,
        context: &PortContext,
        scope: &ShipmentStockScope,
    ) -> Result<Arc<dyn PreparedShipmentStock<T>>, ShipmentStockError>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct UnconfiguredShipmentStockPort;
#[async_trait]
impl<T: Sync + 'static> ShipmentStockPort<T> for UnconfiguredShipmentStockPort {
    async fn prepare(
        &self,
        _context: &PortContext,
        _scope: &ShipmentStockScope,
    ) -> Result<Arc<dyn PreparedShipmentStock<T>>, ShipmentStockError> {
        Err(ShipmentStockError::NotConfigured)
    }
}

/// Explicit deployment/test opt-out, not an unavailable selected dependency or nullable-SKU fact.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopShipmentStockPort;
#[async_trait]
impl<T: Sync + 'static> ShipmentStockPort<T> for NoopShipmentStockPort {
    async fn prepare(
        &self,
        _context: &PortContext,
        _scope: &ShipmentStockScope,
    ) -> Result<Arc<dyn PreparedShipmentStock<T>>, ShipmentStockError> {
        Ok(Arc::new(Self))
    }
}
#[async_trait]
impl<T: Sync + 'static> PreparedShipmentStock<T> for NoopShipmentStockPort {
    async fn apply(
        &self,
        _txn: &T,
        _requests: &[ShipmentStockRequest],
    ) -> Result<(), ShipmentStockError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The portable package can be built without any native database type.
    struct OtherNativeTransaction;
    #[test]
    fn selected_stock_contract_is_transaction_generic() {
        let _closed: Arc<dyn ShipmentStockPort<OtherNativeTransaction>> =
            Arc::new(UnconfiguredShipmentStockPort);
        let _explicit_opt_out: Arc<dyn ShipmentStockPort<OtherNativeTransaction>> =
            Arc::new(NoopShipmentStockPort);
        let _prepared: Arc<dyn PreparedShipmentStock<OtherNativeTransaction>> =
            Arc::new(NoopShipmentStockPort);
    }
}
