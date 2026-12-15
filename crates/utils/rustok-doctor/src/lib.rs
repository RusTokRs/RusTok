//! Repository diagnostics shared by the RusToK command-line tools.

mod catalog;
mod cli;
mod compiler;
// Stage the binding core under unit tests until its AST consumer is wired.
#[cfg(test)]
#[path = "dataflow/bindings.rs"]
mod dataflow;
mod discovery;
mod hotspots;
mod hygiene;
mod report;
mod source;

pub use cli::run;
pub use hygiene::{
    Confidence, Evidence, Finding, Severity, parse_dev_only_crates, scan_crate_source, scan_source,
};
