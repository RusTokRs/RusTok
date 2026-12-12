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
