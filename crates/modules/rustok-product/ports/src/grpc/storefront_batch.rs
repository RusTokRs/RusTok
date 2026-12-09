//! Transport mappings for bounded, post-selection Product reads.
use std::collections::HashSet;

use rustok_api::{PortContext, PortError};
use uuid::Uuid;

const MAX_STOREFRONT_BATCH_DEADLINE_MS: u64 = 30_000;

pub(super) fn clamp_deadline(context: &mut PortContext) {
    context.deadline_ms = context
        .deadline_ms
        .map(|value| value.min(MAX_STOREFRONT_BATCH_DEADLINE_MS));
}

pub(super) fn validate_ids(ids: &[Uuid]) -> Result<(), PortError> {
    let mut seen = HashSet::new();
    if ids.len() > crate::MAX_STOREFRONT_TAG_HYDRATION_PRODUCTS
        || ids.iter().any(|id| id.is_nil() || !seen.insert(id))
    {
        return Err(invalid_batch());
    }
    Ok(())
}

pub(super) fn invalid_batch() -> PortError {
    PortError::validation(
        "product.storefront_batch_invalid",
        "Storefront batch requires a public channel and at most 48 distinct Product identities",
    )
}

#[cfg(feature = "grpc-client")]
pub(super) fn request(
    context: &PortContext,
    ids: &[Uuid],
    fallback_locale: Option<String>,
    currency_code: Option<String>,
) -> Result<super::proto::StorefrontBatchRequest, PortError> {
    context.require_read_semantics()?;
    validate_ids(ids)?;
    let channel = context
        .channel
        .as_ref()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(invalid_batch)?;
    Ok(super::proto::StorefrontBatchRequest {
        tenant_id: context.tenant_id.clone(),
        correlation_id: context.correlation_id.clone(),
        locale: context.locale.clone(),
        channel: channel.clone(),
        fallback_locale,
        currency_code,
        traceparent: context.traceparent.clone(),
        causation_id: context.causation_id.clone(),
        deadline_ms: context.deadline_ms.unwrap_or_default(),
        product_ids: ids.iter().map(|id| id.as_bytes().to_vec()).collect(),
    })
}

#[cfg(feature = "grpc-server")]
pub(super) fn context(payload: &super::proto::StorefrontBatchRequest) -> PortContext {
    let mut context = PortContext::new(
        payload.tenant_id.clone(),
        rustok_api::PortActor::system(),
        payload.locale.clone(),
        payload.correlation_id.clone(),
    );
    context.channel = Some(payload.channel.clone());
    context.traceparent.clone_from(&payload.traceparent);
    context.causation_id.clone_from(&payload.causation_id);
    context.deadline_ms = Some(payload.deadline_ms);
    clamp_deadline(&mut context);
    context
}

#[cfg(feature = "grpc-server")]
pub(super) fn ids(payload: &super::proto::StorefrontBatchRequest) -> Result<Vec<Uuid>, PortError> {
    if payload.channel.trim().is_empty()
        || payload.product_ids.len() > crate::MAX_STOREFRONT_TAG_HYDRATION_PRODUCTS
    {
        return Err(invalid_batch());
    }
    let ids = payload
        .product_ids
        .iter()
        .map(|bytes| Uuid::from_slice(bytes).map_err(|_| invalid_batch()))
        .collect::<Result<Vec<_>, _>>()?;
    validate_ids(&ids)?;
    Ok(ids)
}

#[cfg(feature = "grpc-client")]
pub(super) fn invalid_response() -> PortError {
    PortError::invariant_violation(
        "product.storefront_batch_response_invalid",
        "Product returned invalid or out-of-order Storefront details",
    )
}

#[cfg(feature = "grpc-client")]
pub(super) fn card_from_wire(
    wire: super::proto::StorefrontCardDetails,
) -> Result<crate::StorefrontProductCardDetails, PortError> {
    let uuid = |bytes: &[u8]| {
        Uuid::from_slice(bytes)
            .ok()
            .filter(|id| !id.is_nil())
            .ok_or_else(invalid_response)
    };
    let decimal =
        |text: &str| rust_decimal::Decimal::from_str_exact(text).map_err(|_| invalid_response());
    Ok(crate::StorefrontProductCardDetails {
        product_id: uuid(&wire.product_id)?,
        primary_image: wire
            .primary_image
            .map(|image| {
                Ok::<_, PortError>(crate::StorefrontProductListImage {
                    media_id: uuid(&image.media_id)?,
                    url: image.url,
                    alt_text: image.alt_text,
                    position: image.position,
                })
            })
            .transpose()?,
        price_from: wire
            .price_from
            .map(|price| {
                Ok::<_, PortError>(crate::StorefrontProductListPrice {
                    currency_code: price.currency_code,
                    amount: decimal(&price.amount)?,
                    compare_at_amount: price
                        .compare_at_amount
                        .as_deref()
                        .map(decimal)
                        .transpose()?,
                    on_sale: price.on_sale,
                })
            })
            .transpose()?,
    })
}

#[cfg(feature = "grpc-server")]
pub(super) fn card_to_wire(
    card: crate::StorefrontProductCardDetails,
) -> super::proto::StorefrontCardDetails {
    super::proto::StorefrontCardDetails {
        product_id: card.product_id.as_bytes().to_vec(),
        primary_image: card
            .primary_image
            .map(|image| super::proto::StorefrontCardImage {
                media_id: image.media_id.as_bytes().to_vec(),
                url: image.url,
                alt_text: image.alt_text,
                position: image.position,
            }),
        price_from: card
            .price_from
            .map(|price| super::proto::StorefrontCardPrice {
                currency_code: price.currency_code,
                amount: price.amount.to_string(),
                compare_at_amount: price.compare_at_amount.map(|amount| amount.to_string()),
                on_sale: price.on_sale,
            }),
    }
}
