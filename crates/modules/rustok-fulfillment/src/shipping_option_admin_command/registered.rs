//! Regression for the native root re-export of the portable registered writer.
use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use rustok_api::{Permission, PortActor, PortContext, PortError, PortErrorKind};
use rustok_fulfillment_ports::{
    CreateAdminShippingOptionRequest, DeactivateAdminShippingOptionRequest,
    ReactivateAdminShippingOptionRequest, ShippingOptionAdminCommandPort, ShippingOptionResponse,
    UpdateAdminShippingOptionRequest,
};
use uuid::Uuid;

struct UncalledWriter;
#[async_trait]
impl ShippingOptionAdminCommandPort for UncalledWriter {
    async fn create_shipping_option(
        &self,
        _: PortContext,
        _: CreateAdminShippingOptionRequest,
    ) -> Result<ShippingOptionResponse, PortError> {
        panic!("unexpected create")
    }
    async fn update_shipping_option(
        &self,
        _: PortContext,
        _: UpdateAdminShippingOptionRequest,
    ) -> Result<ShippingOptionResponse, PortError> {
        panic!("unexpected update")
    }
    async fn deactivate_shipping_option(
        &self,
        _: PortContext,
        _: DeactivateAdminShippingOptionRequest,
    ) -> Result<ShippingOptionResponse, PortError> {
        panic!("unauthorized deactivation")
    }
    async fn reactivate_shipping_option(
        &self,
        _: PortContext,
        _: ReactivateAdminShippingOptionRequest,
    ) -> Result<ShippingOptionResponse, PortError> {
        panic!("unexpected reactivate")
    }
}

#[tokio::test]
async fn registered_writer_requires_the_specific_grant_and_write_context() {
    let runtime =
        crate::ShippingOptionAdminCommandRuntime::from_module_writer(Arc::new(UncalledWriter));
    let context = PortContext::new(
        Uuid::new_v4().to_string(),
        PortActor::service("shipping-option-test"),
        "en",
        "shipping-option-test",
    )
    .with_deadline(Duration::from_secs(2));
    let request = || DeactivateAdminShippingOptionRequest {
        shipping_option_id: Uuid::new_v4(),
    };
    assert!(
        runtime
            .command_port()
            .deactivate_shipping_option(context.clone(), request())
            .await
            .is_err()
    );
    let context = context
        .with_idempotency_key("shipping-option-test")
        .with_claim(Permission::FULFILLMENTS_CREATE.to_string());
    assert_eq!(
        runtime
            .command_port()
            .deactivate_shipping_option(context, request())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
}
