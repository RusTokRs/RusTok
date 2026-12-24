//! # RusToK Marketplace Payout
//!
//! Native module owner for Marketplace Family seller payout scheduling and ledger-entry assignments.
//! Coordinates seller payout batch scheduling and exclusive ledger entry assignments.

#![deny(clippy::float_arithmetic)]

#[cfg(feature = "server")]
mod receipts;
#[cfg(all(test, feature = "server"))]
mod tests;

#[cfg(feature = "server")]
pub mod dto;
#[cfg(feature = "server")]
pub mod entities;
#[cfg(feature = "server")]
pub mod error;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "server")]
pub mod module;
#[cfg(feature = "server")]
pub mod ports;
#[cfg(feature = "server")]
pub mod service;

#[cfg(feature = "server")]
pub use dto::{
    ListMarketplaceSellerPayoutsRequest, MAX_PAYOUT_ITEMS_PER_BATCH, MAX_PAYOUTS_PER_PAGE,
    MarketplacePayoutItemResponse, MarketplacePayoutListResponse, MarketplacePayoutResponse,
    MarketplacePayoutStatus, ReadMarketplacePayoutRequest, ScheduleMarketplacePayoutInput,
};
#[cfg(feature = "server")]
pub use error::{MarketplacePayoutError, MarketplacePayoutResult};
#[cfg(feature = "server")]
pub use module::MarketplacePayoutModule;
#[cfg(feature = "server")]
pub use ports::{
    MarketplacePayoutCommandPort, MarketplacePayoutReadPort, MarketplacePayoutRuntime,
    in_process_marketplace_payout_runtime,
};
#[cfg(feature = "server")]
pub use service::MarketplacePayoutService;

#[cfg(all(test, feature = "server"))]
mod contract_tests;
