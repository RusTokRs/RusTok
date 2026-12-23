//! Pricing-owned public presentation. Error payloads and rich metadata are never public copy.
use rustok_api::{PortError, PortErrorKind};
use uuid::Uuid;

/// Safe public fields, with a fresh reference unrelated to resource IDs or rich trace IDs.
#[derive(Debug)]
pub struct PricingPublicError {
    pub message: &'static str,
    pub code: &'static str,
    pub retryable: bool,
    pub correlation_id: Uuid,
}

impl std::fmt::Display for PricingPublicError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{} (code: {}; reference: {})",
            self.message, self.code, self.correlation_id
        )
    }
}

impl std::error::Error for PricingPublicError {}

/// Construct safe public copy from a classified owner outcome.
pub fn public_error(kind: &PortErrorKind, owner_retryable: bool) -> PricingPublicError {
    let (code, message) = match kind {
        PortErrorKind::Validation => ("PRICING_REQUEST_INVALID", "Pricing request is invalid"),
        PortErrorKind::NotFound => (
            "PRICING_RESOURCE_NOT_FOUND",
            "Pricing resource was not found",
        ),
        PortErrorKind::Conflict => (
            "PRICING_STATE_CONFLICT",
            "Pricing operation conflicts with the current state",
        ),
        PortErrorKind::Forbidden => (
            "PRICING_ACCESS_DENIED",
            "Pricing operation is not permitted",
        ),
        PortErrorKind::Unavailable | PortErrorKind::Timeout => (
            "PRICING_TEMPORARILY_UNAVAILABLE",
            "Pricing is temporarily unavailable",
        ),
        PortErrorKind::InvariantViolation => (
            "PRICING_OPERATION_FAILED",
            "Pricing operation could not be completed safely",
        ),
    };
    PricingPublicError {
        message,
        code,
        // The owner, not presentation, decides whether retrying the same request can help.
        retryable: owner_retryable,
        correlation_id: Uuid::new_v4(),
    }
}

/// Pure port presentation; the boundary logs only bounded facts using this reference.
/// Arbitrary port codes/messages are not trusted as public content.
pub fn map_pricing_port_error(error: &PortError) -> PricingPublicError {
    let mut public = public_error(&error.kind, error.retryable);
    if error.kind == PortErrorKind::Unavailable
        && matches!(
            error.code.as_str(),
            "pricing.product_identity_capability_unavailable"
                | "pricing.product_write_capability_unavailable"
        )
    {
        public.code = "PRICING_CAPABILITY_UNAVAILABLE";
        public.message = "The selected Product owner does not support this pricing operation";
    }
    public
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_presentation_retains_retry_policy_and_never_exposes_provider_payload() {
        for retryable in [false, true] {
            let err = PortError::new(
                PortErrorKind::Unavailable,
                "provider.private.code",
                "private database information",
                retryable,
            );
            let public = map_pricing_port_error(&err);
            assert_eq!(public.retryable, retryable);
            assert_eq!(public.code, "PRICING_TEMPORARILY_UNAVAILABLE");
            assert!(!format!("{public:?}").contains("private"));
            assert!(!public.correlation_id.is_nil());
        }
    }
}
