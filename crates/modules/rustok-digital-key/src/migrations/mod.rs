mod m20261209_000001_create_digital_key_stock;
mod m20261210_000001_add_invoice_sales_channel;
mod m20261210_000002_add_invoice_paid_at;
mod m20261212_000002_create_digital_key_unit_disclosures;
mod m20261219_000002_create_digital_key_posting_queue;
mod m20261219_000003_create_digital_key_financial_facts;
mod m20261220_000002_create_digital_key_settlements;
mod m20261220_000004_create_digital_key_chargebacks;
mod m20261220_000006_create_digital_key_chargeback_recoveries;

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
            Box::new(m20261219_000002_create_digital_key_posting_queue::Migration),
            Box::new(m20261219_000003_create_digital_key_financial_facts::Migration),
            Box::new(m20261220_000002_create_digital_key_settlements::Migration),
            Box::new(m20261220_000004_create_digital_key_chargebacks::Migration),
            Box::new(m20261220_000006_create_digital_key_chargeback_recoveries::Migration),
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
            MigrationDependencyDescriptor::new(
                "m20261219_000002_create_digital_key_posting_queue",
                vec!["m20261209_000001_create_digital_key_stock"],
            ),
            MigrationDependencyDescriptor::new(
                "m20261219_000003_create_digital_key_financial_facts",
                vec!["m20261210_000002_add_invoice_paid_at"],
            ),
            MigrationDependencyDescriptor::new(
                "m20261220_000002_create_digital_key_settlements",
                vec!["m20261219_000003_create_digital_key_financial_facts"],
            ),
            MigrationDependencyDescriptor::new(
                "m20261220_000004_create_digital_key_chargebacks",
                vec!["m20261220_000002_create_digital_key_settlements"],
            ),
            MigrationDependencyDescriptor::new(
                "m20261220_000006_create_digital_key_chargeback_recoveries",
                vec!["m20261220_000004_create_digital_key_chargebacks"],
            ),
        ]
    }
    fn migration_safety_metadata(&self) -> Vec<rustok_core::MigrationSafetyMetadata> {
        [
            "m20261209_000001_create_digital_key_stock",
            "m20261210_000001_add_invoice_sales_channel",
            "m20261210_000002_add_invoice_paid_at",
            "m20261212_000002_create_digital_key_unit_disclosures",
            "m20261219_000002_create_digital_key_posting_queue",
            "m20261219_000003_create_digital_key_financial_facts",
            "m20261220_000002_create_digital_key_settlements",
            "m20261220_000004_create_digital_key_chargebacks",
            "m20261220_000006_create_digital_key_chargeback_recoveries",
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
