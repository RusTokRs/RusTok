use std::sync::Arc;

use rustok_api::{PortContext, PortError};
use rustok_core::ModuleRuntimeExtensions;
use rustok_core::events::TransactionalEventBus;
use rustok_product_ports::{
    ProductAttachedValuesReadPort, ProductAttachedValuesWritePort,
    ProductStorefrontAttributeFilterReadPort, ProductVariantInventoryReferenceReadPort,
    ProductVariantPublicationReadPort,
};
use rustok_translation_targets::{
    TranslationTargetRegistryError, register_translation_target_provider,
};
use sea_orm::DatabaseConnection;

use crate::services::catalog::CatalogFlexSchemaRead;

use crate::{
    CatalogService, ProductCatalogCommandPort, ProductCatalogReadPort,
    ProductCatalogSchemaReadPort, ProductCatalogSchemaService, ProductCatalogSchemaWritePort,
    ProductMediaMaintenancePort, ProductMediaReferencePolicy, ProductMediaReferencePort,
    ProductStorefrontHttpReadPort, ProductStorefrontTagReadPort, ProductVariantIdentityReadPort,
};

use rustok_product_ports::ProductStorefrontDetailReadPort;
pub use rustok_product_ports::{
    ProductCatalogReadProfile, ProductStorefrontCatalogListPort,
    ProductStorefrontCatalogListRuntime, ProductStorefrontStockHydrator,
};

/// Canonical host-composed Product catalog read capability.
///
/// Consumers receive this wrapper rather than constructing `CatalogService` directly. A host can
/// therefore replace the embedded provider with a remote adapter without changing consumer code. Optional
/// owner capabilities remain explicit and fail closed when an external profile has not selected them.
#[derive(Clone)]
pub struct ProductCatalogReadRuntime {
    read_port: Arc<dyn ProductCatalogReadPort>,
    search_projection_catalog: Option<Arc<CatalogService>>,
    flex_schema_selection: CatalogFlexSchemaRead,
    variant_identity_read_port: Option<Arc<dyn ProductVariantIdentityReadPort>>,
    variant_publication_read_port: Option<Arc<dyn ProductVariantPublicationReadPort>>,
    variant_inventory_reference_read_port:
        Option<Arc<dyn ProductVariantInventoryReferenceReadPort>>,
    variant_inventory_transaction_port:
        Option<Arc<crate::NativeProductVariantInventoryTransactionPort>>,
    variant_pricing_reference_port: Option<Arc<crate::NativeProductVariantPricingReferencePort>>,
    structural_reference_port: Option<Arc<crate::NativeProductStructuralReferencePort>>,
    catalog_price_revision_port: Option<Arc<crate::NativeProductCatalogPriceRevisionPort>>,
    schema_read_port: Option<Arc<dyn ProductCatalogSchemaReadPort>>,
    storefront_attribute_filter_read_port:
        Option<Arc<dyn ProductStorefrontAttributeFilterReadPort>>,
    storefront_http_read_port: Option<Arc<dyn ProductStorefrontHttpReadPort>>,
    storefront_tag_read_port: Option<Arc<dyn ProductStorefrontTagReadPort>>,
    storefront_category_read_port:
        Option<Arc<dyn rustok_product_ports::ProductStorefrontCategoryReadPort>>,
    attached_values_read_port: Option<Arc<dyn ProductAttachedValuesReadPort>>,
    storefront_stock: Option<Arc<dyn ProductStorefrontStockHydrator>>,
    profile: ProductCatalogReadProfile,
}

impl ProductCatalogReadRuntime {
    pub fn new(
        read_port: Arc<dyn ProductCatalogReadPort>,
        profile: ProductCatalogReadProfile,
    ) -> Self {
        Self {
            read_port,
            search_projection_catalog: None,
            flex_schema_selection: CatalogFlexSchemaRead::NativeShared,
            variant_identity_read_port: None,
            variant_publication_read_port: None,
            variant_inventory_reference_read_port: None,
            variant_inventory_transaction_port: None,
            variant_pricing_reference_port: None,
            structural_reference_port: None,
            catalog_price_revision_port: None,
            schema_read_port: None,
            storefront_attribute_filter_read_port: None,
            storefront_http_read_port: None,
            storefront_tag_read_port: None,
            storefront_category_read_port: None,
            attached_values_read_port: None,
            storefront_stock: None,
            profile,
        }
    }

    pub fn in_process(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        Self::in_process_with_pricing(db, event_bus, None)
    }

    /// Composes the embedded read owner with the Pricing capability selected by the host.
    pub fn in_process_with_pricing(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        pricing_port: Option<Arc<crate::NativeProductPricingPort>>,
    ) -> Self {
        Self::in_process_with_collaborators(db, event_bus, pricing_port, None, None)
    }

