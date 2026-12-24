//! Typed error boundary for the Commerce GraphQL query surface.
//!
//! Module identity: the safe-query facade mounts this file as
//! `mod query_error_boundary;`, and the textually included query source forwards
//! typed owner errors through `super::query_error_boundary`.
use ::rustok_api::{PortError, PortErrorKind};
use async_graphql::{Error, ErrorExtensions};
use rustok_api::PortContext;
use rustok_fulfillment::error::FulfillmentError;
use rustok_order::error::OrderError;
use rustok_payment::error::PaymentError;

const QUERY_ERROR_BOUNDARY: &str = "commerce_graphql_query";
const QUERY_REGION_ERROR_BOUNDARY: &str = "commerce_graphql_query_region";

struct QueryDiagnosticError;

impl std::fmt::Debug for QueryDiagnosticError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("redacted")
    }
}

fn text_presence_shape(value: &str) -> &'static str {
    if value.is_empty() { "empty" } else { "present" }
}

#[derive(Clone, Debug)]
pub(crate) enum BoundaryError {
    Graphql(Error),
    Public {
        message: &'static str,
        code: &'static str,
        retryable: bool,
    },
}

pub(crate) trait QueryGraphqlMessage {
    fn into_query_boundary(self) -> BoundaryError;
}

pub(crate) struct RegionGraphqlMessage {
    error: PortError,
}

impl RegionGraphqlMessage {
    pub(crate) fn new(error: PortError) -> Self {
        Self { error }
    }
}

impl BoundaryError {
    pub(crate) fn new<M>(message: M) -> Self
    where
        M: QueryGraphqlMessage,
    {
        message.into_query_boundary()
    }

    fn public(message: &'static str, code: &'static str, retryable: bool) -> Self {
        Self::Public {
            message,
            code,
            retryable,
        }
    }
}

/// The directory port's public envelope uses only its coarse error category,
/// never provider-supplied messages, codes, or metadata.
pub(crate) fn pricing_channel_options_port_error(kind: PortErrorKind) -> BoundaryError {
    let (message, code, retryable) = match kind {
        PortErrorKind::Validation | PortErrorKind::Forbidden => {
            ("Channel query is invalid", "CHANNEL_REQUEST_INVALID", false)
        }
        PortErrorKind::NotFound => (
            "Channel data was not found",
            "CHANNEL_RESOURCE_NOT_FOUND",
            false,
        ),
        PortErrorKind::Conflict => (
            "Channel query conflicted with a concurrent channel update",
            "CHANNEL_CONCURRENT_CONFLICT",
            true,
        ),
        PortErrorKind::Unavailable | PortErrorKind::Timeout => (
            "Channel data is temporarily unavailable",
            "CHANNEL_TEMPORARILY_UNAVAILABLE",
            true,
        ),
        PortErrorKind::InvariantViolation => (
            "Channel query could not be completed safely",
            "CHANNEL_OPERATION_FAILED",
            false,
        ),
    };

    if matches!(
        kind,
        PortErrorKind::Unavailable | PortErrorKind::Timeout | PortErrorKind::InvariantViolation
    ) {
        tracing::error!(
            ?kind,
            code,
            retryable,
            "Commerce GraphQL channel directory failed"
        );
    } else {
        tracing::warn!(
            ?kind,
            code,
            retryable,
            "Commerce GraphQL channel directory was rejected"
        );
    }
    BoundaryError::public(message, code, retryable)
}

/// Saved Channel admission is separate from the Fulfillment owner's option read.
pub(crate) fn shipping_channel_port_error(error: PortError) -> BoundaryError {
    let (message, code) = match error.kind {
        PortErrorKind::Forbidden | PortErrorKind::NotFound | PortErrorKind::Validation => (
            "Shipping is not available in the saved cart channel",
            "SHIPPING_CHANNEL_DENIED",
        ),
        _ => (
            "Saved cart channel could not be verified",
            "SHIPPING_CHANNEL_UNAVAILABLE",
        ),
    };
    BoundaryError::public(message, code, error.retryable)
}

