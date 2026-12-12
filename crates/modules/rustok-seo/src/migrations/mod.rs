mod m20260419_000002_expand_seo_locale_columns;
mod m20260419_000003_create_seo_tables;
mod m20260420_000004_create_seo_bulk_tables;
mod m20260421_000005_create_seo_event_deliveries;
mod m20260602_000006_create_seo_index_tracking;
mod m20260716_000007_add_redirect_cache_cursor_index;
mod m20260724_000008_create_seo_index_repair_jobs;
mod m20260911_000009_add_translation_change_journal;
mod m20260911_000010_add_translation_apply_receipts;
mod m20260930_000011_add_seo_queue_constraints;
mod m20260930_000012_add_seo_tenant_foreign_keys;
mod m20261018_000013_add_seo_bulk_job_skipped_count;
mod m20261201_000014_add_canonical_redirect_receipts;
mod m20261209_000015_order_seo_translation_change_commits;

use sea_orm_migration::prelude::*;

/// Stable owner slug shared by the native registry and migration inventory.
pub const MODULE_SLUG: &str = "seo";

/// Historical schema contribution without loading the server feature.
pub struct SeoMigrationSource;

impl rustok_core::MigrationSource for SeoMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations()
    }
}

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20260419_000002_expand_seo_locale_columns::Migration),
        Box::new(m20260419_000003_create_seo_tables::Migration),
        Box::new(m20260420_000004_create_seo_bulk_tables::Migration),
        Box::new(m20260421_000005_create_seo_event_deliveries::Migration),
        Box::new(m20260602_000006_create_seo_index_tracking::Migration),
        Box::new(m20260716_000007_add_redirect_cache_cursor_index::Migration),
        Box::new(m20260724_000008_create_seo_index_repair_jobs::Migration),
        Box::new(m20260911_000009_add_translation_change_journal::Migration),
        Box::new(m20260911_000010_add_translation_apply_receipts::Migration),
        Box::new(m20260930_000011_add_seo_queue_constraints::Migration),
        Box::new(m20260930_000012_add_seo_tenant_foreign_keys::Migration),
        Box::new(m20261018_000013_add_seo_bulk_job_skipped_count::Migration),
        Box::new(m20261201_000014_add_canonical_redirect_receipts::Migration),
        Box::new(m20261209_000015_order_seo_translation_change_commits::Migration),
    ]
}
