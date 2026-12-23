//! # RusToK Marketplace Seller Module Implementation
//!
//! Provides `MarketplaceSellerModule` implementing `RusToKModule` and `MigrationSource`.

use async_trait::async_trait;
use rustok_api::Permission;
use rustok_core::{MigrationSource, RusToKModule};
use sea_orm_migration::MigrationTrait;

use crate::migrations;

/// Seller identity, lifecycle, onboarding, and membership owner for the
/// Marketplace Family.
pub struct MarketplaceSellerModule;

#[async_trait]
impl RusToKModule for MarketplaceSellerModule {
    fn slug(&self) -> &'static str {
        migrations::MODULE_SLUG
    }

    fn name(&self) -> &'static str {
        "Marketplace Seller"
    }

    fn description(&self) -> &'static str {
        "Marketplace Family seller identity, lifecycle, onboarding, and membership owner"
    }

    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    fn dependencies(&self) -> &[&'static str] {
        &["events"]
    }

    fn register_runtime_extensions(
        &self,
        extensions: &mut rustok_core::ModuleRuntimeExtensions,
    ) -> rustok_core::Result<()> {
        crate::translation_target::declare_translation_target_factory(extensions)
    }

    fn permissions(&self) -> Vec<Permission> {
        vec![
            Permission::MARKETPLACE_SELLERS_CREATE,
            Permission::MARKETPLACE_SELLERS_READ,
            Permission::MARKETPLACE_SELLERS_UPDATE,
            Permission::MARKETPLACE_SELLERS_DELETE,
            Permission::MARKETPLACE_SELLERS_LIST,
            Permission::MARKETPLACE_SELLERS_MANAGE,
        ]
    }
}

impl MigrationSource for MarketplaceSellerModule {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations::MarketplaceSellerMigrationSource.migrations()
    }
}
