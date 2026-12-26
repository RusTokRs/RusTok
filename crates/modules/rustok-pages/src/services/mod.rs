// Service layer for pages operations.
mod builder_computations;
pub mod page;
pub mod page_builder_artifact;
pub mod page_starter;
pub mod page_template;
pub(crate) mod rbac;
pub mod scenario_baseline;
mod scenario_release_binding;
pub mod site_symbol;
mod starter_presets;

pub use page::{
    AuditPageArtifactsInput, DEFAULT_PAGE_ARTIFACT_AUDIT_RECORDS,
    DEFAULT_PAGE_INLINE_EDIT_CLOCK_SKEW_MS, DEFAULT_PAGE_INLINE_EDIT_GRANT_TTL_MS,
    FEATURE_BUILDER_INLINE_EDIT_ENABLED, ImportPageRouteHistoryInput, IssuedPageInlineEditGrant,
    MAX_PAGE_ARTIFACT_AUDIT_FINDINGS, MAX_PAGE_ARTIFACT_AUDIT_RECORDS,
    MAX_PAGE_INLINE_EDIT_GRANT_TTL_MS, MAX_PAGE_INLINE_EDIT_KEYS, MAX_PAGE_PUBLISH_JOB_ATTEMPTS,
    MAX_PAGE_PUBLISH_JOBS_PER_SWEEP, MAX_PAGE_ROUTE_HISTORY_IMPORT_ITEMS,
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
    PAGE_PUBLISH_IDEMPOTENCY_CONFLICT, PAGE_PUBLISH_JOB_LEASE_EXPIRED, PAGE_PUBLISH_JOB_LEASE_SECS,
    PAGE_PUBLISH_OPERATION_INTEGRITY, PAGE_PUBLISH_SCHEDULE_NOT_CANCELABLE,
    PAGE_PUBLISH_SCHEDULE_NOT_FOUND, PAGE_PUBLISH_SCHEDULE_TIME_INVALID,
    PAGE_PUBLISH_SWEEP_INTERVAL_SECS, PAGE_ROLLBACK_IDEMPOTENCY_CONFLICT,
    PAGE_ROLLBACK_OPERATION_INTEGRITY, PAGE_ROLLBACK_REQUIRES_PUBLISHED,
    PAGE_ROLLBACK_TARGET_UNAVAILABLE, PAGE_ROUTE_HISTORY_IMPORT_CONFLICT, PAGE_ROUTE_NOT_FOUND,
    PAGE_ROUTE_RESOLUTION_CONFLICT, PAGE_SCHEDULED_PUBLISH_WORKER,
    PAGES_INLINE_EDIT_GRANT_TTL_MS_ENV, PAGES_INLINE_EDIT_HMAC_KEY_ENV,
    PAGES_INLINE_EDIT_HMAC_KEY_ID_ENV, PageArtifactIntegrityAuditResult,
    PageArtifactIntegrityFinding, PageInlineEditConfigError, PageInlineEditDocument,
    PageInlineEditGrantClaims, PageInlineEditGrantContext, PageInlineEditKeyId,
    PageInlineEditKeyring, PageInlineEditSecret, PagePublishReapOutcome, PagePublishScheduler,
    PagePublishSchedulerMetricsSnapshot, PagePublishSweepOutcome, PageRouteDescriptor,
    PageRouteDisposition, PageRouteHistoryImportItem, PageRouteHistoryImportResult,
    PageRouteHistoryImportService, PageRouteResolution, PageRouteService, PageService,
    inline_edit_context_mismatch, page_inline_edit_keyring_from_environment,
};
#[cfg(feature = "runtime")]
pub use page::{PageScheduledPublishWorkAdapter, PageScheduledPublishWorkRegistration};
pub use page::{PublishedHomePage, StorefrontSection};
pub use page_builder_artifact::{PageBuilderArtifactService, PublishedLandingArtifact};
pub use page_starter::{
    PageStarterRecord, PageStarterService, SavePageStarterInput, StarterPreview,
};
pub use page_template::{MAX_TEMPLATE_SECTIONS, PageTemplateRecord, PageTemplateService};
pub use scenario_baseline::{
    PageBuilderScenarioBaselineRecord, PageBuilderScenarioBaselineService,
    SaveIfCurrentScenarioBaselineRequest,
};
pub use site_symbol::{SaveSiteSymbolInput, SiteSymbolRecord, SiteSymbolService};
