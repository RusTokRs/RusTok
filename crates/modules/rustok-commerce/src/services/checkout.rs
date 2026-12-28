//! Shared typed failures for the staged checkout planner and executor.
use rustok_api::PortErrorKind;
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum CheckoutError {
    #[error("validation failed: {0}")]
    Validation(String),
    #[error("cart {0} cannot be checked out in its current state")]
    CartNotReady(Uuid),
    #[error("cart {0} has no line items")]
    EmptyCart(Uuid),
    #[error(
        "checkout boundary `{stage}` failed with `{code}` ({kind:?}, retryable={retryable}): {message}"
    )]
    BoundaryFailure {
        stage: &'static str,
        kind: PortErrorKind,
        code: String,
        message: String,
        retryable: bool,
    },
    #[error("checkout failed at stage `{stage}`: {source}")]
    StageFailure {
        stage: &'static str,
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
}

pub type CheckoutResult<T> = Result<T, CheckoutError>;
