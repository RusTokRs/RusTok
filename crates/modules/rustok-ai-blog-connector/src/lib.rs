//! Native runtime module for AI Blog Connector.
//!
//! Bridges AI draft generation to the Blog owner without owning Blog data.

#![doc = include_str!("../CRATE_API.md")]

mod integrations;
mod module;

pub use module::AiBlogConnectorModule;

#[cfg(test)]
mod tests;
