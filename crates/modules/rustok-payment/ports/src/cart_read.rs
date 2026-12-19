use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::PaymentCollectionResponse;

#[async_trait]
pub trait PaymentCartReadPort: Send + Sync {
    async fn find_reusable_collection_by_cart(
        &self,
        context: PortContext,
        request: ReusablePaymentCollectionByCartRequest,
    ) -> Result<Option<PaymentCollectionResponse>, PortError>;
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReusablePaymentCollectionByCartRequest {
    pub cart_id: Uuid,
}
