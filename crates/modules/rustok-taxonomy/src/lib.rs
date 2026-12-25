//! # RusToK Taxonomy Module
//!
//! Provides scope-aware hierarchical taxonomy dictionaries, shared and module-local terms,
//! slug normalization, SEO targets, and multi-locale term translations.

#[cfg(feature = "server")]
mod category_delete;
#[cfg(feature = "server")]
mod category_hierarchy;
#[cfg(feature = "server")]
mod category_media_assignments;
#[cfg(feature = "server")]
mod category_media_audit;
#[cfg(feature = "server")]
mod category_presentation;
#[cfg(feature = "server")]
pub mod dto;
#[cfg(feature = "server")]
mod embedded_owner;
#[cfg(feature = "server")]
pub mod entities;
#[cfg(feature = "server")]
pub mod error;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "server")]
mod module_term_lookup;
#[cfg(feature = "server")]
pub mod module_term_mutation;
#[cfg(feature = "server")]
mod normalization;
#[cfg(feature = "server")]
mod owner_category_hierarchy_mutation;
#[cfg(feature = "server")]
mod owner_category_read;
#[cfg(feature = "server")]
mod owner_category_revision;
#[cfg(feature = "server")]
mod owner_category_route_sync;
#[cfg(feature = "server")]
mod owner_category_sync;
#[cfg(feature = "server")]
mod owner_identity;
#[cfg(feature = "server")]
mod owner_read;
#[cfg(feature = "server")]
mod product_category_parents;
#[cfg(feature = "server")]
mod route_key_registry;
#[cfg(feature = "server")]
pub mod seo_targets;
#[cfg(feature = "server")]
pub mod services;
#[cfg(feature = "server")]
mod term_names;
#[cfg(feature = "server")]
mod translation_evidence;
#[cfg(feature = "server")]
pub mod translation_target;

#[cfg(feature = "server")]
pub use seo_targets::TaxonomyCategorySeoTargetProvider;