    /// Composes the embedded read owner with Pricing, Inventory, and Taxonomy capabilities selected by the host.
    pub fn in_process_with_collaborators(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        pricing_port: Option<Arc<crate::NativeProductPricingPort>>,
        inventory_port: Option<Arc<crate::ports::NativeProductInventoryPort>>,
        taxonomy_port: Option<Arc<crate::ports::NativeProductTaxonomyPort>>,
    ) -> Self {
        Self::compose_in_process(
            db,
            event_bus,
            pricing_port,
            inventory_port,
            taxonomy_port,
            CatalogFlexSchemaRead::NativeShared,
        )
    }

    pub fn in_process_with_flex_schema(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        pricing_port: Option<Arc<crate::NativeProductPricingPort>>,
        inventory_port: Option<Arc<crate::ports::NativeProductInventoryPort>>,
        taxonomy_port: Option<Arc<crate::ports::NativeProductTaxonomyPort>>,
        flex_schema: Option<Arc<dyn flex_ports::FlexAttachedSchemaReadPort>>,
    ) -> Self {
        Self::compose_in_process(
            db,
            event_bus,
            pricing_port,
            inventory_port,
            taxonomy_port,
            CatalogFlexSchemaRead::Selected(flex_schema),
        )
    }

    fn compose_in_process(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        pricing_port: Option<Arc<crate::NativeProductPricingPort>>,
        inventory_port: Option<Arc<crate::ports::NativeProductInventoryPort>>,
        taxonomy_port: Option<Arc<crate::ports::NativeProductTaxonomyPort>>,
        flex_schema: CatalogFlexSchemaRead,
    ) -> Self {
        let search_projection_ready =
            pricing_port.is_some() && inventory_port.is_some() && taxonomy_port.is_some();
        let mut catalog = CatalogService::new(db.clone(), event_bus.clone());
        catalog.pricing_port = pricing_port;
        catalog.inventory_port = inventory_port;
        catalog.taxonomy_port = taxonomy_port.clone();
        if let CatalogFlexSchemaRead::Selected(port) = &flex_schema {
            catalog = catalog.with_selected_flex_schema_read_port(port.clone());
        }
        let catalog = Arc::new(catalog);
        let mut schema_service = ProductCatalogSchemaService::new(db, event_bus);
        if let Some(taxonomy) = taxonomy_port {
            schema_service = schema_service.with_taxonomy_port(taxonomy);
        }
        let schema_service = Arc::new(schema_service);
        let mut runtime = Self::new(catalog.clone(), ProductCatalogReadProfile::EmbeddedNative);
        runtime.flex_schema_selection = flex_schema;
        if search_projection_ready {
            runtime.search_projection_catalog = Some(catalog.clone());
        }
        runtime
            .with_schema_read_port(schema_service.clone())
            .with_storefront_attribute_filter_read_port(schema_service)
            .with_storefront_http_read_port(catalog.clone())
            .with_storefront_tag_read_port(catalog.clone())
            .with_storefront_category_read_port(catalog.clone())
            .with_variant_identity_read_port(catalog.clone())
            .with_variant_publication_read_port(catalog.clone())
            .with_variant_inventory_reference_read_port(
                crate::in_process_product_variant_inventory_reference_read_port(
                    catalog.database().clone(),
                ),
            )
            .with_variant_inventory_transaction_port(
                crate::in_process_product_variant_inventory_transaction_port(),
            )
            .with_variant_pricing_reference_port(
                crate::in_process_product_variant_pricing_reference_port(),
            )
            .with_structural_reference_port(crate::in_process_product_structural_reference_port())
            .with_catalog_price_revision_port(
                crate::in_process_product_catalog_price_revision_port(),
            )
            .with_attached_values_read_port(catalog)
    }

    /// A precomposed Product runtime must not silently ignore a separately
    /// supplied (possibly withdrawn) Flex schema authority.
    pub fn matches_selected_flex_schema(
        &self,
        selected: &Option<Arc<dyn flex_ports::FlexAttachedSchemaReadPort>>,
    ) -> bool {
        match (&self.flex_schema_selection, selected) {
            (CatalogFlexSchemaRead::Selected(Some(bound)), Some(requested)) => {
                Arc::ptr_eq(bound, requested)
            }
            (CatalogFlexSchemaRead::Selected(None), None) => true,
            _ => false,
        }
    }

    pub fn external(read_port: Arc<dyn ProductCatalogReadPort>) -> Self {
        Self::new(read_port, ProductCatalogReadProfile::External)
    }

    /// The identity provider belongs to the same selected Product owner. Absence is an
    /// unsupported capability, never permission for a consumer to query local Product data.
    pub fn with_variant_identity_read_port(
        mut self,
        port: Arc<dyn ProductVariantIdentityReadPort>,
    ) -> Self {
        self.variant_identity_read_port = Some(port);
        self.variant_publication_read_port = None;
        self
    }

