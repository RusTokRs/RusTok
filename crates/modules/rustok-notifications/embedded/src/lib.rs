//! Co-located host registration for Notifications contracts.
//! This trusted native adapter is not a remote transport or a notification owner.

mod provider;
mod reconciliation;

pub use provider::*;
pub use reconciliation::*;
