use async_trait::async_trait;
use rustok_api::Permission;
use rustok_core::module::{HealthStatus, MigrationSource, ModuleKind, RusToKModule};
use rustok_core::{MigrationDependencyDescriptor, ModuleRuntimeExtensions};
use sea_orm_migration::MigrationTrait;

use crate::migrations;

/// Inventory adjustments, availability checks, and stock-level persistence.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InventoryModule;

/// Present only when the actual Inventory module participates in the selected registry.
#[derive(Clone, Copy, Debug)]
pub struct InventoryRuntimeSelected;

impl InventoryModule {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl RusToKModule for InventoryModule {
    fn slug(&self) -> &'static str {
        migrations::MODULE_SLUG
    }

    fn name(&self) -> &'static str {
        "Inventory"
    }

    fn description(&self) -> &'static str {
        "Inventory adjustments, availability checks, and stock-level persistence"
    }

    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    fn kind(&self) -> ModuleKind {
        ModuleKind::Optional
    }

    async fn health(&self) -> HealthStatus {
        HealthStatus::Healthy
    }

    fn dependencies(&self) -> &[&'static str] {
        &["events", "product"]
    }

    fn register_runtime_extensions(
        &self,
        extensions: &mut ModuleRuntimeExtensions,
    ) -> rustok_core::Result<()> {
        extensions.insert(InventoryRuntimeSelected);
        crate::translation_target::declare_stock_location_translation_target_provider_factory(
            extensions,
        )
    }

    fn permissions(&self) -> Vec<Permission> {
        vec![
            Permission::INVENTORY_CREATE,
            Permission::INVENTORY_READ,
            Permission::INVENTORY_UPDATE,
            Permission::INVENTORY_DELETE,
            Permission::INVENTORY_LIST,
            Permission::INVENTORY_MANAGE,
        ]
    }
}

impl MigrationSource for InventoryModule {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations::InventoryMigrationSource.migrations()
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        migrations::InventoryMigrationSource.migration_dependencies()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn inventory_module_metadata_and_traits() {
        let module = InventoryModule::new();
        assert_eq!(module.slug(), "inventory");
        assert_eq!(module.name(), "Inventory");
        assert_eq!(
            module.description(),
            "Inventory adjustments, availability checks, and stock-level persistence"
        );
        assert_eq!(module.version(), env!("CARGO_PKG_VERSION"));
        assert_eq!(module.kind(), ModuleKind::Optional);
        assert_eq!(module.dependencies(), &["events", "product"]);
        assert_eq!(module.health().await, HealthStatus::Healthy);
    }

    #[test]
    fn module_permissions_cover_inventory_lifecycle() {
        let module = InventoryModule::new();
        let perms = module.permissions();
        assert!(perms.contains(&Permission::INVENTORY_CREATE));
        assert!(perms.contains(&Permission::INVENTORY_READ));
        assert!(perms.contains(&Permission::INVENTORY_UPDATE));
        assert!(perms.contains(&Permission::INVENTORY_DELETE));
        assert!(perms.contains(&Permission::INVENTORY_LIST));
        assert!(perms.contains(&Permission::INVENTORY_MANAGE));
    }
}
