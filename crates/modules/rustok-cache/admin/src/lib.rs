//! # RusToK Cache Admin
//!
//! Leptos admin UI package for the `rustok-cache` module.
//! Provides cache configuration, diagnostics views, and dual-path transport adapters.

pub mod core;
pub mod i18n;
pub mod model;
pub mod transport;
pub mod ui;

pub use core::{CacheAdminLabels, CacheDiagnosticsViewModel};
pub use model::{
    CacheHealthPayload, DeploymentBackend, DeploymentSource, DeploymentStatus,
    GraphqlCacheDeploymentResponse, GraphqlCacheHealthResponse,
};
pub use transport::{fetch_cache_deployment_status, fetch_cache_health};
pub use ui::CacheAdmin;

#[cfg(test)]
mod contract_tests;
