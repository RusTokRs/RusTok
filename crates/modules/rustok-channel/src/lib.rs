//! # RusToK Channel Module
//!
//! Platform-level channel context for external delivery surfaces such as websites,
//! mobile applications, API clients, and embedded targets.
//!
//! Provides channel entity management, target mappings, module bindings, OAuth app associations,
//! request-level channel resolution pipelines, cache invalidation generations, and transport-neutral
//! channel read ports.

pub mod dto;
pub mod entities;
pub mod error;
pub mod homepage_assignments;
pub mod homepage_web_routing;
mod index_identity;
pub mod invalidation_generation;
pub mod migrations;
pub mod module;
pub mod policy;
pub mod ports;
pub mod resolution;
pub mod services;
pub mod status;
pub mod target_type;

#[cfg(test)]
mod contract_tests;

pub use dto::{
    AvailableChannelModuleItem, AvailableChannelOauthAppItem, BindChannelModuleInput,
    BindChannelModuleRequest, BindChannelOauthAppInput, BindChannelOauthAppRequest,
    BindingExpectation, ModuleBindingState, ChannelAdminCatalog, ChannelAdminOption, ChannelAdminPage,
    ChannelBootstrapRequest, ChannelBootstrapResponse, ChannelDetailResponse,
    ChannelModuleBindingResponse, ChannelNameDisplaySource, ChannelNameEdit,
    ChannelOauthAppResponse, ChannelResolutionPolicySetDetailResponse,
    ChannelResolutionPolicySetResponse, ChannelResolutionRuleResponse, ChannelResponse,
    ChannelRuleFieldEdit, ChannelTargetResponse, CreateChannelInput, CreateChannelRequest,
    CreateChannelResolutionPolicySetInput, CreateChannelResolutionRuleInput,
    CreateChannelTargetInput, CreateChannelTargetRequest, CreateResolutionPolicySetRequest,
    CreateResolutionRuleRequest, TargetEditState, TargetWriteExpectation,
    RenameResolutionPolicySetRequest, ReorderChannelResolutionRulesInput,
    ReorderResolutionRulesRequest, SetChannelActiveRequest, UpdateChannelInput,
    UpdateChannelRequest, UpdateChannelResolutionRuleInput, UpdateChannelTargetInput, UpdateChannelTargetRequest,
    UpdateResolutionRuleRequest, create_channel_input, create_resolution_policy_set_input,
    create_resolution_rule_input, update_resolution_rule_input,
};
pub use error::{ChannelError, ChannelResult};
pub use index_identity::{
    PostgresChannelIndexIdentity, in_process_index_identity_transaction_read_port,
};
pub use invalidation_generation::{
    CHANNEL_RESOLUTION_INVALIDATION_SCOPE, read_resolution_invalidation_generation,
    require_resolution_invalidation_generation_on,
};
pub use module::{ChannelModule, ChannelRuntimeSelected};
pub use policy::{
    CHANNEL_RESOLUTION_POLICY_SCHEMA_VERSION, ChannelResolutionRuleDefinition, ResolutionAction,
    ResolutionPredicate, StoredChannelResolutionRule,
};
pub use ports::{
    ChannelListProjectionPage, ChannelListRequest, ChannelReadPort, ChannelReadProjection,
    ChannelReadRequest, ChannelReadSelector, PortActor, PortCallPolicy, PortContext, PortError,
    PortErrorKind, in_process_channel_read_port,
};
pub use resolution::{
    ChannelResolutionOrigin, ChannelResolver, RequestFacts, ResolutionDecision, ResolutionOutcome,
    ResolutionStage, ResolutionTraceStep, TargetSurface,
};
pub use rustok_channel_ports::{
    CHANNEL_INDEX_IDENTITY_READ_CLAIM, ChannelIndexIdentityReadPort, ChannelIndexIdentitySelector,
    ChannelIndexIdentitySnapshot,
};
pub use services::channel_service::stored_admission::in_process_stored_channel_admission_port;
pub use services::{
    ChannelService, SalesChannelIndexEventWriter, in_process_public_module_read_port,
    in_process_public_module_transaction_read_port,
    in_process_storefront_module_admission_port,
};
pub use status::ChannelStatus;
pub use target_type::ChannelTargetType;

mod translation_journal;
pub mod translation_target;
