mod m20260719_000001_create_marketplace_ledger;
mod m20260721_000002_add_reversals_and_seller_balances;
mod m20260721_000003_add_seller_balance_transfers;
mod m20260721_000004_enforce_seller_balance_transfer_immutability;

use sea_orm_migration::MigrationTrait;

/// Canonical owner of these historical migration steps.
pub const MODULE_SLUG: &str = "marketplace_balance";

/// Historical schema contribution without the balance runtime.
#[derive(Debug, Default, Clone, Copy)]
pub struct MarketplaceBalanceMigrationSource;

impl rustok_core::MigrationSource for MarketplaceBalanceMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations()
    }
}

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20260719_000001_create_marketplace_ledger::Migration),
        Box::new(m20260721_000002_add_reversals_and_seller_balances::Migration),
        Box::new(m20260721_000003_add_seller_balance_transfers::Migration),
        Box::new(m20260721_000004_enforce_seller_balance_transfer_immutability::Migration),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_core::MigrationSource;

    #[test]
    fn preserves_historical_schema_order() {
        let steps = MarketplaceBalanceMigrationSource.migrations();
        let names: Vec<_> = steps.iter().map(|step| step.name()).collect();
        assert_eq!(MODULE_SLUG, "marketplace_balance");
        assert_eq!(
            names,
            [
                "m20260719_000001_create_marketplace_ledger",
                "m20260721_000002_add_reversals_and_seller_balances",
                "m20260721_000003_add_seller_balance_transfers",
                "m20260721_000004_enforce_seller_balance_transfer_immutability"
            ]
        );
    }
}
