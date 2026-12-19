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
