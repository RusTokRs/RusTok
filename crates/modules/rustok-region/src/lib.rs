//! # RusToK Region Module
//!
//! Provides geographical jurisdiction boundaries, country-to-region mapping,
//! currency codes, localized region naming, and regional tax policy definitions.

#[cfg(feature = "server")]
mod domain;
#[cfg(feature = "server")]
pub mod dto;
#[cfg(feature = "server")]
mod entities;
#[cfg(feature = "server")]
pub mod error;
#[cfg(feature = "server")]
mod integrations;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "server")]
pub mod module;
#[cfg(feature = "server")]
pub mod ports;
#[cfg(feature = "server")]
pub mod services;
#[cfg(feature = "server")]
pub use integrations::translation_target;
#[cfg(feature = "server")]
pub use services::translation::changes as translation_changes;

#[cfg(feature = "server")]
pub use dto::{
    CreateRegionInput, RegionCountryTaxPolicyInput, RegionCountryTaxPolicyResponse, RegionResponse,
    RegionTaxPolicy, RegionTranslationInput, RegionTranslationResponse, UpdateRegionInput,
};
#[cfg(feature = "server")]
pub use error::{RegionError, RegionResult};
#[cfg(feature = "server")]
pub use module::RegionModule;
#[cfg(feature = "server")]
pub use ports::{
    RegionCurrencyProjection, RegionCurrencyTransactionRead, RegionListRequest, RegionReadPort,
    RegionReadProjection, RegionReadRequest, RegionReadSelector, RegionTaxPolicyProjection,
    RegionTaxPolicyReadPort, RegionTaxPolicyReadRequest, in_process_region_read_port,
};
#[cfg(feature = "server")]
pub use services::region::read_port::{
    in_process_region_tax_policy_read_port, read_region_currency_projection_in_tx,
    read_region_tax_policy_projection_in_tx,
};
#[cfg(feature = "server")]
pub use services::{
    RegionService, RegionTranslationExactLocaleApply, RegionTranslationExactLocaleApplyReceipt,
    RegionTranslationExactLocaleError, RegionTranslationExactLocaleRecord,
    RegionTranslationExactLocaleResult, RegionTranslationExactLocaleSnapshot,
    RegionTranslationService,
};
#[cfg(feature = "server")]
pub use translation_changes::{RegionTranslationChangeLifecycle, RegionTranslationChangeRecord};
#[cfg(feature = "server")]
pub use translation_target::{
    RegionTranslationTargetProvider, register_region_translation_target_provider,
};

#[cfg(test)]
#[cfg(feature = "server")]
mod tests;
