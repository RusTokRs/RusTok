//! Native runtime module for DigiSeller Connector.
//!
//! Business API and persistence are intentionally absent until specified.

#![doc = include_str!("../CRATE_API.md")]

mod module;

pub use module::DigisellerConnectorModule;

#[cfg(test)]
mod tests;
