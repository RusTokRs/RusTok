//! # RusToK Marketplace Allocation
//!
//! Native module owner for Marketplace Family order-line seller and listing allocations.
//! Persists immutable mapping between customer order lines, seller organizations, and listing records.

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
    AllocateMarketplaceOrderLineInput, AllocateMarketplaceOrderLinesInput,
    AllocateMarketplaceOrderLinesResponse, ListMarketplaceAllocationsByOrderRequest,
    ListMarketplaceAllocationsBySellerRequest, MAX_ALLOCATION_LINES_PER_COMMAND,
    MAX_ALLOCATIONS_PER_PAGE, MarketplaceAllocationListResponse, MarketplaceAllocationStatus,
    MarketplaceOrderAllocationResponse, ReadMarketplaceAllocationByLineRequest,
};
#[cfg(feature = "server")]
pub use error::{MarketplaceAllocationError, MarketplaceAllocationResult};
#[cfg(feature = "server")]
pub use module::MarketplaceAllocationModule;
#[cfg(feature = "server")]
pub use ports::{
    MarketplaceAllocationCommandPort, MarketplaceAllocationReadPort, MarketplaceAllocationRuntime,
    in_process_marketplace_allocation_command_port, in_process_marketplace_allocation_runtime,
};
#[cfg(feature = "server")]
pub use service::MarketplaceAllocationService;

#[cfg(all(test, feature = "server"))]
mod contract_tests;
