use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{PaymentCollectionResponse, RefundResponse};

#[async_trait]
pub trait PaymentAdminReadPort: Send + Sync {
    async fn list_payment_collection_projections(
        &self,
        context: PortContext,
        request: ListPaymentCollectionProjectionsRequest,
    ) -> Result<PaymentCollectionProjectionPage, PortError>;

    async fn read_payment_collection_projection(
        &self,
        context: PortContext,
        request: ReadPaymentCollectionProjectionRequest,
    ) -> Result<PaymentCollectionResponse, PortError>;

    async fn list_refund_projections(
        &self,
        context: PortContext,
        request: ListRefundProjectionsRequest,
    ) -> Result<RefundProjectionPage, PortError>;

    async fn read_refund_projection(
        &self,
        context: PortContext,
        request: ReadRefundProjectionRequest,
    ) -> Result<RefundResponse, PortError>;
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ListPaymentCollectionProjectionsRequest {
    pub page: u64,
    pub per_page: u64,
    pub status: Option<String>,
    pub order_id: Option<Uuid>,
    pub cart_id: Option<Uuid>,
    pub customer_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadPaymentCollectionProjectionRequest {
    pub collection_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaymentCollectionProjectionPage {
    pub items: Vec<PaymentCollectionResponse>,
    pub total: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ListRefundProjectionsRequest {
    pub page: u64,
    pub per_page: u64,
    pub payment_collection_id: Option<Uuid>,
    pub order_id: Option<Uuid>,
    pub status: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadRefundProjectionRequest {
    pub refund_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RefundProjectionPage {
    pub items: Vec<RefundResponse>,
    pub total: u64,
}
