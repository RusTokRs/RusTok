use async_trait::async_trait;
use uuid::Uuid;

use crate::dto::{
    BundleDto, BundleFilter, BundleItemDto, BundleItemInput, BundleListResponse, CreateBundleInput,
    UpdateBundleInput,
};
use crate::error::BundleResult;

/// Detail reads resolve the tenant-scoped bundle and all of its composition in one snapshot.
#[async_trait]
pub trait BundlePort: Send + Sync {
    async fn get_bundle(
        &self,
        tenant_id: Uuid,
        id: Uuid,
        locale: Option<&str>,
    ) -> BundleResult<BundleDto>;

    async fn get_bundle_by_slug(
        &self,
        tenant_id: Uuid,
        slug: &str,
        locale: Option<&str>,
    ) -> BundleResult<BundleDto>;

    /// Lists complete bundle compositions from the same owner snapshot as the total.
    ///
    /// Rows are ordered by creation time and ID, newest first. An out-of-range page
    /// keeps the total and returns no items.
    async fn list_bundles(
        &self,
        tenant_id: Uuid,
        filter: BundleFilter,
        page: u64,
        per_page: u64,
        locale: Option<&str>,
    ) -> BundleResult<BundleListResponse>;

    async fn create_bundle(
        &self,
        tenant_id: Uuid,
        input: CreateBundleInput,
    ) -> BundleResult<BundleDto>;

    async fn update_bundle(
        &self,
        tenant_id: Uuid,
        id: Uuid,
        input: UpdateBundleInput,
    ) -> BundleResult<BundleDto>;

    async fn delete_bundle(&self, tenant_id: Uuid, id: Uuid) -> BundleResult<()>;

    async fn add_bundle_item(
        &self,
        tenant_id: Uuid,
        bundle_id: Uuid,
        item: BundleItemInput,
    ) -> BundleResult<BundleItemDto>;

    async fn remove_bundle_item(
        &self,
        tenant_id: Uuid,
        bundle_id: Uuid,
        item_id: Uuid,
    ) -> BundleResult<()>;

    /// Loads the one bundle owned by the Product editor's `bundle_product_id` association.
    ///
    /// This is intentionally distinct from component membership: a Product can appear as a
    /// component in many bundles, but it can own at most one bundle aggregate.
    async fn get_owned_bundle_for_product(
        &self,
        tenant_id: Uuid,
        product_id: Uuid,
        locale: Option<&str>,
    ) -> BundleResult<Option<BundleDto>>;
}
