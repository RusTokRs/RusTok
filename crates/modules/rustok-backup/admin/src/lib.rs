//! Installation-wide Backup Admin catalog and schedule workspace.
pub mod core;
mod i18n;
mod manual;
pub mod model;
pub mod transport;
mod ui;

pub use i18n::t as translate_ui;
pub use ui::BackupAdmin;
