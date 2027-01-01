/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

#![recursion_limit = "512"]

//! # rustok-pages
//!
//! Pages module for RusToK platform.
//!
//! The module owns pages, localized bodies, deterministic Page Builder artifacts,
//! atomic publish/rollback receipts, cache policy, and Page Builder release baselines.
//!
//! # Example
//!
//! ```rust,ignore
//! use rustok_pages::{CreatePageInput, PageBodyInput, PageService, PageTranslationInput};
//!
//! let service = PageService::new(db, event_bus);
//! let input = CreatePageInput {
//!     translations: vec![PageTranslationInput {
//!         locale: "en".to_string(),
//!         title: "About Us".to_string(),
//!         slug: Some("about-us".to_string()),
//!         meta_title: None,
//!         meta_description: None,
//!     }],
//!     template: Some("default".to_string()),
//!     body: Some(PageBodyInput {
//!         locale: "en".to_string(),
//!         document: project_data,
//!     }),
//!     channel_slugs: None,
//!     publish: false,
//! };
//!
//! let page = service.create(tenant_id, security, input).await?;
//! ```

#[cfg(feature = "server")]
pub mod cache_invalidation;
#[cfg(feature = "server")]
mod channel_availability;
#[cfg(feature = "server")]
pub use channel_availability::{PagesChannelAvailability, pages_module_available_from_host};
#[cfg(feature = "server")]
pub mod controllers;
#[cfg(feature = "server")]
pub mod dto;
#[cfg(feature = "server")]
pub mod entities;
#[cfg(feature = "server")]
pub mod error;
#[cfg(feature = "server")]
pub mod graphql;
#[cfg(feature = "server")]
pub mod http;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "server")]
pub mod module;
#[cfg(feature = "server")]
pub mod openapi;
#[cfg(feature = "server")]
pub mod provider_health_binding;
#[cfg(feature = "server")]
mod publication_locales;
#[cfg(feature = "server")]
pub use publication_locales::{PageChannelLanguageProof, PagePublicationLocales};
#[cfg(feature = "server")]
pub mod search_projection;
#[cfg(test)]
#[cfg(feature = "server")]
mod seo_target_tests;
#[cfg(feature = "server")]
mod seo_targets;
#[cfg(feature = "server")]
pub mod services;
#[cfg(feature = "server")]
pub mod storefront_section_routes;
#[cfg(feature = "server")]
mod translation_evidence;
#[cfg(feature = "server")]
mod translation_target;
#[cfg(test)]
#[cfg(feature = "server")]
mod translation_target_tests;

#[cfg(feature = "server")]
pub use search_projection::{PageSearchProjectionSource, PageSearchProjectionSourceFactory};

