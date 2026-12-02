/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use async_trait::async_trait;
use rustok_api::Permission;
use rustok_core::{
    HealthStatus, MigrationDependencyDescriptor, MigrationPhaseConstraint, MigrationSafetyClass,
    MigrationSafetyMetadata, MigrationSource, ModuleKind, ModuleRuntimeExtensions, RusToKModule,
};
use rustok_seo_targets::register_seo_target_provider;
use sea_orm_migration::MigrationTrait;

use crate::{migrations, seo_targets};

/// Typed marker proving that `ProductModule` participated in runtime extension registration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProductRuntimeSelected;

/// Product catalog, variants, translations, options, and publication lifecycle.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProductModule;

impl ProductModule {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl RusToKModule for ProductModule {
    fn slug(&self) -> &'static str {
        "product"
    }

    fn name(&self) -> &'static str {
        "Product"
    }

    fn description(&self) -> &'static str {
        "Product catalog, variants, translations, options, and publication lifecycle"
    }

    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    fn kind(&self) -> ModuleKind {
        ModuleKind::Optional
    }

    fn dependencies(&self) -> &[&'static str] {
        &["taxonomy"]
    }

    fn permissions(&self) -> Vec<Permission> {
        vec![
            Permission::PRODUCTS_CREATE,
            Permission::PRODUCTS_READ,
            Permission::PRODUCTS_UPDATE,
            Permission::PRODUCTS_DELETE,
            Permission::PRODUCTS_LIST,
            Permission::PRODUCTS_MANAGE,
        ]
    }

    async fn health(&self) -> HealthStatus {
        HealthStatus::Healthy
    }

    fn register_runtime_extensions(
        &self,
        extensions: &mut ModuleRuntimeExtensions,
    ) -> rustok_core::Result<()> {
        register_seo_target_provider(extensions, seo_targets::ProductSeoTargetProvider).map_err(
            |error| {
                rustok_core::Error::Validation(format!(
                    "product SEO target registration failed: {error}"
                ))
            },
        )?;
        extensions.insert(ProductRuntimeSelected);
        Ok(())
    }
}

impl MigrationSource for ProductModule {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations::migrations()
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        migrations::migration_dependencies()
    }

    fn migration_safety_metadata(&self) -> Vec<MigrationSafetyMetadata> {
        [
            "m20261109_000040_fix_index_graph_update_trigger",
            "m20261116_000041_move_product_attached_localized_values",
            "m20261202_000050_enforce_product_channel_visibility",
        ]
        .into_iter()
        .map(|migration| {
            MigrationSafetyMetadata::new(
                migration,
                MigrationSafetyClass::MaintenanceOnly,
                MigrationPhaseConstraint::MaintenanceWindow,
            )
        })
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_product_module_metadata() {
        let module = ProductModule;
        assert_eq!(module.slug(), "product");
        assert_eq!(module.name(), "Product");
        assert_eq!(module.kind(), ModuleKind::Optional);
        assert_eq!(module.dependencies(), &["taxonomy"]);
        assert!(!module.permissions().is_empty());
    }

    #[tokio::test]
    async fn test_product_module_health() {
        let module = ProductModule;
        assert_eq!(module.health().await, HealthStatus::Healthy);
    }
}
