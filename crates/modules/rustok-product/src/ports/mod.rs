//! Owner-defined cross-boundary ports for the product catalog.
//!
//! Provides transport-neutral read projections (`ProductCatalogReadPort`)
//! for checkout, storefront, and administrative commerce consumers.

mod catalog_read;
mod diagnostics;
pub mod inventory;
pub mod pricing;
pub mod taxonomy;
mod types;

pub use catalog_read::ProductCatalogReadPort;
pub use inventory::{
    AsInventoryConnection, InventoryConnection, MAX_CATALOG_DELETE_VARIANTS,
    NativeProductInventoryPort, NoopProductInventoryPort, ProductInitialInventory,
    ProductInventoryDeletionBlocker, ProductInventoryPort, ProductInventoryQuantityBlocker,
};
pub use pricing::{
    AsPricingConnection, CatalogBasePriceSnapshot, InitialPrice,
    NativeProductCatalogPriceRevisionPort, NativeProductPricingPort,
    NativeProductVariantPricingReferencePort, PricingConnection, ProductPricingPort,
};
pub use taxonomy::{
    AsTaxonomyConnection, NativeProductTaxonomyPort, NoopProductTaxonomyPort,
    ProductTaxonomyCategoryCopy, ProductTaxonomyCategoryCopySnapshot,
    ProductTaxonomyCategorySnapshot, ProductTaxonomyCategoryTranslationInput, ProductTaxonomyPort,
    ProductTaxonomyPortFactory, SharedProductTaxonomyPort, TaxonomyConnection,
};
pub use types::{
    AdminCatalogFacetsRequest, AdminProductsRequest, FilteredPublishedProductsRequest,
    LegacyAdminProductsRequest, LegacyStorefrontProductList, LegacyStorefrontProductListItem,
    LegacyStorefrontProductsRequest, MAX_ADMIN_PRODUCTS_PER_PAGE, MAX_PUBLISHED_PRODUCTS_PER_PAGE,
    ProductProjectionRequest, PublishedProductsRequest, StorefrontCatalogFacetsRequest,
    StorefrontProductProjectionRequest, StorefrontProductProjectionSubject,
    StorefrontVariantProductProjectionRequest, VariantProductProjectionRequest,
};

pub(crate) use diagnostics::{product_owner_error_facts, product_port_context_facts};
