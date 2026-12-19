//! # rustok-page-builder-admin
//!
//! SSR-first Leptos visual authoring surface and canvas controller for the RusToK Page Builder.
//!
//! ## Responsibilities & Guarantees
//!
//! - **Strict FFA Separation**: Canvas controllers, intent dispatchers, property editors, and draft session backends
//!   maintain strict isolation between presentation view-models and UI framework runtimes.
//! - **Isolated Preview Canvas**: Sandboxed iframe with instrumented postMessage communication, sequence validation,
//!   and coordinate mapping for drag-and-drop, selection, and hover overlays.
//! - **Multi-Profile Persistence**: Durable SSR draft sessions supporting file-based, distributed KV, and in-memory stores.
//! - **Capability-Aware Authoring**: Dynamic palette, asset provider, and consumer property validation.

// The WASM build lays out deeply nested Leptos hydration futures.
#![recursion_limit = "512"]

#[cfg(test)]
mod context_contract;
#[cfg(test)]
mod contract_tests;
#[cfg(test)]
mod ssr_accessibility_evidence_tests;
#[cfg(test)]
mod ssr_actions_forms_browser_tests;
#[cfg(test)]
mod ssr_assets_browser_tests;
#[cfg(test)]
mod ssr_control_contract_tests;
#[cfg(test)]
mod ssr_page_forms_browser_tests;

pub mod asset_provider;
pub mod browser_intent;
mod capability_access;
pub mod consumer_properties;
pub mod contribution_host;
pub mod core;
pub mod draft_session;
pub mod editor;
mod i18n;
mod model;
mod palette_access;
pub mod provider_status;
pub mod publish_scenario_selection;
pub mod transport;
pub mod ui;

pub const BROWSER_CAPABILITY_DENIAL_CODE: &str = "FLY_CAPABILITY_DENIED";

pub use asset_provider::{
    AssetProviderError, AssetProviderItem, AssetProviderLibraryFuture, AssetProviderLibraryPage,
    AssetProviderPort, AssetProviderUploadFuture, RUSTOK_MEDIA_ASSET_PROVIDER,
    builtin_asset_provider_definitions, media_provider_asset_value,
};
pub use browser_intent::{
    BrowserIntentDispatchError, BrowserIntentDispatchResult, BrowserIntentEffect,
    dispatch_browser_intent,
};
pub use capability_access::{
    BrowserCapabilityAccessError, BrowserCapabilityDenial, CapabilityFailure,
    browser_capability_denial, validate_browser_capability_access,
};
pub use consumer_properties::{
    CONSUMER_PROPERTY_CONTRACT_INVALID, CONSUMER_PROPERTY_EDITOR_UNAVAILABLE,
    CONSUMER_PROPERTY_SAVE_FAILED, ConsumerPropertyEditorError, ConsumerPropertyEditorPort,
    ConsumerPropertyEditorRuntime, ConsumerPropertyEditorSchema, ConsumerPropertyEditorSnapshot,
    ConsumerPropertyFieldDescriptor, ConsumerPropertyFieldKind, ConsumerPropertyLoadFuture,
    ConsumerPropertySaveFuture, ConsumerPropertySaveReceipt,
    PAGE_BUILDER_CONSUMER_PROPERTIES_FORMAT, SaveConsumerPropertiesInput,
};
pub use contribution_host::{
    PageBuilderContributionHostContext, PageBuilderContributionHostExtension,
    PageBuilderContributionPreviewError, PageBuilderContributionPreviewFuture,
    PageBuilderContributionPreviewPort, PageBuilderContributionPreviewRequest,
    PageBuilderContributionPropertyError, PageBuilderContributionPropertyIssue,
    PageBuilderContributionPropertyPort, PageBuilderContributionPropertySchema,
    PageBuilderContributionPropertySchemaFuture, PageBuilderContributionPropertySchemaRequest,
    PageBuilderContributionPropertyValidation, PageBuilderContributionPropertyValidationFuture,
    PageBuilderContributionPropertyValidationRequest, PageBuilderRegistryInstaller,
};
pub use core::{EditorSessionAction, EditorSessionEffect, EditorSessionState, gate_error_message};
pub use draft_session::{
    DRAFT_SESSION_DIR_ENV, DRAFT_SESSION_RECORD_FORMAT, DraftSessionKvDriver, DraftSessionOwner,
    DurableSsrDraftSessionStore, ExternalKvDraftSessionBackend, FileSsrDraftSessionStore,
    InMemorySsrDraftSessionStore, MAX_DRAFT_OPERATION_RECEIPT_BYTES,
    MAX_DRAFT_OPERATION_RECEIPTS_PER_SESSION, MAX_DRAFT_SESSION_RECORD_BYTES,
    MAX_DRAFT_SESSIONS_PER_OWNER, MemoryKvDriver, PersistentDraftSessionBackend,
    PersistentDraftSessionRecord, SsrDraftOperationCommit, SsrDraftOperationReceipt,
    SsrDraftRenderBinding, SsrDraftSessionError, SsrDraftSessionSnapshot, SsrDraftSessionStore,
};
pub use editor::{ConsumerPropertiesPanel, PageBuilderCapabilityExecution};
pub use model::{AdminCanvasController, AdminCanvasEffect, AdminCanvasError, SaveAttempt};
pub use palette_access::{
    browser_palette_block_id, dispatch_browser_intent_with_palette_access,
    validate_browser_palette_access,
};
pub use provider_status::{PageBuilderAdminProviderState, PageBuilderAdminProviderStatus};
pub use publish_scenario_selection::{
    PAGE_BUILDER_PUBLISH_SCENARIO_SELECTION_FORMAT, PublishScenarioSelectionError,
    load_publish_scenario_selection, publish_scenario_selection_key, resolve_publish_scenario,
    save_publish_scenario_selection,
};
pub use transport::{
    PageBuilderAdminFacade, PageBuilderAdminFacadeError, PageBuilderAdminFacadeFuture,
};
pub use ui::leptos::{
    PageBuilderAdmin, PageBuilderAdminHostContext, PageBuilderAdminWithController,
};
