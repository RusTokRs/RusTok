mod artifact_binding_replacement;
mod artifact_integrity_audit;
mod artifact_rebuild;
mod artifact_set;
mod create;
mod document;
mod helpers;
mod homepage_options;
pub(crate) use homepage_options::{
    HomepagePageOptions, HomepagePageOptionsFilter, list_homepage_page_options,
};
#[cfg(test)]
mod builder_settings_tests;
mod inline_edit;
mod inline_edit_feature;
mod inline_edit_runtime;
mod layout;
pub(crate) mod layout_freshness;
mod lifecycle;
pub(crate) use layout::compose_layout_document;
mod metadata;
mod persistence;
pub(super) use persistence::begin_page_read_snapshot;
pub(crate) mod publish_manifest;
mod read;
pub(super) use layout::strip_layout_nodes;
pub(crate) use read::normalize_page_list_size;
mod reviewed_publish;
mod rollback;
mod route;
pub(crate) use route::page_route_path;
mod route_history_import;
mod schedule;
#[cfg(feature = "runtime")]
mod schedule_worker;
mod storefront_home;
pub use storefront_home::{PublishedHomePage, StorefrontSection};
pub(crate) use storefront_home::{read_homepage_module_settings, selected_module_settings};
mod symbols;
pub(crate) use helpers::normalize_locale;
pub(crate) use symbols::{
    content_has_symbol_instances, load_site_symbols_for_locale, lock_site_symbol_catalog_in_tx,
    replace_symbol_block, resolve_content_symbols, strip_site_symbol_projection,
    symbol_used_by_any_page, template_symbol_ids,
};
mod translation_apply;

use crate::PageStatus;
use rustok_core::events::TransactionalEventBus;
use sea_orm::{DatabaseConnection, prelude::DateTimeWithTimeZone};

use crate::entities::page_translation;

