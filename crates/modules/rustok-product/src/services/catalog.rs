mod admin_queries;
mod attached_localized_storage;
mod attached_values;
pub use attached_values::ProductAttachedValuesWriteAdmission;
mod attribute_filters;
mod brand_lifecycle;
pub(crate) use brand_lifecycle::ProductBrandLifecycleAuthority;
mod commands;
pub mod concurrency;
mod facets;
pub mod helpers;
mod image_translation;
mod image_translation_changes;
mod image_translation_progress;
mod projection;
mod publication_days;
mod queries;
pub(crate) use queries::{catalog_page_offset, product_title_search_condition};
mod storefront_attributes;
mod tags;
mod translation;
mod translation_changes;
mod translation_progress;
pub mod types;
pub use types::{AdminProductListQueryExt, StorefrontProductListQueryExt};
mod variant_translation;
mod variant_translation_changes;
mod variant_translation_progress;

pub(crate) use commands::variant_axes::reconfiguration_error_code;
pub(crate) use concurrency::{revision_conflict_of, variant_revision_conflict_of};
pub use facets::{
    MAX_CATALOG_FACET_VALUES, MAX_CATALOG_FACETS, StorefrontCatalogFacet,
    StorefrontCatalogFacetValue,
};
pub(crate) use image_translation::IMAGE_TRANSLATION_ALT_TEXT_MAX;
pub use image_translation::{
    ProductImageTranslationExactLocaleApply, ProductImageTranslationExactLocaleApplyReceipt,
    ProductImageTranslationExactLocaleError, ProductImageTranslationExactLocaleRecord,
    ProductImageTranslationExactLocaleResult, ProductImageTranslationExactLocaleSnapshot,
};
pub(crate) use image_translation_changes::record_product_image_translation_changes_in_tx;
pub use image_translation_changes::{
    MAX_PRODUCT_IMAGE_TRANSLATION_CHANGE_PAGE, ProductImageTranslationChangeLifecycle,
    ProductImageTranslationChangeRecord,
};
pub use translation::{
    ProductTranslationExactLocaleApply, ProductTranslationExactLocaleApplyReceipt,
    ProductTranslationExactLocaleError, ProductTranslationExactLocaleRecord,
    ProductTranslationExactLocaleResult, ProductTranslationExactLocaleSnapshot,
    ProductTranslationExactResourcePage, ProductTranslationExactResourceSummary,
};
pub(crate) use translation_changes::record_product_translation_change_in_tx;
pub use translation_changes::{
    MAX_PRODUCT_TRANSLATION_CHANGE_PAGE, ProductTranslationChangeLifecycle,
    ProductTranslationChangeRecord,
};
pub use types::{
    AdminProductList, AdminProductListItem, AdminProductListQuery,
    MAX_STOREFRONT_PRODUCT_SEARCH_BYTES, ProductAttributeFilter, ProductAttributeFilterSelection,
    ProductTagState, StorefrontProductList, StorefrontProductListImage, StorefrontProductListItem,
    StorefrontProductListPrice, StorefrontProductListQuery, StorefrontProductSortBy,
    StorefrontProductSortDirection, group_product_attribute_filters,
};
pub(crate) use variant_translation::VARIANT_TRANSLATION_TITLE_MAX;
pub use variant_translation::{
    ProductVariantTranslationExactLocaleApply, ProductVariantTranslationExactLocaleApplyReceipt,
    ProductVariantTranslationExactLocaleError, ProductVariantTranslationExactLocaleRecord,
    ProductVariantTranslationExactLocaleResult, ProductVariantTranslationExactLocaleSnapshot,
};
pub(crate) use variant_translation_changes::record_product_variant_translation_changes_in_tx;
pub use variant_translation_changes::{
    MAX_PRODUCT_VARIANT_TRANSLATION_CHANGE_PAGE, ProductVariantTranslationChangeLifecycle,
    ProductVariantTranslationChangeRecord,
};

use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait,
    PaginatorTrait, QueryFilter, QueryOrder, QuerySelect, Set, Statement,
};
use std::collections::{HashMap, HashSet};
use tracing::{debug, info, instrument, warn};
use uuid::Uuid;
use validator::Validate;

use rustok_core::generate_id;

use crate::dto::*;
use crate::entities;
use crate::error::{CommerceError, CommerceResult};
use crate::ports::pricing::{CatalogBasePriceSnapshot, InitialPrice, NativeProductPricingPort};
use rustok_api::PLATFORM_FALLBACK_LOCALE;
use rustok_core::events::TransactionalEventBus;
use rustok_events::DomainEvent;

use crate::ProductCatalogSchemaService;

