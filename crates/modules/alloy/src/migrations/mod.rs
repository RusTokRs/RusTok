mod m20260302_000001_create_scripts;
mod m20260302_000002_create_script_executions;
mod m20260718_000003_create_script_revisions;
mod m20260718_000004_create_script_reviews;
mod m20260718_000005_create_script_test_runs;
mod m20260726_000006_add_execution_evidence;
mod m20260726_000007_add_imported_release_lineage;
mod m20260726_000008_create_release_imports;
mod m20260825_000009_create_component_candidates;
mod m20260913_000010_add_script_presentations;
mod m20260914_000011_add_script_presentation_translation_change_plane;
mod m20261223_000012_add_alloy_cron_cursor;
mod m20261223_000013_create_alloy_cron_reviews;

pub use crate::{ScriptExecutionsMigration, ScriptsMigration};

use rustok_core::MigrationSource;
use sea_orm_migration::MigrationTrait;

pub const MODULE_SLUG: &str = "alloy";

#[derive(Debug, Clone, Copy, Default)]
pub struct AlloyMigrationSource;

impl MigrationSource for AlloyMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations()
    }
}

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20260302_000001_create_scripts::Migration),
        Box::new(m20260302_000002_create_script_executions::Migration),
        Box::new(m20260718_000003_create_script_revisions::Migration),
        Box::new(m20260718_000004_create_script_reviews::Migration),
        Box::new(m20260718_000005_create_script_test_runs::Migration),
        Box::new(m20260726_000006_add_execution_evidence::Migration),
        Box::new(m20260726_000007_add_imported_release_lineage::Migration),
        Box::new(m20260726_000008_create_release_imports::Migration),
        Box::new(m20260825_000009_create_component_candidates::Migration),
        Box::new(m20260913_000010_add_script_presentations::Migration),
        Box::new(m20260914_000011_add_script_presentation_translation_change_plane::Migration),
        Box::new(m20261223_000012_add_alloy_cron_cursor::Migration),
        Box::new(m20261223_000013_create_alloy_cron_reviews::Migration),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_source_preserves_alloy_migration_history() {
        let expected = [
            "m20260302_000001_create_scripts",
            "m20260302_000002_create_script_executions",
            "m20260718_000003_create_script_revisions",
            "m20260718_000004_create_script_reviews",
            "m20260718_000005_create_script_test_runs",
            "m20260726_000006_add_execution_evidence",
            "m20260726_000007_add_imported_release_lineage",
            "m20260726_000008_create_release_imports",
            "m20260825_000009_create_component_candidates",
            "m20260913_000010_add_script_presentations",
            "m20260914_000011_add_script_presentation_translation_change_plane",
            "m20261223_000012_add_alloy_cron_cursor",
            "m20261223_000013_create_alloy_cron_reviews",
        ];
        let migrations = AlloyMigrationSource.migrations();
        assert_eq!(
            migrations
                .iter()
                .map(|migration| migration.name())
                .collect::<Vec<_>>(),
            expected,
        );
        assert!(AlloyMigrationSource.migration_dependencies().is_empty());
    }
}
