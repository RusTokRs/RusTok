use sea_orm::DatabaseConnection;
use std::sync::Arc;

use rustok_api::{PortContext, PortError, PortErrorKind};
use rustok_commerce_foundation::error::{CommerceError, CommerceResult};
use rustok_core::events::TransactionalEventBus;

mod base_price_refresh;
mod base_price_sweep;
pub mod commands;
pub mod projections;
pub mod queries;
pub mod resolution;
pub mod scope;
mod storefront_card_prices;
pub mod types;

pub use base_price_refresh::{
    BasePriceRefreshConfiguration, DeletedBasePriceProof, PendingBasePriceRefresh,
    PendingBasePriceRefreshPage,
};
pub use base_price_sweep::BasePriceSweepLease;
pub(crate) use resolution::ResolutionError;
pub use storefront_card_prices::{
    StorefrontVariantBasePriceItem, StorefrontVariantBasePriceSnapshot,
    VersionedStorefrontVariantBasePriceItem,
};
pub use types::*;

pub struct PricingService {
    pub(crate) db: DatabaseConnection,
    pub(crate) event_bus: TransactionalEventBus,
    pub(crate) channel_reference_read: Option<
        Arc<
            dyn rustok_channel_ports::ChannelReferenceReadPort<
                    sea_orm::DatabaseConnection,
                    sea_orm::DatabaseTransaction,
                    sea_orm::DbErr,
                >,
        >,
    >,
    pub(crate) channel_write_reference: Option<
        Arc<
            dyn rustok_channel_ports::ChannelWriteReferencePort<
                    sea_orm::DatabaseTransaction,
                    sea_orm::DbErr,
                >,
        >,
    >,
    pub(crate) channel_selection: Option<Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort>>,
    pub(crate) region_read: Option<crate::PricingRegionReadPort>,
    pub(crate) product_catalog_read_runtime: crate::PricingProductReadBindings,
}

impl PricingService {
    /// Compose Pricing directly with the selected Product authority, without a local fallback.
    pub fn new_with_product_catalog_read_runtime(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        product_catalog_read_runtime: impl Into<crate::PricingProductReadBindings>,
    ) -> Self {
        Self {
            channel_reference_read: None,
            channel_write_reference: None,
            channel_selection: None,
            region_read: None,
            db,
            event_bus,
            product_catalog_read_runtime: product_catalog_read_runtime.into(),
        }
    }

    /// Install the host-selected Channel authority. Missing bindings refuse scoped
    /// operations; unscoped prices never require a Channel lookup.
    pub fn with_channel_runtime(mut self, runtime: Option<crate::PricingChannelRuntime>) -> Self {
        let runtime = runtime.unwrap_or_default();
        self.channel_reference_read = runtime.reference_read();
        self.channel_write_reference = runtime.write_reference();
        self.channel_selection = runtime.active_selection();
        self
    }

    pub fn with_product_catalog_read_runtime(
        mut self,
        runtime: impl Into<crate::PricingProductReadBindings>,
    ) -> Self {
        self.product_catalog_read_runtime = runtime.into();
        self
    }

    /// Select the co-located reader for existing Channel references.
    pub fn with_channel_reference_read(
        mut self,
        owner: Arc<
            dyn rustok_channel_ports::ChannelReferenceReadPort<
                    sea_orm::DatabaseConnection,
                    sea_orm::DatabaseTransaction,
                    sea_orm::DbErr,
                >,
        >,
    ) -> Self {
        self.channel_reference_read = Some(owner);
        self
    }

    /// Select a co-located Channel participant for this service's writes.
    pub fn with_channel_write_reference(
        mut self,
        owner: Arc<
            dyn rustok_channel_ports::ChannelWriteReferencePort<
                    sea_orm::DatabaseTransaction,
                    sea_orm::DbErr,
                >,
        >,
    ) -> Self {
        self.channel_write_reference = Some(owner);
        self
    }

    /// Mounted callers select the Channel owner explicitly. Missing capability
    /// refuses scoped reads instead of falling back to an embedded database.
    pub fn with_channel_selection(
        mut self,
        channel_selection: Option<Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort>>,
    ) -> Self {
        self.channel_selection = channel_selection;
        self
    }

    /// Legacy preview helpers still require the co-located Product profile.
    /// Direct price writes additionally require both explicitly selected native participants.
    pub(crate) fn require_embedded_variant_state(&self) -> Result<(), PortError> {
        if self.product_catalog_read_runtime.profile()
            != rustok_product_ports::ProductCatalogReadProfile::EmbeddedNative
        {
            return Err(PortError::new(
                PortErrorKind::Unavailable,
                "pricing.product_write_capability_unavailable",
                "SKU price authoring is unavailable for the selected external Product owner",
                false,
            ));
        }
        Ok(())
    }

    pub(crate) fn require_product_write_capabilities(&self) -> Result<(), PortError> {
        self.require_embedded_variant_state()?;
        if self
            .product_catalog_read_runtime
            .variant_pricing_reference_port()
            .is_none()
            || self
                .product_catalog_read_runtime
                .catalog_price_revision_port()
                .is_none()
        {
            return Err(PortError::new(
                PortErrorKind::Unavailable,
                "pricing.product_write_capability_unavailable",
                "SKU price authoring requires selected Product reference and revision capabilities",
                false,
            ));
        }
        Ok(())
    }