pub(crate) struct ShippingOptionGraphqlMessage {
    context: PortContext,
    error: PortError,
}

impl ShippingOptionGraphqlMessage {
    pub(crate) fn new(context: &PortContext, error: PortError) -> Self {
        Self {
            context: context.clone(),
            error,
        }
    }
}

pub(crate) fn shipping_option_port_error(context: &PortContext, error: PortError) -> BoundaryError {
    BoundaryError::new(ShippingOptionGraphqlMessage::new(context, error))
}

impl QueryGraphqlMessage for ShippingOptionGraphqlMessage {
    fn into_query_boundary(self) -> BoundaryError {
        let (message, code, retryable, error_kind, technical) = match &self.error.kind {
            PortErrorKind::Validation => (
                "Shipping option query is invalid",
                "SHIPPING_OPTION_REQUEST_INVALID",
                false,
                "validation",
                false,
            ),
            PortErrorKind::NotFound => (
                "Shipping option was not found",
                "SHIPPING_OPTION_RESOURCE_NOT_FOUND",
                false,
                "not_found",
                false,
            ),
            PortErrorKind::Conflict => (
                "Shipping option state conflicts with this query",
                "SHIPPING_OPTION_STATE_CONFLICT",
                false,
                "conflict",
                false,
            ),
            PortErrorKind::Forbidden => (
                "Shipping option query is not permitted",
                "SHIPPING_OPTION_ACCESS_DENIED",
                false,
                "forbidden",
                false,
            ),
            PortErrorKind::Unavailable | PortErrorKind::Timeout => (
                "Shipping options are temporarily unavailable",
                "SHIPPING_OPTION_TEMPORARILY_UNAVAILABLE",
                true,
                "unavailable",
                true,
            ),
            PortErrorKind::InvariantViolation => (
                "Shipping option query could not be completed safely",
                "SHIPPING_OPTION_OPERATION_FAILED",
                false,
                "invariant_violation",
                true,
            ),
        };

        let owner_message_presence = text_presence_shape(&self.error.message);
        let owner_message_len = self.error.message.chars().count();
        let diagnostic_error = QueryDiagnosticError;

        if technical {
            tracing::error!(
                error = ?diagnostic_error,
                owner = "rustok_fulfillment",
                operation = "shipping_option_projection_read",
                correlation_id = %self.context.correlation_id,
                tenant_id = %self.context.tenant_id,
                owner_code = %self.error.code,
                owner_kind = error_kind,
                owner_message_presence,
                owner_message_len,
                owner_retryable = self.error.retryable,
                public_code = code,
                retryable,
                boundary = "commerce_graphql_shipping_option",
                "commerce GraphQL shipping-option owner read failed"
            );
        } else {
            tracing::warn!(
                error = ?diagnostic_error,
                owner = "rustok_fulfillment",
                operation = "shipping_option_projection_read",
                correlation_id = %self.context.correlation_id,
                tenant_id = %self.context.tenant_id,
                owner_code = %self.error.code,
                owner_kind = error_kind,
                owner_message_presence,
                owner_message_len,
                owner_retryable = self.error.retryable,
                public_code = code,
                retryable,
                boundary = "commerce_graphql_shipping_option",
                "commerce GraphQL shipping-option owner read was rejected"
            );
        }

        BoundaryError::public(message, code, retryable)
    }
}

