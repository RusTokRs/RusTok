//! Explicit Cart owner capabilities selected at host composition.
use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use rustok_fulfillment_ports::{
    ListShippingOptionProjectionsRequest, ReadShippingOptionProjectionRequest,
    ShippingOptionReadPort, ShippingOptionResponse,
};
use rustok_tax_ports::{TaxCalculationInput, TaxCalculationPort, TaxCalculationResult};
use sea_orm::DatabaseConnection;

use crate::services::CartMarketplaceSnapshotService;
use crate::{
    CartCheckoutPort, CartPromotionPort, CartService, CartStorefrontPort,
    MarketplaceCartSnapshotCommandPort,
};

/// The host selects shipping, the transaction-aware Region policy adapter and
/// Tax once for Cart mutations and checkout preparation. The historical type
/// name is retained for existing callers.
/// Unbound capabilities are deliberately unavailable, never native fallbacks.
#[derive(Clone)]
pub struct CartShippingRuntime {
    reader: Arc<dyn ShippingOptionReadPort>,
    region: crate::CartRegionTaxPolicyRuntime,
    tax: Arc<dyn TaxCalculationPort>,
    locales: Option<crate::locale_policy::CartLocalePolicy>,
}

impl Default for CartShippingRuntime {
    fn default() -> Self {
        Self::new(Arc::new(UnavailableShippingOptionReader))
    }
}

impl CartShippingRuntime {
    pub fn new(reader: Arc<dyn ShippingOptionReadPort>) -> Self {
        Self {
            reader,
            region: crate::CartRegionTaxPolicyRuntime::default(),
            tax: Arc::new(UnavailableTaxCalculationPort),
            locales: None,
        }
    }

    pub fn with_locale_policy(
        mut self,
        locales: Option<crate::locale_policy::CartLocalePolicy>,
    ) -> Self {
        self.locales = locales;
        self
    }

    pub fn with_region_tax_policy(mut self, region: crate::CartRegionTaxPolicyRuntime) -> Self {
        self.region = region;
        self
    }

    pub fn region_tax_policy(&self) -> crate::CartRegionTaxPolicyRuntime {
        self.region.clone()
    }

    pub fn with_tax_calculation_port(mut self, port: Arc<dyn TaxCalculationPort>) -> Self {
        self.tax = port;
        self
    }

    pub fn tax_calculation_port(&self) -> Arc<dyn TaxCalculationPort> {
        self.tax.clone()
    }

    pub fn reader_ref(&self) -> &dyn ShippingOptionReadPort {
        self.reader.as_ref()
    }

    pub fn reader(&self) -> Arc<dyn ShippingOptionReadPort> {
        self.reader.clone()
    }

    pub fn cart_service(&self, db: DatabaseConnection) -> CartService {
        CartService::new(db)
            .with_shipping_option_read_port(self.reader())
            .with_region_tax_policy(self.region_tax_policy())
            .with_tax_calculation_port(self.tax_calculation_port())
            .with_locale_policy(self.locales.clone())
    }

    pub fn marketplace_service(&self, db: DatabaseConnection) -> CartMarketplaceSnapshotService {
        CartMarketplaceSnapshotService::new(db)
            .with_shipping_option_read_port(self.reader())
            .with_region_tax_policy(self.region_tax_policy())
            .with_tax_calculation_port(self.tax_calculation_port())
            .with_locale_policy(self.locales.clone())
    }

    pub fn storefront_port(&self, db: DatabaseConnection) -> Arc<dyn CartStorefrontPort> {
        crate::guarded_ports::guarded_cart_storefront_port_for(self.cart_service(db))
    }

    pub fn checkout_port(&self, db: DatabaseConnection) -> Arc<dyn CartCheckoutPort> {
        crate::guarded_ports::guarded_cart_checkout_port_for(self.cart_service(db))
    }

    pub fn promotion_port(&self, db: DatabaseConnection) -> Arc<dyn CartPromotionPort> {
        crate::promotion_guard::guarded_cart_promotion_port_for(self.cart_service(db))
    }

    pub fn marketplace_command_port(
        &self,
        db: DatabaseConnection,
    ) -> Arc<dyn MarketplaceCartSnapshotCommandPort> {
        Arc::new(self.marketplace_service(db))
    }

    pub fn bind_atomic_checkout(
        &self,
        db: DatabaseConnection,
        request: crate::PrepareCartCheckoutSnapshotRequest,
    ) -> crate::AtomicCartCheckoutBinding {
        crate::atomic_checkout_guard::bind_atomic_cart_checkout_for(self.cart_service(db), request)
    }

    /// Compose the selected native checkout admission owner once at the host.
    pub fn storefront_checkout_admission_port(
        &self,
        db: DatabaseConnection,
    ) -> Arc<dyn rustok_cart_ports::StorefrontCheckoutAdmissionPort> {
        crate::atomic_checkout_guard::storefront_checkout_admission_port(self.clone(), db)
    }
}

struct UnavailableShippingOptionReader;

#[async_trait]
impl ShippingOptionReadPort for UnavailableShippingOptionReader {
    async fn list_shipping_option_projections(
        &self,
        _: PortContext,
        _: ListShippingOptionProjectionsRequest,
    ) -> Result<Vec<ShippingOptionResponse>, PortError> {
        Err(unavailable())
    }

    async fn read_shipping_option_projection(
        &self,
        _: PortContext,
        _: ReadShippingOptionProjectionRequest,
    ) -> Result<ShippingOptionResponse, PortError> {
        Err(unavailable())
    }
}

fn unavailable() -> PortError {
    PortError::unavailable(
        "cart.fulfillment_unavailable",
        "Cart shipping option provider is unavailable",
    )
}

struct UnavailableTaxCalculationPort;

#[async_trait]
impl TaxCalculationPort for UnavailableTaxCalculationPort {
    async fn calculate_tax(
        &self,
        _: PortContext,
        _: TaxCalculationInput,
    ) -> Result<TaxCalculationResult, PortError> {
        Err(PortError::unavailable(
            "cart.tax_unavailable",
            "Cart Tax provider is unavailable",
        ))
    }
}
