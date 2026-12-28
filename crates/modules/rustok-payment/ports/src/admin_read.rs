use std::sync::Arc;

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
    pub tenant_id: Uuid,
    /// The selected owner must attest the exact Order filter; RefundResponse has no Order ID.
    pub order_id: Option<Uuid>,
    pub items: Vec<RefundResponse>,
    pub total: u64,
}

/// The selected portable Payment capability; explicit withdrawal is terminal.
#[derive(Clone)]
pub struct PaymentAdminReadRuntime {
    read_port: Option<Arc<dyn PaymentAdminReadPort>>,
}

impl PaymentAdminReadRuntime {
    pub fn new(read_port: Arc<dyn PaymentAdminReadPort>) -> Self {
        Self {
            read_port: Some(read_port),
        }
    }

    pub fn unavailable() -> Self {
        Self { read_port: None }
    }

    pub fn selected_read_port(&self) -> Option<Arc<dyn PaymentAdminReadPort>> {
        self.read_port.clone()
    }

    pub fn read_port(&self) -> Arc<dyn PaymentAdminReadPort> {
        self.selected_read_port()
            .unwrap_or_else(|| Arc::new(UnavailablePaymentAdminReadPort))
    }
}

struct UnavailablePaymentAdminReadPort;

fn unavailable_admin_read() -> PortError {
    PortError::unavailable(
        "payment.admin_read_unavailable",
        "Selected Payment read capability is unavailable",
    )
}

#[async_trait]
impl PaymentAdminReadPort for UnavailablePaymentAdminReadPort {
    async fn list_payment_collection_projections(
        &self,
        _context: PortContext,
        _request: ListPaymentCollectionProjectionsRequest,
    ) -> Result<PaymentCollectionProjectionPage, PortError> {
        Err(unavailable_admin_read())
    }
    async fn read_payment_collection_projection(
        &self,
        _context: PortContext,
        _request: ReadPaymentCollectionProjectionRequest,
    ) -> Result<PaymentCollectionResponse, PortError> {
        Err(unavailable_admin_read())
    }
    async fn list_refund_projections(
        &self,
        _context: PortContext,
        _request: ListRefundProjectionsRequest,
    ) -> Result<RefundProjectionPage, PortError> {
        Err(unavailable_admin_read())
    }
    async fn read_refund_projection(
        &self,
        _context: PortContext,
        _request: ReadRefundProjectionRequest,
    ) -> Result<RefundResponse, PortError> {
        Err(unavailable_admin_read())
    }
}
