use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::OrderResponse;

#[async_trait]
pub trait OrderAdminCommandPort: Send + Sync {
    async fn mark_paid(
        &self,
        context: PortContext,
        request: MarkOrderPaidRequest,
    ) -> Result<OrderResponse, PortError>;

    async fn ship(
        &self,
        context: PortContext,
        request: ShipOrderRequest,
    ) -> Result<OrderResponse, PortError>;

    async fn deliver(
        &self,
        context: PortContext,
        request: DeliverOrderRequest,
    ) -> Result<OrderResponse, PortError>;

    async fn cancel(
        &self,
        context: PortContext,
        request: CancelOrderRequest,
    ) -> Result<OrderResponse, PortError>;
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MarkOrderPaidRequest {
    pub order_id: Uuid,
    pub payment_id: String,
    pub payment_method: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShipOrderRequest {
    pub order_id: Uuid,
    pub tracking_number: String,
    pub carrier: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeliverOrderRequest {
    pub order_id: Uuid,
    pub delivered_signature: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CancelOrderRequest {
    pub order_id: Uuid,
    pub reason: Option<String>,
}
