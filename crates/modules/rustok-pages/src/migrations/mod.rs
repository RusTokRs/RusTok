mod m20260328_000001_create_pages_tables;
mod m20260329_000001_create_page_channel_visibility_table;
mod m20260714_000001_create_page_builder_scenario_baselines;
mod m20260714_000002_add_scenario_baseline_promotion_metadata;
mod m20260718_000002_create_static_landing_artifacts;
mod m20260721_000003_expand_pages_locale_storage_columns;
mod m20260721_000004_enforce_language_agnostic_pages;
mod m20260721_000006_add_static_landing_materialization_evidence;
mod m20260721_000007_create_page_publish_operations;
mod m20260722_000009_create_page_rollback_operations;
mod m20260805_000010_create_page_route_aliases;
mod m20260806_000011_create_page_route_publications;
mod m20260806_000012_create_page_route_history_imports;
mod m20260806_000013_create_page_publish_rebuild_sources;
mod m20260806_000014_add_explicit_artifact_rebuild;
mod m20260806_000014_add_translation_target_support;
mod m20260807_000015_create_page_artifact_binding_replacements;
// Renamed from the July slot it was authored in: the file was never registered, and the composed
// migration plan is name-sorted, so registering the old name would have inserted an entry in the
// middle of the plan instead of appending one.
mod m20261008_000001_create_scenario_baseline_revision_history;
mod m20261009_000001_create_page_body_drafts_and_revisions;
mod m20261009_000002_create_page_publish_jobs;
mod m20261009_000003_create_site_symbols;
mod m20261009_000004_create_page_templates;
mod m20261017_000001_create_page_starters;
mod m20261110_000001_add_page_publish_job_lease_until;
mod m20261114_000001_add_page_starter_revision;
mod m20261123_000001_create_page_document_save_receipts;
mod m20261124_000001_create_page_create_operation_receipts;
mod m20261124_000002_create_page_lifecycle_operation_receipts;
mod m20261208_000001_add_page_publish_retry_not_before;
mod m20261208_000238_replace_page_template_revision;
mod m20261208_000239_order_pages_translation_changes;

use rustok_core::MigrationDependencyDescriptor;
use sea_orm_migration::MigrationTrait;

/// Stable Pages owner slug in the history inventory.
pub const MODULE_SLUG: &str = "pages";

/// Pages schema and release-safety metadata without the application runtime.
pub struct PagesMigrationSource;

impl rustok_core::MigrationSource for PagesMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations()
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        migration_dependencies()
    }

    fn migration_safety_metadata(&self) -> Vec<rustok_core::migrations::MigrationSafetyMetadata> {
        use rustok_core::migrations::{
            MigrationPhaseConstraint, MigrationSafetyClass, MigrationSafetyMetadata,
        };
        let mut layout_revision = MigrationSafetyMetadata::new(
            "m20261208_000238_replace_page_template_revision",
            MigrationSafetyClass::MaintenanceOnly,
            MigrationPhaseConstraint::MaintenanceWindow,
        );
        layout_revision.backfill_required = true;
        vec![layout_revision]
    }
}

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20260328_000001_create_pages_tables::Migration),
        Box::new(m20260329_000001_create_page_channel_visibility_table::Migration),
        Box::new(m20260714_000001_create_page_builder_scenario_baselines::Migration),
        Box::new(m20260714_000002_add_scenario_baseline_promotion_metadata::Migration),
        Box::new(m20260718_000002_create_static_landing_artifacts::Migration),
        Box::new(m20260721_000003_expand_pages_locale_storage_columns::Migration),
        Box::new(m20260721_000004_enforce_language_agnostic_pages::Migration),
        Box::new(m20260721_000006_add_static_landing_materialization_evidence::Migration),
        Box::new(m20260721_000007_create_page_publish_operations::Migration),
        Box::new(m20260722_000009_create_page_rollback_operations::Migration),
        Box::new(m20260805_000010_create_page_route_aliases::Migration),
        Box::new(m20260806_000011_create_page_route_publications::Migration),
        Box::new(m20260806_000012_create_page_route_history_imports::Migration),
        Box::new(m20260806_000013_create_page_publish_rebuild_sources::Migration),
        Box::new(m20260806_000014_add_explicit_artifact_rebuild::Migration),
        Box::new(m20260806_000014_add_translation_target_support::Migration),
        Box::new(m20260807_000015_create_page_artifact_binding_replacements::Migration),
        Box::new(m20261008_000001_create_scenario_baseline_revision_history::Migration),
        Box::new(m20261009_000001_create_page_body_drafts_and_revisions::Migration),
        Box::new(m20261009_000002_create_page_publish_jobs::Migration),
        Box::new(m20261009_000003_create_site_symbols::Migration),
        Box::new(m20261009_000004_create_page_templates::Migration),
        Box::new(m20261017_000001_create_page_starters::Migration),
        Box::new(m20261110_000001_add_page_publish_job_lease_until::Migration),
        Box::new(m20261114_000001_add_page_starter_revision::Migration),
        Box::new(m20261123_000001_create_page_document_save_receipts::Migration),
        Box::new(m20261124_000001_create_page_create_operation_receipts::Migration),
        Box::new(m20261124_000002_create_page_lifecycle_operation_receipts::Migration),
        Box::new(m20261208_000001_add_page_publish_retry_not_before::Migration),
        Box::new(m20261208_000238_replace_page_template_revision::Migration),
        Box::new(m20261208_000239_order_pages_translation_changes::Migration),
    ]
}

pub fn migration_dependencies() -> Vec<MigrationDependencyDescriptor> {
    vec![
        MigrationDependencyDescriptor::new(
            "m20260806_000014_add_translation_target_support",
            vec!["m20260803_000001_create_owner_operation_receipts"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261208_000239_order_pages_translation_changes",
            vec!["m20260806_000014_add_translation_target_support"],
        ),
    ]
}
