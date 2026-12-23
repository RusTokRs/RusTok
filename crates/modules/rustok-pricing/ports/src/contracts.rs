use async_trait::async_trait;
use rustok_api::{PortContext, PortError};

use crate::dto::*;

/// Transport-neutral owner boundary for pricing read projections.
#[async_trait]
pub trait PricingReadPort: Send + Sync {
    async fn resolve_product_price(
        &self,
        context: PortContext,
        request: ResolveProductPriceRequest,
    ) -> Result<ResolvedProductPriceSnapshot, PortError>;

    /// Quote a bounded SKU set in one shared context/snapshot. Missing prices are explicit
    /// items; a missing identity or unsafe resolution rejects the batch, never substitutes.
    async fn resolve_product_prices(
        &self,
        context: PortContext,
        request: ResolveProductPricesRequest,
    ) -> Result<ResolvedProductPricesSnapshot, PortError>;

    async fn list_storefront_product_pricing(
        &self,
        context: PortContext,
        request: StorefrontProductPricingListRequest,
    ) -> Result<crate::StorefrontPricingProductList, PortError>;

    async fn read_price_list_projection(
        &self,
        context: PortContext,
        request: PriceListProjectionRequest,
    ) -> Result<PriceListProjectionSnapshot, PortError>;

    async fn list_active_price_list_projections(
        &self,
        context: PortContext,
        request: ActivePriceListProjectionRequest,
    ) -> Result<Vec<ActivePriceListProjectionSnapshot>, PortError>;

    /// Bounded administrative Product inspection page. Product owns visibility
    /// and identity; Pricing projects its selected Product reader.
    async fn list_admin_product_pricing(
        &self,
        context: PortContext,
        request: AdminProductPricingListRequest,
    ) -> Result<crate::AdminPricingProductList, PortError>;

    async fn read_admin_product_pricing_projection(
        &self,
        context: PortContext,
        request: AdminProductPricingProjectionRequest,
    ) -> Result<crate::AdminPricingProductDetail, PortError>;

    async fn read_storefront_product_pricing_projection(
        &self,
        context: PortContext,
        request: StorefrontProductPricingProjectionRequest,
    ) -> Result<Option<crate::StorefrontPricingProductDetail>, PortError>;

    async fn preview_variant_discount(
        &self,
        context: PortContext,
        request: PreviewVariantDiscountRequest,
    ) -> Result<crate::PriceAdjustmentPreview, PortError>;
}

#[async_trait]
pub trait PricingWritePort: Send + Sync {
    async fn upsert_variant_price(
        &self,
        context: PortContext,
        request: UpsertVariantPriceRequest,
    ) -> Result<crate::AdminPricingPrice, PortError>;

    async fn set_price_list_scope(
        &self,
        context: PortContext,
        request: SetPriceListScopeRequest,
    ) -> Result<crate::ActivePriceListOption, PortError>;

    async fn apply_variant_discount(
        &self,
        context: PortContext,
        request: ApplyVariantDiscountRequest,
    ) -> Result<crate::PriceAdjustmentPreview, PortError>;

    async fn set_price_list_percentage_rule(
        &self,
        context: PortContext,
        request: SetPriceListPercentageRuleRequest,
    ) -> Result<crate::ActivePriceListOption, PortError>;
}
