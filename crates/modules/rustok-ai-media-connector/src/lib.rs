//! Native runtime module for Ai Media Connector.
//!
//! Business API and persistence are intentionally absent until specified.

#![doc = include_str!("../CRATE_API.md")]

mod integrations;
mod module;

pub use module::AiMediaConnectorModule;

#[cfg(test)]
mod tests;
