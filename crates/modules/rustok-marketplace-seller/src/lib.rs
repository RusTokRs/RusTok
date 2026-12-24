//! # RusToK Marketplace Seller
//!
//! Native module owner for Marketplace Family seller identity, onboarding, lifecycle, and membership rosters.
//! Coordinates seller statuses, onboarding review, membership roles, and localized translation projections.

#[cfg(feature = "server")]
mod command_receipts;
#[cfg(feature = "server")]
mod external_events;
#[cfg(feature = "server")]
mod localized_sellers;
#[cfg(feature = "server")]
mod receipted_commands;
#[cfg(feature = "server")]
mod seller_events;
#[cfg(test)]
#[cfg(feature = "server")]
mod seller_events_tests;
#[cfg(test)]
#[cfg(feature = "server")]
mod seller_member_events_tests;
#[cfg(feature = "server")]
mod seller_prose;
#[cfg(test)]
#[cfg(feature = "server")]
mod seller_response_events_tests;
#[cfg(feature = "server")]
mod translation;
#[cfg(feature = "server")]
mod translation_changes;
#[cfg(feature = "server")]
mod translation_progress;
#[cfg(feature = "server")]
pub mod translation_target;

#[cfg(feature = "server")]
mod buyer_revision;
#[cfg(feature = "server")]
pub mod dto;
#[cfg(feature = "server")]
pub mod entities;
#[cfg(feature = "server")]
pub mod error;
#[cfg(feature = "graphql")]
#[cfg(feature = "server")]
pub mod graphql;
#[cfg(feature = "graphql")]
#[cfg(feature = "server")]
pub mod graphql_events;
#[cfg(feature = "graphql")]
#[cfg(feature = "server")]
pub mod graphql_root;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "server")]
pub mod module;
#[cfg(feature = "server")]
pub use buyer_revision::{
    NativeMarketplaceSellerBuyerRevisionPort, in_process_marketplace_seller_buyer_revision_port,
};
#[cfg(feature = "server")]
mod operational_read;
#[cfg(feature = "server")]
pub mod ports;
#[cfg(feature = "server")]
pub mod service;

#[cfg(feature = "server")]
pub use dto::{
    AddMarketplaceSellerMemberInput, CreateMarketplaceSellerInput,
    ListMarketplaceSellerEventsRequest, ListMarketplaceSellerMembersRequest,
    ListMarketplaceSellersInput, MarketplaceSellerEventKind, MarketplaceSellerEventProvenance,
    MarketplaceSellerEventResponse, MarketplaceSellerMemberResponse, MarketplaceSellerMemberRole,
    MarketplaceSellerMemberStatus, MarketplaceSellerOnboardingStatus, MarketplaceSellerResponse,
    MarketplaceSellerStatus, ReadMarketplaceSellerMembershipRequest, ReadMarketplaceSellerRequest,
    ReviewMarketplaceSellerOnboardingInput, SubmitMarketplaceSellerOnboardingInput,
    SuspendMarketplaceSellerInput, UpdateMarketplaceSellerMemberInput,
    UpdateMarketplaceSellerProfileInput,
};
#[cfg(feature = "server")]
pub use error::{MarketplaceSellerError, MarketplaceSellerResult};
#[cfg(feature = "server")]
pub use module::MarketplaceSellerModule;
#[cfg(feature = "server")]
pub use operational_read::{
    MarketplaceSellerOperationalReadPort, MarketplaceSellerOperationalState,
};
#[cfg(feature = "server")]
pub use ports::{
    AddMarketplaceSellerMemberRequest, MarketplaceSellerCommandPort, MarketplaceSellerListResponse,
    MarketplaceSellerReadPort, MarketplaceSellerRuntime, ReactivateMarketplaceSellerRequest,
    ReviewMarketplaceSellerOnboardingRequest, SubmitMarketplaceSellerOnboardingRequest,
    SuspendMarketplaceSellerRequest, UpdateMarketplaceSellerMemberRequest,
    UpdateMarketplaceSellerProfileRequest,
};
#[cfg(feature = "server")]
pub use service::MarketplaceSellerService;
#[cfg(feature = "server")]
pub use translation::{
    MarketplaceSellerTranslationExactLocaleApply,
    MarketplaceSellerTranslationExactLocaleApplyReceipt,
    MarketplaceSellerTranslationExactLocaleError, MarketplaceSellerTranslationExactLocaleRecord,
    MarketplaceSellerTranslationExactLocaleResult, MarketplaceSellerTranslationExactLocaleSnapshot,
    MarketplaceSellerTranslationService,
};
#[cfg(feature = "server")]
pub use translation_changes::{
    MarketplaceSellerTranslationChangeLifecycle, MarketplaceSellerTranslationChangeRecord,
};
#[cfg(feature = "server")]
pub use translation_target::{
    MarketplaceSellerTranslationTargetProvider,
    register_marketplace_seller_translation_target_provider,
};

#[cfg(test)]
#[cfg(feature = "server")]
mod contract_tests;
