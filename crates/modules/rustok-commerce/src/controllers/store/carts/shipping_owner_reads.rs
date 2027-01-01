use rustok_api::{AuthContext, PortContext, PortError, PortErrorKind, RequestContext};
use rustok_cart_ports::CartStorefrontPort;
use rustok_channel_ports::ActiveChannelSelectionPort;
use rustok_fulfillment_ports::{
    ListShippingOptionProjectionsRequest, ReadShippingOptionProjectionRequest,
    ShippingOptionReadPort, ShippingOptionResponse,
};
use rustok_web::{HttpError, HttpResult};
use std::collections::BTreeSet;
use uuid::Uuid;

use crate::{
    dto::{CartResponse, UpdateCartContextInput},
    storefront_channel::is_metadata_visible_for_public_channel,
    storefront_shipping::{
        enrich_cart_delivery_groups_from_options, is_shipping_option_compatible_with_profiles,
        normalize_shipping_profile_slug,
    },
};

use super::super::{StoreCartContextPatch, StoreCartResponse};

pub(super) struct SelectedShippingOptionValidation<'a> {
    pub(super) selected_shipping_option_id: Option<Uuid>,
    pub(super) shipping_selections: Option<&'a [crate::dto::CartShippingSelectionInput]>,
    pub(super) currency_code: &'a str,
    pub(super) public_channel_slug: Option<&'a str>,
    pub(super) requested_locale: Option<&'a str>,
    pub(super) tenant_default_locale: Option<&'a str>,
}

const STOREFRONT_CART_SHIPPING_OWNER: &str = "rustok_fulfillment";
const STOREFRONT_CART_SHIPPING_BOUNDARY: &str = "commerce_storefront_cart_shipping_http";

fn shipping_read_context(
    tenant_id: Uuid,
    request_context: &RequestContext,
    auth: Option<&AuthContext>,
    cart_id: Uuid,
    operation: &str,
) -> PortContext {
    super::super::storefront_cart_port_context(
        tenant_id,
        request_context,
        auth,
        cart_id,
        operation,
        false,
    )
}

fn map_shipping_port_error(
    error: PortError,
    context: &PortContext,
    operation: &'static str,
    tenant_id: Uuid,
    cart_id: Uuid,
) -> HttpError {
    let (status, code, message, error_kind) = match &error.kind {
        PortErrorKind::Validation => (
            axum::http::StatusCode::BAD_REQUEST,
            "commerce_store_shipping_invalid",
            "Shipping request is invalid",
            "validation",
        ),
        PortErrorKind::NotFound => (
            axum::http::StatusCode::NOT_FOUND,
            "commerce_store_not_found",
            "Commerce resource not found",
            "not_found",
        ),
        PortErrorKind::Conflict => (
            axum::http::StatusCode::CONFLICT,
            "commerce_store_shipping_state_conflict",
            "Shipping operation conflicts with the current state",
            "state_conflict",
        ),
        PortErrorKind::Unavailable | PortErrorKind::Timeout => (
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "commerce_store_shipping_unavailable",
            "Shipping service is temporarily unavailable",
            "unavailable",
        ),
        PortErrorKind::Forbidden | PortErrorKind::InvariantViolation => (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "commerce_store_shipping_failed",
            "Shipping operation could not be completed safely",
            "owner_failure",
        ),
    };

    tracing::error!(
        owner = STOREFRONT_CART_SHIPPING_OWNER,
        operation,
        correlation_id = %context.correlation_id,
        tenant_id_non_nil = !tenant_id.is_nil(),
        cart_id_non_nil = !cart_id.is_nil(),
        owner_error_kind = ?error.kind,
        owner_code_length = error.code.chars().count(),
        retryable = error.retryable,
        error_kind,
        public_code = code,
        status = status.as_u16(),
        boundary = STOREFRONT_CART_SHIPPING_BOUNDARY,
        "storefront cart shipping owner read failed with bounded diagnostics"
    );

    HttpError::new(status, code, message).with_retryable(error.retryable)
}

