use std::sync::Arc;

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

/// Selected command capability. Absence is explicit and cannot construct a native owner.
#[derive(Clone)]
pub struct OrderAdminCommandRuntime {
    command_port: Option<Arc<dyn OrderAdminCommandPort>>,
}

impl OrderAdminCommandRuntime {
    pub fn new(command_port: Arc<dyn OrderAdminCommandPort>) -> Self {
        Self {
            command_port: Some(command_port),
        }
    }

    pub fn unavailable() -> Self {
        Self { command_port: None }
    }

    pub fn selected_command_port(&self) -> Option<Arc<dyn OrderAdminCommandPort>> {
        self.command_port.clone()
    }

    pub fn command_port(&self) -> Arc<dyn OrderAdminCommandPort> {
        self.selected_command_port()
            .unwrap_or_else(|| Arc::new(UnavailableOrderAdminCommandPort))
    }
}

struct UnavailableOrderAdminCommandPort;

#[async_trait]
impl OrderAdminCommandPort for UnavailableOrderAdminCommandPort {
    async fn mark_paid(
        &self,
        _context: PortContext,
        _request: MarkOrderPaidRequest,
    ) -> Result<OrderResponse, PortError> {
        Err(PortError::unavailable(
            "order.admin_command_unavailable",
            "Selected Order command capability is unavailable",
        ))
    }

    async fn ship(
        &self,
        _context: PortContext,
        _request: ShipOrderRequest,
    ) -> Result<OrderResponse, PortError> {
        Err(PortError::unavailable(
            "order.admin_command_unavailable",
            "Selected Order command capability is unavailable",
        ))
    }

    async fn deliver(
        &self,
        _context: PortContext,
        _request: DeliverOrderRequest,
    ) -> Result<OrderResponse, PortError> {
        Err(PortError::unavailable(
            "order.admin_command_unavailable",
            "Selected Order command capability is unavailable",
        ))
    }

    async fn cancel(
        &self,
        _context: PortContext,
        _request: CancelOrderRequest,
    ) -> Result<OrderResponse, PortError> {
        Err(PortError::unavailable(
            "order.admin_command_unavailable",
            "Selected Order command capability is unavailable",
        ))
    }
}
