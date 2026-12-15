//! Private local flow analysis; production integration follows the migration plan.

mod bindings;
mod cfg;
mod facts;
mod traversal;
mod positions;

// Internal consumer boundary, currently built only for migration fixtures.
pub(crate) use cfg::reaching::visit_completed_calls;
pub(crate) use positions::SourceMap;

/// Rule-owned syntax contract for a possible append or a direct reset.
/// A reset is only admitted for a local declaration matching the explicit
/// pattern contract. Neither this interface nor the engine resolves types.
#[derive(Clone, Copy)]
pub(crate) struct MutationPolicy {
    pub(crate) select: for<'a> fn(&'a syn::Expr) -> Option<(&'a syn::Expr, Option<&'a syn::Expr>)>,
    pub(crate) reset_pattern: fn(&syn::Pat) -> bool,
}
