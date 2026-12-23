use crate::catalog::BuiltinTenantRbacCatalog;
use async_trait::async_trait;
use rustok_api::{Permission, SharedTenantRbacCatalog};
use rustok_core::module::{
    HealthStatus, MigrationSource, ModuleKind, ModuleRuntimeExtensions, RusToKModule,
};
use rustok_core::{
    MigrationDependencyDescriptor, MigrationPhaseConstraint, MigrationSafetyClass,
    MigrationSafetyMetadata,
};
use sea_orm_migration::MigrationTrait;
use std::sync::Arc;

/// Role-based access control (RBAC) lifecycle and module definition.
pub struct RbacModule;

impl MigrationSource for RbacModule {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(crate::m20260714_900001_enforce_rbac_relation_tenant_integrity::Migration),
            Box::new(crate::m20260714_900002_create_rbac_invalidation_state::Migration),
            Box::new(crate::m20260716_000001_artifact_permission_catalog::Migration),
            Box::new(crate::m20260717_000001_artifact_role_permissions::Migration),
            Box::new(crate::m20260803_000001_canonicalize_artifact_permissions::Migration),
            Box::new(crate::m20260914_000001_localized_presentations::Migration),
            Box::new(crate::m20261127_000001_create_rbac_membership_revision::Migration),
            Box::new(crate::m20261127_000003_create_rbac_role_grant_revision::Migration),
            Box::new(crate::m20261127_000006_fence_rbac_relation_parents::Migration),
            Box::new(crate::m20261127_000012_fence_rbac_invalidation_generation::Migration),
            Box::new(crate::m20261127_000013_preserve_rbac_identity_witnesses::Migration),
            Box::new(crate::m20261127_000016_fence_artifact_catalog_parents::Migration),
            Box::new(crate::m20261127_000017_couple_artifact_grant_generation::Migration),
            Box::new(crate::m20261127_000206_preserve_artifact_operation_witnesses::Migration),
            Box::new(crate::m20261127_000207_couple_static_relation_generation::Migration),
            Box::new(crate::m20261127_000208_fence_static_relation_rowids::Migration),
            Box::new(crate::m20261128_000004_fence_rbac_static_parent_cascades::Migration),
            Box::new(crate::m20261201_000216_fence_static_revision_write_modes::Migration),
            Box::new(crate::m20261201_000222_seal_artifact_release_vocabulary::Migration),
            Box::new(crate::m20261201_000233_verify_relation_generation_successor::Migration),
            Box::new(crate::m20261201_000241_verify_static_relation_revision_successors::Migration),
            Box::new(crate::m20261201_000242_verify_role_identity_revision_successor::Migration),
            Box::new(crate::m20261201_000243_guard_static_parent_identity::Migration),
            Box::new(crate::m20261203_000006_fence_rbac_tenant_parent_cascades::Migration),
            Box::new(crate::m20261210_000002_refresh_rbac_parent_cascade_function::Migration),
            Box::new(crate::m20261211_000001_create_role_assignment_history::Migration),
            Box::new(crate::m20261212_000003_seed_digital_key_secret_grant::Migration),
            Box::new(crate::m20261214_900001_create_rbac_native_role_permissions::Migration),
            Box::new(crate::m20261214_900002_create_rbac_native_grant_operations::Migration),
            Box::new(crate::m20261223_900001_preserve_native_grant_receipts::Migration),
        ]
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        vec![
            MigrationDependencyDescriptor::new(
                crate::m20261210_000002_refresh_rbac_parent_cascade_function::NAME,
                vec!["m20261203_000006_fence_rbac_tenant_parent_cascades"],
            ),
            MigrationDependencyDescriptor::new(
                crate::m20261211_000001_create_role_assignment_history::NAME,
                vec![crate::m20261210_000002_refresh_rbac_parent_cascade_function::NAME],
            ),
            MigrationDependencyDescriptor::new(
                crate::m20261212_000003_seed_digital_key_secret_grant::NAME,
                vec![crate::m20261211_000001_create_role_assignment_history::NAME],
            ),
            MigrationDependencyDescriptor::new(
                crate::m20261214_900001_create_rbac_native_role_permissions::NAME,
                vec![crate::m20261212_000003_seed_digital_key_secret_grant::NAME],
            ),
            MigrationDependencyDescriptor::new(
                crate::m20261214_900002_create_rbac_native_grant_operations::NAME,
                vec![crate::m20261214_900001_create_rbac_native_role_permissions::NAME],
            ),
            MigrationDependencyDescriptor::new(
                crate::m20261223_900001_preserve_native_grant_receipts::NAME,
                vec![crate::m20261214_900002_create_rbac_native_grant_operations::NAME],
            ),
        ]
    }

    fn migration_safety_metadata(&self) -> Vec<MigrationSafetyMetadata> {
        [
            crate::m20261210_000002_refresh_rbac_parent_cascade_function::NAME,
            crate::m20261211_000001_create_role_assignment_history::NAME,
            crate::m20261212_000003_seed_digital_key_secret_grant::NAME,
            crate::m20261214_900001_create_rbac_native_role_permissions::NAME,
            crate::m20261214_900002_create_rbac_native_grant_operations::NAME,
            crate::m20261223_900001_preserve_native_grant_receipts::NAME,
        ]
        .into_iter()
        .map(|name| {
            MigrationSafetyMetadata::new(
                name,
                MigrationSafetyClass::MaintenanceOnly,
                MigrationPhaseConstraint::MaintenanceWindow,
            )
        })
        .collect()
    }
}

#[async_trait]
impl RusToKModule for RbacModule {
    fn slug(&self) -> &'static str {
        "rbac"
    }

    fn name(&self) -> &'static str {
        "RBAC"
    }

    fn description(&self) -> &'static str {
        "Role-based access control helpers."
    }

    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    fn kind(&self) -> ModuleKind {
        ModuleKind::Core
    }

    fn permissions(&self) -> Vec<Permission> {
        vec![
            Permission::SETTINGS_READ,
            Permission::SETTINGS_UPDATE,
            Permission::SETTINGS_MANAGE,
            Permission::LOGS_READ,
            Permission::LOGS_LIST,
        ]
    }

    fn register_runtime_extensions(
        &self,
        extensions: &mut ModuleRuntimeExtensions,
    ) -> rustok_core::Result<()> {
        extensions.insert(SharedTenantRbacCatalog(Arc::new(BuiltinTenantRbacCatalog)));
        Ok(())
    }

    async fn health(&self) -> HealthStatus {
        HealthStatus::Healthy
    }
}
