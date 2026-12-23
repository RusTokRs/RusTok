//! # rustok-product-ports
//!
//! Canonical FBA ports, DTOs, and transport adapters for the RusTok Product module.

pub mod attached_values;
pub mod category_image;
pub mod dto;
pub mod inventory_lifecycle;
pub mod inventory_reference;
pub mod locale_replay;
pub mod media;
pub mod ports;
pub mod pricing_lifecycle;
pub mod schema;
mod shipping_profile;
pub mod storefront_catalog;
pub mod storefront_filters;
pub mod storefront_tags;
pub mod structural_reference;
pub mod taxonomy;
pub mod types;
pub mod variant_identity;
pub mod variant_replay;

#[cfg(any(feature = "grpc-client", feature = "grpc-server"))]
pub mod grpc;

pub use attached_values::{ProductAttachedValuesReadPort, ProductAttachedValuesWritePort};
pub use category_image::*;
pub use dto::*;
pub use inventory_lifecycle::*;
pub use inventory_reference::*;
pub use locale_replay::*;
pub use media::*;
pub use ports::*;
pub use pricing_lifecycle::*;
pub use schema::*;
pub use shipping_profile::*;
pub use storefront_catalog::*;
pub use storefront_filters::*;
pub use storefront_tags::*;
pub use structural_reference::*;
pub use taxonomy::*;
pub use types::*;
pub use variant_identity::*;
pub use variant_replay::*;
