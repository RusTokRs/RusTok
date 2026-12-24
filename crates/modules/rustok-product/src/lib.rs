/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! # RusToK Product Module
//!
//! Provides canonical product catalog management, variant lifecycle handling,
//! custom attribute schemas, faceted search projections, and media attachments.

#[cfg(feature = "server")]
pub use async_trait::async_trait;
#[cfg(feature = "server")]
pub use rustok_events::{
    PRODUCT_INDEX_LOCALE_REFRESH_REQUESTED_EVENT_TYPE,
    PRODUCT_INDEX_VARIANT_REFRESH_REQUESTED_EVENT_TYPE,
};
#[cfg(feature = "server")]
pub use rustok_product_ports::*;

#[cfg(feature = "server")]
mod catalog_command_port;
#[cfg(feature = "server")]
mod catalog_schema_read_port;
#[cfg(feature = "server")]
mod catalog_schema_write_port;
#[cfg(feature = "server")]
pub mod category_image_admin;
#[cfg(feature = "server")]
pub mod dto;
#[cfg(feature = "server")]
pub mod entities;
#[cfg(feature = "server")]
pub mod error;
#[cfg(feature = "server")]
pub mod fulfillment;
#[cfg(feature = "server")]
mod image_translation_progress_target;
#[cfg(feature = "server")]
mod image_translation_target;
#[cfg(feature = "server")]
pub mod index_channel_visibility;
#[cfg(feature = "server")]
pub mod index_projection;
#[cfg(feature = "server")]
mod locale_replay_port;
#[cfg(feature = "server")]
pub use locale_replay_port::PostgresProductLocaleReplay;
#[cfg(feature = "server")]
pub mod media_presentation;
#[cfg(feature = "server")]
mod media_reference;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "server")]
pub mod ports;
#[cfg(feature = "server")]
mod public_error;
#[cfg(feature = "server")]
mod runtime;
#[cfg(feature = "server")]
mod seo_targets;
#[cfg(feature = "server")]
pub mod services;
#[cfg(feature = "server")]
mod shipping_profile;
#[cfg(feature = "server")]
mod storefront_http_read_port;
#[cfg(feature = "server")]
mod storefront_tag_read_port;
#[cfg(feature = "server")]
pub mod tag_membership;
#[cfg(feature = "server")]
mod translation_change_cursor;
#[cfg(feature = "server")]
mod translation_target;
#[cfg(feature = "server")]
mod variant_identity_read_port;
#[cfg(feature = "server")]
mod variant_pricing_reference_port;
#[cfg(feature = "server")]
pub use variant_pricing_reference_port::{
    in_process_product_catalog_price_revision_port,
    in_process_product_variant_pricing_reference_port,
};
#[cfg(feature = "server")]
mod variant_inventory_reference_read_port;
#[cfg(feature = "server")]
pub use variant_inventory_reference_read_port::{
    NativeProductVariantInventoryTransactionPort, in_process_product_inventory_reference_ports,
    in_process_product_variant_inventory_reference_read_port,
    in_process_product_variant_inventory_transaction_port,
};
#[cfg(feature = "server")]
mod variant_replay_port;
#[cfg(feature = "server")]
pub use variant_replay_port::PostgresProductVariantReplay;
#[cfg(feature = "server")]
mod variant_translation_progress_target;
#[cfg(feature = "server")]
mod variant_translation_target;

