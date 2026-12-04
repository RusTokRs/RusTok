//! Repository diagnostics shared by the RusToK command-line tools.

#[allow(clippy::print_stdout, clippy::print_stderr)]
mod cli;
mod compiler;
mod discovery;
#[allow(clippy::print_stdout, clippy::print_stderr)]
mod hotspots;
mod hygiene;
#[allow(clippy::print_stdout, clippy::print_stderr)]
mod report;
mod source;

pub use cli::run;
pub use hygiene::{
    Confidence, Evidence, Finding, Severity, parse_dev_only_crates, scan_crate_source, scan_source,
};
