//! Native runtime module for Ai Order Connector.
//!
//! Business API and persistence are intentionally absent until specified.

#![doc = include_str!("../CRATE_API.md")]

mod integrations;
mod module;

pub use module::AiOrderConnectorModule;

#[cfg(test)]
mod tests;