    pub fn variant_identity_read_port(&self) -> Option<Arc<dyn ProductVariantIdentityReadPort>> {
        self.variant_identity_read_port.clone()
    }

    /// Editorial publication is independent of raw SKU identity; external
    /// authority must explicitly supply this capability.
    pub fn with_variant_publication_read_port(
        mut self,
        port: Arc<dyn ProductVariantPublicationReadPort>,
    ) -> Self {
        self.variant_publication_read_port = Some(port);
        self
    }

    pub fn variant_publication_read_port(
        &self,
    ) -> Option<Arc<dyn ProductVariantPublicationReadPort>> {
        self.variant_publication_read_port.clone()
    }

    /// Bounded stock policy read from the same selected Product authority.
    pub fn with_variant_inventory_reference_read_port(
        mut self,
        port: Arc<dyn ProductVariantInventoryReferenceReadPort>,
    ) -> Self {
        self.variant_inventory_reference_read_port = Some(port);
        // Replacing the authority's read capability cannot silently retain a
        // previous authority's transaction binding.
        self.variant_inventory_transaction_port = None;
        self
    }

    pub fn variant_inventory_reference_read_port(
        &self,
    ) -> Option<Arc<dyn ProductVariantInventoryReferenceReadPort>> {
        self.variant_inventory_reference_read_port.clone()
    }

    /// Only an explicitly selected transaction-capable native authority provides this.
    pub fn with_variant_inventory_transaction_port(
        mut self,
        port: Arc<crate::NativeProductVariantInventoryTransactionPort>,
    ) -> Self {
        self.variant_inventory_transaction_port = Some(port);
        self
    }

    pub fn variant_inventory_transaction_port(
        &self,
    ) -> Option<Arc<crate::NativeProductVariantInventoryTransactionPort>> {
        self.variant_inventory_transaction_port.clone()
    }

    /// Native structural proof belongs to the same deployment-selected Product.
    /// An external read owner has no implicit shared-transaction capability.
    pub fn with_structural_reference_port(
        mut self,
        port: Arc<crate::NativeProductStructuralReferencePort>,
    ) -> Self {
        self.structural_reference_port = Some(port);
        self
    }

    pub fn structural_reference_port(
        &self,
    ) -> Option<Arc<crate::NativeProductStructuralReferencePort>> {
        self.structural_reference_port.clone()
    }

    pub fn with_variant_pricing_reference_port(
        mut self,
        port: Arc<crate::NativeProductVariantPricingReferencePort>,
    ) -> Self {
        self.variant_pricing_reference_port = Some(port);
        self
    }

    pub fn variant_pricing_reference_port(
        &self,
    ) -> Option<Arc<crate::NativeProductVariantPricingReferencePort>> {
        self.variant_pricing_reference_port.clone()
    }

    pub fn with_catalog_price_revision_port(
        mut self,
        port: Arc<crate::NativeProductCatalogPriceRevisionPort>,
    ) -> Self {
        self.catalog_price_revision_port = Some(port);
        self
    }

    pub fn catalog_price_revision_port(
        &self,
    ) -> Option<Arc<crate::NativeProductCatalogPriceRevisionPort>> {
        self.catalog_price_revision_port.clone()
    }

    pub fn with_schema_read_port(
        mut self,
        schema_read_port: Arc<dyn ProductCatalogSchemaReadPort>,
    ) -> Self {
        self.schema_read_port = Some(schema_read_port);
        self
    }

    pub fn with_storefront_http_read_port(
        mut self,
        storefront_http_read_port: Arc<dyn ProductStorefrontHttpReadPort>,
    ) -> Self {
        self.storefront_http_read_port = Some(storefront_http_read_port);
        self
    }

    pub fn with_storefront_category_read_port(
        mut self,
        provider: Arc<dyn rustok_product_ports::ProductStorefrontCategoryReadPort>,
    ) -> Self {
        self.storefront_category_read_port = Some(provider);
        self
    }

    pub fn storefront_category_read_port(
        &self,
    ) -> Option<Arc<dyn rustok_product_ports::ProductStorefrontCategoryReadPort>> {
        self.storefront_category_read_port.clone()
    }

    pub fn with_storefront_tag_read_port(
        mut self,
        storefront_tag_read_port: Arc<dyn ProductStorefrontTagReadPort>,
    ) -> Self {
        self.storefront_tag_read_port = Some(storefront_tag_read_port);
        self
    }

    pub fn read_port(&self) -> Arc<dyn ProductCatalogReadPort> {
        self.read_port.clone()
    }

    pub fn with_storefront_stock_hydrator(
        mut self,
        stock: Arc<dyn ProductStorefrontStockHydrator>,
    ) -> Self {
        self.storefront_stock = Some(stock);
        self
    }

