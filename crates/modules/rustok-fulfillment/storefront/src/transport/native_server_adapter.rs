mod native_client_error_safety;
mod server_functions;

use self::native_client_error_safety::NativeClientErrorContext;
use super::{SelectShippingOptionRequest, ShippingSelectionTransportError};

pub async fn select_shipping_option(
    request: SelectShippingOptionRequest,
) -> Result<(), ShippingSelectionTransportError> {
    let context = NativeClientErrorContext::validate_and_new(&request)?;
    server_functions::select_shipping_option_server(request)
        .await
        .map_err(|error| context.map_error(error))
}

pub(super) async fn change_delivery_country(
    cart_id: String,
    country_code: String,
) -> Result<(), ShippingSelectionTransportError> {
    server_functions::change_delivery_country_native(cart_id, country_code)
        .await
        .map_err(|_| {
            ShippingSelectionTransportError::ServerFn("Delivery country is unconfirmed".into())
        })
}
