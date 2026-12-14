/// Exact range and scale shared by Product weights and decimal EAV storage (NUMERIC(20,6)).
pub(crate) fn fits_catalog_decimal_storage(value: &rust_decimal::Decimal) -> bool {
    let limit = rust_decimal::Decimal::from(100_000_000_000_000_i64);
    *value > -limit && *value < limit && value.normalize().scale() <= 6
}

pub mod catalog;
mod catalog_attribute_terms;
pub mod catalog_references;
pub mod catalog_schema;
pub mod catalog_schema_service;
pub mod flex_schema_projection;
mod index_channel_relation;
mod index_channel_relation_convergence;
mod index_channel_relation_freshness;
mod index_channel_relation_resolver;
mod index_refresh;
mod index_refresh_event;
mod index_refresh_publication;
mod index_refresh_relay;
pub(crate) mod write_transaction;

pub use catalog::{
    AdminProductList, AdminProductListItem, AdminProductListQuery, AdminProductListQueryExt,
    CatalogService, MAX_CATALOG_FACET_VALUES, MAX_CATALOG_FACETS,
    MAX_STOREFRONT_PRODUCT_SEARCH_BYTES, ProductAttributeFilter, ProductAttributeFilterSelection,
    ProductImageTranslationExactLocaleApply, ProductImageTranslationExactLocaleApplyReceipt,
    ProductImageTranslationExactLocaleError, ProductImageTranslationExactLocaleRecord,
    ProductImageTranslationExactLocaleResult, ProductImageTranslationExactLocaleSnapshot,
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
};
pub use catalog_attribute_terms::{
    ProductAttributeTermError, ProductAttributeTermExpr, ProductResolvedAttributeFilter,
    product_attribute_boolean_term, product_attribute_date_term, product_attribute_datetime_term,
    product_attribute_decimal_term, product_attribute_integer_term,
    product_attribute_localized_presence_term, product_attribute_localized_text_expr,
    product_attribute_localized_text_term, product_attribute_option_term,
    product_attribute_text_term,
};
pub use catalog_schema::*;
pub use catalog_schema_service::*;
pub use index_channel_relation::{
    MAX_PRODUCT_SALES_CHANNEL_RELATION_CHANNELS, MAX_PRODUCT_SALES_CHANNEL_RELATION_PAGE,
    MAX_PRODUCT_SALES_CHANNEL_RELATION_TARGETS, ProductSalesChannelIndexRelationError,
    ProductSalesChannelIndexRelationObservation, ProductSalesChannelIndexRelationRecord,
    ProductSalesChannelIndexRelationStore, ProductSalesChannelIndexRelationWriteOutcome,
};
pub use index_channel_relation_convergence::{
    MAX_PRODUCT_SALES_CHANNEL_CONVERGENCE_ERROR_BYTES,
    ProductSalesChannelIndexRelationConvergenceClaim,
    ProductSalesChannelIndexRelationConvergenceClaimOutcome,
    ProductSalesChannelIndexRelationConvergenceError,
    ProductSalesChannelIndexRelationConvergenceStore,
    ProductSalesChannelIndexRelationConvergenceWork,
};
pub use index_channel_relation_freshness::MAX_PRODUCT_SALES_CHANNEL_VISIBILITY_KEY_BYTES;
pub use index_channel_relation_resolver::{
    MAX_PRODUCT_SALES_CHANNEL_RELATION_RESOLVE_PAGE, ProductSalesChannelConvergenceWorkError,
    ProductSalesChannelObservationSource, ProductSalesChannelRelationResolver,
    ProductSalesChannelRelationResolverError, bind_channel_observation, channel_identity_selector,
    load_product_visibility,
};
pub use index_refresh::{
    MAX_PRODUCT_INDEX_LOCALE_REFRESH_PAGE, MAX_PRODUCT_INDEX_VARIANT_REFRESH_PAGE,
    ProductIndexLocaleRefreshRecord, ProductIndexLocaleRefreshSource,
    ProductIndexVariantRefreshRecord, ProductIndexVariantRefreshSource,
};
pub use index_refresh_event::CanonicalProductIndexRefreshEventFactory;
pub use index_refresh_publication::{
    ProductIndexRefreshCanonicalWriter, ProductIndexRefreshContract,
    ProductIndexRefreshContractTarget, ProductIndexRefreshPublicationError,
};
pub use index_refresh_relay::{
    ProductIndexRefreshEventFactory, ProductIndexRefreshRelayError, ProductIndexRefreshRelayStep,
    ProductIndexRefreshRelayStepOutcome,
};

pub(crate) use write_transaction::{
    fail_product_operation_receipt, is_terminal_product_failure, with_product_operation_receipt,
};
