use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{PortCallPolicy, PortContext, PortError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    ApplyOrderChangeInput, CancelOrderChangeInput, CancelOrderReturnInput,
    CompleteOrderReturnInput, CreateOrderChangeInput, CreateOrderReturnInput, OrderChangeResponse,
    OrderReturnResponse,
};

#[async_trait]
pub trait OrderPostOrderCommandPort: Send + Sync {
    async fn create_change(
        &self,
        context: PortContext,
        request: CreateOrderChangeRequest,
    ) -> Result<OrderChangeResponse, PortError>;

    async fn apply_change(
        &self,
        context: PortContext,
        _request: ApplyOrderChangeRequest,
    ) -> Result<OrderChangeResponse, PortError> {
        context.require_policy(PortCallPolicy::write())?;
        Err(PortError::unavailable(
            "order.post_order_apply_change_unavailable",
            "order change apply capability is unavailable",
        ))
    }

    async fn cancel_change(
        &self,
        context: PortContext,
        request: CancelOrderChangeRequest,
    ) -> Result<OrderChangeResponse, PortError>;

    async fn create_return(
        &self,
        context: PortContext,
        request: CreateOrderReturnRequest,
    ) -> Result<OrderReturnResponse, PortError>;

    async fn complete_return(
        &self,
        context: PortContext,
        _request: CompleteOrderReturnRequest,
    ) -> Result<OrderReturnResponse, PortError> {
        context.require_policy(PortCallPolicy::write())?;
        Err(PortError::unavailable(
            "order.post_order_complete_return_unavailable",
            "order return completion capability is unavailable",
        ))
    }

    async fn cancel_return(
        &self,
        context: PortContext,
        request: CancelOrderReturnRequest,
    ) -> Result<OrderReturnResponse, PortError>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateOrderChangeRequest {
    pub order_id: Uuid,
    pub input: CreateOrderChangeInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApplyOrderChangeRequest {
    pub change_id: Uuid,
    pub input: ApplyOrderChangeInput,
    /// Optional SHA-256 digest of the caller's dependent effect. Implementations
    /// must bind it to the command receipt, not persist it as Order metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect_fingerprint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CancelOrderChangeRequest {
    pub change_id: Uuid,
    pub input: CancelOrderChangeInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateOrderReturnRequest {
    pub order_id: Uuid,
    pub input: CreateOrderReturnInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompleteOrderReturnRequest {
    pub return_id: Uuid,
    pub input: CompleteOrderReturnInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CancelOrderReturnRequest {
    pub return_id: Uuid,
    pub input: CancelOrderReturnInput,
}

/// Selected command capability. Absence is explicit and cannot construct a native owner.
#[derive(Clone)]
pub struct OrderPostOrderCommandRuntime {
    command_port: Option<Arc<dyn OrderPostOrderCommandPort>>,
}

impl OrderPostOrderCommandRuntime {
    pub fn new(command_port: Arc<dyn OrderPostOrderCommandPort>) -> Self {
        Self {
            command_port: Some(command_port),
        }
    }

    pub fn unavailable() -> Self {
        Self { command_port: None }
    }

    pub fn selected_command_port(&self) -> Option<Arc<dyn OrderPostOrderCommandPort>> {
        self.command_port.clone()
    }

    pub fn command_port(&self) -> Arc<dyn OrderPostOrderCommandPort> {
        self.selected_command_port()
            .unwrap_or_else(|| Arc::new(UnavailableOrderPostOrderCommandPort))
    }
}

struct UnavailableOrderPostOrderCommandPort;

#[async_trait]
impl OrderPostOrderCommandPort for UnavailableOrderPostOrderCommandPort {
    async fn create_change(
        &self,
        _context: PortContext,
        _request: CreateOrderChangeRequest,
    ) -> Result<OrderChangeResponse, PortError> {
        Err(PortError::unavailable(
            "order.post_order_command_unavailable",
            "Selected Order command capability is unavailable",
        ))
    }

    async fn apply_change(
        &self,
        _context: PortContext,
        _request: ApplyOrderChangeRequest,
    ) -> Result<OrderChangeResponse, PortError> {
        Err(PortError::unavailable(
            "order.post_order_command_unavailable",
            "Selected Order command capability is unavailable",
        ))
    }

    async fn cancel_change(
        &self,
        _context: PortContext,
        _request: CancelOrderChangeRequest,
    ) -> Result<OrderChangeResponse, PortError> {
        Err(PortError::unavailable(
            "order.post_order_command_unavailable",
            "Selected Order command capability is unavailable",
        ))
    }

    async fn create_return(
        &self,
        _context: PortContext,
        _request: CreateOrderReturnRequest,
    ) -> Result<OrderReturnResponse, PortError> {
        Err(PortError::unavailable(
            "order.post_order_command_unavailable",
            "Selected Order command capability is unavailable",
        ))
    }

    async fn complete_return(
        &self,
        _context: PortContext,
        _request: CompleteOrderReturnRequest,
    ) -> Result<OrderReturnResponse, PortError> {
        Err(PortError::unavailable(
            "order.post_order_command_unavailable",
            "Selected Order command capability is unavailable",
        ))
    }

    async fn cancel_return(
        &self,
        _context: PortContext,
        _request: CancelOrderReturnRequest,
    ) -> Result<OrderReturnResponse, PortError> {
        Err(PortError::unavailable(
            "order.post_order_command_unavailable",
            "Selected Order command capability is unavailable",
        ))
    }
}
