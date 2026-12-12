mod shared;

mod m20250130_000015_create_commerce_prices;
mod m20260325_000002_add_decimal_runtime_columns;
mod m20260410_000003_add_price_list_rules;
mod m20260410_000004_add_pricing_channel_scope;
mod m20260411_000005_add_price_list_translations;
mod m20260713_000006_enforce_pricing_money_integrity;
mod m20260912_000007_add_price_list_translation_change_journal;
mod m20261209_000008_order_price_list_translation_change_commits;
mod m20261211_000009_track_base_price_revisions;
mod m20261211_000010_track_pending_base_price_refresh;
mod m20261211_000011_bind_base_price_refresh_scopes;
mod m20261211_000012_bind_base_price_refresh_index_storage;
mod m20261211_000013_schedule_base_price_refresh_sweeps;
mod m20261212_000014_track_base_price_variant_retirement;

use rustok_core::{
    MigrationDependencyDescriptor, MigrationPhaseConstraint, MigrationSafetyClass,
    MigrationSafetyMetadata,
};
use sea_orm_migration::MigrationTrait;

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20250130_000015_create_commerce_prices::Migration),
        Box::new(m20260325_000002_add_decimal_runtime_columns::Migration),
        Box::new(m20260410_000003_add_price_list_rules::Migration),
        Box::new(m20260410_000004_add_pricing_channel_scope::Migration),
        Box::new(m20260411_000005_add_price_list_translations::Migration),
        Box::new(m20260713_000006_enforce_pricing_money_integrity::Migration),
        Box::new(m20260912_000007_add_price_list_translation_change_journal::Migration),
        Box::new(m20261209_000008_order_price_list_translation_change_commits::Migration),
        Box::new(m20261211_000009_track_base_price_revisions::Migration),
        Box::new(m20261211_000010_track_pending_base_price_refresh::Migration),
        Box::new(m20261211_000011_bind_base_price_refresh_scopes::Migration),
        Box::new(m20261211_000012_bind_base_price_refresh_index_storage::Migration),
        Box::new(m20261211_000013_schedule_base_price_refresh_sweeps::Migration),
        Box::new(m20261212_000014_track_base_price_variant_retirement::Migration),
    ]
}

pub fn migration_dependencies() -> Vec<MigrationDependencyDescriptor> {
    vec![
        MigrationDependencyDescriptor::new(
            "m20261211_000011_bind_base_price_refresh_scopes",
            vec!["m20261211_000010_track_pending_base_price_refresh"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261211_000010_track_pending_base_price_refresh",
            vec!["m20261211_000009_track_base_price_revisions"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261211_000009_track_base_price_revisions",
            vec!["m20260713_000006_enforce_pricing_money_integrity"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261209_000008_order_price_list_translation_change_commits",
            vec!["m20260912_000007_add_price_list_translation_change_journal"],
        ),
        MigrationDependencyDescriptor::new(
            "m20250130_000015_create_commerce_prices",
            vec!["m20250130_000014_create_commerce_variants"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260713_000006_enforce_pricing_money_integrity",
            vec![
                "m20250130_000014_create_regions",
                "m20260325_000001_create_channels",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20261211_000012_bind_base_price_refresh_index_storage",
            vec!["m20261211_000011_bind_base_price_refresh_scopes"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261212_000014_track_base_price_variant_retirement",
            vec![
                "m20261211_000010_track_pending_base_price_refresh",
                "m20260731_000004_add_product_index_tombstones",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20261211_000013_schedule_base_price_refresh_sweeps",
            vec!["m20261211_000012_bind_base_price_refresh_index_storage"],
        ),
    ]
}

/// Stable owner slug shared by the registry and the migration inventory.
pub const MODULE_SLUG: &str = "pricing";

/// Historical schema contribution without loading the server feature.
pub struct PricingMigrationSource;

impl rustok_core::MigrationSource for PricingMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        self::migrations()
    }

    fn migration_safety_metadata(&self) -> Vec<MigrationSafetyMetadata> {
        let mut retirement = MigrationSafetyMetadata::new(
            "m20261212_000014_track_base_price_variant_retirement",
            MigrationSafetyClass::MaintenanceOnly,
            MigrationPhaseConstraint::MaintenanceWindow,
        );
        retirement.backfill_required = true;
        vec![retirement]
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        self::migration_dependencies()
    }
}
