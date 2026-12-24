mod aggregate_error_safety;
mod checkout_completion_command_error_safety;
mod graphql_adapter;
mod native_server_adapter;
mod payment_collection_command_error_safety;
mod shared_adapter;
mod shipping_option_command_error_safety;

use crate::core::{
    CheckoutCompletionCommandRequest, FetchCommerceRequest, PaymentCollectionCommandRequest,
    SelectShippingOptionRequest,
};
use crate::model::{
    StorefrontCheckoutCompletion, StorefrontCheckoutPaymentCollection, StorefrontCommerceData,
};
use rustok_fulfillment_storefront::transport::select_shipping_option;
use rustok_order_storefront::transport::complete_checkout;
use rustok_payment_storefront::transport::create_payment_collection;
use rustok_ui_transport::{UiTransportPath, execute_selected_transport};
use shared_adapter::ApiError;

pub async fn fetch_storefront_commerce(
    request: FetchCommerceRequest,
) -> Result<StorefrontCommerceData, ApiError> {
    let error_context = aggregate_error_safety::AggregateFetchErrorContext::new(&request);
    let native_request = request.clone();
    execute_selected_transport(
        "commerce",
        selected_transport_path(),
        move || native_server_adapter::fetch_storefront_commerce(native_request),
        move || graphql_adapter::fetch_storefront_commerce(request),
    )
    .await
    .map_err(|error| error_context.map_error(error))
}

pub async fn create_storefront_payment_collection(
    request: PaymentCollectionCommandRequest,
) -> Result<StorefrontCheckoutPaymentCollection, ApiError> {
    let error_context =
        payment_collection_command_error_safety::PaymentCollectionCommandErrorContext::new(
            &request,
        );
    create_payment_collection(request)
        .await
        .map_err(|error| error_context.map_error(error))
}

pub async fn select_storefront_shipping_option(
    request: SelectShippingOptionRequest,
) -> Result<(), ApiError> {
    let error_context =
        shipping_option_command_error_safety::ShippingOptionCommandErrorContext::new(&request);
    select_shipping_option(request.owner_request)
        .await
        .map_err(|error| error_context.map_error(error))
}

pub async fn complete_storefront_checkout(
    request: CheckoutCompletionCommandRequest,
) -> Result<StorefrontCheckoutCompletion, ApiError> {
    let error_context =
        checkout_completion_command_error_safety::CheckoutCompletionCommandErrorContext::new(
            &request,
        );
    complete_checkout(request)
        .await
        .map_err(|error| error_context.map_error(error))
}

fn selected_transport_path() -> UiTransportPath {
    #[cfg(any(feature = "ssr", feature = "hydrate"))]
    {
        UiTransportPath::NativeServer
    }
    #[cfg(not(any(feature = "ssr", feature = "hydrate")))]
    {
        UiTransportPath::Graphql
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(any(feature = "ssr", feature = "hydrate")))]
    #[test]
    fn default_test_profile_uses_graphql_transport_without_native_fallback() {
        assert_eq!(selected_transport_path(), UiTransportPath::Graphql);
    }

    #[cfg(any(feature = "ssr", feature = "hydrate"))]
    #[test]
    fn ssr_test_profile_uses_native_server_transport() {
        assert_eq!(selected_transport_path(), UiTransportPath::NativeServer);
    }
}

/// Resolve Shop URL settings only for an admitted tenant/channel. The host
/// applies tenant-effective Commerce and Product policy before calling this.
#[cfg(feature = "ssr")]
pub async fn read_admitted_shop_routes(
    locales: &[String],
) -> Result<
    Option<Vec<rustok_commerce::storefront_shop_routes::ShopLocaleRoute>>,
    rustok_api::PortError,
> {
    use leptos::prelude::use_context;
    use rustok_api::{HostRuntimeContext, RequestContext, TenantContext};
    use rustok_commerce::storefront_shop_routes::{read_shop_routes, shop_route_channel_admitted};

    let unavailable = || {
        rustok_api::PortError::unavailable(
            "commerce.shop_routes_unavailable",
            "Storefront shop routes are unavailable",
        )
    };
    let host = use_context::<HostRuntimeContext>().ok_or_else(unavailable)?;
    let tenant = leptos_axum::extract::<TenantContext>()
        .await
        .map_err(|_| unavailable())?;
    let request = leptos_axum::extract::<RequestContext>()
        .await
        .map_err(|_| unavailable())?;
    if !tenant.is_active || tenant.id.is_nil() || tenant.id != request.tenant_id {
        return Ok(None);
    }
    // Module Manager/Tenant, independently of Channel, decides whether the
    // storefront may expose Commerce and Product routes.
    let reader = host
        .shared_get::<rustok_api::module_policy::SharedModuleEffectivePolicyReader>()
        .ok_or_else(unavailable)?;
    let policy = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        reader.0.resolve(tenant.id),
    )
    .await
    .map_err(|_| unavailable())?
    .map_err(|_| unavailable())?;
    if !["commerce", "product"].iter().all(|slug| {
        policy
            .decisions
            .iter()
            .any(|decision| decision.module_slug == *slug && decision.enabled)
    }) {
        return Ok(None);
    }
    if !shop_route_channel_admitted(Some(&host), tenant.id, &request)
        .await
        .map_err(|_| unavailable())?
    {
        return Ok(None);
    }
    let selected = leptos_axum::extract::<rustok_api::OptionalChannel>()
        .await
        .ok()
        .and_then(|channel| channel.0)
        .filter(|channel| {
            Some(channel.id) == request.channel_id
                && Some(channel.slug.as_str()) == request.channel_slug.as_deref()
        });
    if request.channel_id.is_some() && selected.is_none() {
        return Ok(None);
    }
    read_shop_routes(Some(&host), tenant.id, locales, selected.as_ref())
        .await
        .map(Some)
        .map_err(|_| unavailable())
}
