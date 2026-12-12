//! Stateless DigiSeller Supplier API and optional RusToK module identity.

#![doc = include_str!("../CRATE_API.md")]

mod client;
mod config;
mod module;
mod stock;
mod supplier;

#[cfg(feature = "standalone")]
pub mod standalone;

#[cfg(all(test, feature = "standalone"))]
mod supplier_tests;

pub use config::SupplierConfig;
pub use module::DigisellerConnectorModule;
pub use stock::{DeliveredKey, Order, ReceiptStatus, StockGateway, StockUnavailable};
pub use supplier::supplier_router;

#[cfg(test)]
mod tests;

/// Host-composed, tenant-gated callbacks. An unconfigured host contributes no routes.
#[derive(Clone)]
pub struct SupplierRoutes(pub axum::Router);

/// Manifest route hook; the host supplies the owner and authorization adapters.
pub fn axum_webhook_router(
    runtime: &rustok_api::HostRuntimeContext,
) -> anyhow::Result<axum::Router> {
    Ok(runtime
        .shared_get::<SupplierRoutes>()
        .map_or_else(axum::Router::new, |routes| routes.0))
}