pub(super) async fn enrich_storefront_cart_for_read(
    shipping_option_read_port: &dyn ShippingOptionReadPort,
    stored_channel_admission: Option<&dyn ActiveChannelSelectionPort>,
    tenant_id: Uuid,
    request_context: &RequestContext,
    auth: Option<&AuthContext>,
    tenant_default_locale: &str,
    cart: CartResponse,
) -> HttpResult<CartResponse> {
    // No delivery quote is needed for a cart without physical delivery groups.
    if cart.delivery_groups.is_empty() {
        return Ok(cart);
    }
    let (channel, options) = prepare_cart_shipping_response(
        shipping_option_read_port,
        stored_channel_admission,
        tenant_id,
        request_context,
        auth,
        request_context.locale.as_str(),
        tenant_default_locale,
        &cart,
    )
    .await?;
    Ok(apply_cart_shipping_options(
        cart,
        options,
        channel.as_deref(),
    ))
}

pub(super) async fn prepare_line_mutation_shipping_response(
    runtime: &crate::controllers::CommerceHttpRuntime,
    tenant_id: Uuid,
    request_context: &RequestContext,
    auth: Option<&AuthContext>,
    tenant_default_locale: &str,
    cart: &CartResponse,
    has_delivery_groups: bool,
) -> HttpResult<(Option<String>, Vec<ShippingOptionResponse>)> {
    if !has_delivery_groups {
        return Ok((None, Vec::new()));
    }
    prepare_cart_shipping_response(
        runtime.shipping_option_read_port().as_ref(),
        runtime.stored_channel_admission.as_deref(),
        tenant_id,
        request_context,
        auth,
        cart.locale_code
            .as_deref()
            .unwrap_or(&request_context.locale),
        tenant_default_locale,
        cart,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn prepare_cart_shipping_response(
    shipping_option_read_port: &dyn ShippingOptionReadPort,
    stored_channel_admission: Option<&dyn ActiveChannelSelectionPort>,
    tenant_id: Uuid,
    request_context: &RequestContext,
    auth: Option<&AuthContext>,
    requested_locale: &str,
    tenant_default_locale: &str,
    cart: &CartResponse,
) -> HttpResult<(Option<String>, Vec<ShippingOptionResponse>)> {
    let mut context = shipping_read_context(
        tenant_id,
        request_context,
        auth,
        cart.id,
        "shipping-channel",
    );
    let saved_channel = crate::storefront_channel::resolve_cart_channel_with_port(
        stored_channel_admission,
        &context,
        cart,
    )
    .await
    .map_err(|error| match error.kind {
        PortErrorKind::Forbidden => HttpError::forbidden(
            "commerce_store_shipping_channel_denied",
            "Shipping is not available in the saved cart channel",
        ),
        _ => super::super::map_storefront_channel_error(error, request_context),
    })?;
    context.channel = saved_channel.clone();
    context.locale = requested_locale.to_owned();
    let options = list_cart_shipping_options(
        shipping_option_read_port,
        tenant_id,
        context,
        requested_locale,
        tenant_default_locale,
        cart.id,
    )
    .await?;
    Ok((saved_channel, options))
}

async fn list_cart_shipping_options(
    shipping_option_read_port: &dyn ShippingOptionReadPort,
    tenant_id: Uuid,
    context: PortContext,
    requested_locale: &str,
    tenant_default_locale: &str,
    cart_id: Uuid,
) -> HttpResult<Vec<ShippingOptionResponse>> {
    shipping_option_read_port
        .list_shipping_option_projections(
            context.clone(),
            ListShippingOptionProjectionsRequest {
                requested_locale: Some(requested_locale.to_owned()),
                tenant_default_locale: Some(tenant_default_locale.to_string()),
            },
        )
        .await
        .map_err(|error| {
            map_shipping_port_error(
                error,
                &context,
                "list_shipping_option_projections",
                tenant_id,
                cart_id,
            )
        })
}

pub(super) fn apply_cart_shipping_options(
    cart: CartResponse,
    options: Vec<ShippingOptionResponse>,
    public_channel_slug: Option<&str>,
) -> CartResponse {
    let mut cart = enrich_cart_delivery_groups_from_options(cart, options, public_channel_slug);

    if cart.delivery_groups.len() == 1 {
        let is_compatible = |opt_id: Uuid| {
            cart.delivery_groups[0]
                .available_shipping_options
                .iter()
                .any(|opt| opt.id == opt_id)
        };
        let selected_id = cart.delivery_groups[0]
            .selected_shipping_option_id
            .filter(|id| is_compatible(*id))
            .or_else(|| {
                cart.selected_shipping_option_id
                    .filter(|id| is_compatible(*id))
            });

        cart.delivery_groups[0].selected_shipping_option_id = selected_id;
        cart.selected_shipping_option_id = selected_id;
    }

    cart
}

async fn validate_selected_shipping_option(
    shipping_option_read_port: &dyn ShippingOptionReadPort,
    tenant_id: Uuid,
    request_context: &RequestContext,
    auth: Option<&AuthContext>,
    cart: &CartResponse,
    validation: SelectedShippingOptionValidation<'_>,
) -> HttpResult<()> {
    let selections = if let Some(shipping_selections) = validation.shipping_selections {
        shipping_selections.to_vec()
    } else if let Some(selected_shipping_option_id) = validation.selected_shipping_option_id {
        if cart.delivery_groups.len() > 1 {
            return Err(HttpError::bad_request(
                "commerce_store_invalid",
                "selected_shipping_option_id can only be used for carts with a single delivery group"
                    .to_string(),
            ));
        }
        cart.delivery_groups
            .first()
            .map(|group| {
                vec![crate::dto::CartShippingSelectionInput {
                    shipping_profile_slug: group.shipping_profile_slug.clone(),
                    seller_id: group.seller_id.clone(),
                    seller_scope: None,
                    selected_shipping_option_id: Some(selected_shipping_option_id),
                }]
            })
            .unwrap_or_default()
    } else {
        super::super::current_shipping_selections(cart)
    };

    for selection in selections {
        let Some(selected_shipping_option_id) = selection.selected_shipping_option_id else {
            continue;
        };
        let required_shipping_profiles = BTreeSet::from([normalize_shipping_profile_slug(
            selection.shipping_profile_slug.as_str(),
        )
        .unwrap_or_else(|| "default".to_string())]);
        let context = shipping_read_context(
            tenant_id,
            request_context,
            auth,
            cart.id,
            "shipping-option-read",
        );
        let option = shipping_option_read_port
            .read_shipping_option_projection(
                context.clone(),
                ReadShippingOptionProjectionRequest {
                    shipping_option_id: selected_shipping_option_id,
                    requested_locale: validation.requested_locale.map(str::to_string),
                    tenant_default_locale: validation.tenant_default_locale.map(str::to_string),
                },
            )
            .await
            .map_err(|error| {
                map_shipping_port_error(
                    error,
                    &context,
                    "read_shipping_option_projection",
                    tenant_id,
                    cart.id,
                )
            })?;
        if !option
            .currency_code
            .eq_ignore_ascii_case(validation.currency_code)
        {
            return Err(HttpError::bad_request(
                "commerce_store_invalid",
                format!(
                    "Shipping option {} uses currency {}, expected {}",
                    option.id, option.currency_code, validation.currency_code
                ),
            ));
        }
        if !is_metadata_visible_for_public_channel(&option.metadata, validation.public_channel_slug)
        {
            return Err(HttpError::bad_request(
                "commerce_store_invalid",
                format!(
                    "Shipping option {} is not available for the current channel",
                    option.id
                ),
            ));
        }
        if !is_shipping_option_compatible_with_profiles(&option, &required_shipping_profiles) {
            return Err(HttpError::bad_request(
                "commerce_store_invalid",
                format!(
                    "Shipping option {} is not compatible with shipping profile {}",
                    option.id, selection.shipping_profile_slug
                ),
            ));
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn apply_cart_context_patch(
    pricing: Option<&dyn rustok_pricing_ports::PricingReadPort>,
    storefront_port: &dyn CartStorefrontPort,
    shipping_option_read_port: &dyn ShippingOptionReadPort,
    stored_channel_admission: Option<&dyn ActiveChannelSelectionPort>,
    languages: Option<rustok_channel_ports::SharedChannelLocalePolicyPort>,
    region: Option<std::sync::Arc<dyn rustok_region_ports::RegionReadPort>>,
    tenant_id: Uuid,
    request_context: &RequestContext,
    auth: Option<&AuthContext>,
    _tenant_default_locale: &str,
    cart: &CartResponse,
    patch: StoreCartContextPatch,
) -> HttpResult<StoreCartResponse> {
    let reset = matches!(patch.locale, Some(None));
    let requested = super::super::requested_cart_context(cart, request_context, patch);
    let (context, revision) = crate::StoreContextService::with_selected_ports(languages, region)
        .resolve_cart_patch_context(
            tenant_id,
            cart,
            crate::dto::ResolveStoreContextInput {
                region_id: requested.region_id,
                country_code: requested.country_code.clone(),
                locale: requested.locale,
                currency_code: Some(cart.currency_code.clone()),
            },
            reset,
        )
        .await
        .map_err(|error| super::super::map_storefront_context_error(error, tenant_id))?;

    let input = UpdateCartContextInput {
        email: requested.email,
        region_id: context.region.as_ref().map(|region| region.id),
        // A region may contain several countries. Null remains clear, never its first country.
        country_code: requested.country_code,
        locale_code: Some(context.locale.clone()),
        selected_shipping_option_id: requested.selected_shipping_option_id,
        shipping_selections: requested.shipping_selections,
    };
    let target = cart.project_context(&input).map_err(|_| {
        rustok_web::port_error_to_http_error(PortError::validation(
            "commerce.cart_context_invalid",
            "Cart context is invalid",
        ))
    })?;
    let write_context = super::super::storefront_cart_port_context(
        tenant_id,
        request_context,
        auth,
        cart.id,
        "update-context",
        true,
    );
    let public_channel_slug = crate::storefront_channel::resolve_cart_channel_with_port(
        stored_channel_admission,
        &write_context,
        &target,
    )
    .await
    .map_err(rustok_web::port_error_to_http_error)?;
    validate_selected_shipping_option(
        shipping_option_read_port,
        tenant_id,
        request_context,
        auth,
        &target,
        SelectedShippingOptionValidation {
            selected_shipping_option_id: input.selected_shipping_option_id,
            shipping_selections: input.shipping_selections.as_deref(),
            currency_code: &target.currency_code,
            public_channel_slug: public_channel_slug.as_deref(),
            requested_locale: target.locale_code.as_deref(),
            tenant_default_locale: Some(context.default_locale.as_str()),
        },
    )
    .await?;
    let mut command =
        crate::storefront_checkout_pricing::prepare_storefront_cart_context_with_selected_pricing(
            pricing,
            write_context.clone(),
            cart,
            input,
        )
        .await
        .map_err(rustok_web::port_error_to_http_error)?;
    command.expected_default_locale_revision = revision;
    // Read the response options before the write, using the same Channel observation
    // as selection validation. No provider call is needed after Cart has committed.
    let options = if target.delivery_groups.is_empty() {
        Vec::new()
    } else {
        let mut read_context = shipping_read_context(
            tenant_id,
            request_context,
            auth,
            cart.id,
            "shipping-options-list",
        );
        read_context.channel = public_channel_slug.clone();
        list_cart_shipping_options(
            shipping_option_read_port,
            tenant_id,
            read_context,
            target
                .locale_code
                .as_deref()
                .unwrap_or(&request_context.locale),
            context.default_locale.as_str(),
            cart.id,
        )
        .await?
    };
    let updated_cart = storefront_port
        .update_storefront_context(write_context, command)
        .await
        .map_err(rustok_web::port_error_to_http_error)?;
    let updated_cart =
        apply_cart_shipping_options(updated_cart, options, public_channel_slug.as_deref());

    Ok(StoreCartResponse {
        cart: updated_cart,
        context,
    })
}
