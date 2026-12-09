mod m20261209_000010_create_accounting_journal;
mod m20261209_000011_create_accounting_document_fields;

use rustok_core::{
    MigrationDependencyDescriptor, MigrationPhaseConstraint, MigrationSafetyClass,
    MigrationSafetyMetadata, MigrationSource,
};
use sea_orm_migration::MigrationTrait;

const JOURNAL: &str = "m20261209_000010_create_accounting_journal";
const DOCUMENT_FIELDS: &str = "m20261209_000011_create_accounting_document_fields";

pub struct AccountingMigrationSource;

impl MigrationSource for AccountingMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m20261209_000010_create_accounting_journal::Migration),
            Box::new(m20261209_000011_create_accounting_document_fields::Migration),
        ]
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        vec![
            MigrationDependencyDescriptor::new(JOURNAL, vec!["m20250101_000001_create_tenants"]),
            MigrationDependencyDescriptor::new(DOCUMENT_FIELDS, vec![JOURNAL]),
        ]
    }

    fn migration_safety_metadata(&self) -> Vec<MigrationSafetyMetadata> {
        [JOURNAL, DOCUMENT_FIELDS]
            .into_iter()
            .map(|migration| {
                MigrationSafetyMetadata::new(
                    migration,
                    MigrationSafetyClass::AdditiveOnly,
                    MigrationPhaseConstraint::PreActivation,
                )
            })
            .collect()
    }
}
