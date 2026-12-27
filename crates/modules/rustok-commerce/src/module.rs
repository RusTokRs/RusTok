use async_trait::async_trait;
#[cfg(feature = "marketplace-financial")]
use rustok_core::events::TransactionalEventBus;
use rustok_core::{
    MigrationSource, ModuleEventListenerContext, ModuleEventListenerRegistry, RusToKModule,
};
use rustok_fulfillment_ports::PaidOrderLabelRecoveryPort;
use sea_orm_migration::MigrationTrait;
use std::sync::Arc;

#[cfg(feature = "marketplace-financial")]
use crate::services::MarketplaceFinancialRuntime;
use crate::{migrations, services};

/// Ecommerce umbrella/root module for the commerce family and orchestration surface.
pub struct CommerceModule;

#[async_trait]
impl RusToKModule for CommerceModule {
    fn slug(&self) -> &'static str {
        migrations::MODULE_SLUG
    }

    fn name(&self) -> &'static str {
        "Ecommerce"
    }

    fn description(&self) -> &'static str {
        "Ecommerce umbrella/root module for the commerce family and orchestration surface"
    }

    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    fn dependencies(&self) -> &[&'static str] {
        crate::RUNTIME_DEPENDENCIES
    }

    fn register_runtime_extensions(
        &self,
        extensions: &mut rustok_core::ModuleRuntimeExtensions,
    ) -> rustok_core::Result<()> {
        crate::collection_translation_target::declare_translation_target_factory(extensions)
    }

    fn register_event_listeners(
        &self,
        registry: &mut ModuleEventListenerRegistry,
        ctx: &ModuleEventListenerContext<'_>,
    ) {
        // The coordinator publishes one selected authority for both event and sweep.
        // Explicit absence must never construct a local owner behind that choice.
        if let Some(port) = ctx
            .extensions
            .get::<Option<Arc<dyn PaidOrderLabelRecoveryPort>>>()
            .cloned()
            .flatten()
        {
            registry.register(services::PaidOrderCreateLabelHandler::new(port));
        }

        #[cfg(feature = "marketplace-financial")]
        {
            let Some(financial_runtime) =
                ctx.extensions.get::<MarketplaceFinancialRuntime>().cloned()
            else {
                tracing::warn!(
                    "commerce marketplace-financial capability requires MarketplaceFinancialRuntime in ModuleRuntimeExtensions"
                );
                return;
            };
            let Some(event_bus) = ctx.extensions.get::<TransactionalEventBus>().cloned() else {
                tracing::warn!(
                    "commerce marketplace-financial capability requires TransactionalEventBus in ModuleRuntimeExtensions"
                );
                return;
            };
            registry.register(services::MarketplacePaidOrderFinancialHandler::new(
                ctx.db.clone(),
                event_bus,
                financial_runtime.ledger_port(),
                ctx.extensions
                    .get::<rustok_order::OrderServiceRuntime>()
                    .cloned(),
            ));
        }
    }
}

impl MigrationSource for CommerceModule {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations::CommerceMigrationSource.migrations()
    }

    fn migration_dependencies(&self) -> Vec<rustok_core::MigrationDependencyDescriptor> {
        migrations::CommerceMigrationSource.migration_dependencies()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commerce_module_metadata() {
        let module = CommerceModule;
        assert_eq!(module.slug(), "commerce");
        assert_eq!(module.name(), "Ecommerce");
        assert_eq!(
            module.dependencies(),
            &[
                "cart",
                "product",
                "region",
                "pricing",
                "inventory",
                "order",
                "payment",
                "fulfillment",
            ]
        );
    }
}
