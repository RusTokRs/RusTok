//! Product buyer state is a projection of persisted sparse tuples and Pricing observations.
//! No Cartesian SKUs, monetary resolver, reservation, or customer/list eligibility lives here.

use std::collections::{BTreeMap, BTreeSet};

use rustok_pricing_storefront::{normalize_pricing_context, parse_pricing_route_quantity};
use rustok_ui_core::{UiRouteContext, encode_ui_query_pairs};
use serde::{Deserialize, Serialize};

use super::{FetchRequest, RouteInput, build_fetch_request, pricing_quote_matches_request};
use crate::i18n::t;
use crate::model::{PricingResolutionContext, ProductDetail, ProductPricingDetail, ProductVariant};

const MAX_VARIANTS: usize = 256;
const MAX_AXES: usize = 32;
const MAX_OPTIONS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BuyerError {
    Projection,
    Selection,
    Request,
    Quote,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuyerInput {
    pub values: BTreeMap<String, String>,
    pub quantity_text: String,
    pub request: FetchRequest,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuyerQuoteRequest {
    pub product_id: String,
    pub variant_id: String,
    pub variant_ids: Vec<String>,
    pub locale: Option<String>,
    pub pricing: PricingResolutionContext,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuyerQuoteCycle {
    pub input: u64,
    pub scope: u64,
    pub capability: u64,
    pub auth: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProductBuyerSnapshot {
    pub tenant_slug: String,
    pub product: ProductDetail,
    pub route: UiRouteContext,
    pub input: RouteInput,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BuyerQuoteObservation {
    pub request: BuyerQuoteRequest,
    pub cycle: BuyerQuoteCycle,
    pub quote: Option<ProductPricingDetail>,
    pub failed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuyerAxisOptionView {
    pub value: String,
    pub label: String,
    pub disabled: bool,
    pub image_url: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuyerAxisView {
    pub attribute_id: String,
    pub label: String,
    pub value: String,
    pub options: Vec<BuyerAxisOptionView>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuyerPriceView {
    pub current: String,
    pub compare_at: Option<(String, String)>,
    pub discount: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuyerView {
    pub currencies: Vec<String>,
    pub price: Option<BuyerPriceView>,
    pub observed_at: Option<String>,
    pub status: String,
    pub can_purchase: bool,
    pub quantity_valid: bool,
    pub preview: bool,
    pub unavailable: bool,
    pub request: Option<BuyerQuoteRequest>,
}

fn uuid(value: &str) -> Result<String, BuyerError> {
    let id = uuid::Uuid::parse_str(value.trim()).map_err(|_| BuyerError::Selection)?;
    if id.is_nil() {
        return Err(BuyerError::Selection);
    }
    Ok(id.to_string())
}

fn tuple(variant: &ProductVariant) -> BTreeMap<String, String> {
    variant
        .axis_values
        .iter()
        .map(|value| (value.attribute_id.clone(), value.option_id.clone()))
        .collect()
}

/// Refuse incomplete/oversized projections, never truncate them into a different catalog.
pub fn validate_product(product: &ProductDetail) -> Result<(), BuyerError> {
    let invalid = || BuyerError::Projection;
    if product.variant_axes.len() > MAX_AXES
        || product.variants.is_empty()
        || product.variants.len() > MAX_VARIANTS
    {
        return Err(invalid());
    }
    if uuid(&product.id).map_err(|_| invalid())? != product.id {
        return Err(invalid());
    }
    let mut axes = BTreeMap::new();
    let mut config_ids = BTreeSet::new();
    for axis in &product.variant_axes {
        let id = uuid(&axis.attribute_id).map_err(|_| invalid())?;
        if id != axis.attribute_id
            || uuid(&axis.id).map_err(|_| invalid())? != axis.id
            || !config_ids.insert(uuid(&axis.id).map_err(|_| invalid())?)
            || axis.allowed_values.is_empty()
            || axis.allowed_values.len() > MAX_OPTIONS
        {
            return Err(invalid());
        }
        let options = axis
            .allowed_values
            .iter()
            .map(|option| uuid(&option.option_id))
            .collect::<Result<BTreeSet<_>, _>>()
            .map_err(|_| invalid())?;
        if options.len() != axis.allowed_values.len()
            || axis
                .allowed_values
                .iter()
                .any(|option| !options.contains(&option.option_id))
            || axes.insert(id, options).is_some()
        {
            return Err(invalid());
        }
    }
    let mut variant_ids = BTreeSet::new();
    let mut identities = BTreeSet::new();
    for variant in &product.variants {
        let id = uuid(&variant.id).map_err(|_| invalid())?;
        if id != variant.id
            || !variant_ids.insert(id)
            || variant.axis_values.len() != axes.len()
            || !matches!(variant.inventory_policy.as_str(), "deny" | "continue")
        {
            return Err(invalid());
        }
        let values = tuple(variant);
        if values.len() != axes.len()
            || values.iter().any(|(axis, option)| {
                !axes
                    .get(axis)
                    .is_some_and(|allowed| allowed.contains(option))
            })
        {
            return Err(invalid());
        }
        let identity = values
            .iter()
            .map(|(axis, option)| format!("{axis}:{option}"))
            .collect::<Vec<_>>()
            .join(";");
        let stored_identity = (!identity.is_empty()).then_some(identity.clone());
        if variant.combination_identity != stored_identity || !identities.insert(identity) {
            return Err(invalid());
        }
    }
    if axes.is_empty() && product.variants.len() != 1 {
        return Err(invalid());
    }
    Ok(())
}

pub fn buyer_currencies(product: &ProductDetail) -> Vec<String> {
    product
        .variants
        .iter()
        .flat_map(|variant| &variant.prices)
        .filter_map(|price| {
            rustok_pricing_storefront::parse_optional_currency_code(Some(
                price.currency_code.clone(),
            ))
            .unwrap_or_default()
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

pub fn selected_variant<'a>(
    product: &'a ProductDetail,
    values: &BTreeMap<String, String>,
) -> Option<&'a ProductVariant> {
    if values.len() != product.variant_axes.len() {
        return None;
    }
    product
        .variants
        .iter()
        .find(|variant| tuple(variant) == *values)
}

/// Both share adapters call `build_input` before selection; it validates
/// tuple uniqueness. Incomplete axes therefore yield only a Product link.
pub(crate) fn share_variant_id<'a>(
    product: &'a ProductDetail,
    values: &BTreeMap<String, String>,
) -> Option<&'a str> {
    selected_variant(product, values).map(|variant| variant.id.as_str())
}

pub(crate) fn public_product_share_href(
    base: &str,
    product_id: &str,
    variant_id: Option<&str>,
) -> Option<String> {
    // Use a route shape, not the current URL or buyer quote selectors.
    let base = base.split(['?', '#']).next()?;
    if !base.starts_with('/')
        || base.starts_with("//")
        || base.chars().any(|ch| ch == '\\' || ch.is_control())
    {
        return None;
    }
    let product_id = uuid::Uuid::parse_str(product_id)
        .ok()
        .filter(|id| !id.is_nil())?;
    let variant_id = variant_id
        .and_then(|id| uuid::Uuid::parse_str(id).ok())
        .filter(|id| !id.is_nil());
    Some(rustok_ui_core::apply_ui_query_pairs(
        base,
        &[
            ("product_id", Some(product_id.to_string())),
            ("variant_id", variant_id.map(|id| id.to_string())),
        ],
    ))
}

pub fn build_input(
    product: &ProductDetail,
    route: &UiRouteContext,
    input: &RouteInput,
) -> Result<BuyerInput, BuyerError> {
    validate_product(product)?;
    if input
        .product_id
        .is_some_and(|id| id.to_string() != product.id)
    {
        return Err(BuyerError::Projection);
    }
    let mut values = BTreeMap::new();
    for (key, value) in &route.query {
        if let Some(axis) = key.strip_prefix("axis.") {
            let axis = uuid(axis)?;
            let value = uuid(value)?;
            if !product.variant_axes.iter().any(|candidate| {
                candidate.attribute_id == axis
                    && candidate
                        .allowed_values
                        .iter()
                        .any(|option| option.option_id == value)
            }) || values.insert(axis, value).is_some()
            {
                return Err(BuyerError::Selection);
            }
        }
    }
    if let Some(id) = route.query.get("variant_id") {
        let id = uuid(id)?;
        let variant = product
            .variants
            .iter()
            .find(|variant| variant.id == id)
            .ok_or(BuyerError::Selection)?;
        let requested_tuple = tuple(variant);
        if values
            .iter()
            .any(|(axis, value)| requested_tuple.get(axis) != Some(value))
        {
            return Err(BuyerError::Selection);
        }
        values = requested_tuple;
    }
    let mut request = build_fetch_request(input);
    let currencies = buyer_currencies(product);
    if request.currency_code.is_none() && currencies.len() == 1 {
        request.currency_code = Some(currencies[0].clone());
    }
    Ok(BuyerInput {
        values,
        request,
        quantity_text: input.quantity.unwrap_or(1).to_string(),
    })
}

pub fn pick_axis(
    product: &ProductDetail,
    input: &BuyerInput,
    axis: &str,
    option: &str,
) -> Result<BuyerInput, BuyerError> {
    let config = product
        .variant_axes
        .iter()
        .find(|candidate| candidate.attribute_id == axis)
        .ok_or(BuyerError::Selection)?;
    if !option.is_empty()
        && !config
            .allowed_values
            .iter()
            .any(|value| value.option_id == option)
    {
        return Err(BuyerError::Selection);
    }
    let mut next = input.clone();
    if option.is_empty() {
        next.values.remove(axis);
    } else {
        next.values.insert(axis.to_string(), option.to_string());
    }
    Ok(next)
}

pub fn change_currency(input: &BuyerInput, currency: String) -> BuyerInput {
    let mut next = input.clone();
    next.request.currency_code = (!currency.is_empty()).then_some(currency);
    next.request.region_id = None;
    next.request.price_list_id = None;
    next
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QuantityStep {
    Decrease,
    Increase,
}

/// Only an explicit increase can repair malformed input. An unavailable step
/// emits no quantity and leaves the current buyer/quote generation untouched.
pub(crate) fn step_quantity(value: &str, step: QuantityStep) -> Option<i32> {
    let quantity = parse_pricing_route_quantity(Some(value)).ok().flatten();
    match step {
        QuantityStep::Decrease => quantity.filter(|quantity| *quantity > 1)?.checked_sub(1),
        QuantityStep::Increase => quantity.map_or(Some(1), |quantity| quantity.checked_add(1)),
    }
}

pub fn change_quantity(input: &BuyerInput, quantity_text: String) -> BuyerInput {
    let mut next = input.clone();
    next.quantity_text = quantity_text;
    next
}

pub fn ordinary_context(input: &BuyerInput) -> BuyerInput {
    let mut next = input.clone();
    next.request.price_list_id = None;
    next
}

pub fn use_cart_context(
    input: &BuyerInput,
    context: &rustok_cart_storefront::model::StorefrontCart,
) -> BuyerInput {
    let mut next = input.clone();
    next.request.currency_code = Some(context.currency_code.clone());
    next.request.region_id = context.region_id.clone();
    next.request.price_list_id = None;
    next.request.channel_id = context.channel_id.clone();
    next.request.channel_slug = context.channel_slug.clone();
    if let Some(locale) = context.locale_code.as_ref() {
        next.request.locale = Some(locale.clone());
    }
    next
}

pub fn quote_request(
    product: &ProductDetail,
    input: &BuyerInput,
) -> Result<Option<BuyerQuoteRequest>, BuyerError> {
    let quantity = parse_pricing_route_quantity(Some(&input.quantity_text))
        .map_err(|_| BuyerError::Request)?;
    let Some(variant) = selected_variant(product, &input.values) else {
        return Ok(None);
    };
    let Some(currency) = input.request.currency_code.clone() else {
        return Ok(None);
    };
    let pricing = normalize_pricing_context(
        Some(currency),
        input.request.region_id.clone(),
        input.request.price_list_id.clone(),
        input.request.channel_id.clone(),
        input.request.channel_slug.clone(),
        quantity,
    )
    .map_err(|_| BuyerError::Request)?
    .ok_or(BuyerError::Request)?;
    Ok(Some(BuyerQuoteRequest {
        product_id: product.id.clone(),
        variant_id: variant.id.clone(),
        variant_ids: product
            .variants
            .iter()
            .map(|variant| variant.id.clone())
            .collect(),
        locale: input.request.locale.clone(),
        pricing,
    }))
}

pub fn validate_quote_request(request: &BuyerQuoteRequest) -> Result<(), BuyerError> {
    if request.variant_ids.is_empty()
        || request.variant_ids.len() > MAX_VARIANTS
        || uuid(&request.product_id)? != request.product_id
        || uuid(&request.variant_id)? != request.variant_id
        || !request.variant_ids.contains(&request.variant_id)
        || request.locale.as_deref().is_some_and(|locale| {
            rustok_api::normalize_locale_tag(locale).is_none() || locale.len() > 64
        })
    {
        return Err(BuyerError::Request);
    }
    let ids = request
        .variant_ids
        .iter()
        .map(|id| uuid(id))
        .collect::<Result<BTreeSet<_>, _>>()?;
    if ids.len() != request.variant_ids.len()
        || request.variant_ids.iter().any(|id| !ids.contains(id))
    {
        return Err(BuyerError::Request);
    }
    let pricing = &request.pricing;
    let canonical = normalize_pricing_context(
        Some(pricing.currency_code.clone()),
        pricing.region_id.clone(),
        pricing.price_list_id.clone(),
        pricing.channel_id.clone(),
        pricing.channel_slug.clone(),
        Some(pricing.quantity),
    )
    .map_err(|_| BuyerError::Request)?
    .ok_or(BuyerError::Request)?;
    if canonical != *pricing {
        return Err(BuyerError::Request);
    }
    Ok(())
}

pub fn assert_quote(
    product: &ProductDetail,
    request: &BuyerQuoteRequest,
    quote: &ProductPricingDetail,
) -> Result<(), BuyerError> {
    let ids = quote
        .variants
        .iter()
        .map(|variant| variant.id.as_str())
        .collect::<BTreeSet<_>>();
    if quote.id != product.id
        || request.product_id != product.id
        || ids.len() != quote.variants.len()
        || ids.len() != product.variants.len()
        || product
            .variants
            .iter()
            .any(|variant| !ids.contains(variant.id.as_str()))
        || !pricing_quote_matches_request(quote, Some(&request.pricing))
    {
        return Err(BuyerError::Quote);
    }
    Ok(())
}

pub fn observe_quote(
    product: &ProductDetail,
    request: BuyerQuoteRequest,
    cycle: BuyerQuoteCycle,
    result: Result<ProductPricingDetail, String>,
) -> BuyerQuoteObservation {
    match result.and_then(|quote| {
        assert_quote(product, &request, &quote)
            .map(|()| quote)
            .map_err(|_| "Quote identity mismatch".to_string())
    }) {
        Ok(quote) => BuyerQuoteObservation {
            request,
            cycle,
            quote: Some(quote),
            failed: false,
        },
        Err(_) => BuyerQuoteObservation {
            request,
            cycle,
            quote: None,
            failed: true,
        },
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Availability {
    InStock,
    OutOfStock,
    AvailableToOrder,
    QuantityUnavailable,
}

impl Availability {
    pub(crate) fn label(self, locale: Option<&str>) -> String {
        let (key, fallback) = match self {
            Self::InStock => ("product.buyer.availabilityInStock", "In stock"),
            Self::OutOfStock => ("product.buyer.availabilityOutOfStock", "Out of stock"),
            Self::AvailableToOrder => ("product.buyer.availabilityToOrder", "Available to order"),
            Self::QuantityUnavailable => (
                "product.buyer.availabilityQuantityUnavailable",
                "Requested quantity unavailable",
            ),
        };
        t(locale, key, fallback)
    }
}

/// Exact article identifier, never the internal SKU UUID. Like other buyer
/// selections, callers supply a tuple from the verified Product input.
pub(crate) fn selected_sku<'a>(
    product: &'a ProductDetail,
    values: &BTreeMap<String, String>,
) -> Option<&'a str> {
    selected_variant(product, values)?
        .sku
        .as_deref()
        .map(str::trim)
        .filter(|sku| !sku.is_empty())
}

/// A display-only snapshot, independent of Pricing and the Cart purchase gate.
pub(crate) fn selected_availability(
    product: &ProductDetail,
    input: &BuyerInput,
) -> Option<Availability> {
    let variant = selected_variant(product, &input.values)?;
    let quantity = parse_pricing_route_quantity(Some(&input.quantity_text))
        .ok()
        .flatten()
        .unwrap_or(1);
    let physical_stock = variant.inventory_quantity;
    let may_backorder = variant.inventory_policy == "continue";
    let availability = if !variant.in_stock || (!may_backorder && physical_stock <= 0) {
        Availability::OutOfStock
    } else if quantity <= physical_stock {
        Availability::InStock
    } else if may_backorder {
        Availability::AvailableToOrder
    } else {
        Availability::QuantityUnavailable
    };
    Some(availability)
}

pub fn build_view(
    product: &ProductDetail,
    input: &BuyerInput,
    cycle: BuyerQuoteCycle,
    observation: Option<&BuyerQuoteObservation>,
    locale: Option<&str>,
) -> BuyerView {
    let quantity = parse_pricing_route_quantity(Some(&input.quantity_text))
        .ok()
        .flatten();
    let variant = selected_variant(product, &input.values);
    let request_result = quote_request(product, input);
    let request_invalid = request_result.is_err();
    let request = request_result.unwrap_or(None);
    let observation = observation.filter(|observation| {
        observation.cycle == cycle && Some(&observation.request) == request.as_ref()
    });
    let quote = observation
        .and_then(|observation| observation.quote.as_ref())
        .filter(|quote| {
            request
                .as_ref()
                .is_some_and(|request| assert_quote(product, request, quote).is_ok())
        });
    let price = quote
        .and_then(|quote| {
            variant.and_then(|variant| quote.variants.iter().find(|price| price.id == variant.id))
        })
        .and_then(|variant| variant.effective_price.as_ref());
    let preview = quote
        .and_then(|quote| quote.resolution_context.as_ref())
        .is_some_and(|context| context.price_list_id.is_some());
    let has_stock = variant.zip(quantity).is_some_and(|(variant, quantity)| {
        variant.in_stock
            && (variant.inventory_policy == "continue" || variant.inventory_quantity >= quantity)
    });
    let status = if quantity.is_none() {
        "invalidQuantity"
    } else if input.values.len() != product.variant_axes.len() {
        "chooseAxes"
    } else if variant.is_none() {
        "missingTuple"
    } else if input.request.currency_code.is_none() {
        "chooseCurrency"
    } else if request_invalid {
        "requestError"
    } else if observation.is_none() {
        "loading"
    } else if quote.is_none() {
        "unavailable"
    } else if price.is_none() {
        "unpriced"
    } else if preview {
        "preview"
    } else if !has_stock {
        "stock"
    } else {
        "ready"
    };
    let mut currencies = buyer_currencies(product);
    if let Some(currency) = input.request.currency_code.as_ref()
        && !currencies.contains(currency)
    {
        currencies.push(currency.clone());
        currencies.sort();
    }
    BuyerView {
        currencies,
        price: price.map(|price| {
            let compare_at = price
                .compare_at_amount
                .as_deref()
                .filter(|amount| price.on_sale && !amount.trim().is_empty())
                .map(|amount| {
                    let amount = format!("{} {amount}", price.currency_code);
                    let label = crate::i18n::format(
                        locale,
                        "product.selected.compareAt",
                        Some(&rustok_ui_i18n::fluent_args!("value" => amount.clone())),
                        &format!("Compare-at price: {amount}"),
                    );
                    (amount, label)
                });
            BuyerPriceView {
                current: format!("{} {}", price.currency_code, price.amount),
                compare_at,
                discount: price
                    .discount_percent
                    .as_deref()
                    .filter(|value| price.on_sale && !value.trim().is_empty())
                    .map(|value| format!("-{value}%")),
            }
        }),
        observed_at: quote.and_then(|quote| quote.resolved_at.clone()),
        status: t(
            locale,
            &format!("product.buyer.{status}"),
            "The selection or price is not available.",
        ),
        can_purchase: status == "ready",
        quantity_valid: quantity.is_some(),
        preview,
        unavailable: status == "unavailable",
        request,
    }
}

pub fn axis_views(
    product: &ProductDetail,
    values: &BTreeMap<String, String>,
) -> Vec<BuyerAxisView> {
    // The storefront projection already resolves authorized public delivery
    // URLs. Look up by Product attachment identity, never by Media asset ID.
    let gallery: BTreeMap<_, _> = product
        .images
        .iter()
        .filter_map(|image| {
            let attachment = image.id.as_deref()?;
            let url = image.url.trim();
            (!url.is_empty()).then_some((attachment, url))
        })
        .collect();
    let mut axes = product.variant_axes.iter().collect::<Vec<_>>();
    axes.sort_by_key(|axis| (axis.position, &axis.attribute_id));
    axes.into_iter()
        .map(|axis| {
            // Presence means enabled. A missing or divergent attachment stays
            // None even when a later compatible SKU has a photo.
            let mut candidates = BTreeMap::<&str, Option<&str>>::new();
            for variant in product.variants.iter().filter(|variant| {
                variant.axis_values.iter().all(|value| {
                    value.attribute_id == axis.attribute_id
                        || values
                            .get(&value.attribute_id)
                            .is_none_or(|picked| picked == &value.option_id)
                })
            }) {
                for value in variant
                    .axis_values
                    .iter()
                    .filter(|value| value.attribute_id == axis.attribute_id)
                {
                    let attachment = variant.image_id.as_deref();
                    candidates
                        .entry(value.option_id.as_str())
                        .and_modify(|current| {
                            if *current != attachment {
                                *current = None;
                            }
                        })
                        .or_insert(attachment);
                }
            }
            let mut options = axis.allowed_values.iter().collect::<Vec<_>>();
            options.sort_by_key(|option| (option.position, &option.option_id));
            BuyerAxisView {
                attribute_id: axis.attribute_id.clone(),
                label: axis.name.clone(),
                value: values.get(&axis.attribute_id).cloned().unwrap_or_default(),
                options: options
                    .into_iter()
                    .map(|option| BuyerAxisOptionView {
                        value: option.option_id.clone(),
                        label: option.value.clone(),
                        disabled: !candidates.contains_key(option.option_id.as_str()),
                        image_url: candidates
                            .get(option.option_id.as_str())
                            .copied()
                            .flatten()
                            .and_then(|id| gallery.get(id).copied())
                            .map(str::to_owned),
                    })
                    .collect(),
            }
        })
        .collect()
}

/// Preserve unrelated host query state. Only an existing complete tuple receives a SKU UUID.
pub fn selection_href(
    base: &str,
    route: &UiRouteContext,
    product: &ProductDetail,
    input: &BuyerInput,
) -> String {
    let mut query = route.query.clone();
    query.retain(|key, _| key != "variant_id" && !key.starts_with("axis."));
    if let Some(variant) = selected_variant(product, &input.values) {
        query.insert("variant_id".into(), variant.id.clone());
    } else {
        for (axis, option) in &input.values {
            query.insert(format!("axis.{axis}"), option.clone());
        }
    }
    for (key, value) in [
        ("currency", input.request.currency_code.clone()),
        ("region_id", input.request.region_id.clone()),
        ("price_list_id", input.request.price_list_id.clone()),
        ("channel_id", input.request.channel_id.clone()),
        ("channel_slug", input.request.channel_slug.clone()),
    ] {
        if let Some(value) = value {
            query.insert(key.into(), value);
        } else {
            query.remove(key);
        }
    }
    query.insert("quantity".into(), input.quantity_text.clone());
    query.insert("product_id".into(), product.id.clone());
    let pairs = query
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect::<Vec<_>>();
    format!("{base}?{}", encode_ui_query_pairs(&pairs))
}

pub fn error_message(error: BuyerError, locale: Option<&str>) -> String {
    let key = if error == BuyerError::Projection {
        "projectionError"
    } else {
        "requestError"
    };
    t(
        locale,
        &format!("product.buyer.{key}"),
        "The product selection was refused. Reset the selection before continuing.",
    )
}

pub fn snapshot(
    product: ProductDetail,
    route: UiRouteContext,
    tenant_slug: String,
) -> Result<ProductBuyerSnapshot, BuyerError> {
    let input = route_input(&route).map_err(|_| BuyerError::Request)?;
    build_input(&product, &route, &input)?;
    if tenant_slug.trim().is_empty() || tenant_slug.len() > 255 {
        return Err(BuyerError::Projection);
    }
    Ok(ProductBuyerSnapshot {
        product,
        route,
        input,
        tenant_slug,
    })
}

pub fn route_input(
    route: &UiRouteContext,
) -> Result<RouteInput, rustok_pricing_storefront::StorefrontPricingQueryError> {
    let get = |key| route.query.get(key).cloned();
    super::build_route_input(
        get("product_id"),
        get("handle"),
        route.locale.clone(),
        get("currency"),
        get("region_id"),
        get("price_list_id"),
        get("channel_id"),
        get("channel_slug"),
        get("quantity"),
    )
}

/// A snapshot contains public catalog data and query state only, never credentials or capabilities.
pub fn encode_snapshot(snapshot: &ProductBuyerSnapshot) -> Result<String, BuyerError> {
    let json = serde_json::to_string(snapshot).map_err(|_| BuyerError::Projection)?;
    if json.len() > 2 * 1024 * 1024 {
        return Err(BuyerError::Projection);
    }
    Ok(json)
}
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
pub fn decode_snapshot(json: &str) -> Result<ProductBuyerSnapshot, BuyerError> {
    if json.len() > 2 * 1024 * 1024 {
        return Err(BuyerError::Projection);
    }
    let snapshot: ProductBuyerSnapshot =
        serde_json::from_str(json).map_err(|_| BuyerError::Projection)?;
    if snapshot.tenant_slug.trim().is_empty() || snapshot.tenant_slug.len() > 255 {
        return Err(BuyerError::Projection);
    }
    let expected = route_input(&snapshot.route).map_err(|_| BuyerError::Projection)?;
    if expected != snapshot.input {
        return Err(BuyerError::Projection);
    }
    build_input(&snapshot.product, &snapshot.route, &snapshot.input)?;
    Ok(snapshot)
}

pub fn selection_with_cart_href(
    base: &str,
    route: &UiRouteContext,
    product: &ProductDetail,
    input: &BuyerInput,
    cart_id: Option<String>,
) -> String {
    let mut route = route.clone();
    route.query.remove("cart_id");
    if let Some(id) = cart_id {
        route.query.insert("cart_id".into(), id);
    }
    selection_href(base, &route, product, input)
}

pub fn cart_context_href(
    route: &UiRouteContext,
    product: &ProductDetail,
    input: &BuyerInput,
    cart: &rustok_cart_storefront::model::StorefrontCart,
) -> Option<String> {
    rustok_api::normalize_locale_tag(cart.locale_code.as_deref()?)?;
    let next = use_cart_context(input, cart);
    let mut route = route.clone();
    route.locale = next.request.locale.clone();
    let base = route.module_route_base(&super::resolve_route_segment(
        route.route_segment.as_deref(),
    ));
    Some(selection_with_cart_href(
        &base,
        &route,
        product,
        &next,
        Some(cart.id.clone()),
    ))
}

pub fn cart_href(route: &UiRouteContext, cart_id: &str) -> String {
    let base = route.module_route_base("cart");
    format!("{base}?{}", encode_ui_query_pairs(&[("cart_id", cart_id)]))
}

pub fn reset_href(route: &UiRouteContext) -> String {
    let base = route.module_route_base(&super::resolve_route_segment(
        route.route_segment.as_deref(),
    ));
    let pairs = route
        .query
        .iter()
        .filter(|(key, _)| {
            if key.as_str() == "product_id" {
                return route
                    .query
                    .get("product_id")
                    .is_some_and(|value| uuid(value).is_ok());
            }
            !matches!(
                key.as_str(),
                "variant_id"
                    | "quantity"
                    | "currency"
                    | "region_id"
                    | "price_list_id"
                    | "channel_id"
                    | "channel_slug"
            ) && !key.starts_with("axis.")
        })
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect::<Vec<_>>();
    format!("{base}?{}", encode_ui_query_pairs(&pairs))
}

#[derive(Clone, Debug)]
pub struct BuyerLabels {
    pub quantity: String,
    pub decrease_quantity: String,
    pub increase_quantity: String,
    pub currency: String,
    pub not_selected: String,
    pub sku: String,
    pub add: String,
    pub retry: String,
    pub reset: String,
    pub use_cart_context: String,
    pub ordinary: String,
    pub selection_link: String,
    pub inspect_cart: String,
    pub open_cart: String,
    pub checkout: String,
    pub reset_cart: String,
    pub observation: String,
    pub javascript: String,
    pub link_error: String,
    pub cart_locale: String,
}
pub fn labels(locale: Option<&str>) -> BuyerLabels {
    let text = |key: &str, fallback: &str| t(locale, &format!("product.buyer.{key}"), fallback);
    BuyerLabels {
        quantity: text("quantity", "Quantity"),
        decrease_quantity: text("decreaseQuantity", "Decrease quantity"),
        increase_quantity: text("increaseQuantity", "Increase quantity"),
        currency: text("currency", "Currency"),
        not_selected: text("notSelected", "Not selected"),
        sku: text("sku", "SKU"),
        add: text("add", "Add to cart"),
        retry: text("retry", "Request a new quote"),
        reset: text("reset", "Reset selection"),
        use_cart_context: text("useCartContext", "Use cart context and quote again"),
        ordinary: text("ordinary", "Request an ordinary quote"),
        selection_link: text("selectionLink", "Link to this selection"),
        inspect_cart: text("inspectCart", "Inspect cart"),
        open_cart: text("openCart", "Open shopping cart"),
        checkout: text("checkout", "Checkout"),
        reset_cart: text(
            "resetCart",
            "Reset cart reference (does not delete the cart)",
        ),
        observation: text("observation", "Price observed at"),
        javascript: text(
            "javascript",
            "Interactive SKU selection requires the buyer client. If it cannot start, purchases remain disabled.",
        ),
        cart_locale: text(
            "cartLocale",
            "This cart has no verifiable locale. Inspect it or explicitly reset its local reference before continuing.",
        ),
        link_error: text(
            "linkError",
            "The selection link could not be saved. Purchases are disabled; reload this page before continuing.",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn id(value: u32) -> String {
        format!("00000000-0000-4000-8000-{value:012}")
    }
    fn product() -> ProductDetail {
        let axis = |attribute, a, b| {
            serde_json::json!({"id": id(attribute + 100), "attributeId": id(attribute), "name": "Axis", "position": 0,
            "allowedValues": [{"optionId": id(a), "value": "A", "position": 0}, {"optionId": id(b), "value": "B", "position": 1}] })
        };
        let variant = |sku, a, b| {
            serde_json::json!({"id": id(sku), "title": "SKU", "inventoryPolicy": "deny", "inventoryQuantity": 4, "inStock": true, "prices": [],
            "axisValues": [{"attributeId": id(10), "optionId": id(a)}, {"attributeId": id(20), "optionId": id(b)}],
            "combinationIdentity": format!("{}:{};{}:{}", id(10), id(a), id(20), id(b)) })
        };
        serde_json::from_value(serde_json::json!({"id": id(1), "status": "published", "tags": [], "translations": [],
            "variantAxes": [axis(10,11,12), axis(20,21,22)], "variants": [variant(3,11,21), variant(4,12,22)] })).unwrap()
    }
    #[test]
    fn axis_swatch_requires_all_compatible_skus_to_share_a_deliverable_attachment() {
        let mut product = product();
        let photo = |attachment, media, url: &str| crate::model::ProductImage {
            id: Some(id(attachment)),
            media_id: id(media),
            url: url.to_owned(),
            alt_text: None,
            position: 0,
        };
        product.images = vec![
            photo(90, 100, "/photo-a.webp"),
            photo(91, 101, "/photo-b.webp"),
            photo(92, 102, "  "),
        ];
        product.variants[0].image_id = Some(id(90));
        let mut second = product.variants[0].clone();
        second.id = id(5);
        second.axis_values[1].option_id = id(22);
        second.combination_identity = Some(format!("{}:{};{}:{}", id(10), id(11), id(20), id(22)));
        product.variants.push(second);
        let choice = |product: &ProductDetail, other: Option<u32>, option: u32| {
            let selection = other
                .map(|value| BTreeMap::from([(id(20), id(value))]))
                .unwrap_or_default();
            axis_views(product, &selection)
                .into_iter()
                .find(|axis| axis.attribute_id == id(10))
                .unwrap()
                .options
                .into_iter()
                .find(|entry| entry.value == id(option))
                .unwrap()
        };

        assert_eq!(
            choice(&product, None, 11).image_url.as_deref(),
            Some("/photo-a.webp")
        );
        product.variants[2].image_id = Some(id(91));
        assert!(choice(&product, None, 11).image_url.is_none());
        assert_eq!(
            choice(&product, Some(21), 11).image_url.as_deref(),
            Some("/photo-a.webp")
        );
        assert_eq!(
            choice(&product, Some(22), 11).image_url.as_deref(),
            Some("/photo-b.webp")
        );
        let disabled = choice(&product, Some(21), 12);
        assert!(disabled.disabled && disabled.image_url.is_none());

        for attachment in [None, Some(id(92)), Some(id(100))] {
            product.variants[2].image_id = attachment;
            let text_only = choice(&product, Some(22), 11);
            assert!(!text_only.disabled && text_only.image_url.is_none());
            assert!(choice(&product, None, 11).image_url.is_none());
        }
    }

    #[test]
    fn share_links_keep_only_portable_product_and_variant_identity() {
        let product = product();
        let partial = BTreeMap::from([(id(10), id(11))]);
        assert!(share_variant_id(&product, &partial).is_none());
        let exact = BTreeMap::from([(id(10), id(11)), (id(20), id(21))]);
        assert_eq!(
            share_variant_id(&product, &exact),
            Some(product.variants[0].id.as_str())
        );
        assert_eq!(
            public_product_share_href(
                "/ru/modules/products?search=boots&currency=RUB&cart_id=secret#description",
                &id(1),
                Some(&id(2)),
            ),
            Some(format!(
                "/ru/modules/products?product_id={}&variant_id={}",
                id(1),
                id(2)
            )),
        );
        assert_eq!(
            public_product_share_href("/ru/modules/products", &id(1), Some("unknown")),
            Some(format!("/ru/modules/products?product_id={}", id(1))),
        );
        assert_eq!(
            public_product_share_href("//outside.example", &id(1), None),
            None
        );
    }

    #[test]
    fn sparse_tuples_and_snapshot_route_identity_are_not_inferred_or_repaired() {
        let product = product();
        validate_product(&product).unwrap();
        assert!(selected_variant(&product, &BTreeMap::new()).is_none());
        let missing = BTreeMap::from([(id(10), id(11)), (id(20), id(22))]);
        assert!(selected_variant(&product, &missing).is_none());
        let full = BTreeMap::from([(id(10), id(11)), (id(20), id(21))]);
        assert_eq!(
            selected_variant(&product, &full).map(|variant| &variant.id),
            Some(&id(3))
        );
        let route = UiRouteContext {
            locale: Some("en".into()),
            query: BTreeMap::from([
                ("variant_id".into(), id(3)),
                ("quantity".into(), "2".into()),
            ]),
            ..Default::default()
        };
        let mut snapshot = snapshot(product, route, "shop".into()).unwrap();
        let encoded = encode_snapshot(&snapshot).unwrap();
        assert!(decode_snapshot(&encoded).is_ok());
        snapshot.input.quantity = Some(3);
        assert!(decode_snapshot(&encode_snapshot(&snapshot).unwrap()).is_err());
        snapshot.tenant_slug.clear();
        assert!(decode_snapshot(&encode_snapshot(&snapshot).unwrap()).is_err());
    }

    #[test]
    fn sparse_600_combination_catalog_preserves_quote_membership_at_variant_limit() {
        let mut catalog = product();
        let axis_fixture = catalog.variant_axes[0].clone();
        let variant_fixture = catalog.variants[0].clone();
        catalog.variant_axes = [20, 10, 3]
            .into_iter()
            .enumerate()
            .map(|(axis, count)| {
                let mut config = axis_fixture.clone();
                config.id = id(100 + axis as u32);
                config.attribute_id = id(10 + axis as u32);
                config.allowed_values = (0..count)
                    .map(|value| {
                        let mut option = axis_fixture.allowed_values[0].clone();
                        option.option_id = id(200 + 100 * axis as u32 + value);
                        option.value = format!("Option {value}");
                        option.position = value as i32;
                        option
                    })
                    .collect();
                config
            })
            .collect();

        // Step around the grid rather than taking the first contiguous block.
        let variants: Vec<_> = (0..600)
            .map(|index| {
                let combination = (index * 7) % 600;
                let coordinates = [combination / 30, combination / 3 % 10, combination % 3];
                let mut variant = variant_fixture.clone();
                variant.id = id(1000 + index as u32);
                variant.axis_values = catalog
                    .variant_axes
                    .iter()
                    .zip(coordinates)
                    .map(|(axis, option)| {
                        let mut value = variant_fixture.axis_values[0].clone();
                        value.attribute_id = axis.attribute_id.clone();
                        value.option_id = axis.allowed_values[option].option_id.clone();
                        value
                    })
                    .collect();
                variant.combination_identity = Some(
                    tuple(&variant)
                        .iter()
                        .map(|(axis, option)| format!("{axis}:{option}"))
                        .collect::<Vec<_>>()
                        .join(";"),
                );
                variant
            })
            .collect();

        let mut quote_at_limit = None;
        for count in [255, 256] {
            catalog.variants = variants[..count].to_vec();
            let last = &catalog.variants[count - 1];
            let route = UiRouteContext {
                query: BTreeMap::from([("variant_id".into(), last.id.clone())]),
                ..Default::default()
            };
            let mut input = build_input(&catalog, &route, &route_input(&route).unwrap()).unwrap();
            input.request.currency_code = Some("USD".into());
            assert_eq!(input.values, tuple(last));
            assert!(selected_variant(&catalog, &tuple(&variants[count])).is_none());
            let quote = quote_request(&catalog, &input).unwrap().unwrap();
            assert_eq!(quote.variant_id, last.id);
            assert_eq!(
                quote.variant_ids,
                catalog
                    .variants
                    .iter()
                    .map(|sku| sku.id.clone())
                    .collect::<Vec<_>>()
            );
            validate_quote_request(&quote).unwrap();
            quote_at_limit = Some(quote);
        }

        let mut quote = quote_at_limit.unwrap();
        quote.variant_ids.push(variants[256].id.clone());
        assert_eq!(validate_quote_request(&quote), Err(BuyerError::Request));
        for count in [257, 600] {
            catalog.variants = variants[..count].to_vec();
            assert_eq!(validate_product(&catalog), Err(BuyerError::Projection));
        }
    }

    #[test]
    fn quantity_steps_are_bounded_and_invalid_input_only_recovers_upward() {
        use QuantityStep::{Decrease, Increase};

        assert_eq!(step_quantity("1", Decrease), None);
        assert_eq!(step_quantity(" 002 ", Decrease), Some(1));
        assert_eq!(step_quantity(" 002 ", Increase), Some(3));
        assert_eq!(step_quantity("2147483646", Increase), Some(i32::MAX));
        assert_eq!(step_quantity("2147483647", Increase), None);
        assert_eq!(step_quantity("2147483647", Decrease), Some(i32::MAX - 1));
        for invalid in ["", "0", "-1", "1.5", "2x", "2147483648"] {
            assert_eq!(step_quantity(invalid, Decrease), None);
            assert_eq!(step_quantity(invalid, Increase), Some(1));
        }
    }

    #[test]
    fn availability_uses_exact_selection_and_quantity_without_a_quote() {
        let mut product = product();
        let route = UiRouteContext {
            query: BTreeMap::from([("variant_id".into(), id(3))]),
            ..Default::default()
        };
        let mut input = build_input(&product, &route, &route_input(&route).unwrap()).unwrap();
        assert!(input.request.currency_code.is_none());
        let availability =
            |product: &ProductDetail, input: &BuyerInput| selected_availability(product, input);

        input.quantity_text = "4".into();
        assert_eq!(availability(&product, &input), Some(Availability::InStock));
        input.quantity_text = "5".into();
        assert_eq!(
            availability(&product, &input),
            Some(Availability::QuantityUnavailable)
        );

        product.variants[0].inventory_policy = "continue".into();
        assert_eq!(
            availability(&product, &input),
            Some(Availability::AvailableToOrder)
        );
        product.variants[0].inventory_quantity = 0;
        assert_eq!(
            availability(&product, &input),
            Some(Availability::AvailableToOrder)
        );
        product.variants[0].in_stock = false;
        assert_eq!(
            availability(&product, &input),
            Some(Availability::OutOfStock)
        );

        product.variants[0].in_stock = true;
        product.variants[0].inventory_policy = "deny".into();
        assert_eq!(
            availability(&product, &input),
            Some(Availability::OutOfStock)
        );
        product.variants[0].inventory_quantity = 1;
        input.quantity_text = "invalid".into();
        assert_eq!(availability(&product, &input), Some(Availability::InStock));
        assert!(quote_request(&product, &input).is_err());

        input.values.remove(&id(20));
        assert_eq!(availability(&product, &input), None);
    }

    #[test]
    fn selected_article_sku_is_exact_trimmed_and_never_invents_a_missing_code() {
        let mut product = product();
        let input = BuyerInput {
            values: BTreeMap::from([(id(10), id(11)), (id(20), id(21))]),
            quantity_text: "1".into(),
            request: FetchRequest {
                product_id: None,
                selected_handle: Some("boots".into()),
                locale: Some("en".into()),
                currency_code: None,
                region_id: None,
                price_list_id: None,
                channel_id: None,
                channel_slug: None,
                quantity: Some(1),
            },
        };

        assert_eq!(selected_sku(&product, &input.values), None);
        product.variants[0].sku = Some("   ".into());
        assert_eq!(selected_sku(&product, &input.values), None);

        product.variants[0].sku = Some(" SKU-003 ".into());
        product.variants[0].in_stock = false;
        assert_eq!(selected_sku(&product, &input.values), Some("SKU-003"));
        assert_eq!(
            selected_sku(&product, &BTreeMap::from([(id(10), id(11))])),
            None
        );
    }
}
