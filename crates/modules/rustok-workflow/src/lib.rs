//! # rustok-workflow
//!
//! Visual workflow automation module for the RusToK platform.
//!
//! Provides visual workflow automation — an n8n/Directus Flows-style
//! orchestrator that integrates with the platform's event infrastructure.
//!
//! # Architecture
//!
//! Workflows are triggered by domain events, cron schedules, webhooks, or
//! manually. Each workflow is a linear chain of steps (Phase 1). Steps can
//! perform actions, evaluate conditions, emit new domain events, etc.

#[cfg(feature = "server")]
pub mod controllers;
#[cfg(feature = "server")]
pub mod dto;
#[cfg(feature = "server")]
pub mod entities;
#[cfg(feature = "server")]
pub mod error;
#[cfg(feature = "server")]
pub mod graphql;
#[cfg(feature = "migrations")]
pub mod migration;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "server")]
pub mod module;
#[cfg(feature = "server")]
pub mod ports;
#[cfg(feature = "server")]
pub mod services;
#[cfg(feature = "server")]
pub mod steps;
#[cfg(feature = "server")]
pub mod templates;

#[cfg(feature = "server")]
pub use dto::{
    CreateWorkflowInput, CreateWorkflowStepInput, TriggerConfig, UpdateWorkflowInput,
    UpdateWorkflowStepInput, WorkflowCronReconciliationItem, WorkflowExecutionResponse,
    WorkflowResponse, WorkflowStepExecutionResponse, WorkflowStepResponse, WorkflowSummary,
    WorkflowUnconfirmedExecutionItem, WorkflowVersionDetail, WorkflowVersionSummary,
};
#[cfg(feature = "server")]
pub use error::{WorkflowError, WorkflowResult};
#[cfg(feature = "server")]
pub use graphql::{WorkflowMutation, WorkflowQuery};
#[cfg(feature = "migrations")]
pub use migration::{WorkflowPhase4Migration, WorkflowsMigration};
#[cfg(feature = "server")]
pub use module::WorkflowModule;
#[cfg(feature = "server")]
pub use ports::WorkflowReadPort;
#[cfg(feature = "server")]
pub use services::{
    WorkflowCronScheduler, WorkflowEngine, WorkflowService, WorkflowTriggerHandler,
};
#[cfg(feature = "server")]
pub use steps::{AlloyScriptStep, NotificationSender, NotifyStep, ScriptRunner};
#[cfg(feature = "server")]
pub use templates::{BUILTIN_TEMPLATES, WorkflowTemplate};

#[cfg(test)]
#[cfg(feature = "server")]
mod contract_tests;

#[cfg(test)]
#[cfg(feature = "server")]
mod tests {
    use rustok_core::module::RusToKModule;

    use super::*;

    #[test]
    fn module_metadata() {
        let module = WorkflowModule;
        assert_eq!(module.slug(), "workflow");
        assert_eq!(module.name(), "Workflow");
        assert_eq!(module.version(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn module_permissions() {
        let module = WorkflowModule;
        let perms = module.permissions();
        assert!(
            perms
                .iter()
                .any(|p| p.resource == rustok_api::Resource::Workflows
                    && p.action == rustok_api::Action::Execute)
        );
        assert!(
            perms
                .iter()
                .any(|p| p.resource == rustok_api::Resource::WorkflowExecutions
                    && p.action == rustok_api::Action::List)
        );
    }
}
