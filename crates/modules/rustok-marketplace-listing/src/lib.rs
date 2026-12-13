//! # RusToK Marketplace Listing
//!
//! Native module owner for Marketplace Family seller listing identity, versioned commercial terms,
//! approval workflows, lifecycle states, and deterministic eligibility projections.

#[cfg(feature = "server")]
pub mod buyer_offer_source;
#[cfg(feature = "server")]
mod buyer_seller_match;
#[cfg(test)]
#[cfg(feature = "server")]
mod buyer_seller_match_tests;
#[cfg(feature = "server")]
mod command_receipts;
#[cfg(test)]
#[cfg(feature = "server")]
mod command_receipts_tests;
#[cfg(feature = "server")]
mod evented_commands;
#[cfg(feature = "server")]
mod external_events;
#[cfg(feature = "server")]
mod lifecycle_event_commands;
#[cfg(feature = "server")]
mod listing_events;
#[cfg(feature = "server")]
mod replay_safe_commands;

#[cfg(feature = "server")]
pub mod dto;
#[cfg(feature = "server")]
pub mod entities;
#[cfg(feature = "server")]
pub mod error;
#[cfg(feature = "graphql")]
#[cfg(feature = "server")]
pub mod graphql;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "server")]
pub mod module;
#[cfg(feature = "server")]
pub mod ports;
#[cfg(feature = "server")]
pub mod service;

#[cfg(feature = "server")]
pub use buyer_seller_match::{
    BUYER_SELLER_MATCH_CLAIM, BuyerSellerCandidate, BuyerSellerMatchRequest, BuyerSellerOfferMatch,
    MAX_BUYER_SELLER_CANDIDATES, MarketplaceBuyerSellerMatchPort, MarketplaceBuyerSellerMatcher,
};
#[cfg(feature = "server")]
pub use dto::{
    CreateMarketplaceListingInput, ListMarketplaceListingEventsRequest,
    ListMarketplaceListingsInput, MarketplaceListingApprovalStatus,
    MarketplaceListingEligibilityProjection, MarketplaceListingEligibilityRequest,
    MarketplaceListingEventKind, MarketplaceListingEventProvenance,
    MarketplaceListingEventResponse, MarketplaceListingListResponse, MarketplaceListingResponse,
    MarketplaceListingStatus, MarketplaceListingTermsResponse, ReadMarketplaceListingRequest,
    ReviewMarketplaceListingInput, SuspendMarketplaceListingInput,
    UpdateMarketplaceListingTermsInput,
};
#[cfg(feature = "server")]
pub use error::{MarketplaceListingError, MarketplaceListingResult};
#[cfg(feature = "server")]
pub use module::MarketplaceListingModule;
#[cfg(feature = "server")]
pub use ports::{
    MarketplaceListingCommandPort, MarketplaceListingIdRequest, MarketplaceListingPorts,
    MarketplaceListingReadPort, MarketplaceListingRuntime,
};
#[cfg(feature = "server")]
pub const MARKETPLACE_LISTINGS_CREATE: rustok_api::Permission =
    rustok_api::Permission::MARKETPLACE_LISTINGS_CREATE;
#[cfg(feature = "server")]
pub const MARKETPLACE_LISTINGS_READ: rustok_api::Permission =
    rustok_api::Permission::MARKETPLACE_LISTINGS_READ;
#[cfg(feature = "server")]
pub const MARKETPLACE_LISTINGS_UPDATE: rustok_api::Permission =
    rustok_api::Permission::MARKETPLACE_LISTINGS_UPDATE;
#[cfg(feature = "server")]
pub const MARKETPLACE_LISTINGS_LIST: rustok_api::Permission =
    rustok_api::Permission::MARKETPLACE_LISTINGS_LIST;
#[cfg(feature = "server")]
pub const MARKETPLACE_LISTINGS_MANAGE: rustok_api::Permission =
    rustok_api::Permission::MARKETPLACE_LISTINGS_MANAGE;
#[cfg(feature = "server")]
pub const MARKETPLACE_LISTINGS_PUBLISH: rustok_api::Permission =
    rustok_api::Permission::MARKETPLACE_LISTINGS_PUBLISH;
#[cfg(feature = "server")]
pub const MARKETPLACE_LISTINGS_MODERATE: rustok_api::Permission =
    rustok_api::Permission::MARKETPLACE_LISTINGS_MODERATE;
#[cfg(feature = "server")]
pub use service::MarketplaceListingService;

#[cfg(test)]
#[cfg(feature = "server")]
mod contract_tests;
