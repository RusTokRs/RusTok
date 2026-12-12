mod m20260718_000001_create_marketplace_commission;

use sea_orm_migration::MigrationTrait;

/// Canonical owner of these historical migration steps.
pub const MODULE_SLUG: &str = "marketplace_commission";

/// Historical schema contribution without the commission runtime.
#[derive(Debug, Default, Clone, Copy)]
pub struct MarketplaceCommissionMigrationSource;

impl rustok_core::MigrationSource for MarketplaceCommissionMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations()
    }
}

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![Box::new(
        m20260718_000001_create_marketplace_commission::Migration,
    )]
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_core::MigrationSource;

    #[test]
    fn preserves_historical_schema_order() {
        let steps = MarketplaceCommissionMigrationSource.migrations();
        let names: Vec<_> = steps.iter().map(|step| step.name()).collect();
        assert_eq!(MODULE_SLUG, "marketplace_commission");
        assert_eq!(names, ["m20260718_000001_create_marketplace_commission"]);
    }
}