#[cfg(feature = "server")]
pub use category_delete::{
    SharedTaxonomyCategoryDeleteCleanupPort, TaxonomyCategoryDeleteCleanupPort,
    delete_module_leaf_category_in_tx,
};
#[cfg(feature = "server")]
pub use category_hierarchy::{MAX_TAXONOMY_CATEGORY_DEPTH, lock_category_hierarchy_writer_in_tx};
#[cfg(feature = "server")]
pub use category_media_assignments::{
    CategoryMediaRetainAttempt, CategoryMediaRetainPage, CategoryMediaRetainState,
    PreparedCategoryMediaAssignments, RetiredCategoryMediaAssignment,
    TaxonomyCategoryMediaCleanupPort,
};
#[cfg(feature = "server")]
pub use category_media_audit::{
    CategoryMediaAuditCursor, CategoryMediaAuditIssue, CategoryMediaAuditIssueKind,
    CategoryMediaAuditPage, CategoryMediaHold, CategoryMediaHoldPage,
    MAX_CATEGORY_MEDIA_AUDIT_PAGE, TaxonomyCategoryMediaAuditPort,
};
#[cfg(feature = "server")]
pub use category_presentation::{
    CategoryMediaBackfillFailure, CategoryMediaBackfillFailureKind, CategoryMediaBackfillPage,
    MAX_CATEGORY_MEDIA_BACKFILL_PAGE, PreparedModuleCategoryImage,
    TAXONOMY_CATEGORY_ICON_KEY_MAX_BYTES, TaxonomyCategoryMediaReferenceValidator,
    TaxonomyCategoryMediaRetentionPort, apply_prepared_category_media_assignments_in_tx,
    apply_prepared_module_category_image_in_tx, normalize_taxonomy_category_color,
    normalize_taxonomy_category_icon_key, verify_prepared_category_media_assignments_in_tx,
};
#[cfg(feature = "server")]
pub use dto::{
    ApplyExactTaxonomyTranslationInput, CreateTaxonomyTermInput, ListTaxonomyTermsFilter,
    ResolveTaxonomyTermInput, SetTaxonomyCategoryPlacementInput,
    SetTaxonomyCategoryPresentationInput, SetTaxonomyModuleCategoryImageInput,
    SetTaxonomyModuleCategoryVisualsInput, TaxonomyCategoryMediaId, TaxonomyCategoryPlacement,
    TaxonomyCategoryPresentation, TaxonomyModuleCategoryImageTarget, TaxonomyScopeType,
    TaxonomyTermKind, TaxonomyTermListItem, TaxonomyTermResponse, TaxonomyTranslationApplyResult,
    UpdateTaxonomyTermInput,
};
#[cfg(feature = "server")]
pub use embedded_owner::{
    EmbeddedTaxonomyOwnerPort, TaxonomyOwnerSnapshot, in_process_taxonomy_owner,
    lock_module_category_revision_in_tx,
};
#[cfg(feature = "server")]
pub use error::{TaxonomyError, TaxonomyResult};
#[cfg(feature = "server")]
pub use module_term_lookup::TaxonomyModuleRouteMatch;
#[cfg(feature = "server")]
pub use module_term_mutation::{
    ModuleTermCreateInput, ModuleTermMutationResult, ModuleTermUpdateInput,
    delete_module_term_in_tx, lock_module_term_in_tx, update_module_term_in_tx,
};
#[cfg(feature = "server")]
pub use normalization::{normalize_term_locale, normalize_term_route_key};
#[cfg(feature = "server")]
pub use owner_category_hierarchy_mutation::{
    delete_module_category_placement_and_compact_in_tx, move_module_category_in_tx,
    reorder_module_category_siblings_in_tx, shift_module_category_siblings_for_insert_in_tx,
};
#[cfg(feature = "server")]
pub use owner_category_read::{TaxonomyOwnerCategory, TaxonomyOwnerCategoryReader};
#[cfg(feature = "server")]
pub use owner_category_revision::{
    MAX_TAXONOMY_CATEGORY_OWNER_PAGE, TaxonomyCategoryOwnerRevision,
    TaxonomyCategoryOwnerRevisionPage, advance_category_owner_revision_in_tx,
    in_process_taxonomy_category_revision_port, list_category_owner_revisions_in,
    load_category_owner_revisions_in, lock_category_owner_revision_in_tx,
};
#[cfg(feature = "server")]
pub use owner_category_route_sync::{
    TaxonomyModuleCategoryLocaleCopy, load_module_category_locale_copy_in_tx,
    sync_module_category_structure_with_owned_copy_in_tx,
    sync_module_category_with_owned_aliases_in_tx,
};
#[cfg(feature = "server")]
pub use owner_category_sync::{
    SyncModuleCategoryInput, SyncModuleCategoryResult, sync_module_category_copy_in_tx,
    sync_module_category_in_tx,
};
#[cfg(feature = "server")]
pub use owner_identity::taxonomy_term_identity_exists;
#[cfg(feature = "server")]
pub use owner_read::{TaxonomyOwnerReader, TaxonomyOwnerTerm, TaxonomyOwnerTermNames};
#[cfg(feature = "server")]
pub use services::TaxonomyService;
#[cfg(feature = "server")]
pub use translation_target::{
    TaxonomyModuleTermTranslationOwner, TaxonomyModuleTermTranslationOwnerRegistry,
    TaxonomyTermTranslationPolicy, TaxonomyTranslationTargetProvider,
};

#[cfg(test)]
#[cfg(feature = "server")]
mod translation_target_tests;

#[cfg(feature = "server")]
pub mod module;
#[cfg(feature = "server")]
pub use module::{TaxonomyCategoryMediaReleaseListener, TaxonomyModule};

#[cfg(test)]
#[cfg(feature = "server")]
mod contract_tests;
