use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError, PortErrorKind};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::{
    ListPaymentCollectionsInput, ListRefundsInput, PaymentCollectionResponse, PaymentError,
    PaymentService, RefundResponse,
};

const PAYMENT_ADMIN_READ_OWNER: &str = "rustok_payment";
const PAYMENT_ADMIN_READ_BOUNDARY: &str = "payment_admin_read_port";

pub use rustok_payment_ports::{
    ListPaymentCollectionProjectionsRequest, ListRefundProjectionsRequest, PaymentAdminReadPort,
    PaymentCollectionProjectionPage, ReadPaymentCollectionProjectionRequest,
    ReadRefundProjectionRequest, RefundProjectionPage,
};

pub struct InProcessPaymentAdminReadPort {
    inner: PaymentService,
}

impl InProcessPaymentAdminReadPort {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            inner: PaymentService::new(db),
        }
    }
}

pub fn in_process_payment_admin_read_port(db: DatabaseConnection) -> Arc<dyn PaymentAdminReadPort> {
    Arc::new(InProcessPaymentAdminReadPort::new(db))
}

#[async_trait]
impl PaymentAdminReadPort for InProcessPaymentAdminReadPort {
    async fn list_payment_collection_projections(
        &self,
        context: PortContext,
        request: ListPaymentCollectionProjectionsRequest,
    ) -> Result<PaymentCollectionProjectionPage, PortError> {
        let operation = "list_payment_collection_projections";
        let tenant_id = require_admin_read_context(&context, operation)?;
        tracing::debug!(
            boundary = PAYMENT_ADMIN_READ_BOUNDARY,
            operation,
            correlation_id = %context.correlation_id,
            page = request.page,
            per_page = request.per_page,
            order_id = ?request.order_id,
            cart_id = ?request.cart_id,
            customer_id = ?request.customer_id,
            "payment list_payment_collection_projections entered"
        );
        if matches!(request.order_id, Some(id) if id.is_nil()) {
            return Err(PortError::validation(
                "payment.order_id_nil",
                "order_id must not be a nil UUID",
            ));
        }
        if matches!(request.cart_id, Some(id) if id.is_nil()) {
            return Err(PortError::validation(
                "payment.cart_id_nil",
                "cart_id must not be a nil UUID",
            ));
        }
        if matches!(request.customer_id, Some(id) if id.is_nil()) {
            return Err(PortError::validation(
                "payment.customer_id_nil",
                "customer_id must not be a nil UUID",
            ));
        }
        if request.page == 0 || request.per_page == 0 {
            return Err(PortError::validation(
                "payment.pagination_invalid",
                "page and per_page must be greater than zero",
            ));
        }
        let (items, total) = self
            .inner
            .list_collections(
                tenant_id,
                ListPaymentCollectionsInput {
                    page: request.page,
                    per_page: request.per_page,
                    status: request.status.clone().filter(|s| !s.trim().is_empty()),
                    order_id: request.order_id,
                    cart_id: request.cart_id,
                    customer_id: request.customer_id,
                },
            )
            .await
            .map_err(|error| map_payment_error(&context, operation, error))?;
        let response = PaymentCollectionProjectionPage { items, total };
        rustok_payment_ports::validate_payment_collection_projection_page(
            tenant_id, &request, &response,
        )?;
        Ok(response)
    }

    async fn read_payment_collection_projection(
        &self,
        context: PortContext,
        request: ReadPaymentCollectionProjectionRequest,
    ) -> Result<PaymentCollectionResponse, PortError> {
        let operation = "read_payment_collection_projection";
        let tenant_id = require_admin_read_context(&context, operation)?;
        tracing::debug!(
            boundary = PAYMENT_ADMIN_READ_BOUNDARY,
            operation,
            correlation_id = %context.correlation_id,
            collection_id = %request.collection_id,
            "payment read_payment_collection_projection entered"
        );
        if request.collection_id.is_nil() {
            return Err(PortError::validation(
                "payment.collection_id_nil",
                "collection_id must not be a nil UUID",
            ));
        }
        let response = self
            .inner
            .get_collection(tenant_id, request.collection_id)
            .await
            .map_err(|error| map_payment_error(&context, operation, error))?;
        rustok_payment_ports::validate_payment_collection_projection_response(
            tenant_id, &request, &response,
        )?;
        Ok(response)
    }

