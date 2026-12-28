use std::sync::Arc;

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

/// The selected portable Payment capability; explicit withdrawal is terminal.
#[derive(Clone)]
pub struct PaymentCartReadRuntime {
    read_port: Option<Arc<dyn PaymentCartReadPort>>,
}

impl PaymentCartReadRuntime {
    pub fn new(read_port: Arc<dyn PaymentCartReadPort>) -> Self {
        Self {
            read_port: Some(read_port),
        }
    }

    pub fn unavailable() -> Self {
        Self { read_port: None }
    }

    pub fn selected_read_port(&self) -> Option<Arc<dyn PaymentCartReadPort>> {
        self.read_port.clone()
    }

    pub fn read_port(&self) -> Arc<dyn PaymentCartReadPort> {
        self.selected_read_port()
            .unwrap_or_else(|| Arc::new(UnavailablePaymentCartReadPort))
    }
}

struct UnavailablePaymentCartReadPort;

fn unavailable_cart_read() -> PortError {
    PortError::unavailable(
        "payment.cart_read_unavailable",
        "Selected Payment read capability is unavailable",
    )
}

#[async_trait]
impl PaymentCartReadPort for UnavailablePaymentCartReadPort {
    async fn find_reusable_collection_by_cart(
        &self,
        _context: PortContext,
        _request: ReusablePaymentCollectionByCartRequest,
    ) -> Result<Option<PaymentCollectionResponse>, PortError> {
        Err(unavailable_cart_read())
    }
}
