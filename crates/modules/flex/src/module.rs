use async_trait::async_trait;
use rustok_api::Permission;
use rustok_core::{
    MigrationDependencyDescriptor, MigrationSafetyMetadata, MigrationSource, RusToKModule,
};
use sea_orm_migration::MigrationTrait;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FlexModule;

impl FlexModule {
    pub fn new() -> Self {
        Self
    }
}

impl MigrationSource for FlexModule {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        crate::migrations::migrations()
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        crate::migrations::FlexMigrationSource.migration_dependencies()
    }

    fn migration_safety_metadata(&self) -> Vec<MigrationSafetyMetadata> {
        crate::migrations::FlexMigrationSource.migration_safety_metadata()
    }
}

#[async_trait]
impl RusToKModule for FlexModule {
    fn slug(&self) -> &'static str {
        crate::migrations::MODULE_SLUG
    }

    fn name(&self) -> &'static str {
        "Flex"
    }

    fn description(&self) -> &'static str {
        "Capability-only custom fields runtime for attached and standalone extension flows"
    }

    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    fn permissions(&self) -> Vec<Permission> {
        vec![
            Permission::FLEX_SCHEMAS_CREATE,
            Permission::FLEX_SCHEMAS_READ,
            Permission::FLEX_SCHEMAS_UPDATE,
            Permission::FLEX_SCHEMAS_DELETE,
            Permission::FLEX_SCHEMAS_LIST,
            Permission::FLEX_SCHEMAS_MANAGE,
            Permission::FLEX_ENTRIES_CREATE,
            Permission::FLEX_ENTRIES_READ,
            Permission::FLEX_ENTRIES_UPDATE,
            Permission::FLEX_ENTRIES_DELETE,
            Permission::FLEX_ENTRIES_LIST,
            Permission::FLEX_ENTRIES_MANAGE,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_metadata() {
        let module = FlexModule::new();
        assert_eq!(module.slug(), "flex");
        assert_eq!(module.name(), "Flex");
        assert_eq!(
            module.description(),
            "Capability-only custom fields runtime for attached and standalone extension flows"
        );
        assert_eq!(module.version(), env!("CARGO_PKG_VERSION"));
        assert!(
            module
                .permissions()
                .contains(&Permission::FLEX_SCHEMAS_MANAGE)
        );
    }
}
