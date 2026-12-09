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

pub use async_trait::async_trait;
pub use rustok_events::{
    PRODUCT_INDEX_LOCALE_REFRESH_REQUESTED_EVENT_TYPE,
    PRODUCT_INDEX_VARIANT_REFRESH_REQUESTED_EVENT_TYPE,
};
pub use rustok_product_ports::*;

mod catalog_command_port;
mod catalog_schema_read_port;
mod catalog_schema_write_port;
pub mod dto;
pub mod entities;
pub mod error;
pub mod fulfillment;
mod image_translation_progress_target;
mod image_translation_target;
pub mod index_channel_visibility;
pub mod index_projection;
mod locale_replay_port;
pub use locale_replay_port::PostgresProductLocaleReplay;
mod media_reference;
pub mod migrations;
pub mod ports;
mod public_error;
mod runtime;
mod seo_targets;
pub mod services;
mod shipping_profile;
mod storefront_http_read_port;
mod storefront_tag_read_port;
mod translation_change_cursor;
mod translation_target;
mod variant_identity_read_port;
mod variant_replay_port;
pub use variant_replay_port::PostgresProductVariantReplay;
mod variant_translation_progress_target;
mod variant_translation_target;

pub use catalog_command_port::{
    ProductCatalogCommandPort, product_catalog_command_error_is_terminal,
};
pub use catalog_schema_read_port::{
    ProductAttributeValuesRequest, ProductCatalogSchemaReadPort,
    ProductEffectiveFormAttributeProjection, ProductEffectiveFormProjection,
    ProductEffectiveFormRequest, ProductEffectiveFormSubject,
    ProductStorefrontAttributeFilterResolutionRequest,
};
pub use catalog_schema_write_port::{
    PRODUCT_CALLER_IDEMPOTENCY_NAMESPACE, ProductCatalogSchemaWritePort,
    scoped_caller_idempotency_key,
};
pub use error::{CommerceError, CommerceResult};
pub use fulfillment::ProductFulfillmentRequirement;
pub use image_translation_progress_target::ProductImageTranslationTargetProvider;
pub use media_reference::{
    ProductMediaAuditIssue, ProductMediaAuditPage, ProductMediaBackfillPage,
    ProductMediaMaintenancePort, ProductMediaReference, ProductMediaReferencePage,
    ProductMediaReferencePolicy, ProductMediaReferencePort, ProductMediaReleasePage,
    ProductMediaReleaseReport, ProductMediaReleaseStatus, process_product_media_releases,
};
pub use ports::{
    AdminCatalogFacetsRequest, AdminProductsRequest, AsInventoryConnection, AsPricingConnection,
    AsTaxonomyConnection, CatalogBasePriceSnapshot, FilteredPublishedProductsRequest, InitialPrice,
    InventoryConnection, LegacyAdminProductsRequest, LegacyStorefrontProductList,
    LegacyStorefrontProductListItem, LegacyStorefrontProductsRequest, MAX_ADMIN_PRODUCTS_PER_PAGE,
    MAX_CATALOG_DELETE_VARIANTS, MAX_PUBLISHED_PRODUCTS_PER_PAGE, NoopProductInventoryPort,
    NoopProductTaxonomyPort, PricingConnection, ProductCatalogReadPort, ProductInitialInventory,
    ProductInventoryDeletionBlocker, ProductInventoryPort, ProductInventoryQuantityBlocker,
    ProductPricingPort, ProductProjectionRequest, ProductTaxonomyCategorySnapshot,
    ProductTaxonomyCategoryTranslationInput, ProductTaxonomyPort, PublishedProductsRequest,
    StorefrontCatalogFacetsRequest, StorefrontProductProjectionRequest,
    StorefrontProductProjectionSubject, StorefrontVariantProductProjectionRequest,
    TaxonomyConnection, VariantProductProjectionRequest,
};
pub use public_error::{ProductPublicError, map_product_public_error};
pub use runtime::{
    ProductCatalogCommandProfile, ProductCatalogCommandRuntime, ProductCatalogReadProfile,
    ProductCatalogReadRuntime, ProductStorefrontCatalogListPort,
    ProductStorefrontCatalogListRuntime,
};
pub use rustok_product_ports::{
    LegacyStorefrontHttpProductsRequest, ProductStorefrontAttributeFilterReadPort,
    ProductStorefrontHttpReadPort,
};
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
pub use shipping_profile::ProductShippingProfilePort;
pub use storefront_tag_read_port::{
    ProductStorefrontTagHydration, ProductStorefrontTagHydrationItem,
    ProductStorefrontTagHydrationRequest, ProductStorefrontTagReadPort,
};
pub use translation_target::ProductTranslationTargetProvider;
pub use variant_identity_read_port::{
    MAX_VARIANT_IDENTITY_BATCH, ProductVariantIdentitiesRequest, ProductVariantIdentityListRequest,
    ProductVariantIdentityReadPort, ProductVariantIdentitySnapshot,
    validate_product_variant_identity_list_response, validate_variant_identities_response,
};
pub use variant_translation_progress_target::ProductVariantTranslationTargetProvider;

pub mod module;
pub use module::{ProductModule, ProductRuntimeSelected};

#[cfg(test)]
mod tests;
