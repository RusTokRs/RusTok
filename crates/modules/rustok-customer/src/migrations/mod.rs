mod m20260325_000103_create_customers_table;
mod m20260713_000104_enforce_customer_identity;
mod m20260721_000105_expand_customer_locale_contract;

use sea_orm_migration::MigrationTrait;

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20260325_000103_create_customers_table::Migration),
        Box::new(m20260713_000104_enforce_customer_identity::Migration),
        Box::new(m20260721_000105_expand_customer_locale_contract::Migration),
    ]
}

/// Stable owner slug shared by the registry and the migration inventory.
pub const MODULE_SLUG: &str = "customer";

/// Historical schema contribution without loading the runtime.
pub struct CustomerMigrationSource;

impl rustok_core::MigrationSource for CustomerMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        self::migrations()
    }
}
