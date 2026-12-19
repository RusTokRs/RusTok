use async_trait::async_trait;
use rustok_api::{PortCallPolicy, PortContext, PortError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{PaymentCollectionResponse, RefundResponse};

#[async_trait]
pub trait PaymentOrderReadPort: Send + Sync {
    async fn find_latest_collection_by_order(
        &self,
        context: PortContext,
        request: LatestPaymentCollectionByOrderRequest,
    ) -> Result<Option<PaymentCollectionResponse>, PortError>;

    async fn list_refunds_by_order(
        &self,
        context: PortContext,
        _request: ListRefundsByOrderRequest,
    ) -> Result<PaymentOrderRefundPage, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        Err(PortError::unavailable(
            "payment.order_refund_read_unavailable",
            "payment order refund read capability is unavailable",
        ))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LatestPaymentCollectionByOrderRequest {
    pub order_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ListRefundsByOrderRequest {
    pub order_id: Uuid,
    pub page: u64,
    pub per_page: u64,
    pub status: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaymentOrderRefundPage {
    pub items: Vec<RefundResponse>,
    pub total: u64,
}
