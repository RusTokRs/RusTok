//! Tenant scenario builder. The Workflow journal stays in the operator workspace.
#![recursion_limit = "256"]

mod core;
mod i18n;
mod model;
mod transport;
mod ui;

pub use ui::leptos::AutomationAdmin;

#[cfg(test)]
mod contract_tests;
