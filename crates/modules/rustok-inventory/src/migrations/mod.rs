mod shared;
mod m20261218_000031_create_inventory_reservation_identities;

mod m20250130_000016_create_commerce_inventory;
mod m20260411_000001_add_stock_location_translations;
mod m20260713_000017_enforce_reservation_identity;
mod m20260713_000018_enforce_inventory_state_invariants;
mod m20260713_000019_reserve_checkout_order_inventory;
mod m20260713_000020_remove_duplicate_checkout_reservation;
mod m20260713_000021_bound_reservation_metadata_and_inactive_locations;
mod m20260713_000022_repair_oversized_reservation_metadata;
mod m20260912_000023_add_stock_location_translation_change_journal;
mod m20261021_000024_create_inventory_return_restocks;
mod m20261101_000025_create_shipment_stock_proofs;
mod m20261101_000026_index_catalog_deletion_history;
mod m20261101_000027_create_inventory_source_history;
mod m20261208_000028_order_stock_location_translation_change_commits;
mod m20261212_000029_index_stock_location_refresh_fanout;
mod m20261212_000030_create_channel_stock_backfills;

use rustok_core::MigrationDependencyDescriptor;
use sea_orm_migration::MigrationTrait;

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20250130_000016_create_commerce_inventory::Migration),
        Box::new(m20260411_000001_add_stock_location_translations::Migration),
        Box::new(m20260713_000017_enforce_reservation_identity::Migration),
        Box::new(m20260713_000018_enforce_inventory_state_invariants::Migration),
        Box::new(m20260713_000019_reserve_checkout_order_inventory::Migration),
        Box::new(m20260713_000020_remove_duplicate_checkout_reservation::Migration),
        Box::new(m20260713_000021_bound_reservation_metadata_and_inactive_locations::Migration),
        Box::new(m20260713_000022_repair_oversized_reservation_metadata::Migration),
        Box::new(m20260912_000023_add_stock_location_translation_change_journal::Migration),
        Box::new(m20261021_000024_create_inventory_return_restocks::Migration),
        Box::new(m20261101_000025_create_shipment_stock_proofs::Migration),
        Box::new(m20261101_000026_index_catalog_deletion_history::Migration),
        Box::new(m20261101_000027_create_inventory_source_history::Migration),
        Box::new(m20261208_000028_order_stock_location_translation_change_commits::Migration),
        Box::new(m20261212_000029_index_stock_location_refresh_fanout::Migration),
        Box::new(m20261212_000030_create_channel_stock_backfills::Migration),
        Box::new(m20261218_000031_create_inventory_reservation_identities::Migration),
    ]
}

pub fn migration_dependencies() -> Vec<MigrationDependencyDescriptor> {
    vec![
        MigrationDependencyDescriptor::new(
            "m20261218_000031_create_inventory_reservation_identities",
            vec!["m20260713_000017_enforce_reservation_identity"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261212_000030_create_channel_stock_backfills",
            vec![
                "m20261101_000027_create_inventory_source_history",
                "m20250101_000001_create_tenants",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20261212_000029_index_stock_location_refresh_fanout",
            vec!["m20250130_000016_create_commerce_inventory"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261208_000028_order_stock_location_translation_change_commits",
            vec!["m20260912_000023_add_stock_location_translation_change_journal"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261101_000027_create_inventory_source_history",
            vec!["m20261101_000026_index_catalog_deletion_history"],
        ),
        MigrationDependencyDescriptor::new(
            "m20261101_000026_index_catalog_deletion_history",
            vec![
                "m20250130_000016_create_commerce_inventory",
                "m20261021_000024_create_inventory_return_restocks",
                "m20261101_000025_create_shipment_stock_proofs",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20250130_000016_create_commerce_inventory",
            vec!["m20250130_000014_create_commerce_variants"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260713_000019_reserve_checkout_order_inventory",
            vec!["m20260325_000101_create_order_tables"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260713_000020_remove_duplicate_checkout_reservation",
            vec![
                "m20260713_000019_reserve_checkout_order_inventory",
                "m20260713_000005_reserve_inventory_on_order_confirmation",
            ],
        ),
        MigrationDependencyDescriptor::new(
            "m20260713_000021_bound_reservation_metadata_and_inactive_locations",
            vec!["m20260713_000020_remove_duplicate_checkout_reservation"],
        ),
        MigrationDependencyDescriptor::new(
            "m20260713_000022_repair_oversized_reservation_metadata",
            vec!["m20260713_000021_bound_reservation_metadata_and_inactive_locations"],
        ),
    ]
}

/// Stable owner slug shared by the registry and the migration inventory.
pub const MODULE_SLUG: &str = "inventory";

/// Historical schema contribution without loading the server feature.
pub struct InventoryMigrationSource;

impl rustok_core::MigrationSource for InventoryMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        self::migrations()
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        self::migration_dependencies()
    }
}
