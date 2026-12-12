mod m20260914_000001_create_product_relations;
mod m20260921_000002_enforce_product_foreign_keys;
mod m20261017_000003_enforce_relation_positions;
mod m20261017_000005_remove_redundant_product_tenant_key;

use rustok_core::MigrationDependencyDescriptor;
use sea_orm_migration::MigrationTrait;

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20260914_000001_create_product_relations::Migration),
        Box::new(m20260921_000002_enforce_product_foreign_keys::Migration),
        Box::new(m20261017_000003_enforce_relation_positions::Migration),
        Box::new(m20261017_000005_remove_redundant_product_tenant_key::Migration),
    ]
}

pub fn migration_dependencies() -> Vec<MigrationDependencyDescriptor> {
    vec![
        MigrationDependencyDescriptor::new(
            "m20260914_000001_create_product_relations",
            vec!["m20250130_000012_create_commerce_products"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261017_000005_remove_redundant_product_tenant_key",
            vec!["m20261017_000003_enforce_relation_positions"],
        ),
    ]
}

/// Stable owner slug shared by the registry and the migration inventory.
pub const MODULE_SLUG: &str = "product_relations";

/// Historical schema contribution without loading the server feature.
pub struct ProductRelationsMigrationSource;

impl rustok_core::MigrationSource for ProductRelationsMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        self::migrations()
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        self::migration_dependencies()
    }
}