#[cfg(feature = "server")]
pub use cache_invalidation::{
    MAX_PAGE_CACHE_KEY_VARIANT_BYTES, MAX_PAGE_CACHE_VALUE_BYTES, PAGE_CACHE_MUTABLE_SCOPES,
    PAGE_CACHE_SCOPES, PAGES_CACHE_ENTITY_KIND, PAGES_CACHE_EVENT_HANDLER,
    PAGES_CACHE_NAMESPACE_FORMAT, PAGES_STOREFRONT_CACHE_MAX_CAPACITY,
    PAGES_STOREFRONT_CACHE_TTL_SECS, PageCacheError, PageCacheGenerationSnapshot,
    PageCacheInvalidationCause, PageCacheInvalidationEventHandler, PageCacheInvalidationPort,
    PageCacheInvalidationReceipt, PageCacheInvalidationRequest, PageCacheScope,
    PagesCacheInvalidationRuntime, PagesCacheReadPort, PagesCacheReadRuntime, page_cache_key,
    page_cache_namespace, storefront_pages_cache_key,
};
#[cfg(feature = "server")]
pub use dto::{
    ActivateRebuiltPageArtifactTransportResult, CreatePageInput, ListPagesFilter, PageBodyInput,
    PageBodyResponse, PageBodyRevisionInput, PageBodyRevisionResponse, PageBodyRevisionSource,
    PageBodyState, PageListItem, PagePublishJobState, PagePublishScheduleResponse, PageResponse,
    PageStatus, PageTranslationInput, PageTranslationResponse, PatchPageMetadataInput,
    PublishPageInput, PublishPageResult, RebuildPageArtifactInput, RebuildPageArtifactResult,
    RebuildPageArtifactTransportResult, ReplacePageArtifactBindingInput,
    ReplacePageArtifactBindingResult, RestorePageBodyRevisionInput,
    ReviewedPagePublishRuntimeInput, RollbackPageInput, RollbackPageResult, SavePageDocumentInput,
    SchedulePagePublishInput,
};
#[cfg(feature = "server")]
pub use entities::{
    Page, PageArtifactBindingReplacementOperation, PageArtifactRebuildOperation,
    PageBuilderScenarioBaseline, PagePublishOperation, PagePublishOperationArtifact,
    PagePublishRebuildSource, PagePublishedLandingArtifact, PageRollbackOperation, PageRouteAlias,
    PageRouteHistoryImport, PageRoutePublication, PageStaticLandingArtifact,
};
#[cfg(feature = "server")]
pub use error::{
    CANNOT_DELETE_PUBLISHED_ERROR_CODE, PAGE_CREATE_IDEMPOTENCY_CONFLICT,
    PAGE_CREATE_OPERATION_INTEGRITY, PAGE_LIFECYCLE_IDEMPOTENCY_CONFLICT,
    PAGE_LIFECYCLE_OPERATION_INTEGRITY, PagesError, PagesResult,
};
#[cfg(feature = "server")]
pub use graphql::{PagesMutation, PagesQuery};
#[cfg(feature = "server")]
pub use module::PagesModule;
#[cfg(feature = "server")]
pub use provider_health_binding::{
    PAGE_BUILDER_PROVIDER_HEALTH_SOURCE_COMMIT_ENV, PAGES_PROVIDER_HEALTH_ACCEPTANCE_PATH_ENV,
    PAGES_PROVIDER_HEALTH_DEPLOYMENT_ID_ENV, PAGES_PROVIDER_HEALTH_DEPLOYMENT_IMAGE_DIGEST_ENV,
    PagesProviderHealthAuthority, PagesProviderHealthBindingError, PagesProviderHealthLiveIdentity,
    SharedPagesProviderHealthAuthority, page_builder_provider_health_authority_from_environment,
};
#[cfg(feature = "server")]
pub use rustok_page_builder_ports::{
    PageBuilderPublishRuntimeReviewError, PageBuilderReviewedPublishRuntime,
};
#[cfg(feature = "server")]
pub use services::{
    AuditPageArtifactsInput, DEFAULT_PAGE_ARTIFACT_AUDIT_RECORDS,
    DEFAULT_PAGE_INLINE_EDIT_CLOCK_SKEW_MS, DEFAULT_PAGE_INLINE_EDIT_GRANT_TTL_MS,
    ImportPageRouteHistoryInput, IssuedPageInlineEditGrant, MAX_PAGE_ARTIFACT_AUDIT_FINDINGS,
    MAX_PAGE_ARTIFACT_AUDIT_RECORDS, MAX_PAGE_INLINE_EDIT_GRANT_TTL_MS, MAX_PAGE_INLINE_EDIT_KEYS,
    MAX_PAGE_ROUTE_HISTORY_IMPORT_ITEMS, MAX_TEMPLATE_SECTIONS,
    PAGE_ARTIFACT_BINDING_REPLACEMENT_CURRENT_CONFLICT,
    PAGE_ARTIFACT_BINDING_REPLACEMENT_IDEMPOTENCY_CONFLICT,
    PAGE_ARTIFACT_BINDING_REPLACEMENT_OPERATION_FORMAT,
    PAGE_ARTIFACT_BINDING_REPLACEMENT_OPERATION_INTEGRITY,
    PAGE_ARTIFACT_BINDING_REPLACEMENT_TARGET_INVALID, PAGE_ARTIFACT_INTEGRITY_AUDIT_FORMAT,
    PAGE_ARTIFACT_INTEGRITY_INVALID, PAGE_ARTIFACT_REBUILD_IDEMPOTENCY_CONFLICT,
    PAGE_ARTIFACT_REBUILD_OPERATION_FORMAT, PAGE_ARTIFACT_REBUILD_OPERATION_INTEGRITY,
    PAGE_ARTIFACT_REBUILD_SOURCE_INVALID, PAGE_BODY_REVISION_NOT_FOUND,
    PAGE_BUILDER_PUBLISH_RUNTIME_MATERIALIZATION_MISMATCH,
    PAGE_BUILDER_PUBLISH_RUNTIME_REVIEW_INVALID, PAGE_BUILDER_PUBLISH_SANITIZE_FAILED,
    PAGE_BUILDER_REVIEWED_PUBLISH_REQUIRED, PAGE_DOCUMENT_REVISION_CONFLICT,
    PAGE_INLINE_EDIT_CONTEXT_MISMATCH, PAGE_INLINE_EDIT_DOCUMENT_UNAVAILABLE,
    PAGE_INLINE_EDIT_GRANT_EXPIRED, PAGE_INLINE_EDIT_GRANT_INVALID, PAGE_INLINE_EDIT_GRANT_VERSION,
    PAGE_PUBLISH_IDEMPOTENCY_CONFLICT, PAGE_PUBLISH_OPERATION_INTEGRITY,
    PAGE_PUBLISH_SCHEDULE_NOT_CANCELABLE, PAGE_PUBLISH_SCHEDULE_NOT_FOUND,
    PAGE_PUBLISH_SWEEP_INTERVAL_SECS, PAGE_ROLLBACK_IDEMPOTENCY_CONFLICT,
    PAGE_ROLLBACK_OPERATION_INTEGRITY, PAGE_ROLLBACK_REQUIRES_PUBLISHED,
    PAGE_ROLLBACK_TARGET_UNAVAILABLE, PAGE_ROUTE_HISTORY_IMPORT_CONFLICT, PAGE_ROUTE_NOT_FOUND,
    PAGE_ROUTE_RESOLUTION_CONFLICT, PAGE_SCHEDULED_PUBLISH_WORKER,
    PAGES_INLINE_EDIT_GRANT_TTL_MS_ENV, PAGES_INLINE_EDIT_HMAC_KEY_ENV,
    PAGES_INLINE_EDIT_HMAC_KEY_ID_ENV, PageArtifactIntegrityAuditResult,
    PageArtifactIntegrityFinding, PageBuilderArtifactService, PageBuilderScenarioBaselineRecord,
    PageBuilderScenarioBaselineService, PageInlineEditConfigError, PageInlineEditDocument,
    PageInlineEditGrantClaims, PageInlineEditGrantContext, PageInlineEditKeyId,
    PageInlineEditKeyring, PageInlineEditSecret, PageRouteDescriptor, PageRouteDisposition,
    PageRouteHistoryImportItem, PageRouteHistoryImportResult, PageRouteHistoryImportService,
    PageRouteResolution, PageRouteService, PageService, PageStarterRecord, PageStarterService,
    PageTemplateRecord, PageTemplateService, PublishedHomePage, PublishedLandingArtifact,
    SaveIfCurrentScenarioBaselineRequest, SavePageStarterInput, SaveSiteSymbolInput,
    SiteSymbolRecord, SiteSymbolService, StorefrontSection, inline_edit_context_mismatch,
    page_inline_edit_keyring_from_environment,
};
#[cfg(feature = "server")]
pub use translation_target::PagesMetadataTranslationTargetProvider;

#[cfg(feature = "server")]
pub use rustok_channel_ports::ChannelHomepageSelection;

#[cfg(test)]
#[cfg(feature = "server")]
mod contract_tests;
