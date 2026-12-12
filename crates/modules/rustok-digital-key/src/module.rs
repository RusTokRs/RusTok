use async_trait::async_trait;
use rustok_api::Permission;
use rustok_core::module::{MigrationSource, ModuleKind, RusToKModule};
use sea_orm_migration::MigrationTrait;

/// Native runtime registration for this owner.
pub struct DigitalKeyModule;

#[async_trait]
impl RusToKModule for DigitalKeyModule {
    fn slug(&self) -> &'static str {
        "digital_key"
    }

    fn name(&self) -> &'static str {
        "Digital Keys"
    }

    fn description(&self) -> &'static str {
        "Encrypted digital product keys, stock accounting, and external fulfillment intake"
    }

    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    fn kind(&self) -> ModuleKind {
        ModuleKind::Optional
    }

    fn permissions(&self) -> Vec<Permission> {
        vec![
            Permission::DIGITAL_KEYS_CREATE,
            Permission::DIGITAL_KEYS_READ,
            Permission::DIGITAL_KEYS_UPDATE,
            Permission::DIGITAL_KEYS_EXECUTE,
            Permission::DIGITAL_KEYS_RESOLVE,
            Permission::DIGITAL_KEYS_MANAGE,
            Permission::DIGITAL_KEY_SECRETS_READ,
            Permission::DIGITAL_KEY_SECRETS_MANAGE,
        ]
    }
}

impl MigrationSource for DigitalKeyModule {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        crate::migrations::DigitalKeyMigrationSource.migrations()
    }

    fn migration_dependencies(&self) -> Vec<rustok_core::MigrationDependencyDescriptor> {
        crate::migrations::DigitalKeyMigrationSource.migration_dependencies()
    }
    fn migration_safety_metadata(&self) -> Vec<rustok_core::MigrationSafetyMetadata> {
        crate::migrations::DigitalKeyMigrationSource.migration_safety_metadata()
    }
}