    pub(crate) fn require_product_write_service_capabilities(&self) -> CommerceResult<()> {
        self.require_embedded_variant_service_state()?;
        self.require_product_write_capabilities().map_err(|_| {
            CommerceError::Core(rustok_core::error::Error::External(
                "Selected Product SKU price authoring capability is unavailable".to_owned(),
            ))
        })
    }

    pub(crate) fn require_embedded_variant_service_state(&self) -> CommerceResult<()> {
        self.require_embedded_variant_state().map_err(|_| {
            CommerceError::Validation(
                "SKU price authoring requires the embedded Product write protocol; no local fallback is allowed"
                    .to_owned(),
            )
        })
    }

    pub(crate) fn variant_identity_read_port(
        &self,
    ) -> Result<Arc<dyn rustok_product_ports::ProductVariantIdentityReadPort>, PortError> {
        self.product_catalog_read_runtime
            .variant_identity_read_port()
            .ok_or_else(|| {
                PortError::new(
                    PortErrorKind::Unavailable,
                    "pricing.product_identity_capability_unavailable",
                    "The selected Product owner has not supplied SKU identity verification",
                    false,
                )
            })
    }

    pub(crate) async fn read_product_variant_identities(
        &self,
        context: &PortContext,
        request: &rustok_product_ports::ProductVariantIdentitiesRequest,
    ) -> Result<Vec<rustok_product_ports::ProductVariantIdentitySnapshot>, PortError> {
        let identities = self
            .variant_identity_read_port()?
            .read_variant_identities(context.clone(), request.clone())
            .await
            .map_err(projections::pricing_identity_port_error)?;

        rustok_product_ports::validate_variant_identities_response(context, request, &identities)
            .map_err(|error| {
            PortError::new(
                error.kind,
                "pricing.variant_identity_invalid",
                "The selected Product owner returned inconsistent SKU ownership",
                error.retryable,
            )
        })?;

        Ok(identities)
    }

    /// A mounted host or an explicit native composition selects the Region reader.
    pub fn with_region_read_port(mut self, region: Option<crate::PricingRegionReadPort>) -> Self {
        self.region_read = region;
        self
    }

    pub(crate) fn region_read_port(
        &self,
    ) -> Result<&dyn rustok_region_ports::RegionReadPort, PortError> {
        self.region_read
            .as_deref()
            .ok_or_else(crate::ports::read::region_provider_unavailable)
    }

    pub fn db(&self) -> &DatabaseConnection {
        &self.db
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal::Decimal;

    #[test]
    fn validate_discount_percent_bounds() {
        assert!(validate_discount_percent(Decimal::new(10, 0)).is_ok());
        assert!(validate_discount_percent(Decimal::new(100, 0)).is_ok());
        assert!(validate_discount_percent(Decimal::ZERO).is_err());
        assert!(validate_discount_percent(Decimal::new(-5, 0)).is_err());
        assert!(validate_discount_percent(Decimal::new(101, 0)).is_err());
    }

    #[test]
    fn validate_price_tier_quantities_bounds() {
        assert!(validate_price_tier_quantities(Some(1), Some(10)).is_ok());
        assert!(validate_price_tier_quantities(Some(5), Some(5)).is_ok());
        assert!(validate_price_tier_quantities(None, None).is_ok());
        assert!(validate_price_tier_quantities(Some(0), Some(10)).is_err());
        assert!(validate_price_tier_quantities(Some(10), Some(5)).is_err());
        assert!(validate_price_tier_quantities(Some(1), Some(-1)).is_err());
    }

    #[test]
    fn calculate_discount_percent_precision() {
        let amount = Decimal::new(80, 0);
        let compare_at = Some(Decimal::new(100, 0));
        assert_eq!(
            calculate_discount_percent(amount, compare_at),
            Some(Decimal::new(2000, 2))
        );

        let amount_equal = Decimal::new(100, 0);
        assert_eq!(calculate_discount_percent(amount_equal, compare_at), None);

        let amount_greater = Decimal::new(120, 0);
        assert_eq!(calculate_discount_percent(amount_greater, compare_at), None);
    }

    #[test]
    fn normalize_resolution_currency_accepts_valid_and_rejects_invalid() {
        assert_eq!(normalize_resolution_currency("usd").unwrap(), "USD");
        assert_eq!(normalize_resolution_currency("EUR").unwrap(), "EUR");
        assert!(normalize_resolution_currency("US").is_err());
        assert!(normalize_resolution_currency("USDT").is_err());
        assert!(normalize_resolution_currency("123").is_err());
    }

    #[test]
    fn normalize_resolution_quantity_bounds() {
        assert_eq!(normalize_resolution_quantity(Some(5)).unwrap(), 5);
        assert_eq!(normalize_resolution_quantity(None).unwrap(), 1);
        assert!(normalize_resolution_quantity(Some(0)).is_err());
        assert!(normalize_resolution_quantity(Some(-1)).is_err());
    }

    #[test]
    fn is_sale_price_behavior() {
        assert!(is_sale_price(
            Decimal::new(80, 0),
            Some(Decimal::new(100, 0))
        ));
        assert!(!is_sale_price(
            Decimal::new(100, 0),
            Some(Decimal::new(100, 0))
        ));
        assert!(!is_sale_price(
            Decimal::new(120, 0),
            Some(Decimal::new(100, 0))
        ));
        assert!(!is_sale_price(Decimal::new(80, 0), None));
    }
}
