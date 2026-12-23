//! Private local flow analysis; rule activation follows the migration plan.

mod bindings;
mod cfg;
mod facts;
mod positions;
mod traversal;

// Internal consumer boundary shared by migration fixtures and gated selection.
#[cfg(test)]
pub(crate) use cfg::reaching::visit_completed_calls;
pub(crate) use cfg::reaching::{
    visit_completed_calls_with_unresolved, visit_guarded_receivers, visit_ordered_targets,
    visit_replaced_results, visit_result_lifecycle, visit_single_use_call_origins,
};
#[cfg(test)]
pub(crate) use cfg::reaching::{
    visit_discarded_await_origins, visit_matched_value_origins, visit_named_call_origins,
    visit_ordered_operations, visit_ordered_operations_returning_local,
    visit_rechecked_cache_reads, visit_results_before_success, visit_returns_after_calls,
    visit_selected_field_origins, visit_success_before_mutations, visit_unclassified_retries,
    visit_unread_delegation_inputs, visit_unused_derivation,
};
pub(crate) use positions::SourceMap;

/// Rule-selected operand and, for a file-local helper, required absence
/// of a lexical callee binding. Unbound is not global item resolution:
/// the rule must independently establish the exact root helper contract.
pub(crate) struct SingleUseOperand<'a> {
    pub(crate) expr: &'a syn::Expr,
    pub(crate) require_unbound_callee: bool,
}

impl<'a> SingleUseOperand<'a> {
    pub(crate) fn direct(expr: &'a syn::Expr) -> Self {
        Self {
            expr,
            require_unbound_callee: false,
        }
    }

    pub(crate) fn unbound_call(expr: &'a syn::Expr) -> Self {
        Self {
            expr,
            require_unbound_callee: true,
        }
    }
}

/// Rule-owned syntax contract for a possible append or a direct reset.
/// A reset is only admitted for a local declaration matching the explicit
/// pattern contract. Neither this interface nor the engine resolves types.
#[derive(Clone, Copy)]
pub(crate) struct MutationPolicy {
    pub(crate) select: for<'a> fn(&'a syn::Expr) -> Option<(&'a syn::Expr, Option<&'a syn::Expr>)>,
    pub(crate) reset_pattern: fn(&syn::Pat) -> bool,
}

/// Rule-owned classification of a whole RHS, not a proof of Rust type or
/// purity. Independent means the consumer's positive properties are fully
/// represented by this expression's own candidate, if any.
#[derive(Clone)]
pub(crate) enum Classification<P> {
    Unknown,
    Candidate(P),
    Independent(Option<P>),
}

impl<P> Classification<P> {
    fn candidate(self) -> Option<P> {
        match self {
            Self::Unknown => None,
            Self::Candidate(property) => Some(property),
            Self::Independent(property) => property,
        }
    }
}

/// Rule-selected guard receiver. Direct-return pairing requires the
/// rule-selected exit class on the direct true branch. The engine compares
/// classes without inferring Result types or predicate semantics. Option
/// presence checks have no exit class but remain eligible for receiver sinks.
pub(crate) struct GuardCondition<'a> {
    pub(crate) receiver: &'a syn::Expr,
    pub(crate) direct_exit_status: Option<bool>,
}

/// Structural relation of selected condition outcomes to a reachable use.
/// This does not assert that a predicate is pure or that unwrap is safe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GuardOutcome {
    True,
    False,
    Merged,
}

/// A rule-selected sink either consumes a direct receiver or explicitly
/// returns from the current execution root.
pub(crate) enum GuardSink<'a> {
    Receiver(&'a syn::Expr),
    Exit(bool),
}

/// Structural order and local identity of a selected target pair.
/// Different bindings do not imply different runtime objects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TargetRelation {
    GuardBeforeDifferentBinding,
    OperationBeforeSameDefinition,
    GuardBeforeReplacement,
}
