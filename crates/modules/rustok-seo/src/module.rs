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
    HealthStatus, MigrationSource, ModuleEventListenerContext, ModuleEventListenerRegistry,
    ModuleKind, RusToKModule,
};
use sea_orm_migration::MigrationTrait;

use crate::migrations;
use crate::services;

/// SEO runtime, metadata, redirects, sitemaps, and robots module.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SeoModule;

impl SeoModule {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl RusToKModule for SeoModule {
    fn slug(&self) -> &'static str {
        migrations::MODULE_SLUG
    }

    fn name(&self) -> &'static str {
        "SEO"
    }

    fn description(&self) -> &'static str {
        "SEO metadata, routing resolution, redirects, sitemaps, and robots runtime"
    }

    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    fn kind(&self) -> ModuleKind {
        ModuleKind::Optional
    }

    fn dependencies(&self) -> &[&'static str] {
        &["content"]
    }

    fn register_runtime_extensions(
        &self,
        extensions: &mut rustok_core::ModuleRuntimeExtensions,
    ) -> rustok_core::Result<()> {
        crate::services::declare_translation_target_factory(extensions)
    }

    fn permissions(&self) -> Vec<Permission> {
        vec![
            Permission::SEO_READ,
            Permission::SEO_UPDATE,
            Permission::SEO_PUBLISH,
            Permission::SEO_GENERATE,
            Permission::SEO_MANAGE,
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
        let Some(event_bus) = ctx
            .extensions
            .get::<rustok_core::events::TransactionalEventBus>()
            .cloned()
        else {
            tracing::error!("SEO redirect handler requires the host-selected Events writer");
            return;
        };
        let seo_registry = ctx
            .extensions
            .get::<rustok_seo_targets::SeoTargetRegistry>()
            .cloned()
            .unwrap_or_default();

        registry.register(services::SeoCanonicalUrlRedirectHandler::new(
            ctx.db.clone(),
            event_bus,
            std::sync::Arc::new(seo_registry),
        ));
    }
}

impl MigrationSource for SeoModule {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations::SeoMigrationSource.migrations()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_seo_module_metadata() {
        let module = SeoModule;
        assert_eq!(module.slug(), "seo");
        assert_eq!(module.name(), "SEO");
        assert_eq!(module.kind(), ModuleKind::Optional);
        assert_eq!(module.dependencies(), &["content"]);
        assert!(!module.permissions().is_empty());
        assert!(!module.migrations().is_empty());
    }

    #[tokio::test]
    async fn test_seo_module_health() {
        let module = SeoModule;
        assert_eq!(module.health().await, HealthStatus::Healthy);
    }
}
