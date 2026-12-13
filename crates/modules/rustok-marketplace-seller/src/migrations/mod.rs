mod m20260716_000001_create_marketplace_sellers;
mod m20260716_000002_create_seller_command_receipts;
mod m20260718_000003_create_marketplace_seller_events;
mod m20260718_000004_backfill_seller_legacy_prose;
mod m20260721_000005_drop_seller_legacy_prose_columns;
mod m20260913_000006_add_seller_translation_target;
mod m20261209_000007_order_seller_translation_change_commits;
mod m20261212_000008_add_seller_buyer_revision;

use sea_orm_migration::MigrationTrait;

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20260716_000001_create_marketplace_sellers::Migration),
        Box::new(m20260716_000002_create_seller_command_receipts::Migration),
        Box::new(m20260718_000003_create_marketplace_seller_events::Migration),
        Box::new(m20260718_000004_backfill_seller_legacy_prose::Migration),
        Box::new(m20260721_000005_drop_seller_legacy_prose_columns::Migration),
        Box::new(m20260913_000006_add_seller_translation_target::Migration),
        Box::new(m20261209_000007_order_seller_translation_change_commits::Migration),
        Box::new(m20261212_000008_add_seller_buyer_revision::Migration),
    ]
}

/// Stable owner slug shared by the registry and the migration inventory.
pub const MODULE_SLUG: &str = "marketplace_seller";

/// Historical schema contribution without loading the server feature.
pub struct MarketplaceSellerMigrationSource;

impl rustok_core::MigrationSource for MarketplaceSellerMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations()
    }
}
