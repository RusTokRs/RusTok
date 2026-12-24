//! Repository diagnostics shared by the RusToK command-line tools.

mod catalog;
mod cli;
mod compiler;
// Private dataflow core; rule activation remains gated in hygiene.
mod dataflow;
mod discovery;
mod hotspots;
mod hygiene;
mod report;
mod source;
mod syntax;

pub use catalog::{
    SecurityEvidenceLevel, SecurityFamily, SecurityProfile, security_family, security_profile,
};
pub use cli::run;
pub use hygiene::{
    Confidence, Evidence, Finding, Severity, parse_dev_only_crates, scan_crate_source, scan_source,
};
