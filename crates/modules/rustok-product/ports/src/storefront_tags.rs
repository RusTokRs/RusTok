//! Published Product-owned post-page tag projection.

use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MAX_STOREFRONT_TAG_HYDRATION_PRODUCTS: usize = 48;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProductStorefrontTagHydrationRequest {
    pub product_ids: Vec<Uuid>,
    pub fallback_locale: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProductStorefrontTagHydration {
    pub items: Vec<ProductStorefrontTagHydrationItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProductStorefrontTagHydrationItem {
    pub product_id: Uuid,
    pub tags: Vec<String>,
}

/// Product-owned post-page tag projection.
///
/// Consumers provide only Product identities that were already selected by an authoritative page. Product
/// remains responsible for tenant-scoped product-tag relation ordering and Taxonomy requested/fallback name
/// resolution. `product_tags` is the only Product tag attachment source.
#[async_trait]
pub trait ProductStorefrontTagReadPort: Send + Sync {
    async fn hydrate_storefront_product_tags(
        &self,
        context: PortContext,
        request: ProductStorefrontTagHydrationRequest,
    ) -> Result<ProductStorefrontTagHydration, PortError>;
}
