use async_trait::async_trait;
use rustok_core::module::{MigrationSource, ModuleKind, RusToKModule};
use sea_orm_migration::MigrationTrait;

/// Native runtime registration for this owner.
pub struct DigisellerConnectorModule;

#[async_trait]
impl RusToKModule for DigisellerConnectorModule {
    fn slug(&self) -> &'static str {
        "digiseller_connector"
    }

    fn name(&self) -> &'static str {
        "DigiSeller Connector"
    }

    fn description(&self) -> &'static str {
        "Optional DigiSeller channel for Digital Keys"
    }

    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    fn kind(&self) -> ModuleKind {
        ModuleKind::Optional
    }

    fn dependencies(&self) -> &[&'static str] {
        &["digital_key"]
    }
}

impl MigrationSource for DigisellerConnectorModule {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        // Export real owner migrations from src/migrations/mod.rs once the
        // schema and its ordering and safety contracts have been defined.
        Vec::new()
    }
}
