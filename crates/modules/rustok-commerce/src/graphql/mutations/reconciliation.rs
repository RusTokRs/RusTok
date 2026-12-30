use async_graphql::{Context, ErrorExtensions, Object, Result};
use rustok_api::{Permission, PortError, PortErrorKind, graphql::require_module_enabled};
use rustok_payment_ports::RetryRefundProviderRequest;
use uuid::Uuid;

use crate::graphql_runtime::CommerceGraphqlRuntimeData;

use super::super::{MODULE_SLUG, require_commerce_permission, types::GqlRefund};
use super::provider_operations::payment_refund_transition_context;

fn reconciliation_graphql_error(error: PortError) -> async_graphql::Error {
    let (message, code) = match (error.code.as_str(), &error.kind) {
        ("payment.provider_not_configured", _) => (
            "Payment reconciliation is not configured",
            "PAYMENT_CONFIGURATION_ERROR",
        ),
        (
            "payment.refund_reserved_reconciliation_required" | "payment.provider_outcome_unknown",
            _,
        )
        | (_, PortErrorKind::InvariantViolation) => (
            "Payment operation requires reconciliation",
            "PAYMENT_RECONCILIATION_REQUIRED",
        ),
        ("payment.provider_operation_in_progress", _) | (_, PortErrorKind::Conflict) => (
            "Payment reconciliation conflicts with the current state",
            "PAYMENT_RECONCILIATION_STATE_CONFLICT",
        ),
        (_, PortErrorKind::Validation) => (
            "Payment reconciliation request is invalid",
            "PAYMENT_RECONCILIATION_REQUEST_INVALID",
        ),
        (_, PortErrorKind::NotFound) => (
            "Payment resource was not found",
            "PAYMENT_RESOURCE_NOT_FOUND",
        ),
        (_, PortErrorKind::Forbidden) => ("Payment reconciliation is forbidden", "FORBIDDEN"),
        (_, PortErrorKind::Unavailable | PortErrorKind::Timeout) => (
            "Payment reconciliation is temporarily unavailable",
            "PAYMENT_RECONCILIATION_TEMPORARILY_UNAVAILABLE",
        ),
    };
    async_graphql::Error::new(message).extend_with(|_, extensions| {
        extensions.set("code", code);
        extensions.set(
            "retryable",
            error.retryable && code != "PAYMENT_RECONCILIATION_REQUIRED",
        );
    })
}

#[derive(Default)]
pub struct CommerceReconciliationMutation;

#[Object]
impl CommerceReconciliationMutation {
    /// Resume a previously journaled refund provider operation using its original
    /// persisted request and idempotency key.
    async fn retry_refund_provider(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        refund_id: Uuid,
    ) -> Result<GqlRefund> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PAYMENTS_UPDATE],
            "Permission denied: payments:update required",
        )?;
        let context =
            payment_refund_transition_context(ctx, tenant_id, refund_id, "retry_refund_provider")?;
        let runtime = ctx
            .data_opt::<CommerceGraphqlRuntimeData>()
            .ok_or_else(|| {
                reconciliation_graphql_error(PortError::unavailable(
                    "payment.refund_provider_retry_unavailable",
                    "Payment admin runtime is unavailable",
                ))
            })?;
        let refund = runtime
            .payment_command_runtime()
            .refund_command_port()
            .retry_refund_provider(context, RetryRefundProviderRequest { refund_id })
            .await
            .map_err(reconciliation_graphql_error)?;
        if refund.id != refund_id || refund.tenant_id != tenant_id {
            return Err(reconciliation_graphql_error(PortError::new(
                PortErrorKind::InvariantViolation,
                "payment.refund_provider_retry_scope_mismatch",
                "Payment returned a refund outside the requested scope",
                false,
            )));
        }
        Ok(refund.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_selected_refund_outcome_is_non_retryable_and_redacted() {
        for code in [
            "payment.provider_outcome_unknown",
            "payment.refund_reserved_reconciliation_required",
        ] {
            let error = reconciliation_graphql_error(PortError::new(
                PortErrorKind::Conflict,
                code,
                "untrusted provider diagnostic",
                true,
            ));
            assert_eq!(error.message, "Payment operation requires reconciliation");
            let extensions = error.extensions.unwrap();
            assert_eq!(
                extensions.get("code"),
                Some(&async_graphql::Value::from(
                    "PAYMENT_RECONCILIATION_REQUIRED"
                ))
            );
            assert_eq!(
                extensions.get("retryable"),
                Some(&async_graphql::Value::from(false))
            );
        }
    }
}