#[cfg(feature = "server")]
pub use catalog_command_port::{
    ProductCatalogCommandPort, product_catalog_command_error_is_terminal,
};
#[cfg(feature = "server")]
pub use catalog_schema_read_port::{
    ProductAttributeValuesRequest, ProductCatalogSchemaReadPort,
    ProductEffectiveFormAttributeProjection, ProductEffectiveFormProjection,
    ProductEffectiveFormRequest, ProductEffectiveFormSubject,
    ProductStorefrontAttributeFilterResolutionRequest,
};
#[cfg(feature = "server")]
pub use catalog_schema_write_port::{
    PRODUCT_CALLER_IDEMPOTENCY_NAMESPACE, ProductCatalogSchemaWritePort,
    scoped_caller_idempotency_key,
};
#[cfg(feature = "server")]
pub use error::{CommerceError, CommerceResult};
#[cfg(feature = "server")]
pub use fulfillment::ProductFulfillmentRequirement;
#[cfg(feature = "server")]
pub use image_translation_progress_target::ProductImageTranslationTargetProvider;
#[cfg(feature = "server")]
pub use media_reference::{
    ProductMediaAuditIssue, ProductMediaAuditPage, ProductMediaBackfillPage,
    ProductMediaMaintenancePort, ProductMediaReference, ProductMediaReferencePage,
    ProductMediaReferencePolicy, ProductMediaReferencePort, ProductMediaReleasePage,
    ProductMediaReleaseReport, ProductMediaReleaseStatus, process_product_media_releases,
};
#[cfg(feature = "server")]
pub use ports::{
    AdminCatalogFacetsRequest, AdminProductsRequest, AsInventoryConnection, AsPricingConnection,
    AsTaxonomyConnection, CatalogBasePriceSnapshot, FilteredPublishedProductsRequest, InitialPrice,
    InventoryConnection, LegacyAdminProductsRequest, LegacyStorefrontProductList,
    LegacyStorefrontProductListItem, LegacyStorefrontProductsRequest, MAX_ADMIN_PRODUCTS_PER_PAGE,
    MAX_CATALOG_DELETE_VARIANTS, MAX_PUBLISHED_PRODUCTS_PER_PAGE,
    NativeProductCatalogPriceRevisionPort, NativeProductInventoryPort, NativeProductPricingPort,
    NativeProductTaxonomyPort, NativeProductVariantPricingReferencePort, NoopProductInventoryPort,
    NoopProductTaxonomyPort, PricingConnection, ProductCatalogReadPort, ProductInitialInventory,
    ProductInventoryDeletionBlocker, ProductInventoryPort, ProductInventoryQuantityBlocker,
    ProductPricingPort, ProductProjectionRequest, ProductTaxonomyCategorySnapshot,
    ProductTaxonomyCategoryTranslationInput, ProductTaxonomyPort, PublishedProductsRequest,
    StorefrontCatalogFacetsRequest, StorefrontProductProjectionRequest,
    StorefrontProductProjectionSubject, StorefrontVariantProductProjectionRequest,
    TaxonomyConnection, VariantProductProjectionRequest,
};
#[cfg(feature = "server")]
pub use public_error::{ProductPublicError, map_product_public_error};
#[cfg(feature = "server")]
pub use runtime::{
    ProductCatalogCommandProfile, ProductCatalogCommandRuntime, ProductCatalogReadProfile,
    ProductCatalogReadRuntime, ProductStorefrontCatalogListPort,
    ProductStorefrontCatalogListRuntime, ProductStorefrontStockHydrator,
};
#[cfg(feature = "server")]
pub use rustok_product_ports::{
    LegacyStorefrontHttpProductsRequest, ProductStorefrontAttributeFilterReadPort,
    ProductStorefrontHttpReadPort, StorefrontPriceFilter,
};
#[cfg(feature = "server")]
pub use services::{
    AdminProductList, AdminProductListItem, AdminProductListQuery, AdminProductListQueryExt,
    CatalogService, MAX_CATALOG_FACET_VALUES, MAX_CATALOG_FACETS,
    MAX_PRODUCT_INDEX_LOCALE_REFRESH_PAGE, MAX_PRODUCT_INDEX_VARIANT_REFRESH_PAGE,
    MAX_PRODUCT_SALES_CHANNEL_CONVERGENCE_ERROR_BYTES, MAX_PRODUCT_SALES_CHANNEL_RELATION_CHANNELS,
    MAX_PRODUCT_SALES_CHANNEL_RELATION_PAGE, MAX_PRODUCT_SALES_CHANNEL_RELATION_TARGETS,
    MAX_PRODUCT_SALES_CHANNEL_VISIBILITY_KEY_BYTES, ProductAttributeFilter,
    ProductAttributeFilterSelection, ProductAttributeTermError, ProductAttributeTermExpr,
    ProductCatalogSchemaService, ProductImageTranslationExactLocaleApply,
    ProductImageTranslationExactLocaleApplyReceipt, ProductImageTranslationExactLocaleError,
    ProductImageTranslationExactLocaleRecord, ProductImageTranslationExactLocaleResult,
    ProductImageTranslationExactLocaleSnapshot, ProductIndexLocaleRefreshRecord,
    ProductIndexLocaleRefreshSource, ProductIndexRefreshCanonicalWriter,
    ProductIndexRefreshContract, ProductIndexRefreshContractTarget,
    ProductIndexRefreshEventFactory, ProductIndexRefreshPublicationError,
    ProductIndexRefreshRelayError, ProductIndexRefreshRelayStep,
    ProductIndexRefreshRelayStepOutcome, ProductIndexVariantRefreshRecord,
    ProductIndexVariantRefreshSource, ProductResolvedAttributeFilter,
    ProductSalesChannelIndexRelationConvergenceClaim,
    ProductSalesChannelIndexRelationConvergenceClaimOutcome,
    ProductSalesChannelIndexRelationConvergenceError,
    ProductSalesChannelIndexRelationConvergenceStore,
    ProductSalesChannelIndexRelationConvergenceWork, ProductSalesChannelIndexRelationError,
    ProductSalesChannelIndexRelationObservation, ProductSalesChannelIndexRelationRecord,
    ProductSalesChannelIndexRelationStore, ProductSalesChannelIndexRelationWriteOutcome,
    ProductTranslationExactLocaleApply, ProductTranslationExactLocaleApplyReceipt,
    ProductTranslationExactLocaleError, ProductTranslationExactLocaleRecord,
    ProductTranslationExactLocaleResult, ProductTranslationExactLocaleSnapshot,
    ProductTranslationExactResourcePage, ProductTranslationExactResourceSummary,
    ProductVariantTranslationExactLocaleApply, ProductVariantTranslationExactLocaleApplyReceipt,
    ProductVariantTranslationExactLocaleError, ProductVariantTranslationExactLocaleRecord,
    ProductVariantTranslationExactLocaleResult, ProductVariantTranslationExactLocaleSnapshot,
    StorefrontCatalogFacet, StorefrontCatalogFacetValue, StorefrontProductList,
    StorefrontProductListImage, StorefrontProductListItem, StorefrontProductListPrice,
    StorefrontProductListQuery, StorefrontProductListQueryExt, StorefrontProductSortBy,
    StorefrontProductSortDirection, group_product_attribute_filters,
    product_attribute_boolean_term, product_attribute_date_term, product_attribute_datetime_term,
    product_attribute_decimal_term, product_attribute_integer_term,
    product_attribute_localized_presence_term, product_attribute_localized_text_expr,
    product_attribute_localized_text_term, product_attribute_option_term,
    product_attribute_text_term,
};
#[cfg(feature = "server")]
pub use shipping_profile::ProductShippingProfilePort;
#[cfg(feature = "server")]
pub use storefront_tag_read_port::{
    ProductStorefrontTagHydration, ProductStorefrontTagHydrationItem,
    ProductStorefrontTagHydrationRequest, ProductStorefrontTagReadPort,
};
#[cfg(feature = "server")]
pub use translation_target::ProductTranslationTargetProvider;
#[cfg(feature = "server")]
pub use variant_identity_read_port::{
    MAX_VARIANT_IDENTITY_BATCH, ProductVariantIdentitiesRequest, ProductVariantIdentityListRequest,
    ProductVariantIdentityReadPort, ProductVariantIdentitySnapshot,
    validate_product_variant_identity_list_response, validate_variant_identities_response,
};
#[cfg(feature = "server")]
pub use variant_translation_progress_target::ProductVariantTranslationTargetProvider;

#[cfg(feature = "server")]
pub mod module;
#[cfg(feature = "server")]
mod search_consistency;
#[cfg(feature = "server")]
mod search_projection;
#[cfg(feature = "server")]
pub use module::{ProductModule, ProductRuntimeSelected};
#[cfg(feature = "server")]
pub use search_consistency::{
    ProductSearchAttributeValue, ProductSearchAxisFacts, ProductSearchBasePriceFacts,
    ProductSearchDocumentFacts, ProductSearchRootAttributeFacts, ProductSearchVariantAxisFacts,
    ProductSearchVariantCommerceFacts,
};
#[cfg(feature = "server")]
pub use search_projection::{
    NativeProductNamedSearchReadPort, ProductChannelSearchAdmission, ProductChannelSearchCopy,
};

#[cfg(test)]
#[cfg(feature = "server")]
mod tests;

#[cfg(feature = "migrations")]
mod slug;

#[cfg(feature = "server")]
pub use services::catalog::NativeBrandReferenceReadPort;

#[cfg(feature = "server")]
pub use services::catalog_references::{
    NativeProductStructuralReferencePort, in_process_product_structural_reference_port,
};
