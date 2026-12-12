//! # RusToK AI Athanor
//!
//! First-party Athanor library integration for the RusToK AI retrieval boundary.
//!
//! The graph viewer works independently. Enable `rag` here to implement
//! `rustok_ai::RagRetrievalPort` and `rustok_ai::RagIngestionPort`.

#[cfg(test)]
mod contract_tests;

#[cfg(feature = "rag")]
mod adapter;

#[cfg(feature = "rag")]
pub use adapter::{ATHANOR_SOURCE_ID, AthanorRagAdapter, AthanorRagConfig};
