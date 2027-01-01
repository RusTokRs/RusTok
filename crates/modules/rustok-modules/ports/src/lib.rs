//! Portable immutable artifact declarations and validation owned by Modules.
//! No control-plane services, persistence, or admission authority.

mod alloy_staging;
mod artifact;
mod authoring_build;
mod build_protocol;
mod build_submission;
mod contracts;
mod governance_error;
mod installed_parent_policy;
mod oci_reference;
mod ui_schema;

pub use artifact::*;

pub use alloy_staging::*;
pub use contracts::*;
pub use governance_error::*;
pub use installed_parent_policy::*;

pub use authoring_build::*;
pub use build_submission::*;

pub use build_protocol::*;
pub use oci_reference::*;
