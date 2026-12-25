/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::Permission;
use rustok_core::{
    HealthStatus, MigrationDependencyDescriptor, MigrationSource, ModuleEventListenerContext,
    ModuleEventListenerRegistry, ModuleKind, ModuleRuntimeExtensions, RusToKModule,
    events::EventHandler,
};
use sea_orm_migration::MigrationTrait;

use crate::{migrations, seo_targets};

/// Deployment-admitted bridge to the Media owner. Taxonomy registers the
/// listener through the ordinary module registry, never a second dispatcher.
#[derive(Clone)]
pub struct TaxonomyCategoryMediaReleaseListener(Arc<dyn EventHandler>);

impl TaxonomyCategoryMediaReleaseListener {
    pub fn new(handler: Arc<dyn EventHandler>) -> Self {
        Self(handler)
    }
}

/// Scope-aware taxonomy dictionary for shared and module-local terms.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TaxonomyModule;

impl TaxonomyModule {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl RusToKModule for TaxonomyModule {
    fn slug(&self) -> &'static str {
        crate::migrations::MODULE_SLUG
    }

    fn name(&self) -> &'static str {
        "Taxonomy"
    }

    fn description(&self) -> &'static str {
        "Scope-aware taxonomy dictionary for shared and module-local terms"
    }

    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    fn kind(&self) -> ModuleKind {
        ModuleKind::Optional
    }

    fn dependencies(&self) -> &[&'static str] {
        &["events"]
    }

    fn permissions(&self) -> Vec<Permission> {
        vec![
            Permission::TAXONOMY_CREATE,
            Permission::TAXONOMY_READ,
            Permission::TAXONOMY_UPDATE,
            Permission::TAXONOMY_DELETE,
            Permission::TAXONOMY_LIST,
            Permission::TAXONOMY_MANAGE,
        ]
    }

    async fn health(&self) -> HealthStatus {
        HealthStatus::Healthy
    }

    fn register_event_listeners(
        &self,
        registry: &mut ModuleEventListenerRegistry,
        ctx: &ModuleEventListenerContext<'_>,
    ) {
        if let Some(listener) = ctx.extensions.get::<TaxonomyCategoryMediaReleaseListener>() {
            registry.register_boxed(listener.0.clone());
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
                entity_type: rustok_taxonomy_ports::TAXONOMY_CATEGORY_ENTITY_TYPE,
                resource: None,
                storage: flex_ports::FlexDonorStorage::FlexValues,
                versioned: None,
            })
            .map_err(|error| rustok_core::Error::Validation(error.to_string()))?;

        rustok_seo_targets::register_seo_target_provider(
            extensions,
            seo_targets::TaxonomyCategorySeoTargetProvider,
        )
        .map_err(|error| {
            rustok_core::Error::Validation(format!(
                "taxonomy SEO target registration failed: {error}"
            ))
        })?;
        Ok(())
    }
}

impl MigrationSource for TaxonomyModule {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations::TaxonomyMigrationSource.migrations()
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        migrations::TaxonomyMigrationSource.migration_dependencies()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::{Action, Resource};

    #[test]
    fn test_taxonomy_module_metadata() {
        let module = TaxonomyModule;
        assert_eq!(module.slug(), "taxonomy");
        assert_eq!(module.name(), "Taxonomy");
        assert_eq!(module.kind(), ModuleKind::Optional);
        assert_eq!(module.dependencies(), &["events"]);
        assert!(!module.permissions().is_empty());
        assert!(!module.migrations().is_empty());
    }

    #[tokio::test]
    async fn test_taxonomy_module_health() {
        let module = TaxonomyModule;
        assert_eq!(module.health().await, HealthStatus::Healthy);
    }

    #[test]
    fn module_permissions_cover_term_crud() {
        let module = TaxonomyModule;
        let permissions = module.permissions();

        assert!(permissions.contains(&Permission::new(Resource::Taxonomy, Action::Create)));
        assert!(permissions.contains(&Permission::new(Resource::Taxonomy, Action::Read)));
        assert!(permissions.contains(&Permission::new(Resource::Taxonomy, Action::Update)));
        assert!(permissions.contains(&Permission::new(Resource::Taxonomy, Action::Delete)));
        assert!(permissions.contains(&Permission::new(Resource::Taxonomy, Action::List)));
        assert!(permissions.contains(&Permission::new(Resource::Taxonomy, Action::Manage)));
    }
}
