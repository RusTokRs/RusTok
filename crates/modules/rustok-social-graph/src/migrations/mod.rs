mod m20260723_000001_create_social_graph_relations;
mod m20260725_000002_add_follow_relation_kind;
mod m20260726_000003_create_command_receipts;
mod m20260727_000004_create_index_dlq_receipts;
mod m20261211_000050_record_index_source_completions;
mod m20261211_000051_bind_index_source_routes;
mod m20261211_000052_record_index_source_route_adoptions;
mod m20261211_000053_record_index_source_admission_changes;
mod m20261211_000054_record_index_source_drain_observations;
mod m20261211_000055_record_index_source_successors;
mod m20261211_000056_record_index_source_target_admissions;
mod m20261211_000057_record_index_source_transitions;

use rustok_core::MigrationDependencyDescriptor;
use sea_orm_migration::MigrationTrait;

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20260723_000001_create_social_graph_relations::Migration),
        Box::new(m20260725_000002_add_follow_relation_kind::Migration),
        Box::new(m20260726_000003_create_command_receipts::Migration),
        Box::new(m20260727_000004_create_index_dlq_receipts::Migration),
        Box::new(m20261211_000050_record_index_source_completions::Migration),
        Box::new(m20261211_000051_bind_index_source_routes::Migration),
        Box::new(m20261211_000052_record_index_source_route_adoptions::Migration),
        Box::new(m20261211_000053_record_index_source_admission_changes::Migration),
        Box::new(m20261211_000054_record_index_source_drain_observations::Migration),
        Box::new(m20261211_000055_record_index_source_successors::Migration),
        Box::new(m20261211_000056_record_index_source_target_admissions::Migration),
        Box::new(m20261211_000057_record_index_source_transitions::Migration),
    ]
}

pub fn migration_dependencies() -> Vec<MigrationDependencyDescriptor> {
    vec![
        MigrationDependencyDescriptor::new(
            "m20260723_000001_create_social_graph_relations",
            vec!["m20250101_000002_create_users"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260725_000002_add_follow_relation_kind",
            vec!["m20260723_000001_create_social_graph_relations"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260726_000003_create_command_receipts",
            vec!["m20260725_000002_add_follow_relation_kind"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260727_000004_create_index_dlq_receipts",
            vec!["m20260726_000003_create_command_receipts"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261211_000050_record_index_source_completions",
            vec!["m20260727_000004_create_index_dlq_receipts"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261211_000051_bind_index_source_routes",
            vec!["m20261211_000050_record_index_source_completions"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261211_000052_record_index_source_route_adoptions",
            vec!["m20261211_000051_bind_index_source_routes"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261211_000053_record_index_source_admission_changes",
            vec!["m20261211_000052_record_index_source_route_adoptions"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261211_000054_record_index_source_drain_observations",
            vec!["m20261211_000053_record_index_source_admission_changes"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261211_000055_record_index_source_successors",
            vec!["m20261211_000054_record_index_source_drain_observations"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261211_000056_record_index_source_target_admissions",
            vec!["m20261211_000055_record_index_source_successors"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261211_000057_record_index_source_transitions",
            vec!["m20261211_000056_record_index_source_target_admissions"],
        ),
    ]
}

/// Stable owner slug shared by the registry and the migration inventory.
pub const MODULE_SLUG: &str = "social_graph";

/// Historical schema contribution without loading the runtime.
pub struct SocialGraphMigrationSource;

impl rustok_core::MigrationSource for SocialGraphMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        self::migrations()
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        self::migration_dependencies()
    }
}
