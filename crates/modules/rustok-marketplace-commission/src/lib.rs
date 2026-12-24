//! # RusToK Marketplace Commission
//!
//! Native module owner for Marketplace Family versioned commission rules and order line assessments.
//! Computes platform commission and seller net proceeds using immutable snapshot rules and checked integer minor unit math.

#![deny(clippy::float_arithmetic)]

#[cfg(feature = "server")]
mod allocation_filter;
#[cfg(all(test, feature = "server"))]
mod cancelled_allocation_tests;
#[cfg(feature = "server")]
mod commission_service;
#[cfg(feature = "server")]
mod receipts;
#[cfg(feature = "server")]
mod service;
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
pub use commission_service::MarketplaceCommissionService;
#[cfg(feature = "server")]
pub use dto::{
    AssessMarketplaceOrderCommissionsInput, AssessMarketplaceOrderCommissionsResponse,
    CreateMarketplaceCommissionRuleVersionInput,
    ListMarketplaceCommissionAssessmentsByOrderRequest,
    ListMarketplaceCommissionAssessmentsBySellerRequest, ListMarketplaceCommissionRulesRequest,
    MAX_COMMISSION_ASSESSMENTS_PER_PAGE, MAX_COMMISSION_RULES_PER_PAGE,
    MarketplaceCommissionAssessmentListResponse, MarketplaceCommissionAssessmentResponse,
    MarketplaceCommissionAssessmentStatus, MarketplaceCommissionRuleListResponse,
    MarketplaceCommissionRuleResponse, MarketplaceCommissionRuleStatus,
    ReadMarketplaceCommissionAssessmentRequest,
};
#[cfg(feature = "server")]
pub use error::{MarketplaceCommissionError, MarketplaceCommissionResult};
#[cfg(feature = "server")]
pub use module::MarketplaceCommissionModule;
#[cfg(feature = "server")]
pub use ports::{
    MarketplaceCommissionCommandPort, MarketplaceCommissionReadPort, MarketplaceCommissionRuntime,
    in_process_marketplace_commission_command_port, in_process_marketplace_commission_runtime,
};

#[cfg(all(test, feature = "server"))]
mod contract_tests;