    /// The displayed buyer detail requires verified stock, while other consumers
    /// can still read the selected Product authority without depending on Inventory.
    pub async fn read_storefront_detail(
        &self,
        mut context: PortContext,
        request: crate::StorefrontProductProjectionRequest,
    ) -> Result<Option<crate::dto::ProductResponse>, PortError> {
        if self.profile == ProductCatalogReadProfile::EmbeddedNative {
            return self
                .read_port
                .read_storefront_product_projection(context, request)
                .await;
        }
        context.require_policy(rustok_api::PortCallPolicy::read())?;
        let missing_stock = || {
            PortError::unavailable(
                "product.storefront_stock_unavailable",
                "Product storefront stock is temporarily unavailable",
            )
        };
        let tenant_id = context
            .tenant_id
            .parse::<uuid::Uuid>()
            .ok()
            .filter(|id| !id.is_nil())
            .ok_or_else(missing_stock)?;
        if request.public_channel_slug != context.channel {
            return Err(PortError::validation(
                "product.storefront_detail_channel_invalid",
                "Product storefront channel does not match the admitted request",
            ));
        }
        let expected = match &request.subject {
            crate::StorefrontProductProjectionSubject::ProductId { product_id } => {
                Some(*product_id)
            }
            crate::StorefrontProductProjectionSubject::Handle { .. } => None,
        };
        let budget =
            std::time::Duration::from_millis(context.deadline_ms.unwrap_or_default().min(30_000));
        let started = std::time::Instant::now();
        tokio::time::timeout(budget, async {
            context.deadline_ms = Some(budget.as_millis() as u64);
            let projection_started = tracing::enabled!(
                target: "rustok_product::storefront_detail_profile", tracing::Level::DEBUG
            )
            .then(std::time::Instant::now);
            let projected = self
                .read_port
                .read_storefront_product_projection(context.clone(), request)
                .await?;
            if let Some(projection_started) = projection_started {
                tracing::debug!(target: "rustok_product::storefront_detail_profile",
                    phase = "product_projection",
                    elapsed_us = projection_started.elapsed().as_micros() as u64,
                    "Storefront detail phase");
            }
            let Some(mut product) = projected else {
                return Ok(None);
            };
            if product.id.is_nil()
                || expected.is_some_and(|expected| expected != product.id)
                || product.tenant_id != tenant_id
                || product.status != crate::dto::ProductStatus::Active
                || product.published_at.is_none()
                || product
                    .variants
                    .iter()
                    .any(|sku| sku.product_id != product.id)
            {
                return Err(missing_stock());
            }
            if !product.variants.is_empty() {
                let stock = self.storefront_stock.as_ref().ok_or_else(missing_stock)?;
                context.deadline_ms =
                    Some(budget.saturating_sub(started.elapsed()).as_millis() as u64);
                context.require_policy(rustok_api::PortCallPolicy::read())?;
                stock
                    .hydrate_storefront_stock(context, &mut product)
                    .await?;
            }
            Ok(Some(product))
        })
        .await
        .map_err(|_| {
            PortError::timeout(
                "product.storefront_detail_deadline",
                "Product storefront detail deadline elapsed",
            )
        })?
    }

    pub fn storefront_detail_read_port(&self) -> Arc<dyn ProductStorefrontDetailReadPort> {
        Arc::new(self.clone())
    }

    /// Search must read the same owner service and collaborators selected for Product.
    /// External or partially configured runtimes intentionally expose no local source.
    pub(crate) fn search_projection_catalog_service(&self) -> Option<Arc<CatalogService>> {
        self.search_projection_catalog.clone()
    }

    /// The named Search host consumes only the selected native read capability,
    /// never the concrete Product service. External profiles remain unbound.
    pub fn named_search_projection_port(
        &self,
    ) -> Option<Arc<crate::NativeProductNamedSearchReadPort>> {
        self.search_projection_catalog
            .as_ref()
            .map(|catalog| catalog.clone() as Arc<crate::NativeProductNamedSearchReadPort>)
    }

    pub fn with_storefront_attribute_filter_read_port(
        mut self,
        port: Arc<dyn ProductStorefrontAttributeFilterReadPort>,
    ) -> Self {
        self.storefront_attribute_filter_read_port = Some(port);
        self
    }

    pub fn storefront_attribute_filter_read_port(
        &self,
    ) -> Option<Arc<dyn ProductStorefrontAttributeFilterReadPort>> {
        self.storefront_attribute_filter_read_port.clone()
    }

    pub fn schema_read_port(&self) -> Option<Arc<dyn ProductCatalogSchemaReadPort>> {
        self.schema_read_port.clone()
    }

