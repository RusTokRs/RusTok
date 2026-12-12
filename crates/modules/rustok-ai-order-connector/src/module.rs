use async_trait::async_trait;
use rustok_core::module::{MigrationSource, ModuleKind, RusToKModule};
use sea_orm_migration::MigrationTrait;

/// Native runtime registration for this owner.
pub struct AiOrderConnectorModule;

#[async_trait]
impl RusToKModule for AiOrderConnectorModule {
    fn slug(&self) -> &'static str {
        "ai_order_connector"
    }

    fn name(&self) -> &'static str {
        "Ai Order Connector"
    }

    fn description(&self) -> &'static str {
        "Tenant-scoped read-only order status for AI through the Order owner"
    }

    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    fn kind(&self) -> ModuleKind {
        ModuleKind::Optional
    }

    fn dependencies(&self) -> &[&'static str] {
        &["ai", "order"]
    }

    fn is_dependency_gated_connector(&self) -> bool {
        true
    }

    fn register_runtime_extensions(
        &self,
        extensions: &mut rustok_core::ModuleRuntimeExtensions,
    ) -> rustok_core::Result<()> {
        use rustok_ai::order_status_reader::SharedAiOrderStatusReaderFactory;
        if extensions.contains::<SharedAiOrderStatusReaderFactory>() {
            return Err(rustok_core::Error::Validation(
                "AI order status reader factory is already registered".to_string(),
            ));
        }
        extensions.insert(SharedAiOrderStatusReaderFactory(
            crate::integrations::embedded_reader,
        ));
        Ok(())
    }
}

impl MigrationSource for AiOrderConnectorModule {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        // All durable data belongs to Order.
        Vec::new()
    }
}
