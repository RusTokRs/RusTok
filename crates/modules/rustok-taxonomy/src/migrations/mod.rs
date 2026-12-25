mod m20260329_000001_create_taxonomy_tables;
mod m20260711_000001_add_tenant_identity_key;
mod m20260721_000006_expand_taxonomy_locale_storage_columns;
mod m20260803_000007_add_translation_target_support;
mod m20260812_000008_add_route_key_registry;
mod m20260813_000009_remove_term_status;
mod m20260822_000010_create_taxonomy_category_hierarchy;
mod m20260822_000011_create_taxonomy_category_presentations;
mod m20261124_000012_order_taxonomy_translation_changes;
mod m20261215_000013_add_category_media_assignment_slots;
mod m20261215_000014_fence_category_media_assignments;
mod m20261215_000015_reserve_category_media_assignment_ids;
mod m20261215_000016_journal_category_media_retain_attempts;
mod m20261215_000017_fence_category_media_tenant_deletion;
mod m20261215_000018_retire_category_media_retain_attempts;
mod m20261215_000019_record_category_media_retain_cleanup;
mod m20261225_000020_enforce_taxonomy_localized_tenant_identity;

use rustok_core::MigrationDependencyDescriptor;
use sea_orm_migration::MigrationTrait;

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20260329_000001_create_taxonomy_tables::Migration),
        Box::new(m20260711_000001_add_tenant_identity_key::Migration),
        Box::new(m20260721_000006_expand_taxonomy_locale_storage_columns::Migration),
        Box::new(m20260803_000007_add_translation_target_support::Migration),
        Box::new(m20260812_000008_add_route_key_registry::Migration),
        Box::new(m20260813_000009_remove_term_status::Migration),
        Box::new(m20260822_000010_create_taxonomy_category_hierarchy::Migration),
        Box::new(m20260822_000011_create_taxonomy_category_presentations::Migration),
        Box::new(m20261124_000012_order_taxonomy_translation_changes::Migration),
        Box::new(m20261215_000013_add_category_media_assignment_slots::Migration),
        Box::new(m20261215_000014_fence_category_media_assignments::Migration),
        Box::new(m20261215_000015_reserve_category_media_assignment_ids::Migration),
        Box::new(m20261215_000016_journal_category_media_retain_attempts::Migration),
        Box::new(m20261215_000017_fence_category_media_tenant_deletion::Migration),
        Box::new(m20261215_000018_retire_category_media_retain_attempts::Migration),
        Box::new(m20261215_000019_record_category_media_retain_cleanup::Migration),
        Box::new(m20261225_000020_enforce_taxonomy_localized_tenant_identity::Migration),
    ]
}

pub fn migration_dependencies() -> Vec<MigrationDependencyDescriptor> {
    vec![
        MigrationDependencyDescriptor::new(
            "m20260803_000007_add_translation_target_support",
            vec!["m20260803_000001_create_owner_operation_receipts"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260812_000008_add_route_key_registry",
            vec!["m20260803_000007_add_translation_target_support"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260813_000009_remove_term_status",
            vec!["m20260812_000008_add_route_key_registry"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260822_000010_create_taxonomy_category_hierarchy",
            vec!["m20260813_000009_remove_term_status"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260822_000011_create_taxonomy_category_presentations",
            vec!["m20260822_000010_create_taxonomy_category_hierarchy"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261124_000012_order_taxonomy_translation_changes",
            vec!["m20260822_000011_create_taxonomy_category_presentations"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261215_000013_add_category_media_assignment_slots",
            vec!["m20261124_000012_order_taxonomy_translation_changes"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261215_000014_fence_category_media_assignments",
            vec!["m20261215_000013_add_category_media_assignment_slots"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261215_000015_reserve_category_media_assignment_ids",
            vec!["m20261215_000014_fence_category_media_assignments"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261215_000016_journal_category_media_retain_attempts",
            vec!["m20261215_000015_reserve_category_media_assignment_ids"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261215_000017_fence_category_media_tenant_deletion",
            vec!["m20261215_000016_journal_category_media_retain_attempts"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261215_000018_retire_category_media_retain_attempts",
            vec!["m20261215_000017_fence_category_media_tenant_deletion"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261215_000019_record_category_media_retain_cleanup",
            vec!["m20261215_000018_retire_category_media_retain_attempts"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261225_000020_enforce_taxonomy_localized_tenant_identity",
            vec!["m20261215_000019_record_category_media_retain_cleanup"],
        ),
    ]
}

/// Stable owner slug shared by the registry and the migration inventory.
pub const MODULE_SLUG: &str = "taxonomy";

/// Historical schema contribution without loading the runtime.
pub struct TaxonomyMigrationSource;

impl rustok_core::MigrationSource for TaxonomyMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        self::migrations()
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        self::migration_dependencies()
    }
}
