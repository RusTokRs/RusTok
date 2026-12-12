mod m20261209_000001_create_digital_key_stock;
mod m20261210_000001_add_invoice_sales_channel;
mod m20261210_000002_add_invoice_paid_at;
mod m20261212_000002_create_digital_key_unit_disclosures;

use rustok_core::{MigrationDependencyDescriptor, MigrationSource};
use sea_orm_migration::MigrationTrait;

/// Schema contribution for the composed migrator.
pub struct DigitalKeyMigrationSource;

impl MigrationSource for DigitalKeyMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m20261209_000001_create_digital_key_stock::Migration),
            Box::new(m20261210_000001_add_invoice_sales_channel::Migration),
            Box::new(m20261210_000002_add_invoice_paid_at::Migration),
            Box::new(m20261212_000002_create_digital_key_unit_disclosures::Migration),
        ]
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        vec![
            MigrationDependencyDescriptor::new(
                "m20261209_000001_create_digital_key_stock",
                vec!["m20250101_000001_create_tenants"],
            ),
            MigrationDependencyDescriptor::new(
                "m20261210_000001_add_invoice_sales_channel",
                vec!["m20261209_000001_create_digital_key_stock"],
            ),
            MigrationDependencyDescriptor::new(
                "m20261210_000002_add_invoice_paid_at",
                vec!["m20261210_000001_add_invoice_sales_channel"],
            ),
            MigrationDependencyDescriptor::new(
                "m20261212_000002_create_digital_key_unit_disclosures",
                vec!["m20261209_000001_create_digital_key_stock"],
            ),
        ]
    }
    fn migration_safety_metadata(&self) -> Vec<rustok_core::MigrationSafetyMetadata> {
        [
            "m20261209_000001_create_digital_key_stock",
            "m20261210_000001_add_invoice_sales_channel",
            "m20261210_000002_add_invoice_paid_at",
            "m20261212_000002_create_digital_key_unit_disclosures",
        ]
        .into_iter()
        .map(|name| {
            rustok_core::MigrationSafetyMetadata::new(
                name,
                rustok_core::MigrationSafetyClass::AdditiveOnly,
                rustok_core::MigrationPhaseConstraint::PreActivation,
            )
        })
        .collect()
    }
}
