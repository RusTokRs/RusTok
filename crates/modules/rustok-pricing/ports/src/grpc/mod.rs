use std::collections::HashSet;
use std::time::Duration;

use prost::Message;
use rustok_api::{PortError, PortErrorKind};
use tonic::metadata::{Ascii, MetadataValue};
use uuid::Uuid;

use crate::MAX_STOREFRONT_CARD_PRICE_PRODUCTS;

#[cfg(feature = "grpc-client")]
mod client;
#[cfg(feature = "grpc-server")]
mod server;
#[cfg(feature = "grpc-client")]
pub use client::GrpcStorefrontCardPriceProvider;
#[cfg(feature = "grpc-server")]
pub use server::StorefrontCardPriceGrpcService;

pub mod proto {
    tonic::include_proto!("rustok.pricing.v1");
}

const AUTHORIZATION: &str = "authorization";
const MAX_TOKEN_BYTES: usize = 4096;
const MAX_MESSAGE_BYTES: usize = 16 * 1024;

fn authorization(secret: &str) -> Result<MetadataValue<Ascii>, PortError> {
    let invalid = || {
        PortError::validation(
            "pricing.grpc_token_invalid",
            "invalid Pricing service credential",
        )
    };
    if secret.is_empty()
        || secret.len() > MAX_TOKEN_BYTES
        || !secret.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err(invalid());
    }
    let mut value: MetadataValue<Ascii> =
        format!("Bearer {secret}").parse().map_err(|_| invalid())?;
    value.set_sensitive(true);
    Ok(value)
}

fn context_budget(request: &proto::ReadStorefrontCardPricesRequest) -> Result<Duration, PortError> {
    if request.deadline_ms == 0 {
        return Err(PortError::timeout(
            "port.deadline_required",
            "Pricing reads require a deadline",
        ));
    }
    if request.deadline_ms > 30_000
        || request.channel.is_empty()
        || request.locale.is_empty()
        || request.correlation_id.is_empty()
        || [
            request.channel.as_str(),
            request.locale.as_str(),
            request.correlation_id.as_str(),
            request.traceparent.as_deref().unwrap_or_default(),
        ]
        .into_iter()
        .any(|field| field.len() > 255 || field.contains('\0'))
    {
        return Err(PortError::validation(
            "pricing.grpc_context_invalid",
            "invalid Pricing request context",
        ));
    }
    Ok(Duration::from_millis(request.deadline_ms))
}

fn non_nil_uuid(value: &str) -> Option<Uuid> {
    Uuid::parse_str(value).ok().filter(|id| !id.is_nil())
}

fn product_ids(values: &[String]) -> Result<Vec<Uuid>, PortError> {
    let invalid = || {
        PortError::validation(
            "pricing.storefront_card_product_page_invalid",
            "request a bounded page of unique non-nil Product IDs",
        )
    };
    if values.is_empty() || values.len() > MAX_STOREFRONT_CARD_PRICE_PRODUCTS {
        return Err(invalid());
    }
    let mut seen = HashSet::with_capacity(values.len());
    values
        .iter()
        .map(|value| {
            non_nil_uuid(value)
                .filter(|id| seen.insert(*id))
                .ok_or_else(invalid)
        })
        .collect()
}

#[cfg(feature = "grpc-server")]
fn to_status(error: PortError) -> tonic::Status {
    let code = match error.kind {
        PortErrorKind::Validation => tonic::Code::InvalidArgument,
        PortErrorKind::NotFound => tonic::Code::NotFound,
        PortErrorKind::Conflict => tonic::Code::FailedPrecondition,
        PortErrorKind::Forbidden => tonic::Code::PermissionDenied,
        PortErrorKind::Unavailable => tonic::Code::Unavailable,
        PortErrorKind::Timeout => tonic::Code::DeadlineExceeded,
        PortErrorKind::InvariantViolation => tonic::Code::Internal,
    };
    tonic::Status::with_details(
        code,
        "Pricing could not complete the card price read",
        proto::CardPriceError {
            retryable: Some(error.retryable),
        }
        .encode_to_vec()
        .into(),
    )
}

#[cfg(feature = "grpc-client")]
fn from_status(error: tonic::Status) -> PortError {
    let (kind, transport_default) = match error.code() {
        tonic::Code::InvalidArgument => (PortErrorKind::Validation, false),
        tonic::Code::NotFound => (PortErrorKind::NotFound, false),
        tonic::Code::FailedPrecondition => (PortErrorKind::Conflict, false),
        tonic::Code::Unauthenticated | tonic::Code::PermissionDenied => {
            (PortErrorKind::Forbidden, false)
        }
        tonic::Code::DeadlineExceeded | tonic::Code::Cancelled => (PortErrorKind::Timeout, true),
        tonic::Code::Unavailable => (PortErrorKind::Unavailable, true),
        _ => (PortErrorKind::InvariantViolation, false),
    };
    let retryable = if error.details().len() <= 16 && !error.details().is_empty() {
        proto::CardPriceError::decode(error.details()).map_or(transport_default, |details| {
            details.retryable.unwrap_or(transport_default)
        })
    } else {
        transport_default
    };
    PortError::new(
        kind,
        "pricing.grpc_card_price_failed",
        "Pricing could not complete the card price read",
        retryable,
    )
}
