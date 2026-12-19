use async_trait::async_trait;
use rustok_core::{
    MigrationSource, ModuleEventListenerContext, ModuleEventListenerRegistry, ModuleKind,
    RusToKModule, module::HealthStatus,
};
use sea_orm::DbBackend;
use sea_orm_migration::MigrationTrait;

use crate::{
    SearchConnectorDescriptor, SearchIngestionHandler, SearchNativeProjectionScopes,
    search_projection_source_registry_from_extensions,
};

/// Core search module that owns engine selection and connector-facing contracts.
pub struct SearchModule;

impl SearchModule {
    pub fn available_engines(&self) -> Vec<SearchConnectorDescriptor> {
        vec![SearchConnectorDescriptor::postgres_default()]
    }
}

impl MigrationSource for SearchModule {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        crate::migrations::migrations()
    }
}

#[async_trait]
impl RusToKModule for SearchModule {
    fn slug(&self) -> &'static str {
        "search"
    }

    fn name(&self) -> &'static str {
        "Search"
    }

    fn description(&self) -> &'static str {
        "Postgres-first search capability with settings-driven engine selection."
    }

    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    fn kind(&self) -> ModuleKind {
        ModuleKind::Core
    }

    fn register_event_listeners(
        &self,
        registry: &mut ModuleEventListenerRegistry,
        ctx: &ModuleEventListenerContext<'_>,
    ) {
        if ctx.db.get_database_backend() != DbBackend::Postgres {
            return;
        }
        let native_scopes = ctx
            .extensions
            .get::<SearchNativeProjectionScopes>()
            .copied()
            .unwrap_or_default();
        let sources = search_projection_source_registry_from_extensions(ctx.extensions);
        let forum_source = sources
            .as_ref()
            .and_then(|s| s.build_with_extensions("forum", ctx.db.clone(), ctx.extensions));
        let blog_source = sources
            .as_ref()
            .and_then(|s| s.build_with_extensions("blog", ctx.db.clone(), ctx.extensions));
        let pages_source = sources
            .as_ref()
            .and_then(|s| s.build_with_extensions("pages", ctx.db.clone(), ctx.extensions));
        let docs_source = sources
            .as_ref()
            .and_then(|s| s.build_with_extensions("docs", ctx.db.clone(), ctx.extensions));
        let additional_sources = sources.as_ref().into_iter().flat_map(|r| {
            r.source_modules().into_iter().filter_map(move |slug| {
                if matches!(
                    slug.as_str(),
                    "blog" | "forum" | "pages" | "docs" | "product" | "content"
                ) {
                    return None;
                }
                r.build_with_extensions(&slug, ctx.db.clone(), ctx.extensions)
            })
        });
        registry.register(
            SearchIngestionHandler::with_all_projection_sources(
                ctx.db.clone(),
                blog_source,
                forum_source,
                pages_source,
                docs_source,
            )
            .with_native_scopes(&ctx.db, native_scopes)
            .with_additional_projection_sources(&ctx.db, additional_sources),
        );
        if let Some(listener) =
            ctx.extensions
                .get::<crate::product_channel_projection::NamedProductSearchEventListener>()
        {
            registry.register_boxed(listener.0.clone());
        }
    }

    async fn health(&self) -> HealthStatus {
        HealthStatus::Degraded
    }
}

#[cfg(test)]
mod tests {
    use super::SearchModule;
    use rustok_core::module::{HealthStatus, RusToKModule};

    #[tokio::test]
    async fn search_module_health_defers_to_host_readiness() {
        assert_eq!(SearchModule.health().await, HealthStatus::Degraded);
    }
}
