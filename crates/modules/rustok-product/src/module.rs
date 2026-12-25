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
    HealthStatus, MigrationDependencyDescriptor, MigrationSafetyMetadata, MigrationSource,
    ModuleEventListenerContext, ModuleEventListenerRegistry, ModuleKind, ModuleRuntimeExtensions,
    RusToKModule,
};
use rustok_seo_targets::register_seo_target_provider;
use sea_orm_migration::MigrationTrait;

use crate::{migrations, seo_targets};

pub const PRODUCT_INDEX_REFRESH_TOPIC: &str = "domain";
pub const PRODUCT_INDEX_REFRESH_CONSUMER_GROUP: &str = "rustok-product-index-refresh";
pub const PRODUCT_INDEX_REFRESH_CONSUMER_ENABLED_ENV: &str =
    "RUSTOK_PRODUCT_INDEX_REFRESH_CONSUMER_ENABLED";
pub const PRODUCT_INDEX_REFRESH_CONSUMER: rustok_events::PersistentEventConsumerDeclaration =
    rustok_events::PersistentEventConsumerDeclaration {
        worker: "Product Index refresh consumer",
        topic: PRODUCT_INDEX_REFRESH_TOPIC,
        group: PRODUCT_INDEX_REFRESH_CONSUMER_GROUP,
        enable: rustok_events::ConsumerEnableFlag::DefaultOff {
            name: PRODUCT_INDEX_REFRESH_CONSUMER_ENABLED_ENV,
            extended_boolean: true,
        },
    };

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
        migrations::MODULE_SLUG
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

    fn persistent_event_consumers(
        &self,
    ) -> &'static [rustok_events::PersistentEventConsumerDeclaration] {
        &[PRODUCT_INDEX_REFRESH_CONSUMER]
    }

    fn register_event_listeners(
        &self,
        registry: &mut ModuleEventListenerRegistry,
        context: &ModuleEventListenerContext<'_>,
    ) {
        if let Some(authority) = context
            .extensions
            .get::<Option<crate::services::catalog::ProductBrandLifecycleAuthority>>()
            .and_then(Option::as_ref)
        {
            registry.register(authority.clone());
        }
    }

    fn register_runtime_extensions(
        &self,
        extensions: &mut ModuleRuntimeExtensions,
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
                entity_type: rustok_product_ports::PRODUCT_ENTITY_TYPE,
                resource: None,
                storage: flex_ports::FlexDonorStorage::OwnerLocal,
                versioned: Some(flex_ports::FlexVersionedSchemaDeclaration {
                    definitions_table: "product_field_definitions",
                    revisions_table: "flex_product_attached_schema_revisions",
                }),
            })
            .map_err(|error| rustok_core::Error::Validation(error.to_string()))?;

        register_seo_target_provider(extensions, seo_targets::ProductSeoTargetProvider).map_err(
            |error| {
                rustok_core::Error::Validation(format!(
                    "product SEO target registration failed: {error}"
                ))
            },
        )?;
        extensions.insert(rustok_search_ports::embedded::ProductSearchConsistencyPort(
            std::sync::Arc::new(crate::search_consistency::SearchConsistencyReader),
        ));
        rustok_search_ports::embedded::register_public_search_sources(
            extensions,
            [crate::search_projection::COMMERCE_SEARCH_SOURCE_MODULE],
        )?;
        rustok_search_ports::embedded::register_search_projection_source(
            extensions,
            crate::search_projection::ProductSearchProjectionSourceFactory,
        )?;
        let category_seo: std::sync::Arc<dyn rustok_seo_targets::ProductCategorySeoCopyReader> =
            std::sync::Arc::new(seo_targets::ProductCategorySeoReader);
        extensions.insert(category_seo);
        let category_image: std::sync::Arc<dyn rustok_seo_targets::ProductCategorySeoImageReader> =
            std::sync::Arc::new(seo_targets::ProductCategorySeoReader);
        extensions.insert(category_image);
        extensions.insert(ProductRuntimeSelected);
        Ok(())
    }
}

impl MigrationSource for ProductModule {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations::ProductMigrationSource.migrations()
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        migrations::ProductMigrationSource.migration_dependencies()
    }

    fn migration_safety_metadata(&self) -> Vec<MigrationSafetyMetadata> {
        migrations::ProductMigrationSource.migration_safety_metadata()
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

    #[test]
    fn registers_product_category_seo_reader() {
        let extensions = rustok_core::ModuleRegistry::new()
            .register(ProductModule)
            .build_runtime_extensions()
            .unwrap();
        assert!(
            extensions
                .get::<std::sync::Arc<dyn rustok_seo_targets::ProductCategorySeoCopyReader>>()
                .is_some()
        );
        assert!(
            extensions
                .get::<std::sync::Arc<dyn rustok_seo_targets::ProductCategorySeoImageReader>>()
                .is_some()
        );
    }

    #[tokio::test]
    async fn test_product_module_health() {
        let module = ProductModule;
        assert_eq!(module.health().await, HealthStatus::Healthy);
    }
}
