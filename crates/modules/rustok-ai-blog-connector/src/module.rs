use async_trait::async_trait;
use rustok_core::module::{MigrationSource, ModuleKind, RusToKModule};
use sea_orm_migration::MigrationTrait;

/// Native runtime registration for this owner.
pub struct AiBlogConnectorModule;

#[async_trait]
impl RusToKModule for AiBlogConnectorModule {
    fn slug(&self) -> &'static str {
        "ai_blog_connector"
    }

    fn name(&self) -> &'static str {
        "AI Blog Connector"
    }

    fn description(&self) -> &'static str {
        "Unpublished editorial draft generation through the Blog owner"
    }

    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    fn kind(&self) -> ModuleKind {
        ModuleKind::Optional
    }

    fn dependencies(&self) -> &[&'static str] {
        &["ai", "blog"]
    }

    fn is_dependency_gated_connector(&self) -> bool {
        true
    }

    fn register_runtime_extensions(
        &self,
        extensions: &mut rustok_core::ModuleRuntimeExtensions,
    ) -> rustok_core::Result<()> {
        use rustok_ai::blog_draft::SharedAiBlogDraftFactory;
        if extensions.contains::<SharedAiBlogDraftFactory>() {
            return Err(rustok_core::Error::Validation(
                "AI Blog draft factory is already registered".to_string(),
            ));
        }
        extensions.insert(SharedAiBlogDraftFactory(
            crate::integrations::embedded_drafts,
        ));
        Ok(())
    }
}

impl MigrationSource for AiBlogConnectorModule {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        // All durable data belongs to Blog.
        Vec::new()
    }
}
