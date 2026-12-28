//! Shared DTOs and typed errors for the single selected post-order execution paths.

use rust_decimal::Decimal;
use rustok_api::PortError;
use rustok_order_ports::{CreateOrderReturnInput, OrderChangeResponse, OrderReturnResponse};
use rustok_payment_ports::RefundResponse;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use utoipa::ToSchema;
use uuid::Uuid;
use validator::Validate;

#[derive(Debug, Error)]
pub enum PostOrderOrchestrationError {
    #[error("owner port error ({owner}): {error}")]
    OwnerPort {
        owner: &'static str,
        error: PortError,
    },
    #[error("validation error: {0}")]
    Validation(String),
}

pub type PostOrderOrchestrationResult<T> = Result<T, PostOrderOrchestrationError>;

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct CreateReturnDecisionInput {
    pub return_request: CreateOrderReturnInput,
    pub decision: ReturnDecisionInput,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct ReturnDecisionInput {
    #[validate(length(min = 1, max = 32))]
    pub action: String,
    pub refund: Option<ReturnRefundDecisionInput>,
    pub exchange: Option<ReturnExchangeDecisionInput>,
    pub claim: Option<ReturnClaimDecisionInput>,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct ReturnRefundDecisionInput {
    pub payment_collection_id: Option<Uuid>,
    pub amount: Option<Decimal>,
    #[validate(length(max = 255))]
    pub reason: Option<String>,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct ReturnExchangeDecisionInput {
    #[validate(length(max = 2000))]
    pub description: Option<String>,
    pub preview: Value,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct ReturnClaimDecisionInput {
    #[validate(length(max = 2000))]
    pub description: Option<String>,
    pub preview: Value,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ReturnDecisionResponse {
    pub action: String,
    pub order_return: OrderReturnResponse,
    pub refund: Option<RefundResponse>,
    pub order_change: Option<OrderChangeResponse>,
    pub metadata: Value,
}

/// Input for an optional difference refund when applying an exchange order change.
#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct ExchangeDifferenceRefundInput {
    pub amount: Decimal,
    #[validate(length(max = 255))]
    pub reason: Option<String>,
    pub metadata: Value,
}

/// Result of applying an exchange or claim order change.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ApplyOrderChangeResult {
    pub order_change: OrderChangeResponse,
    pub refund: Option<RefundResponse>,
}
