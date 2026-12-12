mod m20260722_000001_create_navigation_tables;
mod m20260803_000017_add_translation_target_support;
mod m20261208_000001_order_navigation_translation_changes;
use rustok_core::MigrationDependencyDescriptor;
use sea_orm_migration::MigrationTrait;
pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20260722_000001_create_navigation_tables::Migration),
        Box::new(m20260803_000017_add_translation_target_support::Migration),
        Box::new(m20261208_000001_order_navigation_translation_changes::Migration),
    ]
}
pub fn migration_dependencies() -> Vec<MigrationDependencyDescriptor> {
    vec![
        MigrationDependencyDescriptor::new(
            "m20260722_000001_create_navigation_tables",
            vec!["m20260325_000001_create_channels"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260803_000017_add_translation_target_support",
            vec!["m20260803_000001_create_owner_operation_receipts"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261208_000001_order_navigation_translation_changes",
            vec!["m20260803_000017_add_translation_target_support"],
        ),
    ]
}

/// Stable owner slug shared by the registry and the migration inventory.
pub const MODULE_SLUG: &str = "navigation";

/// Historical schema contribution without loading the runtime.
pub struct NavigationMigrationSource;

impl rustok_core::MigrationSource for NavigationMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        self::migrations()
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        self::migration_dependencies()
    }
}