    pub fn storefront_http_read_port(&self) -> Option<Arc<dyn ProductStorefrontHttpReadPort>> {
        self.storefront_http_read_port.clone()
    }

    pub fn storefront_tag_read_port(&self) -> Option<Arc<dyn ProductStorefrontTagReadPort>> {
        self.storefront_tag_read_port.clone()
    }

    pub fn attached_values_read_port(&self) -> Option<Arc<dyn ProductAttachedValuesReadPort>> {
        self.attached_values_read_port.clone()
    }

    pub fn with_attached_values_read_port(
        mut self,
        port: Arc<dyn ProductAttachedValuesReadPort>,
    ) -> Self {
        self.attached_values_read_port = Some(port);
        self
    }

    pub const fn profile(&self) -> ProductCatalogReadProfile {
        self.profile
    }
}

impl From<ProductCatalogReadRuntime>
    for rustok_product_ports::ProductPricingReadBindings<
        sea_orm::DatabaseTransaction,
        sea_orm::DbErr,
        rustok_core::error::Error,
    >
{
    fn from(runtime: ProductCatalogReadRuntime) -> Self {
        let bindings = Self::new(runtime.read_port(), runtime.profile()).with_native_participants(
            runtime.variant_pricing_reference_port(),
            runtime.catalog_price_revision_port(),
        );
        match runtime.variant_identity_read_port() {
            Some(identities) => bindings.with_variant_identity_read_port(identities),
            None => bindings,
        }
    }
}

/// Host-selected execution profile for the Product catalog command boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProductCatalogCommandProfile {
    EmbeddedNative,
    External,
}

impl ProductCatalogCommandProfile {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::EmbeddedNative => "embedded_native",
            Self::External => "external",
        }
    }
}

/// Canonical host-composed Product catalog lifecycle command capability.
///
/// Product schema writes are an explicit optional secondary capability. External command profiles
/// therefore fail closed until a host deliberately composes a schema-write provider.
#[derive(Clone)]
pub struct ProductCatalogCommandRuntime {
    command_port: Arc<dyn ProductCatalogCommandPort>,
    attached_values_write_port: Option<Arc<dyn ProductAttachedValuesWritePort>>,
    schema_write_port: Option<Arc<dyn ProductCatalogSchemaWritePort>>,
    embedded_schema_write_service: Option<ProductCatalogSchemaService>,
    media_reference_port: Option<Arc<dyn ProductMediaReferencePort>>,
    embedded_catalog: Option<CatalogService>,
    media_maintenance_port: Option<Arc<dyn ProductMediaMaintenancePort>>,
    profile: ProductCatalogCommandProfile,
}

impl ProductCatalogCommandRuntime {
    pub fn new(
        command_port: Arc<dyn ProductCatalogCommandPort>,
        profile: ProductCatalogCommandProfile,
    ) -> Self {
        Self {
            command_port,
            attached_values_write_port: None,
            schema_write_port: None,
            embedded_schema_write_service: None,
            media_reference_port: None,
            embedded_catalog: None,
            media_maintenance_port: None,
            profile,
        }
    }

    pub fn in_process(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        Self::in_process_with_pricing(db, event_bus, None)
    }

    /// Composes the embedded command owner with same-transaction Pricing operations.
    pub fn in_process_with_pricing(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        pricing_port: Option<Arc<crate::NativeProductPricingPort>>,
    ) -> Self {
        Self::in_process_with_collaborators(db, event_bus, pricing_port, None, None)
    }

    /// Composes the embedded command owner with Pricing, Inventory, and Taxonomy capabilities selected by the host.
    pub fn in_process_with_collaborators(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        pricing_port: Option<Arc<crate::NativeProductPricingPort>>,
        inventory_port: Option<Arc<crate::ports::NativeProductInventoryPort>>,
        taxonomy_port: Option<Arc<crate::ports::NativeProductTaxonomyPort>>,
    ) -> Self {
        let mut catalog = CatalogService::new(db.clone(), event_bus.clone());
        catalog.pricing_port = pricing_port;
        catalog.inventory_port = inventory_port;
        catalog.taxonomy_port = taxonomy_port.clone();
        let mut schema_service = ProductCatalogSchemaService::new(db, event_bus);
        if let Some(taxonomy) = taxonomy_port {
            schema_service = schema_service.with_taxonomy_port(taxonomy);
        }
        let mut runtime = Self::new(
            Arc::new(catalog.clone()),
            ProductCatalogCommandProfile::EmbeddedNative,
        );
        runtime.schema_write_port = Some(Arc::new(schema_service.clone()));
        runtime.embedded_schema_write_service = Some(schema_service);
        runtime.media_maintenance_port = Some(Arc::new(catalog.clone()));
        runtime.embedded_catalog = Some(catalog);
        runtime
    }

