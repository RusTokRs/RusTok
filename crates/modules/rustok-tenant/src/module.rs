use async_trait::async_trait;
use rustok_api::Permission;
use rustok_core::MigrationDependencyDescriptor;
use rustok_core::module::{HealthStatus, MigrationSource, ModuleKind, RusToKModule};
use sea_orm_migration::MigrationTrait;

/// RusToK multi-tenancy lifecycle and tenant-scoped module-state module.
pub struct TenantModule;

impl MigrationSource for TenantModule {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        crate::migrations::migrations()
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        vec![
            MigrationDependencyDescriptor::new(
                "m20260726_000001_enforce_tenant_locale_policy",
                vec!["m20260405_000001_expand_locale_storage_columns"],
            ),
            MigrationDependencyDescriptor::new(
                "m20261102_000002_tenant_identity_keys",
                vec!["m20250101_000001_create_tenants"],
            ),
            MigrationDependencyDescriptor::new(
                "m20261103_000003_tenant_identity_index",
                vec!["m20261102_000002_tenant_identity_keys"],
            ),
            MigrationDependencyDescriptor::new(
                "m20261127_000015_preserve_tenant_uuid",
                vec!["m20261103_000003_tenant_identity_index"],
            ),
            MigrationDependencyDescriptor::new(
                "m20261211_000010_index_active_tenant_uuid_cursor",
                vec!["m20261127_000015_preserve_tenant_uuid"],
            ),
            MigrationDependencyDescriptor::new(
                "m20261225_000010_root_tenant",
                vec!["m20261211_000010_index_active_tenant_uuid_cursor"],
            ),
        ]
    }
}

#[async_trait]
impl RusToKModule for TenantModule {
    fn slug(&self) -> &'static str {
        "tenant"
    }

    fn name(&self) -> &'static str {
        "Tenant"
    }

    fn description(&self) -> &'static str {
        "Multi-tenancy helpers and tenant metadata."
    }

    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    fn kind(&self) -> ModuleKind {
        ModuleKind::Core
    }

    fn register_runtime_extensions(
        &self,
        extensions: &mut rustok_core::ModuleRuntimeExtensions,
    ) -> rustok_core::Result<()> {
        if extensions.contains::<crate::TenantReadFactory<sea_orm::DatabaseConnection>>() {
            return Err(rustok_core::Error::Internal(
                "Duplicate Tenant read factory".into(),
            ));
        }
        extensions.insert(crate::TenantReadFactory(crate::ports::tenant_read_port));
        if !extensions.contains::<rustok_api::JobContextFactory<sea_orm::DatabaseConnection>>() {
            extensions.insert(rustok_api::JobContextFactory(
                crate::ports::job_context_port,
            ));
        }
        if !extensions.contains::<rustok_api::WebhookRouteFactory<sea_orm::DatabaseConnection>>() {
            extensions.insert(rustok_api::WebhookRouteFactory(
                crate::ports::webhook_route_port,
            ));
        }
        Ok(())
    }

    fn permissions(&self) -> Vec<Permission> {
        vec![
            Permission::TENANTS_CREATE,
            Permission::TENANTS_READ,
            Permission::TENANTS_UPDATE,
            Permission::TENANTS_DELETE,
            Permission::TENANTS_LIST,
            Permission::TENANTS_MANAGE,
            Permission::MODULES_READ,
            Permission::MODULES_LIST,
            Permission::MODULES_MANAGE,
        ]
    }

    async fn health(&self) -> HealthStatus {
        HealthStatus::Healthy
    }
}

#[cfg(test)]
mod tenant_read_factory_tests {
    use super::*;

    #[test]
    fn tenant_owner_registers_the_public_read_factory() {
        let extensions = rustok_core::ModuleRegistry::new()
            .register(TenantModule)
            .build_runtime_extensions()
            .unwrap();
        assert!(extensions.contains::<crate::TenantReadFactory<sea_orm::DatabaseConnection>>());
        assert!(
            extensions.contains::<rustok_api::JobContextFactory<sea_orm::DatabaseConnection>>()
        );
        assert!(
            extensions.contains::<rustok_api::WebhookRouteFactory<sea_orm::DatabaseConnection>>()
        );
    }
}
