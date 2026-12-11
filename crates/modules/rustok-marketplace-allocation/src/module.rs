//! # RusToK Marketplace Allocation Module Implementation
//!
//! Provides `MarketplaceAllocationModule` implementing `RusToKModule` and `MigrationSource`.

use async_trait::async_trait;
use rustok_api::Permission;
use rustok_core::{MigrationSource, RusToKModule};
use sea_orm_migration::MigrationTrait;

use crate::migrations;

/// Owns the immutable seller and listing allocation of every marketplace order line.
pub struct MarketplaceAllocationModule;

#[async_trait]
impl RusToKModule for MarketplaceAllocationModule {
    fn slug(&self) -> &'static str {
        migrations::MODULE_SLUG
    }

    fn name(&self) -> &'static str {
        "Marketplace Allocation"
    }

    fn description(&self) -> &'static str {
        "Marketplace Family order-line seller and listing allocation owner"
    }

    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    fn dependencies(&self) -> &[&'static str] {
        &["marketplace_seller", "marketplace_listing", "order"]
    }

    fn permissions(&self) -> Vec<Permission> {
        vec![
            Permission::ORDERS_READ,
            Permission::ORDERS_LIST,
            Permission::ORDERS_MANAGE,
            Permission::MARKETPLACE_SELLERS_READ,
            Permission::MARKETPLACE_LISTINGS_READ,
        ]
    }
}

impl MigrationSource for MarketplaceAllocationModule {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations::MarketplaceAllocationMigrationSource.migrations()
    }
}