    /// Configures or clears the native Brand owner inside Product's receipt boundary.
    pub fn with_brand_reference_port(
        mut self,
        port: Option<Arc<crate::NativeBrandReferenceReadPort>>,
    ) -> Result<Self, PortError> {
        let catalog = self
            .embedded_catalog
            .take()
            .ok_or_else(|| {
                PortError::validation(
                    "product.brand_owner_configuration_invalid",
                    "Brand reference admission must be configured inside the Product owner",
                )
            })?
            .with_brand_reference_port(port);
        self.command_port = Arc::new(catalog.clone());
        self.media_maintenance_port = Some(Arc::new(catalog.clone()));
        self.embedded_catalog = Some(catalog);
        Ok(self)
    }

    pub fn brand_reference_port(&self) -> Option<Arc<crate::NativeBrandReferenceReadPort>> {
        self.embedded_catalog
            .as_ref()
            .and_then(|catalog| catalog.brand_reference_port.clone())
    }

    pub fn with_inventory_port(
        mut self,
        port: Arc<crate::ports::NativeProductInventoryPort>,
    ) -> Result<Self, PortError> {
        let catalog = self
            .embedded_catalog
            .take()
            .ok_or_else(|| {
                PortError::validation(
                    "product.inventory_owner_configuration_invalid",
                    "Inventory capability must be configured inside the Product owner",
                )
            })?
            .with_inventory_port(port);
        self.command_port = Arc::new(catalog.clone());
        self.media_maintenance_port = Some(Arc::new(catalog.clone()));
        self.embedded_catalog = Some(catalog);
        Ok(self)
    }

    pub fn with_taxonomy_port(
        mut self,
        port: Arc<crate::ports::NativeProductTaxonomyPort>,
    ) -> Result<Self, PortError> {
        let catalog = self
            .embedded_catalog
            .take()
            .ok_or_else(|| {
                PortError::validation(
                    "product.taxonomy_owner_configuration_invalid",
                    "Taxonomy capability must be configured inside the Product owner",
                )
            })?
            .with_taxonomy_port(port.clone());
        self.command_port = Arc::new(catalog.clone());
        self.media_maintenance_port = Some(Arc::new(catalog.clone()));
        self.embedded_catalog = Some(catalog);
        if let Some(schema_service) = self.embedded_schema_write_service.take() {
            let schema_service = schema_service.with_taxonomy_port(port);
            self.schema_write_port = Some(Arc::new(schema_service.clone()));
            self.embedded_schema_write_service = Some(schema_service);
        }
        Ok(self)
    }

    pub fn external(command_port: Arc<dyn ProductCatalogCommandPort>) -> Self {
        Self::new(command_port, ProductCatalogCommandProfile::External)
    }

    pub fn with_schema_write_port(
        mut self,
        schema_write_port: Arc<dyn ProductCatalogSchemaWritePort>,
    ) -> Self {
        self.schema_write_port = Some(schema_write_port);
        self.embedded_schema_write_service = None;
        self
    }

    pub fn command_port(&self) -> Arc<dyn ProductCatalogCommandPort> {
        self.command_port.clone()
    }

    pub fn schema_write_port(&self) -> Option<Arc<dyn ProductCatalogSchemaWritePort>> {
        self.schema_write_port.clone()
    }

    /// The selected co-located Taxonomy participant, without a default/no-op
    /// substitution. Category image admission uses the same owner as the
    /// native Product command runtime.
    pub(crate) fn selected_native_taxonomy_port(
        &self,
    ) -> Option<crate::ports::SharedProductTaxonomyPort> {
        self.embedded_catalog.as_ref()?.taxonomy_port.clone()
    }

    /// Present only when the host selects this runtime's actual embedded Product owner.
    pub fn register_brand_lifecycle_authority(&self, extensions: &mut ModuleRuntimeExtensions) {
        let authority = if self.profile == ProductCatalogCommandProfile::EmbeddedNative {
            self.embedded_catalog
                .as_ref()
                .cloned()
                .map(crate::services::catalog::ProductBrandLifecycleAuthority::new)
        } else {
            None
        };
        extensions.insert(authority);
    }

