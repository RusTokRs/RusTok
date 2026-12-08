//! # rustok-mcp-admin
//!
//! Leptos admin UI package for the `rustok-mcp` control plane.
//!
//! Exposes MCP tool registry inspection, server configuration, resource views,
//! and prompt templates for platform operators.

mod access;
pub mod core;
pub mod transport;
pub mod ui;

pub use access::{McpAdminRoute, mcp_admin_nav};
pub use ui::McpAdmin;

#[cfg(test)]
mod contract_tests;
