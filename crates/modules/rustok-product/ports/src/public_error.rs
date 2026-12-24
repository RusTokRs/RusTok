//! Portable public Product error envelope.
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProductPublicError {
    pub message: &'static str,
    pub code: &'static str,
    pub retryable: bool,
    pub correlation_id: Uuid,
}

impl ProductPublicError {
    /// Only parse/validation failures produced by the portable catalog grammar.
    /// Never render an arbitrary provider payload as public copy.
    pub fn query_input() -> Self {
        Self {
            message: "Product request is invalid",
            code: "PRODUCT_VALIDATION",
            retryable: false,
            correlation_id: Uuid::new_v4(),
        }
    }

    pub fn internal() -> Self {
        Self {
            message: "Product operation could not be completed safely",
            code: "PRODUCT_OPERATION_FAILED",
            retryable: false,
            correlation_id: Uuid::new_v4(),
        }
    }
}

impl std::fmt::Display for ProductPublicError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{} (code: {}; reference: {})",
            self.message, self.code, self.correlation_id
        )
    }
}