    /// Registers Translation targets only for the embedded owner services this runtime
    /// actually holds. External command/schema owners must register their own targets.
    pub fn register_translation_target_providers(
        &self,
        read_runtime: &ProductCatalogReadRuntime,
        extensions: &mut ModuleRuntimeExtensions,
    ) -> Result<(), TranslationTargetRegistryError> {
        // Translation reads and writes must use the same selected Product owner. In particular,
        // do not let an embedded command runtime become a hidden read fallback for an external owner.
        if self.profile != ProductCatalogCommandProfile::EmbeddedNative
            || read_runtime.profile() != ProductCatalogReadProfile::EmbeddedNative
        {
            return Ok(());
        }

        if let Some(catalog) = self.embedded_catalog.as_ref() {
            let catalog = Arc::new(catalog.clone());
            register_translation_target_provider(
                extensions,
                crate::ProductTranslationTargetProvider::new(catalog.clone()),
            )?;
            register_translation_target_provider(
                extensions,
                crate::ProductVariantTranslationTargetProvider::new(catalog.clone()),
            )?;
            register_translation_target_provider(
                extensions,
                crate::ProductImageTranslationTargetProvider::new(catalog),
            )?;
        }

        if let Some(schema_service) = self.embedded_schema_write_service.as_ref() {
            let schema_service = Arc::new(schema_service.clone());
            register_translation_target_provider(
                extensions,
                ProductCatalogSchemaService::attribute_translation_target_provider(
                    schema_service.clone(),
                ),
            )?;
            register_translation_target_provider(
                extensions,
                ProductCatalogSchemaService::attribute_schema_translation_target_provider(
                    schema_service.clone(),
                ),
            )?;
            register_translation_target_provider(
                extensions,
                ProductCatalogSchemaService::category_form_translation_target_provider(
                    schema_service.clone(),
                ),
            )?;
            register_translation_target_provider(
                extensions,
                ProductCatalogSchemaService::category_seo_translation_target_provider(
                    schema_service.clone(),
                ),
            )?;
            register_translation_target_provider(
                extensions,
                ProductCatalogSchemaService::attribute_value_translation_target_provider(
                    schema_service.clone(),
                ),
            )?;
            register_translation_target_provider(
                extensions,
                ProductCatalogSchemaService::variant_attribute_value_translation_target_provider(
                    schema_service,
                ),
            )?;
        }

        Ok(())
    }

    /// The consumer boundary is installed inside the embedded owner, never in a
    /// decorator in front of receipt replay. An external owner enforces its own policy.
    pub fn with_media_reference_port(
        mut self,
        port: Arc<dyn ProductMediaReferencePort>,
    ) -> Result<Self, PortError> {
        let catalog = self.embedded_catalog.take().ok_or_else(|| {
            PortError::validation(
                "product.media_owner_configuration_invalid",
                "Media retention must be configured inside the Product owner",
            )
        })?;
        let catalog = catalog.with_media_reference_port(port.clone());
        self.command_port = Arc::new(catalog.clone());
        self.media_maintenance_port = Some(Arc::new(catalog.clone()));
        self.media_reference_port = catalog.media_reference_port.clone();
        self.embedded_catalog = Some(catalog);
        Ok(self)
    }

    /// Installs policy inside the receipt-owning CatalogService, never around its port.
    /// A remote Product owner must compose its own Shipping Profile authority.
    pub fn with_shipping_profile_port(
        mut self,
        port: Arc<dyn crate::ProductShippingProfilePort>,
    ) -> Result<Self, PortError> {
        let catalog = self
            .embedded_catalog
            .take()
            .ok_or_else(|| {
                PortError::validation(
                    "product.shipping_owner_configuration_invalid",
                    "Shipping Profile admission must be configured inside the Product owner",
                )
            })?
            .with_shipping_profile_port(port);
        self.command_port = Arc::new(catalog.clone());
        self.media_maintenance_port = Some(Arc::new(catalog.clone()));
        self.embedded_catalog = Some(catalog);
        Ok(self)
    }
    pub fn shipping_profile_port(&self) -> Option<Arc<dyn crate::ProductShippingProfilePort>> {
        self.embedded_catalog
            .as_ref()
            .and_then(|catalog| catalog.shipping_profile_port.clone())
    }

    pub fn media_maintenance_port(&self) -> Option<Arc<dyn ProductMediaMaintenancePort>> {
        self.media_maintenance_port.clone()
    }

    pub fn media_reference_port(&self) -> Option<Arc<dyn ProductMediaReferencePort>> {
        self.media_reference_port.clone()
    }

    pub fn with_attached_values_write_port(
        mut self,
        port: Arc<dyn ProductAttachedValuesWritePort>,
    ) -> Self {
        self.attached_values_write_port = Some(port);
        self
    }

    pub fn attached_values_write_port(
        &self,
        admission: Option<Arc<dyn crate::services::catalog::ProductAttachedValuesWriteAdmission>>,
    ) -> Option<Arc<dyn ProductAttachedValuesWritePort>> {
        match self.profile {
            ProductCatalogCommandProfile::External => self.attached_values_write_port.clone(),
            ProductCatalogCommandProfile::EmbeddedNative => {
                let catalog = self.embedded_catalog.as_ref()?.clone();
                Some(Arc::new(
                    catalog.with_attached_values_write_admission(admission?),
                ))
            }
        }
    }