    async fn list_refund_projections(
        &self,
        context: PortContext,
        request: ListRefundProjectionsRequest,
    ) -> Result<RefundProjectionPage, PortError> {
        let operation = "list_refund_projections";
        let tenant_id = require_admin_read_context(&context, operation)?;
        tracing::debug!(
            boundary = PAYMENT_ADMIN_READ_BOUNDARY,
            operation,
            correlation_id = %context.correlation_id,
            page = request.page,
            per_page = request.per_page,
            payment_collection_id = ?request.payment_collection_id,
            order_id = ?request.order_id,
            "payment list_refund_projections entered"
        );
        if matches!(request.payment_collection_id, Some(id) if id.is_nil()) {
            return Err(PortError::validation(
                "payment.payment_collection_id_nil",
                "payment_collection_id must not be a nil UUID",
            ));
        }
        if matches!(request.order_id, Some(id) if id.is_nil()) {
            return Err(PortError::validation(
                "payment.order_id_nil",
                "order_id must not be a nil UUID",
            ));
        }
        if request.page == 0 || request.per_page == 0 {
            return Err(PortError::validation(
                "payment.pagination_invalid",
                "page and per_page must be greater than zero",
            ));
        }
        let (items, total) = self
            .inner
            .list_refunds(
                tenant_id,
                ListRefundsInput {
                    page: request.page,
                    per_page: request.per_page,
                    payment_collection_id: request.payment_collection_id,
                    order_id: request.order_id,
                    status: request.status.clone().filter(|s| !s.trim().is_empty()),
                },
            )
            .await
            .map_err(|error| map_payment_error(&context, operation, error))?;
        let response = RefundProjectionPage {
            tenant_id,
            order_id: request.order_id,
            items,
            total,
        };
        rustok_payment_ports::validate_refund_projection_page(tenant_id, &request, &response)?;
        Ok(response)
    }

    async fn read_refund_projection(
        &self,
        context: PortContext,
        request: ReadRefundProjectionRequest,
    ) -> Result<RefundResponse, PortError> {
        let operation = "read_refund_projection";
        let tenant_id = require_admin_read_context(&context, operation)?;
        tracing::debug!(
            boundary = PAYMENT_ADMIN_READ_BOUNDARY,
            operation,
            correlation_id = %context.correlation_id,
            refund_id = %request.refund_id,
            "payment read_refund_projection entered"
        );
        if request.refund_id.is_nil() {
            return Err(PortError::validation(
                "payment.refund_id_nil",
                "refund_id must not be a nil UUID",
            ));
        }
        let response = self
            .inner
            .get_refund(tenant_id, request.refund_id)
            .await
            .map_err(|error| map_payment_error(&context, operation, error))?;
        rustok_payment_ports::validate_refund_projection_response(tenant_id, &request, &response)?;
        Ok(response)
    }
}

fn require_admin_read_context(
    context: &PortContext,
    operation: &'static str,
) -> Result<Uuid, PortError> {
    if let Err(error) = context.require_policy(PortCallPolicy::read()) {
        log_context_rejection(context, operation, "policy", &error);
        return Err(error);
    }
    let tenant_id = Uuid::parse_str(&context.tenant_id).map_err(|_| {
        let error = PortError::validation(
            "payment.admin_read_context_invalid",
            "payment admin read context is invalid",
        );
        log_context_rejection(context, operation, "tenant_id", &error);
        error
    })?;
    if tenant_id.is_nil() {
        let error = PortError::validation(
            "payment.tenant_id_nil",
            "PortContext.tenant_id must not be a nil UUID",
        );
        log_context_rejection(context, operation, "tenant_id", &error);
        return Err(error);
    }
    Ok(tenant_id)
}

