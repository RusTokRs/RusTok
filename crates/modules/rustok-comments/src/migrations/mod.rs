mod m20260328_000001_create_comments_tables;
mod m20260721_000007_expand_comment_locale_storage_columns;
mod m20260723_000008_repair_comment_thread_counters;
mod m20260723_000009_add_comment_thread_identity_locks;
mod m20261204_000001_add_comment_revision;
mod m20261211_000002_add_comment_thread_status_revision;

use sea_orm_migration::MigrationTrait;

/// Stable owner slug shared by the native registry and migration inventory.
pub const MODULE_SLUG: &str = "comments";

/// Historical schema contribution without loading the server feature.
pub struct CommentsMigrationSource;

impl rustok_core::MigrationSource for CommentsMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations()
    }
}

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20260328_000001_create_comments_tables::Migration),
        Box::new(m20260721_000007_expand_comment_locale_storage_columns::Migration),
        Box::new(m20260723_000008_repair_comment_thread_counters::Migration),
        Box::new(m20260723_000009_add_comment_thread_identity_locks::Migration),
        Box::new(m20261204_000001_add_comment_revision::Migration),
        Box::new(m20261211_000002_add_comment_thread_status_revision::Migration),
    ]
}
