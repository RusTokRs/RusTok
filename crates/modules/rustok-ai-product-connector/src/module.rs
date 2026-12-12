use async_trait::async_trait;
use rustok_core::module::{MigrationSource, ModuleKind, RusToKModule};
use sea_orm_migration::MigrationTrait;

/// Native runtime registration for this owner.
pub struct AiProductConnectorModule;

#[async_trait]
impl RusToKModule for AiProductConnectorModule {
    fn slug(&self) -> &'static str {
        "ai_product_connector"
    }

    fn name(&self) -> &'static str {
        "Ai Product Connector"
    }

    fn description(&self) -> &'static str {
        "Tenant-scoped AI catalogue enrichment and localized copy through Product"
    }

    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    fn kind(&self) -> ModuleKind {
        ModuleKind::Optional
    }

    fn dependencies(&self) -> &[&'static str] {
        &["ai", "product"]
    }

    fn is_dependency_gated_connector(&self) -> bool {
        true
    }

    fn register_runtime_extensions(
        &self,
        extensions: &mut rustok_core::ModuleRuntimeExtensions,
    ) -> rustok_core::Result<()> {
        use rustok_ai::product_catalog::SharedAiProductCatalogFactory;
        if extensions.contains::<SharedAiProductCatalogFactory>() {
            return Err(rustok_core::Error::Validation(
                "AI product catalog factory is already registered".to_string(),
            ));
        }
        extensions.insert(SharedAiProductCatalogFactory(
            crate::integrations::catalog_access,
        ));
        Ok(())
    }
}

impl MigrationSource for AiProductConnectorModule {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        // All durable data belongs to Product.
        Vec::new()
    }
}
