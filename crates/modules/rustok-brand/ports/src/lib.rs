//! Published Brand catalog and native reference capabilities, independent of storage.
pub mod dto;
mod key;
mod logo;
pub use dto::*;
pub use key::scoped_caller_idempotency_key;
pub use logo::brand_logo_public_url;

use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use uuid::Uuid;

/// Active references admitted by the selected Brand owner in the caller's transaction.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
pub struct BrandReferenceAdmission {
    pub tenant_id: Uuid,
    pub brand_ids: Vec<Uuid>,
}

/// Same-transaction owner proof. Tx is supplied by the native host, not this package.
/// The provider must hold a fence against Brand deletion and deactivation until
/// the caller commits or rolls back. It may return a subset for invalid references.
#[async_trait]
pub trait BrandReferenceReadPort<Tx>: Send + Sync {
    async fn validate_brand_ids_in(
        &self,
        transaction: &Tx,
        tenant_id: Uuid,
        brand_ids: &[Uuid],
    ) -> Result<BrandReferenceAdmission, PortError>;
}

pub const STOREFRONT_BRAND_DIRECTORY_LIMIT: usize = 24;

/// Exact tenant-bound active directory, not Product publication evidence.
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
pub struct BrandDirectorySnapshot {
    pub tenant_id: Uuid,
    pub directory: StorefrontBrandDirectory,
}

/// Selected Brand catalog observations. The caller admits tenant/module/channel
/// access; the owner scopes rows and supplies exact Brand identities.
#[async_trait]
pub trait BrandCatalogReadPort: Send + Sync {
    async fn get_brand(
        &self,
        context: PortContext,
        id: Uuid,
        locale: Option<String>,
    ) -> Result<Option<BrandDto>, PortError>;
    async fn get_brand_by_slug(
        &self,
        context: PortContext,
        slug: String,
        locale: Option<String>,
    ) -> Result<Option<BrandDto>, PortError>;
    async fn list_brands(
        &self,
        context: PortContext,
        filter: BrandFilter,
        page: u64,
        per_page: u64,
        locale: Option<String>,
    ) -> Result<BrandListResponse, PortError>;
    async fn validate_brand_ids(
        &self,
        context: PortContext,
        brand_ids: Vec<Uuid>,
    ) -> Result<BrandReferenceAdmission, PortError>;
    async fn get_brands_batch(
        &self,
        context: PortContext,
        brand_ids: Vec<Uuid>,
        locale: Option<String>,
    ) -> Result<Vec<BrandDto>, PortError>;
    async fn list_brands_for_category(
        &self,
        context: PortContext,
        category_id: Uuid,
        locale: Option<String>,
    ) -> Result<Vec<BrandDto>, PortError>;
    async fn storefront_directory(
        &self,
        context: PortContext,
        search: Option<String>,
    ) -> Result<BrandDirectorySnapshot, PortError>;
}

/// Receipt-bound Brand commands. The selected owner commits lifecycle events
/// and the response receipt in the same transaction. Retrying the same key
/// cannot repeat an already committed command.
#[async_trait]
pub trait BrandCatalogWritePort: Send + Sync {
    async fn create_brand(
        &self,
        context: PortContext,
        input: CreateBrandInput,
    ) -> Result<BrandDto, PortError>;
    async fn update_brand(
        &self,
        context: PortContext,
        id: Uuid,
        input: UpdateBrandInput,
    ) -> Result<BrandDto, PortError>;
    async fn delete_brand(&self, context: PortContext, id: Uuid) -> Result<(), PortError>;
}