fn map_payment_error(
    context: &PortContext,
    operation: &'static str,
    error: PaymentError,
) -> PortError {
    let (kind, code, message, retryable, error_variant) = match &error {
        PaymentError::PaymentCollectionNotFound(_)
        | PaymentError::PaymentNotFound(_)
        | PaymentError::RefundNotFound(_) => (
            PortErrorKind::NotFound,
            "payment.admin_read_not_found",
            "payment resource was not found",
            false,
            "not_found",
        ),
        PaymentError::Validation(_) => (
            PortErrorKind::Validation,
            "payment.admin_read_validation",
            "payment read request is invalid",
            false,
            "validation",
        ),
        PaymentError::InvalidTransition { .. } | PaymentError::ProviderRejected { .. } => (
            PortErrorKind::Conflict,
            "payment.admin_read_conflict",
            "payment state conflicts with the read request",
            false,
            "conflict",
        ),
        PaymentError::ProviderConfiguration { .. } => (
            PortErrorKind::Unavailable,
            "payment.admin_read_configuration",
            "payment read capability is temporarily unavailable",
            true,
            "provider_configuration",
        ),
        PaymentError::ProviderUnavailable { .. } | PaymentError::Database(_) => (
            PortErrorKind::Unavailable,
            "payment.admin_read_unavailable",
            "payment read capability is temporarily unavailable",
            true,
            "unavailable",
        ),
        PaymentError::ProviderInvalidResponse { .. }
        | PaymentError::ProviderOutcomeUnknown { .. } => (
            PortErrorKind::InvariantViolation,
            "payment.admin_read_invariant",
            "payment state could not be read safely",
            false,
            "invariant_violation",
        ),
    };
    let technical_failure = matches!(
        &kind,
        PortErrorKind::Unavailable | PortErrorKind::InvariantViolation
    );
    if technical_failure {
        tracing::error!(
            owner = PAYMENT_ADMIN_READ_OWNER,
            operation,
            correlation_id = %context.correlation_id,
            tenant_id_length = context.tenant_id.chars().count(),
            actor_kind = actor_kind(&context.actor.kind),
            actor_id_length = context.actor.id.chars().count(),
            channel_present = context.channel.is_some(),
            locale_length = context.locale.chars().count(),
            deadline_ms = ?context.deadline_ms,
            error_variant,
            boundary = PAYMENT_ADMIN_READ_BOUNDARY,
            "payment admin read owner operation failed"
        );
    } else {
        tracing::warn!(
            owner = PAYMENT_ADMIN_READ_OWNER,
            operation,
            correlation_id = %context.correlation_id,
            tenant_id_length = context.tenant_id.chars().count(),
            actor_kind = actor_kind(&context.actor.kind),
            actor_id_length = context.actor.id.chars().count(),
            channel_present = context.channel.is_some(),
            locale_length = context.locale.chars().count(),
            deadline_ms = ?context.deadline_ms,
            error_variant,
            boundary = PAYMENT_ADMIN_READ_BOUNDARY,
            "payment admin read owner operation was rejected"
        );
    }
    PortError::new(kind, code, message, retryable)
}

fn log_context_rejection(
    context: &PortContext,
    operation: &'static str,
    admission: &'static str,
    error: &PortError,
) {
    tracing::warn!(
        owner = PAYMENT_ADMIN_READ_OWNER,
        operation,
        admission,
        correlation_id = %context.correlation_id,
        tenant_id_length = context.tenant_id.chars().count(),
        actor_kind = actor_kind(&context.actor.kind),
        actor_id_length = context.actor.id.chars().count(),
        channel_present = context.channel.is_some(),
        locale_length = context.locale.chars().count(),
        deadline_ms = ?context.deadline_ms,
        code = %error.code,
        retryable = error.retryable,
        boundary = PAYMENT_ADMIN_READ_BOUNDARY,
        "payment admin read context was rejected"
    );
}

fn actor_kind(kind: &PortActorKind) -> &'static str {
    match kind {
        PortActorKind::User => "user",
        PortActorKind::Service => "service",
        PortActorKind::System => "system",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::{PortActor, PortContext};

    #[test]
    fn require_admin_read_context_accepts_valid_and_rejects_nil_or_invalid() {
        let valid_tenant = Uuid::new_v4();
        let ctx = PortContext::new(
            valid_tenant.to_string(),
            PortActor::system(),
            "en-US",
            Uuid::new_v4(),
        )
        .with_deadline(std::time::Duration::from_millis(5000));
        assert_eq!(
            require_admin_read_context(&ctx, "test_op").unwrap(),
            valid_tenant
        );

        let nil_ctx = PortContext::new(
            Uuid::nil().to_string(),
            PortActor::system(),
            "en-US",
            Uuid::new_v4(),
        )
        .with_deadline(std::time::Duration::from_millis(5000));
        let err = require_admin_read_context(&nil_ctx, "test_op").unwrap_err();
        assert_eq!(err.code, "payment.tenant_id_nil");
        assert_eq!(err.kind, PortErrorKind::Validation);

        let invalid_ctx =
            PortContext::new("not-a-uuid", PortActor::system(), "en-US", Uuid::new_v4())
                .with_deadline(std::time::Duration::from_millis(5000));
        let err = require_admin_read_context(&invalid_ctx, "test_op").unwrap_err();
        assert_eq!(err.code, "payment.admin_read_context_invalid");
        assert_eq!(err.kind, PortErrorKind::Validation);
    }
}