use super::flex_schema_projection::ProductFlexSchemaSource;
use super::write_transaction::{
    ProductWriteTransaction, current_product_operation_id, record_product_operation_result,
};
use helpers::*;

fn map_product_unique_violation(
    error: sea_orm::DbErr,
    handle: &str,
    locale: &str,
    sku: Option<&str>,
) -> CommerceError {
    let Some(sea_orm::SqlErr::UniqueConstraintViolation(details)) = error.sql_err() else {
        return CommerceError::Database(error);
    };

    let constraint = &details;
    if constraint.contains("product_variants_tenant_sku") {
        // Never surface an empty SKU: a caller whose failing statement cannot
        // know the offending value still yields a readable conflict instead of
        // "Duplicate SKU: ".
        let sku = sku
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("unknown");
        return CommerceError::DuplicateSku(sku.to_owned());
    }
    if constraint.contains("product_translations_tenant_locale_handle") {
        return CommerceError::DuplicateHandle {
            handle: handle.to_owned(),
            locale: locale.to_owned(),
        };
    }
    if constraint.contains("product_trans_unique")
        || constraint.contains("product_translations_product_id_locale_key")
    {
        return CommerceError::Validation(format!(
            "A translation for locale `{locale}` already exists for this product"
        ));
    }
    if constraint.contains("product_variants_combination") {
        return CommerceError::Validation(
            "A variant with this axis combination already exists for this product".to_owned(),
        );
    }
    if constraint.contains("product_variants_default") {
        return CommerceError::Validation(
            "A default variant already exists for this product".to_owned(),
        );
    }
    CommerceError::Database(error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::{NativeProductTaxonomyPort, NoopProductTaxonomyPort};
    use rustok_test_utils::mock_transactional_event_bus;
    use sea_orm::Database;
    use std::sync::Arc;

    #[tokio::test]
    async fn schema_service_uses_the_catalog_selected_taxonomy_provider() {
        let database = Database::connect("sqlite::memory:")
            .await
            .expect("database should connect");
        let taxonomy: Arc<NativeProductTaxonomyPort> = Arc::new(NoopProductTaxonomyPort);
        let catalog = CatalogService::new(database, mock_transactional_event_bus())
            .with_taxonomy_port(taxonomy.clone());

        let schema = catalog.schema_service();

        assert!(Arc::ptr_eq(&taxonomy, &schema.taxonomy()));
    }
}

/// Native host binding of the storage-neutral Brand reference contract.
pub type NativeBrandReferenceReadPort =
    dyn rustok_brand_ports::BrandReferenceReadPort<sea_orm::DatabaseTransaction>;

/// Defines which authority may supply public attached-schema reads.
#[derive(Clone)]
pub(crate) enum CatalogFlexSchemaRead {
    NativeShared,
    Selected(Option<std::sync::Arc<dyn flex_ports::FlexAttachedSchemaReadPort>>),
}

#[derive(Clone)]
pub struct CatalogService {
    pub(crate) db: DatabaseConnection,
    event_bus: TransactionalEventBus,
    pub(crate) shipping_profile_port: Option<std::sync::Arc<dyn crate::ProductShippingProfilePort>>,
    pub(crate) media_reference_port: Option<std::sync::Arc<dyn crate::ProductMediaReferencePort>>,
    pub(crate) brand_reference_port: Option<std::sync::Arc<NativeBrandReferenceReadPort>>,
    pub(crate) pricing_port: Option<std::sync::Arc<NativeProductPricingPort>>,
    pub(crate) storefront_card_price_port:
        Option<std::sync::Arc<dyn rustok_pricing_ports::StorefrontCardPriceReadPort>>,
    pub(crate) inventory_port: Option<std::sync::Arc<crate::ports::NativeProductInventoryPort>>,
    pub(crate) taxonomy_port: Option<std::sync::Arc<crate::ports::NativeProductTaxonomyPort>>,
    pub(crate) category_parents_port:
        Option<std::sync::Arc<dyn rustok_taxonomy_ports::ProductCategoryParentsReadPort>>,
    taxonomy_term_names_port:
        Option<std::sync::Arc<dyn rustok_taxonomy_ports::TaxonomyTermNamesReadPort>>,
    flex_schema_read_port: CatalogFlexSchemaRead,
    flex_schema_source: ProductFlexSchemaSource,
    attached_values_write_admission:
        Option<std::sync::Arc<dyn ProductAttachedValuesWriteAdmission>>,
}

impl CatalogService {
    pub fn new(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        Self {
            db,
            event_bus,
            media_reference_port: None,
            shipping_profile_port: None,
            brand_reference_port: None,
            pricing_port: None,
            storefront_card_price_port: None,
            inventory_port: None,
            taxonomy_port: None,
            category_parents_port: None,
            taxonomy_term_names_port: None,
            flex_schema_read_port: CatalogFlexSchemaRead::NativeShared,
            flex_schema_source: ProductFlexSchemaSource::Shared,
            attached_values_write_admission: None,
        }
    }

    pub fn with_flex_schema_read_port(
        self,
        port: std::sync::Arc<dyn flex_ports::FlexAttachedSchemaReadPort>,
    ) -> Self {
        self.with_selected_flex_schema_read_port(Some(port))
    }

    /// A selected but withdrawn authority must not fall back to historical
    /// tables. An unconfigured native profile remains an explicit SQL owner.
    pub fn with_selected_flex_schema_read_port(
        mut self,
        port: Option<std::sync::Arc<dyn flex_ports::FlexAttachedSchemaReadPort>>,
    ) -> Self {
        self.flex_schema_read_port = CatalogFlexSchemaRead::Selected(port);
        self
    }

    /// Installs the owner-local, transaction-bound policy authority for attached writes.
    pub fn with_attached_values_write_admission(
        mut self,
        admission: std::sync::Arc<dyn ProductAttachedValuesWriteAdmission>,
    ) -> Self {
        self.attached_values_write_admission = Some(admission);
        self
    }

    pub fn with_projected_flex_schema(mut self) -> Self {
        self.flex_schema_source = ProductFlexSchemaSource::Projection;
        self
    }

    pub fn with_media_reference_port(
        mut self,
        port: std::sync::Arc<dyn crate::ProductMediaReferencePort>,
    ) -> Self {
        self.media_reference_port = Some(crate::media_reference::bound_media_reference_port(port));
        self
    }

    pub fn with_brand_reference_port(
        mut self,
        port: Option<std::sync::Arc<NativeBrandReferenceReadPort>>,
    ) -> Self {
        self.brand_reference_port = port;
        self
    }

    pub fn with_pricing_port(mut self, port: std::sync::Arc<NativeProductPricingPort>) -> Self {
        self.pricing_port = Some(port);
        self
    }

    /// Selects the read-only card Pricing provider; does not authorize Product price writes.
    pub fn with_storefront_card_price_port(
        mut self,
        port: std::sync::Arc<dyn rustok_pricing_ports::StorefrontCardPriceReadPort>,
    ) -> Self {
        self.storefront_card_price_port = Some(port);
        self
    }

    pub fn with_inventory_port(
        mut self,
        port: std::sync::Arc<crate::ports::NativeProductInventoryPort>,
    ) -> Self {
        self.inventory_port = Some(port);
        self
    }

    pub fn with_taxonomy_port(
        mut self,
        port: std::sync::Arc<crate::ports::NativeProductTaxonomyPort>,
    ) -> Self {
        self.taxonomy_port = Some(port);
        self
    }

    /// Selects the provider for reads outside the Product write transaction.
    pub fn with_category_parents_port(
        mut self,
        port: std::sync::Arc<dyn rustok_taxonomy_ports::ProductCategoryParentsReadPort>,
    ) -> Self {
        self.category_parents_port = Some(port);
        self
    }

    pub fn with_taxonomy_term_names_port(
        mut self,
        port: std::sync::Arc<dyn rustok_taxonomy_ports::TaxonomyTermNamesReadPort>,
    ) -> Self {
        self.taxonomy_term_names_port = Some(port);
        self
    }

    pub(crate) fn inventory(&self) -> std::sync::Arc<crate::ports::NativeProductInventoryPort> {
        self.inventory_port
            .clone()
            .unwrap_or_else(|| std::sync::Arc::new(crate::ports::NoopProductInventoryPort))
    }

    pub(crate) fn taxonomy(&self) -> std::sync::Arc<crate::ports::NativeProductTaxonomyPort> {
        self.taxonomy_port
            .clone()
            .unwrap_or_else(|| std::sync::Arc::new(crate::ports::NoopProductTaxonomyPort))
    }

    /// Build schema operations with the same Taxonomy owner selected for catalog commands.
    /// Attribute writes resolve effective forms inside the caller's transaction and must never
    /// silently fall back to the no-op provider when the host supplied a real owner.
    pub(crate) fn schema_service(&self) -> ProductCatalogSchemaService {
        ProductCatalogSchemaService::new(self.db.clone(), self.event_bus.clone())
            .with_taxonomy_port(self.taxonomy())
    }

    pub(crate) fn database(&self) -> &DatabaseConnection {
        &self.db
    }
}
