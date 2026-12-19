use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    AuthorizePaymentInput, CancelPaymentInput, CapturePaymentInput, PaymentCollectionResponse,
};

#[async_trait]
pub trait PaymentAdminCollectionCommandPort: Send + Sync {
    async fn authorize_payment_collection(
        &self,
        context: PortContext,
        request: AuthorizeAdminPaymentCollectionRequest,
    ) -> Result<PaymentCollectionResponse, PortError>;

    async fn capture_payment_collection(
        &self,
        context: PortContext,
        request: CaptureAdminPaymentCollectionRequest,
    ) -> Result<PaymentCollectionResponse, PortError>;

    async fn cancel_payment_collection(
        &self,
        context: PortContext,
        request: CancelAdminPaymentCollectionRequest,
    ) -> Result<PaymentCollectionResponse, PortError>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthorizeAdminPaymentCollectionRequest {
    pub collection_id: Uuid,
    pub input: AuthorizePaymentInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaptureAdminPaymentCollectionRequest {
    pub collection_id: Uuid,
    pub input: CapturePaymentInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CancelAdminPaymentCollectionRequest {
    pub collection_id: Uuid,
    pub input: CancelPaymentInput,
}
