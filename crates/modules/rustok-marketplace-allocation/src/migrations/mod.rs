mod m20260718_000001_create_marketplace_order_allocations;

use sea_orm_migration::MigrationTrait;

/// Canonical owner of these historical migration steps.
pub const MODULE_SLUG: &str = "marketplace_allocation";

/// Historical schema contribution without the allocation runtime.
#[derive(Debug, Default, Clone, Copy)]
pub struct MarketplaceAllocationMigrationSource;

impl rustok_core::MigrationSource for MarketplaceAllocationMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations()
    }
}

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![Box::new(
        m20260718_000001_create_marketplace_order_allocations::Migration,
    )]
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_core::MigrationSource;

    #[test]
    fn preserves_historical_schema_order() {
        let steps = MarketplaceAllocationMigrationSource.migrations();
        let names: Vec<_> = steps.iter().map(|step| step.name()).collect();
        assert_eq!(MODULE_SLUG, "marketplace_allocation");
        assert_eq!(
            names,
            ["m20260718_000001_create_marketplace_order_allocations"]
        );
    }
}
