//! Portable immutable artifact declarations and validation owned by Modules.
//! No control-plane services, persistence, or admission authority.

mod artifact;
mod ui_schema;

pub use artifact::*;
