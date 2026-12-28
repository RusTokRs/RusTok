use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{CancelRefundInput, CompleteRefundInput, CreateRefundInput, RefundResponse};

#[async_trait]
pub trait PaymentAdminRefundCommandPort: Send + Sync {
    async fn create_refund(
        &self,
        context: PortContext,
        request: CreateAdminRefundRequest,
    ) -> Result<RefundResponse, PortError>;

    async fn complete_refund(
        &self,
        context: PortContext,
        request: CompleteAdminRefundRequest,
    ) -> Result<RefundResponse, PortError>;

    /// Resume the existing provider operation, never create a new refund.
    async fn retry_refund_provider(
        &self,
        _context: PortContext,
        _request: RetryRefundProviderRequest,
    ) -> Result<RefundResponse, PortError> {
        Err(PortError::unavailable(
            "payment.refund_provider_retry_unavailable",
            "selected Payment owner does not support refund provider retry",
        ))
    }

    async fn cancel_refund(
        &self,
        context: PortContext,
        request: CancelAdminRefundRequest,
    ) -> Result<RefundResponse, PortError>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateAdminRefundRequest {
    pub collection_id: Uuid,
    pub creation_key: String,
    pub input: CreateRefundInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompleteAdminRefundRequest {
    pub refund_id: Uuid,
    pub input: CompleteRefundInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CancelAdminRefundRequest {
    pub refund_id: Uuid,
    pub input: CancelRefundInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetryRefundProviderRequest {
    pub refund_id: Uuid,
}

/// Selected portable Payment capability. Withdrawal never reconstructs an owner.
#[derive(Clone)]
pub struct PaymentAdminRefundCommandRuntime {
    command_port: Option<Arc<dyn PaymentAdminRefundCommandPort>>,
}

impl PaymentAdminRefundCommandRuntime {
    pub fn new(command_port: Arc<dyn PaymentAdminRefundCommandPort>) -> Self {
        Self {
            command_port: Some(command_port),
        }
    }

    pub fn unavailable() -> Self {
        Self { command_port: None }
    }

    pub fn selected_command_port(&self) -> Option<Arc<dyn PaymentAdminRefundCommandPort>> {
        self.command_port.clone()
    }

    pub fn command_port(&self) -> Arc<dyn PaymentAdminRefundCommandPort> {
        self.selected_command_port()
            .unwrap_or_else(|| Arc::new(UnavailablePaymentAdminRefundCommandPort))
    }
}

struct UnavailablePaymentAdminRefundCommandPort;

#[async_trait]
impl PaymentAdminRefundCommandPort for UnavailablePaymentAdminRefundCommandPort {
    async fn create_refund(
        &self,
        _context: PortContext,
        _request: CreateAdminRefundRequest,
    ) -> Result<RefundResponse, PortError> {
        Err(PortError::unavailable(
            "payment.admin_refund_command_unavailable",
            "Selected Payment capability is unavailable",
        ))
    }
    async fn complete_refund(
        &self,
        _context: PortContext,
        _request: CompleteAdminRefundRequest,
    ) -> Result<RefundResponse, PortError> {
        Err(PortError::unavailable(
            "payment.admin_refund_command_unavailable",
            "Selected Payment capability is unavailable",
        ))
    }
    async fn retry_refund_provider(
        &self,
        _context: PortContext,
        _request: RetryRefundProviderRequest,
    ) -> Result<RefundResponse, PortError> {
        Err(PortError::unavailable(
            "payment.admin_refund_command_unavailable",
            "Selected Payment capability is unavailable",
        ))
    }
    async fn cancel_refund(
        &self,
        _context: PortContext,
        _request: CancelAdminRefundRequest,
    ) -> Result<RefundResponse, PortError> {
        Err(PortError::unavailable(
            "payment.admin_refund_command_unavailable",
            "Selected Payment capability is unavailable",
        ))
    }
}
