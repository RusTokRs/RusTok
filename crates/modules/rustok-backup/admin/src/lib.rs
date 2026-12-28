//! Installation-wide Backup Admin catalog and schedule workspace.

// Shared Leptos grids generate deeply nested view types in full SSR/CSR builds.
#![recursion_limit = "256"]

pub mod core;
mod i18n;
mod manual;
pub mod model;
pub mod transport;
mod ui;

pub use i18n::t as translate_ui;
pub use ui::BackupAdmin;
