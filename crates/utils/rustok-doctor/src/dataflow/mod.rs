//! Private local flow analysis; production integration follows the migration plan.

mod bindings;
mod cfg;
mod facts;
mod traversal;
mod positions;

// Internal consumer boundary, currently built only for migration fixtures.
pub(crate) use cfg::reaching::visit_completed_calls;
pub(crate) use positions::SourceMap;
