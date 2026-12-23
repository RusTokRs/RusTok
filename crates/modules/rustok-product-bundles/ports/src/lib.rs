//! Published Product Bundles operations; no persistence or owner runtime.
pub mod dto;
mod key;
pub use dto::*;
pub use key::*;

use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use uuid::Uuid;

/// Reads tenant-scoped composition in one owner snapshot.
#[async_trait]
pub trait ProductBundlesReadPort: Send + Sync {
    async fn get_bundle(
        &self,
        context: PortContext,
        id: Uuid,
        locale: Option<String>,
    ) -> Result<BundleDto, PortError>;
    async fn get_bundle_by_slug(
        &self,
        context: PortContext,
        slug: String,
        locale: Option<String>,
    ) -> Result<BundleDto, PortError>;
    async fn list_bundles(
        &self,
        context: PortContext,
        filter: BundleFilter,
        page: u64,
        per_page: u64,
        locale: Option<String>,
    ) -> Result<BundleListResponse, PortError>;
    async fn get_owned_bundle_for_product(
        &self,
        context: PortContext,
        product_id: Uuid,
        locale: Option<String>,
    ) -> Result<Option<BundleDto>, PortError>;
}

/// Receipt-bound owner operations. Repeated keys return the original committed response.
#[async_trait]
pub trait ProductBundlesWritePort: Send + Sync {
    async fn create_bundle(
        &self,
        context: PortContext,
        input: CreateBundleInput,
    ) -> Result<BundleDto, PortError>;
    async fn update_bundle(
        &self,
        context: PortContext,
        id: Uuid,
        input: UpdateBundleInput,
    ) -> Result<BundleDto, PortError>;
    async fn delete_bundle(&self, context: PortContext, id: Uuid) -> Result<(), PortError>;
    async fn add_bundle_item(
        &self,
        context: PortContext,
        bundle_id: Uuid,
        item: BundleItemInput,
    ) -> Result<BundleItemDto, PortError>;
    async fn remove_bundle_item(
        &self,
        context: PortContext,
        bundle_id: Uuid,
        item_id: Uuid,
    ) -> Result<(), PortError>;
}
