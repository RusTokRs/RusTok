mod m20260720_000001_create_moderation_core;
mod m20260720_000002_add_active_case_deduplication;
mod m20260723_000003_create_moderation_decision_effects;
mod m20260807_000004_create_moderation_application_operations;

use rustok_core::MigrationDependencyDescriptor;
use sea_orm_migration::MigrationTrait;

/// Stable owner slug shared by the native registry and migration inventory.
pub const MODULE_SLUG: &str = "moderation";

/// The same owner migrations in an independent or historical combined plan.
///
/// The first Moderation migration has no Checkout/Fulfillment table references.
/// The combined plan retains the historical predecessor when that schema is
/// explicitly selected; standalone Content must not acquire it implicitly.
#[derive(Clone, Copy, Debug)]
pub enum ModerationMigrationSource {
    Independent,
    WithCheckoutHistory,
}

impl rustok_core::MigrationSource for ModerationMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations()
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        migration_dependencies_for(*self)
    }
}

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20260720_000001_create_moderation_core::Migration),
        Box::new(m20260720_000002_add_active_case_deduplication::Migration),
        Box::new(m20260723_000003_create_moderation_decision_effects::Migration),
        Box::new(m20260807_000004_create_moderation_application_operations::Migration),
    ]
}

pub fn migration_dependencies() -> Vec<MigrationDependencyDescriptor> {
    migration_dependencies_for(ModerationMigrationSource::Independent)
}

fn migration_dependencies_for(
    source: ModerationMigrationSource,
) -> Vec<MigrationDependencyDescriptor> {
    let first_after = match source {
        ModerationMigrationSource::Independent => vec![],
        ModerationMigrationSource::WithCheckoutHistory => {
            vec!["m20260713_000117_enforce_checkout_fulfillment_identity"]
        }
    };
    vec![
        MigrationDependencyDescriptor::new("m20260720_000001_create_moderation_core", first_after),
        MigrationDependencyDescriptor::new(
            "m20260720_000002_add_active_case_deduplication",
            vec!["m20260720_000001_create_moderation_core"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260723_000003_create_moderation_decision_effects",
            vec!["m20260720_000002_add_active_case_deduplication"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260807_000004_create_moderation_application_operations",
            vec!["m20260723_000003_create_moderation_decision_effects"],
        ),
    ]
}
