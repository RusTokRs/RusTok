//! # rustok-product-ports
//!
//! Canonical FBA ports, DTOs, and transport adapters for the RusTok Product module.

pub mod attached_values;
pub mod catalog_query_input;
pub mod category_image;
pub mod channel_visibility;
pub mod dto;
pub mod inventory_error;
pub mod inventory_lifecycle;
pub mod inventory_reference;
pub mod locale_replay;
pub mod media;
#[cfg(feature = "presentation")]
pub mod media_presentation;
pub mod ports;
pub mod postgres_projection;
pub mod pricing_lifecycle;
mod public_error;
pub mod schema;
mod search_projection;
mod shipping_profile;
pub mod storefront_catalog;
pub mod storefront_filters;
pub mod storefront_tags;
pub mod structural_reference;
pub mod taxonomy;
pub mod types;
pub mod variant_identity;
pub mod variant_publication;
pub mod variant_replay;

#[cfg(any(feature = "grpc-client", feature = "grpc-server"))]
pub mod grpc;

pub use attached_values::{ProductAttachedValuesReadPort, ProductAttachedValuesWritePort};
pub use catalog_query_input::{
    AdminProductListQueryInputExt, ProductQueryInputError, StorefrontProductListQueryInputExt,
};
pub use category_image::*;
pub use dto::*;
pub use inventory_lifecycle::*;
pub use inventory_reference::*;
pub use locale_replay::*;
pub use media::*;
pub use ports::*;
pub use pricing_lifecycle::*;
pub use public_error::ProductPublicError;
pub use schema::*;
pub use search_projection::*;
pub use shipping_profile::*;
pub use storefront_catalog::*;
pub use storefront_filters::*;
pub use storefront_tags::*;
pub use structural_reference::*;
pub use taxonomy::*;
pub use types::*;
pub use variant_identity::*;
pub use variant_publication::*;
pub use variant_replay::*;

/// Stable key of the owner entity exposed to extension capabilities.
pub const PRODUCT_ENTITY_TYPE: &str = "product";
