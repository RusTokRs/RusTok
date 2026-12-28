//! Typed refusal at the selected Fulfillment orchestration boundary.
use thiserror::Error;

#[derive(Debug, Error)]
pub enum FulfillmentOrchestrationError {
    #[error("an owner port refused the fulfillment operation")]
    Owner(rustok_api::PortError),
    #[error("Validation error: {0}")]
    Validation(String),
}
pub type FulfillmentOrchestrationResult<T> = Result<T, FulfillmentOrchestrationError>;