pub use crate::error::{
    PAGE_BUILDER_PUBLISH_RUNTIME_MATERIALIZATION_MISMATCH,
    PAGE_BUILDER_PUBLISH_RUNTIME_REVIEW_INVALID, PAGE_BUILDER_PUBLISH_SANITIZE_FAILED,
    PAGE_PUBLISH_IDEMPOTENCY_CONFLICT, PAGE_PUBLISH_OPERATION_INTEGRITY,
    PAGE_ROLLBACK_IDEMPOTENCY_CONFLICT, PAGE_ROLLBACK_OPERATION_INTEGRITY,
    PAGE_ROLLBACK_REQUIRES_PUBLISHED, PAGE_ROLLBACK_TARGET_UNAVAILABLE,
};
pub use artifact_binding_replacement::{
    PAGE_ARTIFACT_BINDING_REPLACEMENT_CURRENT_CONFLICT,
    PAGE_ARTIFACT_BINDING_REPLACEMENT_IDEMPOTENCY_CONFLICT,
    PAGE_ARTIFACT_BINDING_REPLACEMENT_OPERATION_FORMAT,
    PAGE_ARTIFACT_BINDING_REPLACEMENT_OPERATION_INTEGRITY,
    PAGE_ARTIFACT_BINDING_REPLACEMENT_TARGET_INVALID,
};
pub use artifact_integrity_audit::{
    AuditPageArtifactsInput, DEFAULT_PAGE_ARTIFACT_AUDIT_RECORDS, MAX_PAGE_ARTIFACT_AUDIT_FINDINGS,
    MAX_PAGE_ARTIFACT_AUDIT_RECORDS, PAGE_ARTIFACT_INTEGRITY_AUDIT_FORMAT,
    PAGE_ARTIFACT_INTEGRITY_INVALID, PageArtifactIntegrityAuditResult,
    PageArtifactIntegrityFinding,
};
pub use artifact_rebuild::{
    PAGE_ARTIFACT_REBUILD_IDEMPOTENCY_CONFLICT, PAGE_ARTIFACT_REBUILD_OPERATION_FORMAT,
    PAGE_ARTIFACT_REBUILD_OPERATION_INTEGRITY, PAGE_ARTIFACT_REBUILD_SOURCE_INVALID,
};
pub use document::{
    PAGE_BODY_REVISION_NOT_FOUND, PAGE_DOCUMENT_REVISION_CONFLICT,
    PAGE_DOCUMENT_SAVE_IDEMPOTENCY_CONFLICT, PAGE_DOCUMENT_SAVE_RECEIPT_EXPIRED,
};
pub(crate) use helpers::{is_page_visible_for_channel, status_to_storage};
pub use inline_edit::{
    DEFAULT_PAGE_INLINE_EDIT_CLOCK_SKEW_MS, DEFAULT_PAGE_INLINE_EDIT_GRANT_TTL_MS,
    IssuedPageInlineEditGrant, MAX_PAGE_INLINE_EDIT_GRANT_TTL_MS, MAX_PAGE_INLINE_EDIT_KEYS,
    PAGE_INLINE_EDIT_CONTEXT_MISMATCH, PAGE_INLINE_EDIT_DOCUMENT_UNAVAILABLE,
    PAGE_INLINE_EDIT_GRANT_EXPIRED, PAGE_INLINE_EDIT_GRANT_INVALID, PAGE_INLINE_EDIT_GRANT_VERSION,
    PageInlineEditConfigError, PageInlineEditDocument, PageInlineEditGrantClaims,
    PageInlineEditGrantContext, PageInlineEditKeyId, PageInlineEditKeyring, PageInlineEditSecret,
    inline_edit_context_mismatch,
};
pub use inline_edit_feature::FEATURE_BUILDER_INLINE_EDIT_ENABLED;
pub use inline_edit_runtime::{
    PAGES_INLINE_EDIT_GRANT_TTL_MS_ENV, PAGES_INLINE_EDIT_HMAC_KEY_ENV,
    PAGES_INLINE_EDIT_HMAC_KEY_ID_ENV, page_inline_edit_keyring_from_environment,
};
pub use lifecycle::PAGE_BUILDER_REVIEWED_PUBLISH_REQUIRED;
pub(crate) use read::{PageSeoMetadata, PublishedPageCursor};
pub use route::{
    PAGE_ROUTE_NOT_FOUND, PAGE_ROUTE_RESOLUTION_CONFLICT, PageRouteDescriptor,
    PageRouteDisposition, PageRouteResolution, PageRouteService,
};
pub use route_history_import::{
    ImportPageRouteHistoryInput, MAX_PAGE_ROUTE_HISTORY_IMPORT_ITEMS,
    PAGE_ROUTE_HISTORY_IMPORT_CONFLICT, PageRouteHistoryImportItem, PageRouteHistoryImportResult,
    PageRouteHistoryImportService,
};
pub use schedule::{
    MAX_PAGE_PUBLISH_JOB_ATTEMPTS, MAX_PAGE_PUBLISH_JOBS_PER_SWEEP, PAGE_PUBLISH_JOB_LEASE_EXPIRED,
    PAGE_PUBLISH_JOB_LEASE_SECS, PAGE_PUBLISH_SCHEDULE_NOT_CANCELABLE,
    PAGE_PUBLISH_SCHEDULE_NOT_FOUND, PAGE_PUBLISH_SCHEDULE_TIME_INVALID,
    PAGE_PUBLISH_SWEEP_INTERVAL_SECS, PAGE_SCHEDULED_PUBLISH_WORKER, PagePublishReapOutcome,
    PagePublishScheduler, PagePublishSchedulerMetricsSnapshot, PagePublishSweepOutcome,
};
#[cfg(feature = "runtime")]
pub use schedule_worker::{PageScheduledPublishWorkAdapter, PageScheduledPublishWorkRegistration};
pub(crate) use translation_apply::ApplyExactPageMetadataTranslationInput;

pub(super) const PAGE_KIND: &str = "page";

#[derive(Clone)]
pub struct PageService {
    pub(super) db: DatabaseConnection,
    pub(super) event_bus: TransactionalEventBus,
    pub(super) homepage_channel:
        Option<std::sync::Arc<dyn rustok_channel_ports::ChannelHomepageReadPort>>,
    pub(super) publication_locales: Option<crate::PagePublicationLocales>,
    builder_computations: super::builder_computations::BuilderComputations,
    scenario_release: Option<super::scenario_release_binding::SelectedScenarioRelease>,
    module_settings: Option<rustok_api::SharedStaticModuleSettingsReader>,
    module_settings_tx: Option<rustok_api::SharedStaticModuleSettingsTransactionReader>,
}