impl QueryGraphqlMessage for RegionGraphqlMessage {
    fn into_query_boundary(self) -> BoundaryError {
        let (message, code, retryable, error_kind, technical) = match &self.error.kind {
            PortErrorKind::Validation => (
                "Region query is invalid",
                "REGION_REQUEST_INVALID",
                false,
                "validation",
                false,
            ),
            PortErrorKind::NotFound => (
                "Region data was not found",
                "REGION_RESOURCE_NOT_FOUND",
                false,
                "not_found",
                false,
            ),
            PortErrorKind::Conflict => (
                "Region state conflicts with this query",
                "REGION_STATE_CONFLICT",
                false,
                "conflict",
                false,
            ),
            PortErrorKind::Forbidden => (
                "Region query is not permitted",
                "REGION_ACCESS_DENIED",
                false,
                "forbidden",
                false,
            ),
            PortErrorKind::Unavailable | PortErrorKind::Timeout => (
                "Region data is temporarily unavailable",
                "REGION_TEMPORARILY_UNAVAILABLE",
                true,
                "unavailable",
                true,
            ),
            PortErrorKind::InvariantViolation => (
                "Region query could not be completed safely",
                "REGION_OPERATION_FAILED",
                false,
                "invariant",
                true,
            ),
        };
        let owner_message_presence = text_presence_shape(&self.error.message);
        let owner_message_len = self.error.message.chars().count();
        let diagnostic_error = QueryDiagnosticError;
        if technical {
            tracing::error!(
                error = ?diagnostic_error,
                owner = "rustok_region",
                error_kind,
                owner_code = %self.error.code,
                owner_message_presence,
                owner_message_len,
                owner_retryable = self.error.retryable,
                public_code = code,
                retryable,
                boundary = QUERY_REGION_ERROR_BOUNDARY,
                "commerce GraphQL region query failed"
            );
        } else {
            tracing::warn!(
                error = ?diagnostic_error,
                owner = "rustok_region",
                error_kind,
                owner_code = %self.error.code,
                owner_message_presence,
                owner_message_len,
                owner_retryable = self.error.retryable,
                public_code = code,
                retryable,
                boundary = QUERY_REGION_ERROR_BOUNDARY,
                "commerce GraphQL region query was rejected"
            );
        }
        BoundaryError::public(message, code, retryable)
    }
}

impl QueryGraphqlMessage for String {
    fn into_query_boundary(self) -> BoundaryError {
        let message_presence = text_presence_shape(&self);
        let message_len = self.len();
        let error = QueryDiagnosticError;
        tracing::error!(
            error = ?error,
            source_owner = "commerce_graphql_query.dynamic_message",
            error_kind = "dynamic_message",
            message_presence,
            message_len,
            public_code = "COMMERCE_QUERY_OPERATION_FAILED",
            retryable = false,
            boundary = QUERY_ERROR_BOUNDARY,
            "commerce GraphQL query dynamic error was redacted"
        );
        BoundaryError::public(
            "Commerce query could not be completed safely",
            "COMMERCE_QUERY_OPERATION_FAILED",
            false,
        )
    }
}

impl QueryGraphqlMessage for &str {
    fn into_query_boundary(self) -> BoundaryError {
        let message_presence = text_presence_shape(self);
        let message_len = self.len();
        let error = QueryDiagnosticError;
        tracing::error!(
            error = ?error,
            source_owner = "commerce_graphql_query.borrowed_message",
            error_kind = "borrowed_message",
            message_presence,
            message_len,
            public_code = "COMMERCE_QUERY_OPERATION_FAILED",
            retryable = false,
            boundary = QUERY_ERROR_BOUNDARY,
            "commerce GraphQL query borrowed error was redacted"
        );
        BoundaryError::public(
            "Commerce query could not be completed safely",
            "COMMERCE_QUERY_OPERATION_FAILED",
            false,
        )
    }
}

impl QueryGraphqlMessage for BoundaryError {
    fn into_query_boundary(self) -> BoundaryError {
        self
    }
}

impl From<Error> for BoundaryError {
    fn from(error: Error) -> Self {
        Self::Graphql(error)
    }
}

impl From<String> for BoundaryError {
    fn from(message: String) -> Self {
        message.into_query_boundary()
    }
}

impl From<sea_orm::DbErr> for BoundaryError {
    fn from(_error: sea_orm::DbErr) -> Self {
        let error = QueryDiagnosticError;
        tracing::error!(
            error = ?error,
            owner = "sea_orm",
            error_kind = "database",
            public_code = "COMMERCE_QUERY_TEMPORARILY_UNAVAILABLE",
            retryable = true,
            boundary = QUERY_ERROR_BOUNDARY,
            "commerce GraphQL query database operation failed"
        );
        Self::public(
            "Commerce data is temporarily unavailable",
            "COMMERCE_QUERY_TEMPORARILY_UNAVAILABLE",
            true,
        )
    }
}

