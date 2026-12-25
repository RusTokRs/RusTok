use async_trait::async_trait;
use rustok_api::Permission;
use rustok_core::{MigrationSource, RusToKModule};
use sea_orm_migration::MigrationTrait;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AccountingModule;

#[async_trait]
impl RusToKModule for AccountingModule {
    fn slug(&self) -> &'static str {
        crate::migrations::MODULE_SLUG
    }

    fn name(&self) -> &'static str {
        "Accounting"
    }

    fn description(&self) -> &'static str {
        "Universal double-entry General Ledger, Chart of Accounts, and Posting Rules"
    }

    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    fn kind(&self) -> rustok_core::module::ModuleKind {
        rustok_core::module::ModuleKind::Optional
    }

    fn register_runtime_extensions(
        &self,
        extensions: &mut rustok_core::ModuleRuntimeExtensions,
    ) -> rustok_core::Result<()> {
        let owner = extensions.registering_module_slug().ok_or_else(|| {
            rustok_core::Error::Validation(
                "Flex donor registration requires a selected module".into(),
            )
        })?;
        extensions
            .get_or_insert_with(flex_ports::FlexDonorRegistry::default)
            .declare(flex_ports::FlexDonorDescriptor {
                owner,
                entity_type: rustok_accounting_ports::ACCOUNTING_DOCUMENT_ENTITY_TYPE,
                resource: Some(rustok_api::Resource::Accounting),
                storage: flex_ports::FlexDonorStorage::OwnerAnnotations,
                versioned: None,
            })
            .map_err(|error| rustok_core::Error::Validation(error.to_string()))?;
        Ok(())
    }

    fn permissions(&self) -> Vec<Permission> {
        vec![
            Permission::ACCOUNTING_READ,
            Permission::ACCOUNTING_UPDATE,
            Permission::ACCOUNTING_MANAGE,
        ]
    }

    async fn health(&self) -> rustok_core::module::HealthStatus {
        rustok_core::module::HealthStatus::Healthy
    }
}

impl MigrationSource for AccountingModule {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        crate::migrations::AccountingMigrationSource.migrations()
    }

    fn migration_dependencies(&self) -> Vec<rustok_core::MigrationDependencyDescriptor> {
        crate::migrations::AccountingMigrationSource.migration_dependencies()
    }

    fn migration_safety_metadata(&self) -> Vec<rustok_core::MigrationSafetyMetadata> {
        crate::migrations::AccountingMigrationSource.migration_safety_metadata()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::default_constructed_unit_structs)]
    fn test_accounting_module_metadata_and_traits() {
        let module = AccountingModule::default();
        assert_eq!(module.slug(), "accounting");
        assert_eq!(module.name(), "Accounting");
        assert_eq!(
            module.description(),
            "Universal double-entry General Ledger, Chart of Accounts, and Posting Rules"
        );
        assert!(!module.version().is_empty());
        assert!(module.dependencies().is_empty());
        assert_eq!(module.kind(), rustok_core::module::ModuleKind::Optional);
        assert!(
            module
                .permissions()
                .contains(&Permission::ACCOUNTING_MANAGE)
        );
        assert_eq!(
            module
                .migrations()
                .iter()
                .map(|migration| migration.name())
                .collect::<Vec<_>>(),
            [
                "m20261209_000010_create_accounting_journal",
                "m20261209_000011_create_accounting_document_fields",
                "m20261209_000012_index_accounting_journal",
                "m20261212_000001_add_accounting_journal_initiator",
                "m20261219_000001_add_accounting_journal_operation",
                "m20261220_000001_create_accounting_refund_links",
                "m20261220_000003_create_accounting_settlement_links",
                "m20261220_000005_create_accounting_chargeback_links",
            ],
        );

        let cloned = module;
        assert_eq!(module, cloned);
    }
}