impl PageService {
    pub fn new(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        Self {
            db,
            event_bus,
            homepage_channel: None,
            publication_locales: None,
            builder_computations: Default::default(),
            scenario_release: None,
            module_settings: None,
            module_settings_tx: None,
        }
    }

    /// Bind the exact publication snapshot for a mounted read. Authoring and
    /// owner-internal inventory access remain independent.
    pub fn with_publication_locales(mut self, locales: &crate::PagePublicationLocales) -> Self {
        self.publication_locales = Some(locales.clone());
        self
    }

    /// Select static source verification and document rendering independently.
    /// Missing bindings fail only operations that actually need computation.
    pub fn with_builder_computations_host(
        mut self,
        host: Option<&rustok_api::HostRuntimeContext>,
    ) -> Self {
        self.builder_computations =
            super::builder_computations::BuilderComputations::from_host(host);
        self
    }

    /// Bind the trusted native scenario computation selected for this host.
    /// A missing/withdrawn evaluator blocks actual baseline evaluation, not reads or replay.
    pub fn with_scenario_release_host(
        mut self,
        host: Option<&rustok_api::HostRuntimeContext>,
    ) -> Self {
        self.scenario_release = super::scenario_release_binding::selected_scenario_release(host);
        self
    }

    /// Bind ordinary and transactional reads independently. A withheld provider
    /// stays unavailable, even when the host has a database connection.
    pub fn with_module_settings_host(
        mut self,
        host: Option<&rustok_api::HostRuntimeContext>,
    ) -> Self {
        self.module_settings = selected_module_settings(host);
        self.module_settings_tx = host.and_then(|host| {
            host.shared_get::<Option<rustok_api::SharedStaticModuleSettingsTransactionReader>>()
                .unwrap_or_else(|| host.shared_get())
        });
        self
    }

    /// Explicit co-located composition for standalone importers.
    pub fn with_module_settings<R>(mut self, reader: R) -> Self
    where
        R: rustok_api::StaticModuleSettingsReader
            + rustok_api::StaticModuleSettingsTransactionReader
            + 'static,
    {
        let reader = std::sync::Arc::new(reader);
        self.module_settings = Some(rustok_api::SharedStaticModuleSettingsReader(reader.clone()));
        self.module_settings_tx = Some(rustok_api::SharedStaticModuleSettingsTransactionReader(
            reader,
        ));
        self
    }

    pub(crate) fn database(&self) -> &DatabaseConnection {
        &self.db
    }
}

pub(super) struct PageResponseParts {
    pub(super) publication_locales: Option<crate::PagePublicationLocales>,
    pub(super) channel_slugs: Vec<String>,
    pub(super) locale: String,
    pub(super) fallback_locale: Option<String>,
}

#[derive(Clone)]
pub(super) struct PreparedPageBody {
    pub(super) locale: String,
    pub(super) content: String,
    pub(super) format: String,
}

/// The editable copy of one localized page body.
///
/// While a page is published the working copy is the page body draft (the current body stays
/// the public one); every other lifecycle state edits the current body directly.
pub(super) struct WorkingBody {
    pub(super) locale: String,
    pub(super) content: String,
    pub(super) format: String,
    pub(super) updated_at: DateTimeWithTimeZone,
}

impl From<&crate::entities::page_body::Model> for WorkingBody {
    fn from(body: &crate::entities::page_body::Model) -> Self {
        Self {
            locale: body.locale.clone(),
            content: body.content.clone(),
            format: body.format.clone(),
            updated_at: body.updated_at,
        }
    }
}

impl From<&crate::entities::page_body_draft::Model> for WorkingBody {
    fn from(draft: &crate::entities::page_body_draft::Model) -> Self {
        Self {
            locale: draft.locale.clone(),
            content: draft.content.clone(),
            format: draft.format.clone(),
            updated_at: draft.updated_at,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PageTransition {
    Publish,
    Unpublish,
    Archive,
}

impl PageTransition {
    pub(super) fn status(self) -> PageStatus {
        match self {
            Self::Publish => PageStatus::Published,
            Self::Unpublish => PageStatus::Draft,
            Self::Archive => PageStatus::Archived,
        }
    }
}

pub(super) struct ResolvedTranslationRecord<'a> {
    pub(super) translation: Option<&'a page_translation::Model>,
    pub(super) effective_locale: String,
}
