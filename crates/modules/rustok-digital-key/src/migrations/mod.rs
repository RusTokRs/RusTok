mod m20261209_000001_create_digital_key_stock;

use rustok_core::{MigrationDependencyDescriptor, MigrationSource};
use sea_orm_migration::MigrationTrait;

/// Schema contribution for the composed migrator.
pub struct DigitalKeyMigrationSource;

impl MigrationSource for DigitalKeyMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        vec![Box::new(
            m20261209_000001_create_digital_key_stock::Migration,
        )]
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        vec![MigrationDependencyDescriptor::new(
            "m20261209_000001_create_digital_key_stock",
            vec!["m20250101_000001_create_tenants"],
        )]
    }
    fn migration_safety_metadata(&self) -> Vec<rustok_core::MigrationSafetyMetadata> {
        vec![rustok_core::MigrationSafetyMetadata::new(
            "m20261209_000001_create_digital_key_stock",
            rustok_core::MigrationSafetyClass::AdditiveOnly,
            rustok_core::MigrationPhaseConstraint::PreActivation,
        )]
    }
}
