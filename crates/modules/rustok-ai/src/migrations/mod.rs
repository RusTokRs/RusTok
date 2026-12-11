mod m20260710_000001_rig_provider_profiles;
mod m20260712_000001_provider_targets;
mod m20260712_000002_approval_batches;
mod m20260713_000001_agent_control_plane;
mod m20260713_000002_agent_stage_leases;
// Keep the runtime's existing structured-execution fixture entrypoint.
#[doc(hidden)]
pub mod m20260729_000001_structured_execution;

use rustok_core::MigrationSource;
use sea_orm_migration::MigrationTrait;

/// The same canonical identity used by the runtime and composed schema.
pub const MODULE_SLUG: &str = "ai";

/// Owner-owned migration source for the AI capability boundary.
#[derive(Debug, Default, Clone, Copy)]
pub struct AiMigrationSource;

impl MigrationSource for AiMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations()
    }
}

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20260710_000001_rig_provider_profiles::Migration),
        Box::new(m20260712_000001_provider_targets::Migration),
        Box::new(m20260712_000002_approval_batches::Migration),
        Box::new(m20260713_000001_agent_control_plane::Migration),
        Box::new(m20260713_000002_agent_stage_leases::Migration),
        Box::new(m20260729_000001_structured_execution::Migration),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ai_owner_source_preserves_exact_migration_identities() {
        let expected = [
            "m20260710_000001_rig_provider_profiles",
            "m20260712_000001_provider_targets",
            "m20260712_000002_approval_batches",
            "m20260713_000001_agent_control_plane",
            "m20260713_000002_agent_stage_leases",
            "m20260729_000001_structured_execution",
        ];
        let migrations = AiMigrationSource.migrations();
        assert_eq!(
            migrations
                .iter()
                .map(|migration| migration.name())
                .collect::<Vec<_>>(),
            expected,
        );
        assert!(AiMigrationSource.migration_dependencies().is_empty());
    }
}
