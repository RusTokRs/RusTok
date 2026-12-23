//! User-authored scenarios, templates and integration steps for Workflow.
#![doc = include_str!("../CRATE_API.md")]

pub use rustok_workflow_ports::{WorkflowError, error};
pub mod graphql;
mod module;
pub mod steps;
pub mod templates;
pub mod webhook;
pub use module::AutomationModule;

#[cfg(test)]
mod tests;
