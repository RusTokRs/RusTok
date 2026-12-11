use async_trait::async_trait;
use rustok_core::module::{MigrationSource, ModuleKind, RusToKModule};
use sea_orm_migration::MigrationTrait;

/// Native runtime registration for this owner.
pub struct AiMediaConnectorModule;

#[async_trait]
impl RusToKModule for AiMediaConnectorModule {
    fn slug(&self) -> &'static str {
        "ai_media_connector"
    }

    fn name(&self) -> &'static str {
        "Ai Media Connector"
    }

    fn description(&self) -> &'static str {
        "Tenant-scoped storage for AI-generated images through the Media owner"
    }

    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    fn kind(&self) -> ModuleKind {
        ModuleKind::Optional
    }

    fn dependencies(&self) -> &[&'static str] {
        &["ai", "media"]
    }

    fn is_dependency_gated_connector(&self) -> bool {
        true
    }

    fn register_runtime_extensions(
        &self,
        extensions: &mut rustok_core::ModuleRuntimeExtensions,
    ) -> rustok_core::Result<()> {
        use rustok_ai::generated_image_sink::SharedGeneratedImageSinkFactory;
        if extensions.contains::<SharedGeneratedImageSinkFactory>() {
            return Err(rustok_core::Error::Validation(
                "AI generated image sink factory is already registered".to_string(),
            ));
        }
        extensions.insert(SharedGeneratedImageSinkFactory(
            crate::integrations::embedded_sink,
        ));
        Ok(())
    }
}

impl MigrationSource for AiMediaConnectorModule {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        // All durable data belongs to Media.
        Vec::new()
    }
}