impl From<rustok_product_ports::ProductQueryInputError> for BoundaryError {
    fn from(error: rustok_product_ports::ProductQueryInputError) -> Self {
        Self::Graphql(super::map_product_query_input_error(
            error,
            "commerce_query",
        ))
    }
}

impl From<crate::CommerceError> for BoundaryError {
    fn from(error: crate::CommerceError) -> Self {
        let (message, code, retryable, error_kind) = match &error {
            crate::CommerceError::Database(_) => (
                "Commerce data is temporarily unavailable",
                "COMMERCE_QUERY_TEMPORARILY_UNAVAILABLE",
                true,
                "database",
            ),
            _ => (
                "Commerce query could not be completed safely",
                "COMMERCE_QUERY_OPERATION_FAILED",
                false,
                "commerce",
            ),
        };
        let error = QueryDiagnosticError;
        tracing::error!(
            error = ?error,
            owner = "rustok_commerce",
            error_kind,
            public_code = code,
            retryable,
            boundary = QUERY_ERROR_BOUNDARY,
            "commerce GraphQL owner operation failed"
        );
        Self::public(message, code, retryable)
    }
}

impl From<FulfillmentError> for BoundaryError {
    fn from(error: FulfillmentError) -> Self {
        let (message, code, retryable, error_kind) = match &error {
            FulfillmentError::Validation(_) => (
                "Fulfillment query is invalid",
                "FULFILLMENT_REQUEST_INVALID",
                false,
                "validation",
            ),
            FulfillmentError::ShippingOptionNotFound(_)
            | FulfillmentError::FulfillmentNotFound(_) => (
                "Fulfillment resource was not found",
                "FULFILLMENT_RESOURCE_NOT_FOUND",
                false,
                "not_found",
            ),
            FulfillmentError::InvalidTransition { .. }
            | FulfillmentError::ShippingOptionTranslationRevisionConflict(_)
            | FulfillmentError::ProviderResultInvalid(_) => (
                "Fulfillment state conflicts with this query",
                "FULFILLMENT_STATE_CONFLICT",
                false,
                "invalid_transition",
            ),
            FulfillmentError::OwnerPort(stock) => (
                "Fulfillment operation requires owner reconciliation",
                "FULFILLMENT_RECONCILIATION_REQUIRED",
                rustok_fulfillment::error::owner_port_error(stock).retryable,
                "shipment_stock",
            ),
            FulfillmentError::Database(_) => (
                "Fulfillment data is temporarily unavailable",
                "FULFILLMENT_TEMPORARILY_UNAVAILABLE",
                true,
                "database",
            ),
        };
        let error = QueryDiagnosticError;
        tracing::error!(
            error = ?error,
            owner = "rustok_fulfillment",
            error_kind,
            public_code = code,
            retryable,
            boundary = QUERY_ERROR_BOUNDARY,
            "commerce GraphQL fulfillment query failed"
        );
        Self::public(message, code, retryable)
    }
}

impl From<OrderError> for BoundaryError {
    fn from(error: OrderError) -> Self {
        let (message, code, retryable, error_kind) = match &error {
            OrderError::Validation(_) => (
                "Order query is invalid",
                "ORDER_REQUEST_INVALID",
                false,
                "validation",
            ),
            OrderError::OrderNotFound(_)
            | OrderError::OrderReturnNotFound(_)
            | OrderError::OrderChangeNotFound(_) => (
                "Order resource was not found",
                "ORDER_RESOURCE_NOT_FOUND",
                false,
                "not_found",
            ),
            OrderError::InvalidTransition { .. } | OrderError::IdempotencyConflict => (
                "Order state conflicts with this query",
                "ORDER_STATE_CONFLICT",
                false,
                "invalid_transition",
            ),
            OrderError::Database(_) | OrderError::CommandReceiptCorrupt => (
                "Order data is temporarily unavailable",
                "ORDER_TEMPORARILY_UNAVAILABLE",
                true,
                "database",
            ),
            OrderError::Core(_) => (
                "Order query could not be completed safely",
                "ORDER_OPERATION_FAILED",
                false,
                "core",
            ),
        };
        let error = QueryDiagnosticError;
        tracing::error!(
            error = ?error,
            owner = "rustok_order",
            error_kind,
            public_code = code,
            retryable,
            boundary = QUERY_ERROR_BOUNDARY,
            "commerce GraphQL order query failed"
        );
        Self::public(message, code, retryable)
    }
}

