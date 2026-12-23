use async_trait::async_trait;
use rustok_core::module::{MigrationSource, ModuleKind, RusToKModule};
use sea_orm_migration::MigrationTrait;

/// Native runtime registration for this owner.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AutomationModule;

impl AutomationModule {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl RusToKModule for AutomationModule {
    fn slug(&self) -> &'static str {
        "automation"
    }

    fn name(&self) -> &'static str {
        "Automation"
    }

    fn description(&self) -> &'static str {
        "Tenant-authored scenarios and integrations powered by Workflow"
    }

    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    fn kind(&self) -> ModuleKind {
        ModuleKind::Optional
    }

    fn dependencies(&self) -> &[&'static str] {
        &["workflow"]
    }

    fn register_runtime_extensions(
        &self,
        extensions: &mut rustok_core::ModuleRuntimeExtensions,
    ) -> rustok_core::Result<()> {
        use crate::steps::{condition::ConditionStep, http::HttpStep, transform::TransformStep};
        use rustok_workflow_ports::StepProviders;
        rustok_workflow_ports::ScenarioAuthor::register(extensions)?;
        StepProviders::register(extensions, ConditionStep)?;
        StepProviders::register(extensions, HttpStep)?;
        StepProviders::register(extensions, TransformStep)
    }
}

impl MigrationSource for AutomationModule {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        Vec::new()
    }
}
