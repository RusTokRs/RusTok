use std::sync::Arc;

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
    pub tenant_id: Uuid,
    pub order_id: Uuid,
    pub items: Vec<RefundResponse>,
    pub total: u64,
}

/// The selected portable Payment capability; explicit withdrawal is terminal.
#[derive(Clone)]
pub struct PaymentOrderReadRuntime {
    read_port: Option<Arc<dyn PaymentOrderReadPort>>,
}

impl PaymentOrderReadRuntime {
    pub fn new(read_port: Arc<dyn PaymentOrderReadPort>) -> Self {
        Self {
            read_port: Some(read_port),
        }
    }

    pub fn unavailable() -> Self {
        Self { read_port: None }
    }

    pub fn selected_read_port(&self) -> Option<Arc<dyn PaymentOrderReadPort>> {
        self.read_port.clone()
    }

    pub fn read_port(&self) -> Arc<dyn PaymentOrderReadPort> {
        self.selected_read_port()
            .unwrap_or_else(|| Arc::new(UnavailablePaymentOrderReadPort))
    }
}

struct UnavailablePaymentOrderReadPort;

fn unavailable_order_read() -> PortError {
    PortError::unavailable(
        "payment.order_read_unavailable",
        "Selected Payment read capability is unavailable",
    )
}

#[async_trait]
impl PaymentOrderReadPort for UnavailablePaymentOrderReadPort {
    async fn find_latest_collection_by_order(
        &self,
        _context: PortContext,
        _request: LatestPaymentCollectionByOrderRequest,
    ) -> Result<Option<PaymentCollectionResponse>, PortError> {
        Err(unavailable_order_read())
    }
    async fn list_refunds_by_order(
        &self,
        _context: PortContext,
        _request: ListRefundsByOrderRequest,
    ) -> Result<PaymentOrderRefundPage, PortError> {
        Err(unavailable_order_read())
    }
}
