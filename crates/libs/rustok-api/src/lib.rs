/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! # RusToK API
//!
//! Canonical platform interface and contract library for the RusToK platform.
//!
//! `rustok-api` defines shared web, API, context, permissions, and port contracts
//! required by the host server (`apps/server`) and sovereign domain modules. It remains
//! decoupled from concrete database entities and business logic, providing the stable
//! foundation for multi-tenant context propagation, authorization, and transport boundaries.
//!
//! ## Core Architecture & Modules
//!
//! - **Context Propagation**: [`context`] (including [`ChannelContext`], and under the `server`
//!   feature: `TenantContext`, `AuthContext`) provides typed tenant isolation, user identity,
//!   and channel resolution across HTTP, GraphQL, and native server functions.
//! - **Permissions & RBAC**: [`permissions`] (including [`Permission`], [`Action`], [`Resource`])
//!   defines the platform-wide resource and action vocabulary.
//! - **Port Architecture**: [`ports`] (including [`PortContext`], [`PortCallPolicy`], [`PortError`])
//!   defines cross-boundary application port mechanics, execution policies, and typed error envelopes.
//! - **Runtime Abstractions**: under the `runtime` feature, `HostRuntimeContext` enables host-managed
//!   extension registration and state access without importing host-wide dependencies.
//! - **Rich Text**: [`richtext`] (including [`RichTextDocument`]) provides neutral document AST
//!   models shared across web, mobile, and API adapters.
//! - **Locale & I18n**: [`locale`] provides canonical Unicode/CLDR locale tagging and candidate resolution.

#[cfg(feature = "server")]
pub mod admin_delegation;
pub mod artifact_permissions;
pub mod artifact_ui;
#[cfg(feature = "server")]
pub mod bound_table;
pub mod context;
pub mod digest;
pub mod document_read;
pub mod event_delivery;
pub mod field_schema;
#[cfg(feature = "server")]
pub mod graphql;
pub mod locale;
pub mod localized_index;
pub mod manifest_hash;
pub mod module_composition;
pub mod module_lifecycle;
pub mod module_marketplace;
pub mod module_policy;
pub mod module_registry_contract;
pub mod module_transition;
pub mod module_work;
pub mod patch;
pub mod permissions;
pub mod platform_build;
pub mod ports;
mod storage_scope;
pub use storage_scope::StorageScope;
#[cfg(feature = "server")]
pub mod request;
pub mod richtext;
#[cfg(feature = "runtime")]
pub mod runtime;
#[cfg(feature = "runtime")]
pub mod search_publication;
#[cfg(feature = "runtime")]
pub mod storage_namespace;
pub mod tenant_rbac;
pub mod tenant_slug;
pub mod write_path_feedback;