impl From<PaymentError> for BoundaryError {
    fn from(error: PaymentError) -> Self {
        let (message, code, retryable, error_kind) = match &error {
            PaymentError::Validation(_) => (
                "Payment query is invalid",
                "PAYMENT_REQUEST_INVALID",
                false,
                "validation",
            ),
            PaymentError::PaymentCollectionNotFound(_)
            | PaymentError::PaymentNotFound(_)
            | PaymentError::RefundNotFound(_) => (
                "Payment resource was not found",
                "PAYMENT_RESOURCE_NOT_FOUND",
                false,
                "not_found",
            ),
            PaymentError::InvalidTransition { .. } | PaymentError::ProviderRejected { .. } => (
                "Payment state conflicts with this query",
                "PAYMENT_STATE_CONFLICT",
                false,
                "state_conflict",
            ),
            PaymentError::ProviderUnavailable { .. } | PaymentError::Database(_) => (
                "Payment data is temporarily unavailable",
                "PAYMENT_TEMPORARILY_UNAVAILABLE",
                true,
                "temporarily_unavailable",
            ),
            PaymentError::ProviderInvalidResponse { .. }
            | PaymentError::ProviderOutcomeUnknown { .. } => (
                "Payment state requires reconciliation",
                "PAYMENT_RECONCILIATION_REQUIRED",
                false,
                "reconciliation_required",
            ),
            PaymentError::ProviderConfiguration { .. } => (
                "Payment provider configuration is invalid",
                "PAYMENT_CONFIGURATION_ERROR",
                false,
                "configuration",
            ),
        };
        let error = QueryDiagnosticError;
        tracing::error!(
            error = ?error,
            owner = "rustok_payment",
            error_kind,
            public_code = code,
            retryable,
            boundary = QUERY_ERROR_BOUNDARY,
            "commerce GraphQL payment query failed"
        );
        Self::public(message, code, retryable)
    }
}

impl From<BoundaryError> for Error {
    fn from(error: BoundaryError) -> Self {
        match error {
            BoundaryError::Graphql(error) => error,
            BoundaryError::Public {
                message,
                code,
                retryable,
            } => Error::new(message).extend_with(|_, extensions| {
                extensions.set("code", code);
                extensions.set("retryable", retryable);
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ShippingOptionGraphqlMessage, shipping_option_port_error};
    use async_graphql::Error;
    use rustok_api::{PortActor, PortContext, PortError};

    #[test]
    fn shipping_option_owner_message_is_redacted() {
        let context = PortContext::new(
            "00000000-0000-0000-0000-000000000001",
            PortActor::service("commerce-graphql-test"),
            "en",
            "shipping-options:test",
        );
        let boundary = shipping_option_port_error(
            &context,
            PortError::validation(
                "fulfillment.internal",
                "database stack detail must stay internal",
            ),
        );
        let error: Error = boundary.into();
        assert_eq!(error.message, "Shipping option query is invalid");
        assert!(!error.message.contains("database stack detail"));
        assert_eq!(
            error.extensions.as_ref().and_then(|ext| ext.get("code")),
            Some(&::async_graphql::Value::String(
                "SHIPPING_OPTION_REQUEST_INVALID".to_string(),
            ))
        );
        let _ = ShippingOptionGraphqlMessage::new(
            &context,
            PortError::validation("fulfillment.internal", "another internal detail"),
        );
    }
}
