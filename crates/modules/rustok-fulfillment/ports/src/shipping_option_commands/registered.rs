use std::sync::Arc;

use crate::{
    CreateAdminShippingOptionRequest, DeactivateAdminShippingOptionRequest,
    ReactivateAdminShippingOptionRequest, ShippingOptionAdminCommandPort, ShippingOptionResponse,
    UpdateAdminShippingOptionRequest,
};
use async_trait::async_trait;
use rustok_api::{Permission, PortCallPolicy, PortContext, PortError};
use uuid::Uuid;

/// Protect the native registration boundary without owning the writer's transaction or receipt.
pub(super) struct RegisteredShippingOptionWriter(
    pub(super) Arc<dyn ShippingOptionAdminCommandPort>,
);

fn admit(
    context: &PortContext,
    permission: Permission,
    target: Option<Uuid>,
) -> Result<Uuid, PortError> {
    context.require_policy(PortCallPolicy::write())?;
    if !context.claims.contains(&permission.to_string()) {
        return Err(PortError::forbidden(
            "fulfillment.shipping_option_command_forbidden",
            "Shipping option command permission is required",
        ));
    }
    if target.is_some_and(|id| id.is_nil()) {
        return Err(PortError::validation(
            "fulfillment.shipping_option_id_nil",
            "shipping option id cannot be nil",
        ));
    }
    Uuid::parse_str(&context.tenant_id)
        .ok()
        .filter(|tenant| !tenant.is_nil())
        .ok_or_else(|| {
            PortError::validation(
                "fulfillment.tenant_id_invalid",
                "fulfillment command tenant context is invalid",
            )
        })
}

fn check_result(
    option: ShippingOptionResponse,
    tenant: Uuid,
    target: Option<Uuid>,
    active: Option<bool>,
) -> Result<ShippingOptionResponse, PortError> {
    if option.tenant_id != tenant
        || option.id.is_nil()
        || target.is_some_and(|id| option.id != id)
        || active.is_some_and(|active| option.active != active)
    {
        return Err(PortError::invariant_violation(
            "fulfillment.invalid_shipping_option_command_result",
            "Shipping option command returned an inconsistent result",
        ));
    }
    Ok(option)
}

#[async_trait]
impl ShippingOptionAdminCommandPort for RegisteredShippingOptionWriter {
    async fn create_shipping_option(
        &self,
        context: PortContext,
        request: CreateAdminShippingOptionRequest,
    ) -> Result<ShippingOptionResponse, PortError> {
        let tenant = admit(&context, Permission::FULFILLMENTS_CREATE, None)?;
        let option = self.0.create_shipping_option(context, request).await?;
        check_result(option, tenant, None, Some(true))
    }

    async fn update_shipping_option(
        &self,
        context: PortContext,
        request: UpdateAdminShippingOptionRequest,
    ) -> Result<ShippingOptionResponse, PortError> {
        let target = Some(request.shipping_option_id);
        let tenant = admit(&context, Permission::FULFILLMENTS_UPDATE, target)?;
        let option = self.0.update_shipping_option(context, request).await?;
        check_result(option, tenant, target, None)
    }

    async fn deactivate_shipping_option(
        &self,
        context: PortContext,
        request: DeactivateAdminShippingOptionRequest,
    ) -> Result<ShippingOptionResponse, PortError> {
        let target = Some(request.shipping_option_id);
        let tenant = admit(&context, Permission::FULFILLMENTS_UPDATE, target)?;
        let option = self.0.deactivate_shipping_option(context, request).await?;
        check_result(option, tenant, target, Some(false))
    }

    async fn reactivate_shipping_option(
        &self,
        context: PortContext,
        request: ReactivateAdminShippingOptionRequest,
    ) -> Result<ShippingOptionResponse, PortError> {
        let target = Some(request.shipping_option_id);
        let tenant = admit(&context, Permission::FULFILLMENTS_UPDATE, target)?;
        let option = self.0.reactivate_shipping_option(context, request).await?;
        check_result(option, tenant, target, Some(true))
    }
}

/// Deliberately absent owner: no native fallback, fabricated receipt or write.
pub(super) struct WithheldShippingOptionWriter;

fn withheld() -> PortError {
    PortError::unavailable(
        "fulfillment.shipping_option_command_unavailable",
        "Shipping option command owner is unavailable",
    )
}

#[async_trait]
impl ShippingOptionAdminCommandPort for WithheldShippingOptionWriter {
    async fn create_shipping_option(
        &self,
        _: PortContext,
        _: CreateAdminShippingOptionRequest,
    ) -> Result<ShippingOptionResponse, PortError> {
        Err(withheld())
    }
    async fn update_shipping_option(
        &self,
        _: PortContext,
        _: UpdateAdminShippingOptionRequest,
    ) -> Result<ShippingOptionResponse, PortError> {
        Err(withheld())
    }
    async fn deactivate_shipping_option(
        &self,
        _: PortContext,
        _: DeactivateAdminShippingOptionRequest,
    ) -> Result<ShippingOptionResponse, PortError> {
        Err(withheld())
    }
    async fn reactivate_shipping_option(
        &self,
        _: PortContext,
        _: ReactivateAdminShippingOptionRequest,
    ) -> Result<ShippingOptionResponse, PortError> {
        Err(withheld())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::{PortActor, PortErrorKind};
    use std::time::Duration;

    #[test]
    fn registered_writer_requires_the_specific_grant_and_write_context() {
        let tenant = Uuid::new_v4();
        let target = Some(Uuid::new_v4());
        let context = PortContext::new(
            tenant.to_string(),
            PortActor::service("shipping-option-test"),
            "en",
            "shipping-option-test",
        )
        .with_deadline(Duration::from_secs(2));
        assert!(admit(&context, Permission::FULFILLMENTS_UPDATE, target).is_err());

        let context = context
            .with_idempotency_key("shipping-option-test")
            .with_claim(Permission::FULFILLMENTS_CREATE.to_string());
        assert_eq!(
            admit(&context, Permission::FULFILLMENTS_UPDATE, target)
                .unwrap_err()
                .kind,
            PortErrorKind::Forbidden,
        );
        assert_eq!(
            admit(&context, Permission::FULFILLMENTS_CREATE, None).unwrap(),
            tenant
        );
    }
}
