//! # RusToK Marketplace Payout Module Implementation
//!
//! Provides `MarketplacePayoutModule` implementing `RusToKModule` and `MigrationSource`.

use async_trait::async_trait;
use rustok_api::Permission;
use rustok_core::{MigrationSource, RusToKModule};
use sea_orm_migration::MigrationTrait;

use crate::migrations;

/// Owns seller payout scheduling and ledger-entry assignment.
pub struct MarketplacePayoutModule;

#[async_trait]
impl RusToKModule for MarketplacePayoutModule {
    fn slug(&self) -> &'static str {
        migrations::MODULE_SLUG
    }

    fn name(&self) -> &'static str {
        "Marketplace Payout"
    }

    fn description(&self) -> &'static str {
        "Marketplace Family seller payout scheduling owner"
    }

    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    fn dependencies(&self) -> &[&'static str] {
        &["marketplace_balance"]
    }

    fn permissions(&self) -> Vec<Permission> {
        vec![
            Permission::ORDERS_READ,
            Permission::ORDERS_LIST,
            Permission::ORDERS_MANAGE,
            Permission::MARKETPLACE_SELLERS_READ,
            Permission::MARKETPLACE_SELLERS_MANAGE,
        ]
    }
}

impl MigrationSource for MarketplacePayoutModule {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations::MarketplacePayoutMigrationSource.migrations()
    }
}
