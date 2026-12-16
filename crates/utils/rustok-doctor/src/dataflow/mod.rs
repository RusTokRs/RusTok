//! Private local flow analysis; rule activation follows the migration plan.

#[cfg(test)]
mod bindings;
#[cfg(test)]
mod cfg;
#[cfg(test)]
mod facts;
#[cfg(test)]
mod traversal;
mod positions;

// Internal consumer boundary shared by migration fixtures and gated selection.
#[cfg(test)]
pub(crate) use cfg::reaching::{visit_completed_calls, visit_guarded_receivers, visit_result_lifecycle, visit_ordered_targets, visit_replaced_results};
#[cfg(test)]
pub(crate) use cfg::reaching::{visit_unused_derivation, visit_unread_delegation_inputs, visit_matched_value_origins, visit_named_call_origins, visit_selected_field_origins, visit_results_before_success, visit_ordered_mutations, visit_unclassified_retries, visit_success_before_mutations};
pub(crate) use positions::SourceMap;

/// Rule-owned syntax contract for a possible append or a direct reset.
/// A reset is only admitted for a local declaration matching the explicit
/// pattern contract. Neither this interface nor the engine resolves types.
#[cfg(test)]
#[derive(Clone, Copy)]
pub(crate) struct MutationPolicy {
    pub(crate) select: for<'a> fn(&'a syn::Expr) -> Option<(&'a syn::Expr, Option<&'a syn::Expr>)>,
    pub(crate) reset_pattern: fn(&syn::Pat) -> bool,
}

/// Rule-owned classification of a whole RHS, not a proof of Rust type or
/// purity. Independent means the consumer's positive properties are fully
/// represented by this expression's own candidate, if any.
#[cfg(test)]
#[derive(Clone)]
pub(crate) enum Classification<P> {
    Unknown,
    Candidate(P),
    Independent(Option<P>),
}

#[cfg(test)]
impl<P> Classification<P> {
    fn candidate(self) -> Option<P> {
        match self {
            Self::Unknown => None,
            Self::Candidate(property) => Some(property),
            Self::Independent(property) => property,
        }
    }
}

/// Structural relation of selected condition outcomes to a reachable use.
/// This does not assert that a predicate is pure or that unwrap is safe.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GuardOutcome {
    True,
    False,
    Merged,
}

/// A rule-selected sink either consumes a direct receiver or explicitly
/// returns from the current execution root.
#[cfg(test)]
pub(crate) enum GuardSink<'a> {
    Receiver(&'a syn::Expr),
    Exit,
}

/// Structural order and local identity of a selected target pair.
/// Different bindings do not imply different runtime objects.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TargetRelation {
    GuardBeforeDifferentBinding,
    OperationBeforeSameDefinition,
    GuardBeforeReplacement,
}
