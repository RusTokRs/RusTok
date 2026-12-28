use std::sync::Arc;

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

/// Selected portable Payment capability. Withdrawal never reconstructs an owner.
#[derive(Clone)]
pub struct PaymentAdminCollectionCommandRuntime {
    command_port: Option<Arc<dyn PaymentAdminCollectionCommandPort>>,
}

impl PaymentAdminCollectionCommandRuntime {
    pub fn new(command_port: Arc<dyn PaymentAdminCollectionCommandPort>) -> Self {
        Self {
            command_port: Some(command_port),
        }
    }

    pub fn unavailable() -> Self {
        Self { command_port: None }
    }

    pub fn selected_command_port(&self) -> Option<Arc<dyn PaymentAdminCollectionCommandPort>> {
        self.command_port.clone()
    }

    pub fn command_port(&self) -> Arc<dyn PaymentAdminCollectionCommandPort> {
        self.selected_command_port()
            .unwrap_or_else(|| Arc::new(UnavailablePaymentAdminCollectionCommandPort))
    }
}

struct UnavailablePaymentAdminCollectionCommandPort;

#[async_trait]
impl PaymentAdminCollectionCommandPort for UnavailablePaymentAdminCollectionCommandPort {
    async fn authorize_payment_collection(
        &self,
        _context: PortContext,
        _request: AuthorizeAdminPaymentCollectionRequest,
    ) -> Result<PaymentCollectionResponse, PortError> {
        Err(PortError::unavailable(
            "payment.admin_collection_command_unavailable",
            "Selected Payment capability is unavailable",
        ))
    }
    async fn capture_payment_collection(
        &self,
        _context: PortContext,
        _request: CaptureAdminPaymentCollectionRequest,
    ) -> Result<PaymentCollectionResponse, PortError> {
        Err(PortError::unavailable(
            "payment.admin_collection_command_unavailable",
            "Selected Payment capability is unavailable",
        ))
    }
    async fn cancel_payment_collection(
        &self,
        _context: PortContext,
        _request: CancelAdminPaymentCollectionRequest,
    ) -> Result<PaymentCollectionResponse, PortError> {
        Err(PortError::unavailable(
            "payment.admin_collection_command_unavailable",
            "Selected Payment capability is unavailable",
        ))
    }
}