pub use artifact_permissions::{
    ArtifactPermissionContinuityReceipt, ArtifactPermissionDiff, ArtifactPermissionLocalization,
    ArtifactPermissionRegistration, ArtifactPermissionRegistrationPort, ArtifactPermissionScope,
    PermissionContinuityEvaluationRequest, ReleasePermissionAdmissionRequest,
    ScopedPermissionProjectionRequest, compute_canonical_authorization_fingerprint,
};
pub use artifact_ui::{
    ArtifactBindingExecutionAuditEntry, ArtifactUiActionConfirmation, ArtifactUiContributionView,
    ArtifactUiContributionViewContent, ArtifactUiSurface,
};
#[cfg(feature = "server")]
pub use context::{
    AuthContext, AuthContextExtension, AuthPrincipalContext, AuthPrincipalContextExtension,
    ChannelContextExt, ChannelContextExtension, HOST_AUTHORITY_REQUIRED, HostAuthority,
    HostAuthorityContext, OptionalAuthContext, OptionalChannel, OptionalTenant, TenantContextExt,
    TenantContextExtension, authorizes_host_or_permission, current_host_authority, scope_matches,
    with_host_authority_scope,
};
pub use context::{
    AuthPrincipalKind, ChannelContext, ChannelResolutionOutcome, ChannelResolutionSource,
    ChannelResolutionStage, ChannelResolutionTraceStep, JobContextFactory, JobContextPort,
    RequestContext, TenantContext, WebhookRouteFactory, WebhookRoutePort,
};
pub use digest::{
    SHA256_BLOCK_BYTES, SHA256_DIGEST_BYTES, fixed_work_sha256_eq, hmac_sha256, sha256_digest,
};
pub use event_delivery::{
    EventDeliveryConfigurationSnapshot, EventDeliveryControl, EventDeliveryControlError,
    EventDeliveryUpdateOutcome, OutboxTenantDiagnostics, OutboxTenantDiagnosticsSnapshot,
    SharedEventDeliveryControl, SharedOutboxTenantDiagnostics,
};
pub use locale::{ChannelPublicationScope, SiteLocaleAdmission};
pub use locale::{
    LocalePolicy, LocalePolicyEntry, LocalePolicyPort, LocaleTypeError, PLATFORM_FALLBACK_LOCALE,
    RuntimeLocale, StoredLocale, TenantLocale, UNKNOWN_PROVENANCE_LOCALE, build_locale_candidates,
    extract_locale_tag_from_header, is_valid_locale_tag, locale_primary_language,
    locale_tags_match, normalize_locale_tag, push_locale_candidate,
};
pub use module_composition::{ModuleCompositionSnapshotView, StaticInstalledModuleView};
pub use module_lifecycle::{
    ModuleOperationRecoveryPlanView, SharedStaticModuleSettingsReader, StaticModuleSettingsGrant,
    StaticModuleSettingsReader, StaticModuleSettingsSnapshot, StaticTenantModuleView,
};
#[cfg(feature = "server")]
pub use module_lifecycle::{
    SharedStaticModuleSettingsAdminReader, StaticModuleSettingsAdminReader,
};
pub use module_marketplace::{
    MarketplaceModule, MarketplaceModuleVersion, MarketplaceRegistryFreshness,
    MarketplaceRegistryStatus, ModuleSettingField, RegistryAutomatedCheckLifecycle,
    RegistryFollowUpGateLifecycle, RegistryGovernanceActionLifecycle,
    RegistryGovernanceEventLifecycle, RegistryGovernanceEventPayloadLifecycle,
    RegistryModerationPolicyLifecycle, RegistryModuleLifecycle, RegistryMutationResult,
    RegistryOwnerLifecycle, RegistryOwnerTransitionLifecycle, RegistryPublishRequestLifecycle,
    RegistryPublishStatus, RegistryReleaseLifecycle, RegistryValidationStageLifecycle,
};
pub use module_policy::{
    ModuleEffectivePolicyDecisionView, ModuleEffectivePolicyDenialReasonView,
    ModuleEffectivePolicySelectionSource, ModuleEffectivePolicyView,
};
pub use module_registry_contract::{StaticModuleRegistryView, is_valid_module_slug};
pub use module_transition::{
    ArtifactRollbackView, ModuleRetentionHoldView, ModuleTransitionCheckpointView,
    ModuleTransitionStateView,
};
pub use module_work::{
    ModuleWorkError, ModuleWorkHandler, ModuleWorkItem, ModuleWorkOutcome, ModuleWorkSource,
};
pub use patch::Patch;
pub use permissions::{
    Action, ActionParseError, Permission, PermissionParseError, Resource, ResourceParseError,
    has_any_effective_permission, has_effective_permission,
};
pub use platform_build::{
    ParsePlatformCodeError, PlatformBuildSnapshot, PlatformBuildStage, PlatformBuildStatus,
    PlatformDeploymentProfile,
};
pub use ports::{
    PortActor, PortActorKind, PortCallPolicy, PortContext, PortError, PortErrorKind,
    PortOperationKind,
};
#[cfg(feature = "server")]
pub use request::{
    RequestTraceParent, ResolvedRequestLocale, extract_correlation_id, extract_traceparent,
    is_valid_correlation_id, resolve_request_locale,
};
pub use richtext::{
    RichTextDocument, RichTextMark, RichTextNode, RichTextProfileId, RichTextProfileIdError,
    RichTextView, document_json_schema,
};
#[cfg(feature = "runtime")]
pub use runtime::{
    HostRuntimeContext, SharedStaticModuleSettingsTransactionReader,
    StaticModuleSettingsTransactionReader, is_tenant_module_enabled, tenant_module_settings,
    tenant_module_settings_in_tx,
};
pub use tenant_rbac::{
    SharedTenantRbacCatalog, TenantRbacCatalog, TenantRbacCatalogError, TenantRbacPermission,
    TenantRbacRole,
};
pub use write_path_feedback::{
    WritePathIssue, WritePathIssueKind, classify_write_path_issue, new_command_id,
};
