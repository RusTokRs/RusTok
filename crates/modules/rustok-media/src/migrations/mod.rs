mod m20260722_000001_create_media_lifecycle;
mod m20260726_000002_add_media_translation_revision;
mod m20260727_000003_create_media_translation_changes;
mod m20260916_000004_add_media_owner_module;
mod m20260924_000005_add_media_asset_reference_holds;
mod m20261208_000006_order_media_translation_changes;
mod m20261211_000007_create_media_object_write_intents;
mod m20261211_000008_add_media_attempt_fences;
mod m20261212_000009_bind_media_upload_owner;
mod m20261215_000010_fence_taxonomy_reference_tenant_deletion;
mod m20261215_000011_fence_retired_taxonomy_reference_generations;

use rustok_core::{MigrationDependencyDescriptor, MigrationSource};
use sea_orm_migration::{MigrationTrait, MigratorTrait};

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        migrations()
    }
}

/// Stable module ownership shared by the runtime and migration inventory.
pub const MODULE_SLUG: &str = "media";

/// Historical schema contribution without the domain runtime.
pub struct MediaMigrationSource;

impl MigrationSource for MediaMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations()
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        migration_dependencies()
    }
}

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20260722_000001_create_media_lifecycle::Migration),
        Box::new(m20260726_000002_add_media_translation_revision::Migration),
        Box::new(m20260727_000003_create_media_translation_changes::Migration),
        Box::new(m20260916_000004_add_media_owner_module::Migration),
        Box::new(m20260924_000005_add_media_asset_reference_holds::Migration),
        Box::new(m20261208_000006_order_media_translation_changes::Migration),
        Box::new(m20261211_000007_create_media_object_write_intents::Migration),
        Box::new(m20261211_000008_add_media_attempt_fences::Migration),
        Box::new(m20261212_000009_bind_media_upload_owner::Migration),
        Box::new(m20261215_000010_fence_taxonomy_reference_tenant_deletion::Migration),
        Box::new(m20261215_000011_fence_retired_taxonomy_reference_generations::Migration),
    ]
}

pub fn migration_dependencies() -> Vec<MigrationDependencyDescriptor> {
    vec![
        MigrationDependencyDescriptor::new(
            "m20260722_000001_create_media_lifecycle",
            vec![
                "m20250101_000001_create_tenants",
                "m20250101_000002_create_users",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20261215_000010_fence_taxonomy_reference_tenant_deletion",
            vec!["m20261212_000009_bind_media_upload_owner"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261215_000011_fence_retired_taxonomy_reference_generations",
            vec!["m20261215_000010_fence_taxonomy_reference_tenant_deletion"],
        ),
    ]
}
