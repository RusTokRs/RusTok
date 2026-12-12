mod m20260719_000001_create_marketplace_payouts;

use sea_orm_migration::MigrationTrait;

/// Canonical owner of these historical migration steps.
pub const MODULE_SLUG: &str = "marketplace_payout";

/// Historical schema contribution without the payout runtime.
#[derive(Debug, Default, Clone, Copy)]
pub struct MarketplacePayoutMigrationSource;

impl rustok_core::MigrationSource for MarketplacePayoutMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations()
    }
}

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![Box::new(
        m20260719_000001_create_marketplace_payouts::Migration,
    )]
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_core::MigrationSource;

    #[test]
    fn preserves_historical_schema_order() {
        let steps = MarketplacePayoutMigrationSource.migrations();
        let names: Vec<_> = steps.iter().map(|step| step.name()).collect();
        assert_eq!(MODULE_SLUG, "marketplace_payout");
        assert_eq!(names, ["m20260719_000001_create_marketplace_payouts"]);
    }
}
