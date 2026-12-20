mod m20261209_000010_create_accounting_journal;
mod m20261209_000011_create_accounting_document_fields;
mod m20261209_000012_index_accounting_journal;
mod m20261212_000001_add_accounting_journal_initiator;
mod m20261219_000001_add_accounting_journal_operation;
mod m20261220_000001_create_accounting_refund_links;
mod m20261220_000003_create_accounting_settlement_links;
mod m20261220_000005_create_accounting_chargeback_links;

use rustok_core::{
    MigrationDependencyDescriptor, MigrationPhaseConstraint, MigrationSafetyClass,
    MigrationSafetyMetadata, MigrationSource,
};
use sea_orm_migration::MigrationTrait;

const JOURNAL: &str = "m20261209_000010_create_accounting_journal";
const DOCUMENT_FIELDS: &str = "m20261209_000011_create_accounting_document_fields";
const JOURNAL_INDEXES: &str = "m20261209_000012_index_accounting_journal";
const JOURNAL_INITIATOR: &str = "m20261212_000001_add_accounting_journal_initiator";

const JOURNAL_OPERATION: &str = "m20261219_000001_add_accounting_journal_operation";

const REFUND_LINKS: &str = "m20261220_000001_create_accounting_refund_links";

const SETTLEMENT_LINKS: &str = "m20261220_000003_create_accounting_settlement_links";

const CHARGEBACK_LINKS: &str = "m20261220_000005_create_accounting_chargeback_links";

pub struct AccountingMigrationSource;

impl MigrationSource for AccountingMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m20261209_000010_create_accounting_journal::Migration),
            Box::new(m20261209_000011_create_accounting_document_fields::Migration),
            Box::new(m20261209_000012_index_accounting_journal::Migration),
            Box::new(m20261212_000001_add_accounting_journal_initiator::Migration),
            Box::new(m20261219_000001_add_accounting_journal_operation::Migration),
            Box::new(m20261220_000001_create_accounting_refund_links::Migration),
            Box::new(m20261220_000003_create_accounting_settlement_links::Migration),
            Box::new(m20261220_000005_create_accounting_chargeback_links::Migration),
        ]
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        vec![
            MigrationDependencyDescriptor::new(JOURNAL, vec!["m20250101_000001_create_tenants"]),
            MigrationDependencyDescriptor::new(DOCUMENT_FIELDS, vec![JOURNAL]),
            MigrationDependencyDescriptor::new(JOURNAL_INDEXES, vec![JOURNAL]),
            MigrationDependencyDescriptor::new(JOURNAL_INITIATOR, vec![JOURNAL]),
            MigrationDependencyDescriptor::new(JOURNAL_OPERATION, vec![JOURNAL_INITIATOR]),
            MigrationDependencyDescriptor::new(REFUND_LINKS, vec![JOURNAL_OPERATION]),
            MigrationDependencyDescriptor::new(SETTLEMENT_LINKS, vec![REFUND_LINKS]),
            MigrationDependencyDescriptor::new(CHARGEBACK_LINKS, vec![SETTLEMENT_LINKS]),
        ]
    }

    fn migration_safety_metadata(&self) -> Vec<MigrationSafetyMetadata> {
        [
            JOURNAL,
            DOCUMENT_FIELDS,
            JOURNAL_INDEXES,
            JOURNAL_INITIATOR,
            JOURNAL_OPERATION,
            REFUND_LINKS,
            SETTLEMENT_LINKS,
            CHARGEBACK_LINKS,
        ]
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

/// Stable owner slug shared by the registry and the migration inventory.
pub const MODULE_SLUG: &str = "accounting";
