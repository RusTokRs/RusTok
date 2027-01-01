mod m20260716_000000_create_field_definition_cache_generation;
mod m20260822_000001_create_generic_attached_donor_storage;
mod m20260909_000002_add_schema_translation_change_journal;
mod m20260909_000003_add_attached_translation_change_journal;
mod m20260910_000004_add_attached_field_policies;
mod m20260910_000005_add_standalone_translation_change_journal;
mod m20260911_000006_add_standalone_field_policies;
mod m20260911_000007_prune_standalone_field_policies;
mod m20260911_000008_enforce_standalone_field_policy_integrity;
mod m20261219_000002_order_flex_schema_translation_change_commits;
mod m20261219_000003_order_flex_value_translation_change_commits;
mod m20270101_000001_add_flex_definition_command_receipts;

use rustok_core::{
    MigrationDependencyDescriptor, MigrationPhaseConstraint, MigrationSafetyClass,
    MigrationSafetyMetadata, MigrationSource,
};
use sea_orm_migration::MigrationTrait;

pub const MODULE_SLUG: &str = "flex";

#[derive(Debug, Clone, Copy, Default)]
pub struct FlexMigrationSource;

impl MigrationSource for FlexMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations()
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        vec![
            MigrationDependencyDescriptor::new(
                "m20270101_000001_add_flex_definition_command_receipts",
                vec!["m20260716_000000_create_field_definition_cache_generation"],
            ),
            MigrationDependencyDescriptor::new(
                "m20261219_000003_order_flex_value_translation_change_commits",
                vec![
                    "m20260909_000003_add_attached_translation_change_journal",
                    "m20260910_000005_add_standalone_translation_change_journal",
                    "m20261219_000002_order_flex_schema_translation_change_commits",
                ],
            ),
            MigrationDependencyDescriptor::new(
                "m20261219_000002_order_flex_schema_translation_change_commits",
                vec!["m20260909_000002_add_schema_translation_change_journal"],
            ),
            MigrationDependencyDescriptor::new(
                "m20260909_000003_add_attached_translation_change_journal",
                vec![
                    "m20260405_000004_create_flex_attached_localized_values",
                    "m20260822_000001_create_generic_attached_donor_storage",
                ],
            ),
            MigrationDependencyDescriptor::new(
                "m20260910_000005_add_standalone_translation_change_journal",
                vec![
                    "m20260317_000001_create_flex_standalone_tables",
                    "m20260407_000001_split_flex_entry_localized_values",
                ],
            ),
            MigrationDependencyDescriptor::new(
                "m20260911_000006_add_standalone_field_policies",
                vec!["m20260317_000001_create_flex_standalone_tables"],
            ),
        ]
    }

    fn migration_safety_metadata(&self) -> Vec<MigrationSafetyMetadata> {
        vec![
            MigrationSafetyMetadata::new(
                "m20270101_000001_add_flex_definition_command_receipts",
                MigrationSafetyClass::ExpandContract,
                MigrationPhaseConstraint::PreActivation,
            ),
            MigrationSafetyMetadata::new(
                "m20261219_000003_order_flex_value_translation_change_commits",
                MigrationSafetyClass::ExpandContract,
                MigrationPhaseConstraint::PreActivation,
            ),
            MigrationSafetyMetadata::new(
                "m20261219_000002_order_flex_schema_translation_change_commits",
                MigrationSafetyClass::ExpandContract,
                MigrationPhaseConstraint::PreActivation,
            ),
            MigrationSafetyMetadata::new(
                "m20260909_000003_add_attached_translation_change_journal",
                MigrationSafetyClass::ExpandContract,
                MigrationPhaseConstraint::PreActivation,
            ),
            MigrationSafetyMetadata::new(
                "m20260910_000004_add_attached_field_policies",
                MigrationSafetyClass::ExpandContract,
                MigrationPhaseConstraint::PreActivation,
            ),
            MigrationSafetyMetadata::new(
                "m20260910_000005_add_standalone_translation_change_journal",
                MigrationSafetyClass::ExpandContract,
                MigrationPhaseConstraint::PreActivation,
            ),
            MigrationSafetyMetadata::new(
                "m20260911_000006_add_standalone_field_policies",
                MigrationSafetyClass::ExpandContract,
                MigrationPhaseConstraint::PreActivation,
            ),
        ]
    }
}

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20260716_000000_create_field_definition_cache_generation::Migration),
        Box::new(m20260822_000001_create_generic_attached_donor_storage::Migration),
        Box::new(m20260909_000002_add_schema_translation_change_journal::Migration),
        Box::new(m20260909_000003_add_attached_translation_change_journal::Migration),
        Box::new(m20260910_000004_add_attached_field_policies::Migration),
        Box::new(m20260910_000005_add_standalone_translation_change_journal::Migration),
        Box::new(m20260911_000006_add_standalone_field_policies::Migration),
        Box::new(m20260911_000007_prune_standalone_field_policies::Migration),
        Box::new(m20260911_000008_enforce_standalone_field_policy_integrity::Migration),
        Box::new(m20261219_000002_order_flex_schema_translation_change_commits::Migration),
        Box::new(m20261219_000003_order_flex_value_translation_change_commits::Migration),
        Box::new(m20270101_000001_add_flex_definition_command_receipts::Migration),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_source_preserves_flex_migration_history_and_declarations() {
        let expected = [
            "m20260716_000000_create_field_definition_cache_generation",
            "m20260822_000001_create_generic_attached_donor_storage",
            "m20260909_000002_add_schema_translation_change_journal",
            "m20260909_000003_add_attached_translation_change_journal",
            "m20260910_000004_add_attached_field_policies",
            "m20260910_000005_add_standalone_translation_change_journal",
            "m20260911_000006_add_standalone_field_policies",
            "m20260911_000007_prune_standalone_field_policies",
            "m20260911_000008_enforce_standalone_field_policy_integrity",
            "m20261219_000002_order_flex_schema_translation_change_commits",
            "m20261219_000003_order_flex_value_translation_change_commits",
            "m20270101_000001_add_flex_definition_command_receipts",
        ];
        let source = FlexMigrationSource;
        let migrations = source.migrations();
        assert_eq!(
            migrations
                .iter()
                .map(|migration| migration.name())
                .collect::<Vec<_>>(),
            expected,
        );
        let dependencies = source.migration_dependencies();
        assert_eq!(dependencies.len(), 6);
        assert_eq!(
            dependencies
                .iter()
                .map(|entry| entry.after.len())
                .sum::<usize>(),
            10
        );
        let safety = source.migration_safety_metadata();
        assert_eq!(safety.len(), 7);
        assert!(safety.iter().all(|entry| {
            entry.safety_class == MigrationSafetyClass::ExpandContract
                && entry.phase_constraint == MigrationPhaseConstraint::PreActivation
        }));
    }
}