    /// Trusted background delivery on the exact owner snapshot used for commands.
    /// Never combine a host-default database with a separately published Media port.
    /// External Product owners deliver their own obligations; there is no local fallback.
    pub async fn process_media_releases(
        &self,
        batch_limit: u64,
    ) -> Result<crate::ProductMediaReleaseReport, PortError> {
        let catalog = self
            .embedded_catalog
            .as_ref()
            .filter(|_| self.profile == ProductCatalogCommandProfile::EmbeddedNative)
            .ok_or_else(|| {
                PortError::unavailable(
                    "product.media_delivery_owner_unavailable",
                    "Product Media release delivery requires the embedded owner",
                )
            })?;
        catalog
            .process_media_releases(batch_limit)
            .await
            .map_err(crate::media_reference::maintenance_error)
    }

    pub const fn media_reference_policy(&self) -> ProductMediaReferencePolicy {
        if matches!(self.profile, ProductCatalogCommandProfile::External) {
            ProductMediaReferencePolicy::ExternalOwner
        } else if self.media_reference_port.is_some() {
            ProductMediaReferencePolicy::DurableRetention
        } else {
            ProductMediaReferencePolicy::Unavailable
        }
    }

    pub const fn profile(&self) -> ProductCatalogCommandProfile {
        self.profile
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::{NativeProductTaxonomyPort, NoopProductTaxonomyPort};
    use rustok_test_utils::mock_transactional_event_bus;
    use sea_orm::Database;

    #[tokio::test]
    async fn named_search_is_not_inferred_from_a_plain_or_external_catalog_reader() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let local = ProductCatalogReadRuntime::in_process(db, mock_transactional_event_bus());
        assert!(local.named_search_projection_port().is_none());
        let external = ProductCatalogReadRuntime::external(local.read_port());
        assert!(external.named_search_projection_port().is_none());
    }

    #[tokio::test]
    async fn publication_is_explicit_and_does_not_follow_a_replaced_identity_authority() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let local = ProductCatalogReadRuntime::in_process(db, mock_transactional_event_bus());
        assert!(local.variant_publication_read_port().is_some());
        let identities = local.variant_identity_read_port().unwrap();
        let external = ProductCatalogReadRuntime::external(local.read_port())
            .with_variant_identity_read_port(identities.clone());
        assert!(external.variant_publication_read_port().is_none());
        let replaced = local.clone().with_variant_identity_read_port(identities);
        assert!(replaced.variant_publication_read_port().is_none());
    }

    #[tokio::test]
    async fn embedded_runtime_registers_all_product_translation_targets() {
        let database = Database::connect("sqlite::memory:")
            .await
            .expect("database should connect");
        let event_bus = mock_transactional_event_bus();
        let read_runtime =
            ProductCatalogReadRuntime::in_process(database.clone(), event_bus.clone());
        let runtime = ProductCatalogCommandRuntime::in_process(database, event_bus);
        let mut extensions = ModuleRuntimeExtensions::default();

        runtime
            .register_translation_target_providers(&read_runtime, &mut extensions)
            .expect("embedded Product translation targets should register");

        let registry = rustok_translation_targets::translation_target_registry(&extensions)
            .expect("Product Translation target registry should be created");
        let descriptors = registry.descriptors();
        let actual = descriptors
            .iter()
            .map(|descriptor| descriptor.resource_kind.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            actual,
            std::collections::BTreeSet::from([
                "attribute",
                "attribute_schema",
                "attribute_value",
                "category_form",
                "category_seo",
                "image",
                "product",
                "variant",
                "variant_attribute_value",
            ])
        );
    }

    #[tokio::test]
    async fn taxonomy_builder_recomposes_the_embedded_schema_writer() {
        let database = Database::connect("sqlite::memory:")
            .await
            .expect("database should connect");
        let taxonomy: Arc<NativeProductTaxonomyPort> = Arc::new(NoopProductTaxonomyPort);

        let runtime =
            ProductCatalogCommandRuntime::in_process(database, mock_transactional_event_bus())
                .with_taxonomy_port(taxonomy.clone())
                .expect("embedded Taxonomy capability should compose");

        let schema_service = runtime
            .embedded_schema_write_service
            .as_ref()
            .expect("embedded schema service should remain available");
        assert!(Arc::ptr_eq(&taxonomy, &schema_service.taxonomy()));
        assert!(runtime.schema_write_port().is_some());
    }
}

#[async_trait::async_trait]
impl ProductStorefrontDetailReadPort for ProductCatalogReadRuntime {
    async fn read_storefront_detail(
        &self,
        context: PortContext,
        request: crate::StorefrontProductProjectionRequest,
    ) -> Result<Option<crate::dto::ProductResponse>, PortError> {
        ProductCatalogReadRuntime::read_storefront_detail(self, context, request).await
    }
}
