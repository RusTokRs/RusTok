pub mod m20261029_000001_create_blog_schema;
pub mod m20261030_000001_widen_blog_translation_columns;
pub mod m20261030_000002_add_blog_list_indexes;
pub mod m20261204_000001_guard_blog_storage_identity;
pub mod m20261204_000002_guard_blog_route_target_tenant;
pub mod m20261204_000003_guard_blog_post_route_delete_order;
pub mod m20261204_000004_lock_blog_route_targets;
pub mod m20261204_000005_guard_sqlite_parent_replacements;
pub mod m20261205_000001_add_blog_tag_usage_created_at;
pub mod m20261208_000001_add_blog_comment_projection_revision;
pub mod m20261211_000001_create_blog_scheduled_publish_cursors;

use rustok_core::{MigrationDependencyDescriptor, MigrationSource};
use sea_orm_migration::MigrationTrait;

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20261029_000001_create_blog_schema::Migration),
        Box::new(m20261030_000001_widen_blog_translation_columns::Migration),
        Box::new(m20261030_000002_add_blog_list_indexes::Migration),
        Box::new(m20261204_000001_guard_blog_storage_identity::Migration),
        Box::new(m20261204_000002_guard_blog_route_target_tenant::Migration),
        Box::new(m20261204_000003_guard_blog_post_route_delete_order::Migration),
        Box::new(m20261204_000004_lock_blog_route_targets::Migration),
        Box::new(m20261204_000005_guard_sqlite_parent_replacements::Migration),
        Box::new(m20261205_000001_add_blog_tag_usage_created_at::Migration),
        Box::new(m20261208_000001_add_blog_comment_projection_revision::Migration),
        Box::new(m20261211_000001_create_blog_scheduled_publish_cursors::Migration),
    ]
}

pub fn migration_dependencies() -> Vec<MigrationDependencyDescriptor> {
    vec![
        MigrationDependencyDescriptor::new(
            "m20261029_000001_create_blog_schema",
            vec![
                "m20260711_000001_add_tenant_identity_key",
                "m20260329_000001_create_taxonomy_tables",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20261030_000001_widen_blog_translation_columns",
            vec!["m20261029_000001_create_blog_schema"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261030_000002_add_blog_list_indexes",
            vec!["m20261029_000001_create_blog_schema"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261204_000001_guard_blog_storage_identity",
            vec!["m20261030_000002_add_blog_list_indexes"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261204_000002_guard_blog_route_target_tenant",
            vec!["m20261204_000001_guard_blog_storage_identity"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261204_000003_guard_blog_post_route_delete_order",
            vec!["m20261204_000002_guard_blog_route_target_tenant"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261204_000004_lock_blog_route_targets",
            vec!["m20261204_000003_guard_blog_post_route_delete_order"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261204_000005_guard_sqlite_parent_replacements",
            vec!["m20261204_000004_lock_blog_route_targets"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261205_000001_add_blog_tag_usage_created_at",
            vec!["m20261204_000005_guard_sqlite_parent_replacements"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261208_000001_add_blog_comment_projection_revision",
            vec!["m20261205_000001_add_blog_tag_usage_created_at"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261211_000001_create_blog_scheduled_publish_cursors",
            vec!["m20261208_000001_add_blog_comment_projection_revision"],
        ),
    ]
}

/// Canonical installed-module identity used by both the runtime and inventory.
pub const MODULE_SLUG: &str = "blog";

/// Category settings limit enforced by the baseline schema.
pub const BLOG_CATEGORY_SETTINGS_MAX_BYTES: usize = 64 * 1024;

/// Blog schema contribution without the runtime or UI.
pub struct BlogMigrationSource;

impl MigrationSource for BlogMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations()
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        migration_dependencies()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_contribution_preserves_published_order_and_names() {
        let expected = [
            "m20261029_000001_create_blog_schema",
            "m20261030_000001_widen_blog_translation_columns",
            "m20261030_000002_add_blog_list_indexes",
            "m20261204_000001_guard_blog_storage_identity",
            "m20261204_000002_guard_blog_route_target_tenant",
            "m20261204_000003_guard_blog_post_route_delete_order",
            "m20261204_000004_lock_blog_route_targets",
            "m20261204_000005_guard_sqlite_parent_replacements",
            "m20261205_000001_add_blog_tag_usage_created_at",
            "m20261208_000001_add_blog_comment_projection_revision",
            "m20261211_000001_create_blog_scheduled_publish_cursors",
        ];
        let schema = BlogMigrationSource;
        let migrations = schema.migrations();
        let names = migrations
            .iter()
            .map(|migration| migration.name())
            .collect::<Vec<_>>();
        assert_eq!(names, expected);
        let dependencies = schema.migration_dependencies();
        assert_eq!(dependencies.len(), expected.len());
        assert_eq!(dependencies[0].migration, expected[0]);
        assert_eq!(
            dependencies[0].after,
            [
                "m20260711_000001_add_tenant_identity_key",
                "m20260329_000001_create_taxonomy_tables"
            ],
        );
    }
}
