//! # RusToK Pricing
//!
//! Pricing domain module extracted from commerce.
//! Provides price resolution, currency rules, discount calculation, price list management,
//! and transactional translation change tracking.

#![deny(clippy::float_arithmetic)]

#[cfg(feature = "server")]
pub mod entities;

#[cfg(feature = "server")]
pub mod dto;
#[cfg(feature = "server")]
pub mod error;
#[cfg(feature = "server")]
pub mod index_projection;
#[cfg(feature = "server")]
pub mod integrations;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "server")]
pub mod module;
#[cfg(feature = "server")]
pub mod ports;
#[cfg(feature = "server")]
pub mod services;

#[cfg(test)]
#[cfg(feature = "server")]
mod tests;

#[cfg(feature = "server")]
pub use error::{PricingPublicError, map_pricing_port_error, map_pricing_service_error};
#[cfg(feature = "server")]
pub use integrations::{
    InProcessPricingReadPort, InProcessPricingWritePort, NativeProductPricingPort,
    NativeProductVariantPricingReferencePort, PriceListTranslationChangeLifecycle,
    PriceListTranslationChangeRecord, PriceListTranslationTargetProvider,
    PricingProductPricingPortAdapter, ensure_pricing_tables, in_process_price_list_owner_port,
    in_process_pricing_read_port, in_process_pricing_write_port, in_process_product_pricing_port,
    register_price_list_translation_target_provider,
};
#[cfg(feature = "server")]
pub use module::PricingModule;
#[cfg(feature = "server")]
pub use ports::{
    ActivePriceListProjectionRequest, ActivePriceListProjectionSnapshot,
    AdminProductPricingListRequest, AdminProductPricingProjectionRequest,
    ApplyVariantDiscountRequest, MAX_PRICE_RESOLUTION_VARIANTS, PreviewVariantDiscountRequest,
    PriceListOwnerPort, PriceListProjectionRequest, PriceListProjectionSnapshot,
    PricingComparisonSnapshot, PricingReadPort, PricingWritePort, ProductPriceResolutionSnapshot,
    ResolveProductPriceRequest, ResolveProductPricesRequest, ResolvedProductPriceSnapshot,
    ResolvedProductPricesSnapshot, SetPriceListPercentageRuleRequest, SetPriceListScopeRequest,
    StorefrontProductPricingListRequest, StorefrontProductPricingProjectionRequest,
    UpsertVariantPriceRequest,
};
#[cfg(feature = "server")]
pub use services::{
    ActivePriceListOption, AdminPricingPrice, AdminPricingProductDetail, AdminPricingProductList,
    AdminPricingProductListItem, AdminPricingProductTranslation, AdminPricingVariant,
    BasePriceRefreshConfiguration, BasePriceSweepLease, BootstrapService,
    CreatePriceListOwnerInput, DeletedBasePriceProof, PendingBasePriceRefresh,
    PendingBasePriceRefreshPage, PriceAdjustmentKind, PriceAdjustmentPreview,
    PriceListOwnerService, PriceListOwnerSnapshot, PriceListOwnerTranslationInput, PriceListRule,
    PriceListRuleKind, PriceListTranslationExactLocaleApply,
    PriceListTranslationExactLocaleApplyReceipt, PriceListTranslationExactLocaleError,
    PriceListTranslationExactLocaleRecord, PriceListTranslationExactLocaleResult,
    PriceListTranslationExactLocaleSnapshot, PriceListTranslationService, PriceResolutionContext,
    PriceResolutionSource, PricingService, ResolvedPrice, StorefrontPricingPrice,
    StorefrontPricingProductDetail, StorefrontPricingProductList, StorefrontPricingProductListItem,
    StorefrontPricingProductTranslation, StorefrontPricingVariant, StorefrontVariantBasePriceItem,
    StorefrontVariantBasePriceSnapshot, UpdatePriceListOwnerInput,
    VersionedStorefrontVariantBasePriceItem, catalog_base_scope, legacy_amount_units,
};

// Shared signal for embedded storefront base-price callers.
#[cfg(feature = "server")]
pub use rustok_pricing_ports::STOREFRONT_CARD_PRICE_READ_CLAIM;

#[cfg(feature = "server")]
mod channel_runtime;
#[cfg(feature = "server")]
pub use channel_runtime::PricingChannelRuntime;

/// Host-selected Product capability set. Native transaction handle types are
/// supplied by Pricing; catalog reads and identity validation are portable.
#[cfg(feature = "server")]
pub type PricingProductReadBindings = rustok_product_ports::ProductPricingReadBindings<
    sea_orm::DatabaseTransaction,
    sea_orm::DbErr,
    rustok_core::error::Error,
>;

/// Host-selected Region reader consumed by scoped quotes.
#[cfg(feature = "server")]
pub type PricingRegionReadPort = std::sync::Arc<dyn rustok_region_ports::RegionReadPort>;
/// Host-selected Region participant for a native quote snapshot.
#[cfg(feature = "server")]
pub type PricingRegionCurrencyTransactionRead =
    rustok_region_ports::RegionCurrencyTransactionRead<sea_orm::DatabaseTransaction>;
