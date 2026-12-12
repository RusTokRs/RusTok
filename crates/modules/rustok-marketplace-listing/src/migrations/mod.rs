mod m20260716_000001_create_marketplace_listings;
mod m20260717_000002_create_marketplace_listing_events;
mod m20260717_000003_backfill_listing_event_provenance;

use sea_orm_migration::MigrationTrait;

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20260716_000001_create_marketplace_listings::Migration),
        Box::new(m20260717_000002_create_marketplace_listing_events::Migration),
        Box::new(m20260717_000003_backfill_listing_event_provenance::Migration),
    ]
}

/// Stable owner slug shared by the registry and the migration inventory.
pub const MODULE_SLUG: &str = "marketplace_listing";

/// Historical schema contribution without loading the server feature.
pub struct MarketplaceListingMigrationSource;

impl rustok_core::MigrationSource for MarketplaceListingMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        self::migrations()
    }
}
