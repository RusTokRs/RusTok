//! Storefront identity admission shared by owner-port HTTP and GraphQL adapters.
use rustok_api::{AuthContext, PortContext, PortError, PortErrorKind, RequestContext};
use rustok_customer::{CustomerReadPort, CustomerResponse, CustomerUserProjectionRequest};
use uuid::Uuid;

pub(crate) fn authenticated_customer_context(
    tenant_id: Uuid,
    request: &RequestContext,
    auth: &AuthContext,
) -> PortContext {
    let context = PortContext::new(
        tenant_id.to_string(),
        auth.port_actor(),
        &request.locale,
        &request.correlation_id,
    )
    .with_deadline(std::time::Duration::from_secs(2));
    match request.channel_slug.as_deref() {
        Some(channel) => context.with_channel(channel),
        None => context,
    }
}

pub(crate) fn customer_identity_missing(error: &PortError) -> bool {
    error.kind == PortErrorKind::NotFound && error.code == "customer.customer_by_user_not_found"
}

pub(crate) async fn read_authenticated_customer(
    port: Option<&dyn CustomerReadPort>,
    context: PortContext,
    tenant_id: Uuid,
    auth: &AuthContext,
) -> Result<CustomerResponse, PortError> {
    if tenant_id.is_nil() || auth.tenant_id != tenant_id || auth.user_id.is_nil() {
        return Err(PortError::forbidden(
            "customer.identity_scope_invalid",
            "Customer identity is not in the authenticated tenant",
        ));
    }
    let port = port.ok_or_else(|| {
        PortError::unavailable(
            "customer.owner_unavailable",
            "Customer owner is not configured",
        )
    })?;
    let deadline = std::time::Duration::from_millis(context.deadline_ms.unwrap_or_default());
    let customer = tokio::time::timeout(
        deadline,
        port.read_customer_projection_by_user(
            context,
            CustomerUserProjectionRequest {
                user_id: auth.user_id,
            },
        ),
    )
    .await
    .map_err(|_| {
        PortError::timeout(
            "customer.identity_deadline",
            "Customer identity lookup timed out",
        )
    })??;
    if customer.id.is_nil()
        || customer.tenant_id != tenant_id
        || customer.user_id != Some(auth.user_id)
    {
        return Err(PortError::invariant_violation(
            "customer.identity_projection_mismatch",
            "Customer owner returned an unrelated identity",
        ));
    }
    Ok(customer)
}
