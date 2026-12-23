//! Bounded forward data-flow solver. Only completed fixpoints expose facts.
//! The graph and transfers remain root-local; a file shares resource budgets.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use syn::spanned::Spanned;

use super::{
    Analysis, DefinitionId, Error, FileFlow, NodeId, NodeKind, QueryBudget,
    transfer::{Mutation, Transfers, rhs},
};
#[cfg(test)]
use super::{
    UseLink,
    evidence::{Evidence, EvidenceError},
};
use crate::dataflow::facts::{FactError, MAX_FACT_ENTRIES, State, transfer::Literal};
use crate::dataflow::{
    Classification, GuardCondition, GuardOutcome, GuardSink, MutationPolicy, TargetRelation,
    bindings::{BindingId, Resolution},
    traversal::{Access, transparent},
};

const ROOT_VISITS: usize = 65_536;
const ROOT_WORK: usize = 2_000_000;
const FILE_VISITS: usize = 500_000;
const FILE_WORK: usize = 10_000_000;
// FileSolutions retains completed roots together. Bound that storage as
// well as each root's working set; this is an initial conservative ceiling.
const FILE_RETAINED: usize = 4 * MAX_FACT_ENTRIES;

#[derive(Clone, Copy)]
enum Order {
    Fifo,
    #[cfg(test)]
    Lifo,
}

#[derive(Clone, Copy)]
struct Limits {
    visits: usize,
    work: usize,
    retained: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            visits: ROOT_VISITS,
            work: ROOT_WORK,
            retained: MAX_FACT_ENTRIES,
        }
    }
}

struct Budget {
    visits: usize,
    work: usize,
}

impl Budget {
    fn file() -> Self {
        Self {
            visits: FILE_VISITS,
            work: FILE_WORK,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum SolveError {
    RootVisits,
    FileVisits,
    RootWork,
    FileWork,
    Retained,
    FileRetained,
    Transfer(FactError),
    Preparation(Error),
    Unavailable,
}

impl From<FactError> for SolveError {
    fn from(error: FactError) -> Self {
        Self::Transfer(error)
    }
}

impl SolveError {
    fn file_exhausted(&self) -> bool {
        matches!(self, Self::FileVisits | Self::FileWork | Self::FileRetained)
    }
}

struct Meter<'a> {
    root: Budget,
    file: &'a mut Budget,
}

impl Meter<'_> {
    fn visit(&mut self) -> Result<(), SolveError> {
        if self.file.visits == 0 {
            return Err(SolveError::FileVisits);
        }
        if self.root.visits == 0 {
            return Err(SolveError::RootVisits);
        }
        self.file.visits -= 1;
        self.root.visits -= 1;
        Ok(())
    }

    fn charge(&mut self, units: usize) -> Result<(), SolveError> {
        if units > self.file.work {
            return Err(SolveError::FileWork);
        }
        if units > self.root.work {
            return Err(SolveError::RootWork);
        }
        self.file.work -= units;
        self.root.work -= units;
        Ok(())
    }

    fn prepare<P: Clone + Ord>(
        &mut self,
        analysis: &Analysis<'_>,
        classify: &mut impl FnMut(&syn::Expr) -> Classification<P>,
        mutation_policy: Option<MutationPolicy>,
    ) -> Result<
        (
            Transfers,
            BTreeMap<DefinitionId, Classification<P>>,
            BTreeMap<NodeId, Mutation<P>>,
        ),
        SolveError,
    > {
        let allowance = self.root.work.min(self.file.work);
        let mut work = QueryBudget {
            remaining: allowance,
        };
        let transfers = Transfers::build(analysis, &mut work).and_then(|transfers| {
            let seeds = Transfers::seed_properties(analysis, &mut work, classify)?;
            let mutations = match mutation_policy {
                Some(select) => Transfers::seed_mutations(analysis, &mut work, classify, select)?,
                None => BTreeMap::new(),
            };
            Ok((transfers, seeds, mutations))
        });
        self.charge(allowance - work.remaining)?;
        match transfers {
            Ok(transfers) => Ok(transfers),
            Err(Error::Graph(super::GraphError::QueryWork)) => {
                if self.file.work == 0 {
                    Err(SolveError::FileWork)
                } else {
                    Err(SolveError::RootWork)
                }
            }
            Err(error) => Err(SolveError::Preparation(error)),
        }
    }
}

/// Incoming states only. A solution exists only after the queue is empty.
#[derive(Debug)]
struct Solution<P> {
    incoming: Vec<State<Literal, P>>,
    #[cfg(test)]
    visits: usize,
    #[cfg(test)]
    work: usize,
    retained: usize,
}

impl<P: Clone + Ord> Solution<P> {
    fn at(&self, node: NodeId) -> Option<&State<Literal, P>> {
        self.incoming.get(node.0)
    }

    #[cfg(test)]
    fn solve(
        analysis: &Analysis<'_>,
        limits: Limits,
        file: &mut Budget,
    ) -> Result<Self, SolveError> {
        Self::solve_ordered(analysis, limits, file, Order::Fifo)
    }

    #[cfg(test)]
    fn solve_ordered(
        analysis: &Analysis<'_>,
        limits: Limits,
        file: &mut Budget,
        order: Order,
    ) -> Result<Self, SolveError> {
        Self::solve_classified(
            analysis,
            limits,
            file,
            order,
            &mut |_| Classification::Unknown,
            None,
        )
    }

    fn solve_classified(
        analysis: &Analysis<'_>,
        limits: Limits,
        file: &mut Budget,
        order: Order,
        classify: &mut impl FnMut(&syn::Expr) -> Classification<P>,
        mutation_policy: Option<MutationPolicy>,
    ) -> Result<Self, SolveError> {
        let mut meter = Meter {
            root: Budget {
                visits: limits.visits,
                work: limits.work,
            },
            file,
        };
        let (transfers, seeds, mutations) = meter.prepare(analysis, classify, mutation_policy)?;
        let graph = &analysis.graph;
        let count = graph.nodes.len();
        meter.charge(count * 2 + 1)?;
        let mut incoming = vec![State::unreachable(); count];
        let mut queued = vec![false; count];
        let mut queue = VecDeque::new();
        incoming[graph.entry.0] = State::entry();
        queued[graph.entry.0] = true;
        queue.push_back(graph.entry);
        let mut retained = 0usize;
        let ceiling = limits.retained.min(MAX_FACT_ENTRIES);

        while let Some(node) = match order {
            Order::Fifo => queue.pop_front(),
            #[cfg(test)]
            Order::Lifo => queue.pop_back(),
        } {
            meter.visit()?;
            queued[node.0] = false;
            meter.charge(incoming[node.0].entries() + 1)?;
            let mut outgoing = incoming[node.0].clone();
            transfers.apply_node_seeded(node, &mut outgoing, &seeds, &mutations, &mut |units| {
                meter.charge(units)
            })?;
            for edge in &graph.nodes[node.0].successors {
                meter.charge(outgoing.entries() + 1)?;
                let mut candidate = outgoing.clone();
                let target = edge.target;
                transfers.apply_edge_metered(
                    analysis,
                    node,
                    target,
                    &mut candidate,
                    &mut |units| meter.charge(units),
                )?;
                let old = &incoming[target.0];
                meter.charge(old.entries() + candidate.entries() + 1)?;
                let other = retained
                    .checked_sub(old.entries())
                    .ok_or(SolveError::Retained)?;
                let allowance = ceiling.checked_sub(other).ok_or(SolveError::Retained)?;
                let joined =
                    old.join_bounded(&candidate, allowance)
                        .map_err(|error| match error {
                            FactError::Entries => SolveError::Retained,
                            _ => SolveError::Transfer(error),
                        })?;
                if &joined == old {
                    continue;
                }
                retained = other
                    .checked_add(joined.entries())
                    .ok_or(SolveError::Retained)?;
                incoming[target.0] = joined;
                if !queued[target.0] {
                    queued[target.0] = true;
                    queue.push_back(target);
                }
            }
        }

        Ok(Self {
            incoming,
            retained,
            #[cfg(test)]
            visits: limits.visits - meter.root.visits,
            #[cfg(test)]
            work: limits.work - meter.root.work,
        })
    }
}

/// Aligned with the completed discovery prefix. An unavailable or failed
/// root has no solution; file exhaustion leaves further roots unexamined.
pub(super) struct FileSolutions<'flow, 'ast, P> {
    // Keep the exact discovery/analysis owner borrowed. Root-local IDs
    // must never be interpreted against an independently supplied graph.
    flow: &'flow FileFlow<'ast>,
    roots: Vec<Result<Solution<P>, SolveError>>,
    incomplete: bool,
}

impl<'flow, 'ast, P: Clone + Ord> FileSolutions<'flow, 'ast, P> {
    pub(super) fn solve(flow: &'flow FileFlow<'ast>) -> Self {
        Self::bounded(flow, Limits::default(), &mut Budget::file())
    }

    fn bounded(flow: &'flow FileFlow<'ast>, limits: Limits, file: &mut Budget) -> Self {
        Self::bounded_retained(flow, limits, file, FILE_RETAINED)
    }

    fn bounded_retained(
        flow: &'flow FileFlow<'ast>,
        limits: Limits,
        file: &mut Budget,
        retained_limit: usize,
    ) -> Self {
        Self::bounded_classified(
            flow,
            limits,
            file,
            retained_limit,
            &mut |_| Classification::Unknown,
            None,
        )
    }

    fn bounded_classified(
        flow: &'flow FileFlow<'ast>,
        limits: Limits,
        file: &mut Budget,
        retained_limit: usize,
        classify: &mut impl FnMut(&syn::Expr) -> Classification<P>,
        mutation_policy: Option<MutationPolicy>,
    ) -> Self {
        let mut result = Self {
            flow,
            roots: Vec::new(),
            incomplete: flow.discovery_incomplete.is_some() || flow.flow_incomplete,
        };
        let mut remaining = retained_limit;
        for root in &flow.roots {
            // Even unavailable roots consume a unit of file work.
            if file.work == 0 {
                result.incomplete = true;
                result.roots.push(Err(SolveError::FileWork));
                break;
            }
            file.work -= 1;
            let root_limit = limits.retained.min(MAX_FACT_ENTRIES);
            let allowance = root_limit.min(remaining);
            let solution = match &root.result {
                Ok(analysis) => Solution::solve_classified(
                    analysis,
                    Limits {
                        retained: allowance,
                        ..limits
                    },
                    file,
                    Order::Fifo,
                    classify,
                    mutation_policy,
                )
                .map_err(|error| {
                    if error == SolveError::Retained && allowance < root_limit {
                        SolveError::FileRetained
                    } else {
                        error
                    }
                }),
                Err(_) => Err(SolveError::Unavailable),
            };
            if let Ok(completed) = &solution {
                // The solver enforced allowance before retaining entries.
                remaining -= completed.retained;
            }
            let exhausted = solution
                .as_ref()
                .err()
                .is_some_and(SolveError::file_exhausted);
            result.incomplete |= solution.is_err();
            result.roots.push(solution);
            if exhausted {
                break;
            }
        }
        result
    }

    /// Request evidence only from a completed root in this exact file.
    /// A failed root or undiscovered suffix cannot supply a partial proof.
    #[cfg(test)]
    pub(super) fn evidence(
        &self,
        root: usize,
        sink: usize,
        work: &mut QueryBudget,
    ) -> Result<Evidence, EvidenceError> {
        let metadata = self.flow.roots.get(root).ok_or({
            if self.incomplete {
                EvidenceError::RootUnexamined
            } else {
                EvidenceError::InvalidIdentity
            }
        })?;
        let solution = self
            .roots
            .get(root)
            .ok_or(EvidenceError::RootUnexamined)?
            .as_ref()
            .map_err(|_| EvidenceError::RootUnavailable)?;
        let analysis = metadata
            .result
            .as_ref()
            .map_err(|_| EvidenceError::RootUnavailable)?;
        Evidence::completed(
            analysis,
            sink,
            root,
            metadata.optional,
            self.incomplete,
            work,
            |usage| {
                let link = analysis
                    .uses
                    .get(usage)
                    .ok_or(EvidenceError::InvalidIdentity)?;
                if !matches!(link, UseLink::Reached { .. }) {
                    return Ok(None);
                }
                let occurrence = analysis
                    .root
                    .uses
                    .get(usage)
                    .ok_or(EvidenceError::InvalidIdentity)?;
                let Resolution::Local(binding) = occurrence.resolution else {
                    return Err(EvidenceError::InvalidIdentity);
                };
                let node = analysis
                    .use_nodes
                    .get(usage)
                    .copied()
                    .flatten()
                    .ok_or(EvidenceError::InvalidIdentity)?;
                let state = solution.at(node).ok_or(EvidenceError::InvalidIdentity)?;
                // A reached structural use must have a reachable solver state.
                // Reject inconsistencies instead of falling back to a proof.
                state
                    .origins_for(binding)
                    .map(Some)
                    .ok_or(EvidenceError::InvalidIdentity)
            },
        )
    }
}

fn solver_incomplete_stages<P>(solved: &FileSolutions<'_, '_, P>) -> BTreeSet<&'static str> {
    let mut stages = BTreeSet::new();
    let flow = solved.flow;
    if flow.discovery_incomplete.is_some() {
        stages.insert("root-discovery-limit");
    }
    if flow.flow_incomplete {
        if flow.roots.iter().any(|root| root.result.is_err()) {
            stages.insert("root-analysis-failed");
        } else {
            stages.insert("root-flow-file-budget");
        }
    }
    for result in &solved.roots {
        let Err(error) = result else {
            continue;
        };
        stages.insert(match error {
            SolveError::RootVisits => "root-solver-visit-limit",
            SolveError::FileVisits => "file-solver-visit-limit",
            SolveError::RootWork => "root-solver-work-limit",
            SolveError::FileWork => "file-solver-work-limit",
            SolveError::Retained => "root-solver-retained-limit",
            SolveError::FileRetained => "file-solver-retained-limit",
            SolveError::Transfer(_) => "root-fact-transfer-failed",
            SolveError::Preparation(_) => "root-solver-preparation-failed",
            SolveError::Unavailable => "root-solver-unavailable",
        });
    }
    if solved.incomplete && stages.is_empty() {
        stages.insert("solver-incomplete-unclassified");
    }
    stages
}

/// Project selected call arguments from completed roots only. The rule owns
/// classification and sink selection; the engine owns identity, transfers,
/// reachability and property queries. Return stage labels for incomplete coverage.
#[cfg(test)]
pub(crate) fn visit_completed_calls<P: Clone + Ord>(
    file: &syn::File,
    classify: impl FnMut(&syn::Expr) -> Classification<P>,
    mutation_policy: Option<MutationPolicy>,
    select: impl for<'a> FnMut(&'a syn::Expr) -> Option<&'a syn::Expr>,
    visit: impl FnMut(&syn::Expr, BTreeSet<P>, bool),
) -> BTreeSet<&'static str> {
    visit_completed_calls_with_unresolved(file, classify, mutation_policy, select, |_| false, visit)
        .0
}

/// Project selected call arguments from completed roots only. The rule owns
/// classification and sink selection; the engine owns identity, transfers,
/// reachability and property queries. Return stage labels and exact source spans
/// for unresolved local path operands. The final callback may certify only
/// exact unbound paths; local and unknown/captured bindings are never exempted.
pub(crate) fn visit_completed_calls_with_unresolved<P: Clone + Ord>(
    file: &syn::File,
    mut classify: impl FnMut(&syn::Expr) -> Classification<P>,
    mutation_policy: Option<MutationPolicy>,
    select: impl for<'a> FnMut(&'a syn::Expr) -> Option<&'a syn::Expr>,
    is_known_unbound_path: impl FnMut(&syn::Expr) -> bool,
    visit: impl FnMut(&syn::Expr, BTreeSet<P>, bool),
) -> (BTreeSet<&'static str>, Vec<proc_macro2::Span>) {
    let flow = FileFlow::analyze(file);
    let solved = FileSolutions::<P>::bounded_classified(
        &flow,
        Limits::default(),
        &mut Budget::file(),
        FILE_RETAINED,
        &mut classify,
        mutation_policy,
    );
    let mut unresolved_paths = Vec::new();
    let stages = project_completed_calls_with_unresolved(
        &solved,
        &mut QueryBudget::default(),
        classify,
        select,
        is_known_unbound_path,
        visit,
        &mut unresolved_paths,
    );
    (stages, unresolved_paths)
}

// Keep projection separate from solving so a deterministic small query
// budget can exercise the same path as the default consumer.
#[cfg(test)]
fn project_completed_calls<P: Clone + Ord>(
    solved: &FileSolutions<'_, '_, P>,
    work: &mut QueryBudget,
    classify: impl FnMut(&syn::Expr) -> Classification<P>,
    select: impl for<'a> FnMut(&'a syn::Expr) -> Option<&'a syn::Expr>,
    visit: impl FnMut(&syn::Expr, BTreeSet<P>, bool),
) -> BTreeSet<&'static str> {
    let mut unresolved_paths = Vec::new();
    project_completed_calls_with_unresolved(
        solved,
        work,
        classify,
        select,
        |_| false,
        visit,
        &mut unresolved_paths,
    )
}

fn project_completed_calls_with_unresolved<P: Clone + Ord>(
    solved: &FileSolutions<'_, '_, P>,
    work: &mut QueryBudget,
    mut classify: impl FnMut(&syn::Expr) -> Classification<P>,
    mut select: impl for<'a> FnMut(&'a syn::Expr) -> Option<&'a syn::Expr>,
    mut is_known_unbound_path: impl FnMut(&syn::Expr) -> bool,
    mut visit: impl FnMut(&syn::Expr, BTreeSet<P>, bool),
    unresolved_paths: &mut Vec<proc_macro2::Span>,
) -> BTreeSet<&'static str> {
    let flow = solved.flow;
    let mut incomplete = solver_incomplete_stages(solved);
    for (root, solution) in flow.roots.iter().zip(&solved.roots) {
        let (Ok(analysis), Ok(solution)) = (&root.result, solution) else {
            continue;
        };
        if work.charge(analysis.root.uses.len()).is_err() {
            incomplete.insert("completed-call-query-budget");
            return incomplete;
        }
        let paths: BTreeMap<_, _> = analysis
            .root
            .uses
            .iter()
            .enumerate()
            .map(|(index, usage)| (usage.path, index))
            .collect();
        for (index, node) in analysis.graph.nodes.iter().enumerate() {
            if work.charge(1).is_err() {
                incomplete.insert("completed-call-query-budget");
                return incomplete;
            }
            let super::NodeKind::Call(expression) = &node.kind else {
                continue;
            };
            if !solution.at(NodeId(index)).is_some_and(State::is_reachable) {
                continue;
            }
            let Some(argument) = select(expression) else {
                continue;
            };
            let conditional = root.optional
                || analysis
                    .root
                    .optional_expressions
                    .contains(&std::ptr::from_ref(*expression));
            let mut properties = BTreeSet::new();
            if let Some(property) = classify(argument).candidate() {
                properties.insert(property);
            }
            // Read a direct argument at its own operand node, not after the
            // call's unresolved effects. The identity map is root-local.
            // The bounded wrapper walks must also consume the shared
            // query budget. An exhausted peel is not an ordinary non-path.
            if work.charge(128).is_err() {
                incomplete.insert("completed-call-query-budget");
                return incomplete;
            }
            let Some(argument) = transparent(argument, 128) else {
                incomplete.insert("completed-call-argument-peel-limit");
                return incomplete;
            };
            let (place, access) = match argument {
                syn::Expr::Reference(reference)
                    if reference.attrs.is_empty() && reference.mutability.is_none() =>
                {
                    if work.charge(128).is_err() {
                        incomplete.insert("completed-call-query-budget");
                        return incomplete;
                    }
                    (transparent(&reference.expr, 128), Access::SharedBorrow)
                }
                _ => (Some(argument), Access::Value),
            };
            let Some(place) = place else {
                incomplete.insert("completed-call-place-peel-limit");
                return incomplete;
            };
            if let syn::Expr::Path(path) = place {
                // Query only the exact modeled operand. On an enabled cfg
                // edge a resolved local remains usable for May evidence.
                // A rule may exempt an exact, proven external constant, but
                // conditional shadows and captured/unknown names stay opaque.
                let mut accounted = false;
                if let Some((usage_index, usage)) = paths
                    .get(&std::ptr::from_ref(path))
                    .map(|&index| (index, &analysis.root.uses[index]))
                    && usage.access == access
                {
                    match usage.resolution {
                        Resolution::Local(binding) => {
                            if let Some(id) = analysis.use_nodes[usage_index]
                                && let Some(state) = solution.at(id)
                                && state.is_reachable()
                            {
                                if work.charge(state.entries() + 1).is_err() {
                                    incomplete.insert("completed-call-query-budget");
                                    return incomplete;
                                }
                                properties.extend(state.possible_properties(binding).cloned());
                                accounted = true;
                            }
                        }
                        Resolution::Unbound if is_known_unbound_path(place) => {
                            accounted = true;
                        }
                        Resolution::Unknown | Resolution::Unbound => {}
                    }
                }
                if !accounted {
                    unresolved_paths.push(path.span());
                    incomplete.insert("completed-call-unresolved-local-path");
                }
            }
            if !properties.is_empty() {
                visit(expression, properties, conditional);
            }
        }
    }
    incomplete
}

/// Project rule-selected condition/use pairs from completed roots. The
/// receiver must resolve to the same root-local binding and singleton
/// candidate definition at both operand nodes. Exit sites instead query
/// the checked local at the return. Unknown effects deliberately
/// prevent interpreting this relation as a preserved-value or safety proof.
/// Return stage labels for incomplete coverage or exhausted shared query budget.
pub(crate) fn visit_guarded_receivers(
    file: &syn::File,
    mut guard: impl for<'a> FnMut(&'a syn::Expr) -> Option<GuardCondition<'a>>,
    mut sink: impl for<'a> FnMut(&'a syn::Expr) -> Option<GuardSink<'a>>,
    mut visit: impl FnMut(&syn::Expr, &syn::Expr, GuardOutcome, bool, bool, Option<proc_macro2::Span>),
) -> BTreeSet<&'static str> {
    use super::super::EdgeKind;
    use super::NodeKind;

    let flow = FileFlow::analyze(file);
    let solved = FileSolutions::<()>::solve(&flow);
    let mut incomplete = solver_incomplete_stages(&solved);
    let mut work = QueryBudget::default();
    for (root, solution) in flow.roots.iter().zip(&solved.roots) {
        let (Ok(analysis), Ok(solution)) = (&root.result, solution) else {
            continue;
        };
        if work.charge(analysis.root.uses.len()).is_err() {
            incomplete.insert("guarded-query-budget");
            return incomplete;
        }
        let paths: BTreeMap<_, _> = analysis
            .root
            .uses
            .iter()
            .enumerate()
            .map(|(index, usage)| (usage.path, index))
            .collect();
        // Read at the receiver operand, not the later condition or call
        // effect. Only singleton syntactic origins are accepted here.
        let receiver =
            |expr: &syn::Expr,
             work: &mut QueryBudget|
             -> Result<Option<(BindingId, DefinitionId, bool)>, super::GraphError> {
                work.charge(128)?;
                let Some(syn::Expr::Path(path)) = transparent(expr, 128) else {
                    return Ok(None);
                };
                let Some(&index) = paths.get(&std::ptr::from_ref(path)) else {
                    return Ok(None);
                };
                let usage = &analysis.root.uses[index];
                let Resolution::Local(binding) = usage.resolution else {
                    return Ok(None);
                };
                if usage.access != Access::Value {
                    return Ok(None);
                }
                let Some(node) = analysis.use_nodes[index] else {
                    return Ok(None);
                };
                let Some(state) = solution.at(node) else {
                    return Ok(None);
                };
                work.charge(state.entries() + 1)?;
                let Some(origins) = state.origins_for(binding) else {
                    return Ok(None);
                };
                let Some(ids) = origins.candidates() else {
                    return Ok(None);
                };
                if ids.len() != 1 {
                    return Ok(None);
                }
                Ok(ids
                    .first()
                    .copied()
                    .map(|id| (binding, id, origins.has_unknown() || usage.optional)))
            };

        // Retain exact syntax ownership as well as graph dominance. A
        // later return on the continuation is not the direct then-return
        // of this if, even when its condition dominates that return.
        let mut if_anchors = BTreeMap::new();
        for node in &analysis.graph.nodes {
            if work.charge(1).is_err() {
                incomplete.insert("guarded-query-budget");
                return incomplete;
            }
            if let NodeKind::IfFalse(value) = &node.kind {
                if work.charge(128).is_err() {
                    incomplete.insert("guarded-query-budget");
                    return incomplete;
                }
                if let Some(condition) = transparent(&value.cond, 128)
                    && guard(condition).is_some()
                {
                    let direct_return = match value.then_branch.stmts.as_slice() {
                        [syn::Stmt::Expr(expression @ syn::Expr::Return(ret), _)]
                            if ret.attrs.is_empty() =>
                        {
                            Some(std::ptr::from_ref(expression))
                        }
                        _ => None,
                    };
                    if_anchors.insert(
                        std::ptr::from_ref(condition),
                        (value.if_token.span, direct_return),
                    );
                }
            }
        }
        let mut guards = BTreeMap::<BindingId, Vec<_>>::new();
        let mut unresolved_guards = Vec::new();
        for (index, node) in analysis.graph.nodes.iter().enumerate() {
            if work.charge(1).is_err() {
                incomplete.insert("guarded-query-budget");
                return incomplete;
            }
            let NodeKind::Condition(expression) = &node.kind else {
                continue;
            };
            if !solution.at(NodeId(index)).is_some_and(State::is_reachable) {
                continue;
            }
            // Receiver review also includes compound-condition operands.
            // Only a direct if condition has a legacy return-rule anchor.
            let owner = if_anchors.get(&std::ptr::from_ref(*expression)).copied();
            let Some(selected_guard) = guard(expression) else {
                continue;
            };
            match receiver(selected_guard.receiver, &mut work) {
                Ok(Some((binding, definition, uncertain))) => {
                    guards.entry(binding).or_default().push((
                        NodeId(index),
                        *expression,
                        definition,
                        uncertain,
                        owner,
                        selected_guard.direct_exit_status,
                    ));
                }
                Ok(None) => unresolved_guards.push((
                    NodeId(index),
                    owner,
                    selected_guard.direct_exit_status,
                )),
                Err(_) => {
                    incomplete.insert("guarded-graph-query-failed");
                    return incomplete;
                }
            }
        }

        for (index, node) in analysis.graph.nodes.iter().enumerate() {
            if work.charge(1).is_err() {
                incomplete.insert("guarded-query-budget");
                return incomplete;
            }
            let (expression, is_return) = match &node.kind {
                NodeKind::Call(expression) => (*expression, false),
                NodeKind::Return(expression) => (*expression, true),
                _ => continue,
            };
            let use_node = NodeId(index);
            if !solution.at(use_node).is_some_and(State::is_reachable) {
                continue;
            }
            let Some(selected) = sink(expression) else {
                continue;
            };
            // A missing receiver identity can block a candidate pair, not
            // an isolated predicate. Apply the same structural gate used
            // for resolved guards before marking coverage incomplete.
            // Keep all solver/discovery failures and unresolved sinks visible.
            if !incomplete.contains("guarded-condition-receiver-unresolved") {
                for &(condition, owner, direct_exit_status) in &unresolved_guards {
                    if work.charge(1).is_err() {
                        incomplete.insert("guarded-query-budget");
                        return incomplete;
                    }
                    match &selected {
                        GuardSink::Receiver(_) if !is_return => {}
                        GuardSink::Exit(status)
                            if is_return
                                && direct_exit_status == Some(*status)
                                && owner.and_then(|(_, direct)| direct)
                                    == Some(std::ptr::from_ref(expression)) => {}
                        _ => continue,
                    }
                    match analysis.graph.dominates(condition, use_node, &mut work) {
                        Ok(true) => {
                            incomplete.insert("guarded-condition-receiver-unresolved");
                            break;
                        }
                        Ok(false) => {}
                        Err(_) => {
                            incomplete.insert("guarded-graph-query-failed");
                            return incomplete;
                        }
                    }
                }
            }
            let exit_status = match &selected {
                GuardSink::Exit(status) => Some(*status),
                GuardSink::Receiver(_) => None,
            };
            let receiver_facts = match selected {
                GuardSink::Receiver(operand) if !is_return => match receiver(operand, &mut work) {
                    Ok(Some(value)) => Some(value),
                    Ok(None) => {
                        incomplete.insert("guarded-sink-receiver-unresolved");
                        continue;
                    }
                    Err(_) => {
                        incomplete.insert("guarded-graph-query-failed");
                        return incomplete;
                    }
                },
                GuardSink::Exit(_) if is_return => None,
                _ => {
                    incomplete.insert("guarded-sink-shape-unsupported");
                    continue;
                }
            };
            // Receiver sites use the indexed local only. Return sites have
            // no receiver, so inspect the bounded guard set and require
            // matching origin evidence at the actual return node.
            let candidates: Box<dyn Iterator<Item = _>> = match receiver_facts {
                Some((binding, _, _)) => Box::new(
                    guards
                        .get_key_value(&binding)
                        .into_iter()
                        .flat_map(|(id, entries)| entries.iter().map(move |entry| (*id, entry))),
                ),
                None => Box::new(
                    guards
                        .iter()
                        .flat_map(|(id, entries)| entries.iter().map(move |entry| (*id, entry))),
                ),
            };
            for (
                binding,
                &(
                    condition,
                    checked,
                    checked_definition,
                    checked_uncertain,
                    owner,
                    direct_exit_status,
                ),
            ) in candidates
            {
                if work.charge(1).is_err() {
                    incomplete.insert("guarded-query-budget");
                    return incomplete;
                }
                // Return eligibility is rule-owned and requires the exact
                // selected exit class. Never pair a guard with a different
                // branch, a later return, or an isolated short-circuit operand.
                if is_return
                    && (direct_exit_status != exit_status
                        || owner.and_then(|(_, direct)| direct)
                            != Some(std::ptr::from_ref(expression)))
                {
                    continue;
                }
                let if_anchor = owner.map(|(anchor, _)| anchor);
                // Reject unrelated branches before querying return-state
                // origins. An exited local must not abort other roots.
                match analysis.graph.dominates(condition, use_node, &mut work) {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(_) => {
                        incomplete.insert("guarded-graph-query-failed");
                        return incomplete;
                    }
                }
                let uncertain = if let Some((_, definition, uncertain)) = receiver_facts {
                    if checked_definition != definition {
                        continue;
                    }
                    uncertain
                } else {
                    let Some(state) = solution.at(use_node) else {
                        incomplete.insert("guarded-state-unavailable");
                        return incomplete;
                    };
                    if work.charge(state.entries() + 1).is_err() {
                        incomplete.insert("guarded-query-budget");
                        return incomplete;
                    }
                    let Some(origins) = state.origins_for(binding) else {
                        incomplete.insert("guarded-return-origin-unavailable");
                        continue;
                    };
                    let Some(ids) = origins.candidates() else {
                        incomplete.insert("guarded-return-origin-unknown");
                        continue;
                    };
                    if ids.len() != 1 {
                        if ids.contains(&checked_definition) {
                            incomplete.insert("guarded-return-origin-ambiguous");
                        }
                        continue;
                    }
                    if ids.first() != Some(&checked_definition) {
                        continue;
                    }
                    origins.has_unknown()
                };
                let Some(definition) = analysis.definitions.get(checked_definition.0) else {
                    incomplete.insert("guarded-definition-unavailable");
                    return incomplete;
                };
                match analysis.graph.definition_may_repeat(
                    condition,
                    definition.node,
                    use_node,
                    &mut work,
                ) {
                    Ok(false) => {}
                    Ok(true) => {
                        incomplete.insert("guarded-definition-may-repeat");
                        continue;
                    }
                    Err(_) => {
                        incomplete.insert("guarded-graph-query-failed");
                        return incomplete;
                    }
                }
                let Some(branch) = analysis.graph.node(condition) else {
                    incomplete.insert("guarded-condition-node-unavailable");
                    return incomplete;
                };
                let mut outcome = GuardOutcome::Merged;
                for edge in &branch.successors {
                    if work.charge(1).is_err() {
                        incomplete.insert("guarded-query-budget");
                        return incomplete;
                    }
                    let selected = match edge.kind {
                        EdgeKind::True => GuardOutcome::True,
                        EdgeKind::False => GuardOutcome::False,
                        _ => continue,
                    };
                    match analysis
                        .graph
                        .edge_dominates(condition, *edge, use_node, &mut work)
                    {
                        Ok(true) => {
                            outcome = selected;
                            break;
                        }
                        Ok(false) => {}
                        Err(_) => {
                            incomplete.insert("guarded-graph-query-failed");
                            return incomplete;
                        }
                    }
                }
                // Even exact static definition IDs cannot prove a value is
                // unchanged across a loop, a custom predicate or a call.
                let conditional = root.optional
                    || analysis
                        .root
                        .optional_expressions
                        .contains(&std::ptr::from_ref(checked))
                    || analysis
                        .root
                        .optional_expressions
                        .contains(&std::ptr::from_ref(expression));
                visit(
                    checked,
                    expression,
                    outcome,
                    uncertain || checked_uncertain || conditional,
                    conditional,
                    if_anchor,
                );
            }
        }
    }
    incomplete
}

/// Project discarded result expressions and named definitions reaching a
/// selected successful exit without any modeled read of that definition.
/// Selectors own semantic names and success shapes. Absence of a modeled
/// consumer is advisory, not proof that a call has a non-unit result.
pub(crate) fn visit_result_lifecycle(
    file: &syn::File,
    select: impl FnMut(&syn::Expr) -> bool,
    success: impl FnMut(&syn::Expr) -> bool,
    visit: impl FnMut(&syn::Expr, Option<&syn::Expr>, bool, Option<proc_macro2::Span>),
) -> bool {
    project_result_lifecycle(file, select, success, false, visit)
}

// D05.2: the mutation-result rule requires an explicit successful exit even
// for discarded calls. Keep the D04 validation-only behavior unchanged.
#[cfg(test)]
pub(crate) fn visit_results_before_success(
    file: &syn::File,
    select: impl FnMut(&syn::Expr) -> bool,
    success: impl FnMut(&syn::Expr) -> bool,
    mut visit: impl FnMut(&syn::Expr, &syn::Expr, bool, Option<proc_macro2::Span>),
) -> bool {
    project_result_lifecycle(
        file,
        select,
        success,
        true,
        |source, exit, conditional, anchor| {
            if let Some(exit) = exit {
                visit(source, exit, conditional, anchor);
            }
        },
    )
}

fn selected_call_expression(expression: &syn::Expr) -> Option<&syn::Expr> {
    match expression {
        syn::Expr::Call(_) | syn::Expr::MethodCall(_) => Some(expression),
        syn::Expr::Paren(value) => selected_call_expression(&value.expr),
        syn::Expr::Group(value) => selected_call_expression(&value.expr),
        syn::Expr::Try(value) => selected_call_expression(&value.expr),
        syn::Expr::Await(value) => selected_call_expression(&value.base),
        syn::Expr::Return(value) => value.expr.as_deref().and_then(selected_call_expression),
        syn::Expr::Unary(value) => selected_call_expression(&value.expr),
        _ => None,
    }
}

// The graph evaluates the inner expression; the legacy diagnostic
// identifies the outer tail statement. Preserve both independently.
fn root_tail(
    body: crate::dataflow::traversal::Body<'_>,
) -> Option<(&syn::Expr, proc_macro2::Span)> {
    use crate::dataflow::traversal::Body;

    fn anchored(expression: &syn::Expr) -> Option<(&syn::Expr, proc_macro2::Span)> {
        Some((transparent(expression, 128)?, expression.span()))
    }
    let block = match body {
        Body::Function(_, block) | Body::Block(block) => block,
        Body::Closure(value) => match value.body.as_ref() {
            syn::Expr::Block(value) => &value.block,
            expression => return anchored(expression),
        },
        Body::Expression(expression) => return anchored(expression),
    };
    match block.stmts.last()? {
        syn::Stmt::Expr(expression, None) => anchored(expression),
        _ => None,
    }
}

fn project_result_lifecycle(
    file: &syn::File,
    mut select: impl FnMut(&syn::Expr) -> bool,
    mut success: impl FnMut(&syn::Expr) -> bool,
    pair_discarded: bool,
    mut visit: impl FnMut(&syn::Expr, Option<&syn::Expr>, bool, Option<proc_macro2::Span>),
) -> bool {
    use super::NodeKind;
    use crate::dataflow::traversal::direct_pattern;

    let flow = FileFlow::analyze(file);
    let solved = FileSolutions::<()>::solve(&flow);
    let mut incomplete = solved.incomplete;
    let mut work = QueryBudget::default();
    for (root, solution) in flow.roots.iter().zip(&solved.roots) {
        let (Ok(analysis), Ok(solution)) = (&root.result, solution) else {
            continue;
        };
        if work.charge(128).is_err() {
            return true;
        }
        let root_tail = root_tail(root.body);
        let mut exits = Vec::new();
        let mut definitions = Vec::new();
        let mut discarded = Vec::new();
        for (index, node) in analysis.graph.nodes.iter().enumerate() {
            // Node inspection is cheap; charge bounded AST selectors at their call sites.
            if work.charge(1).is_err() {
                return true;
            }
            let id = NodeId(index);
            if !solution.at(id).is_some_and(State::is_reachable) {
                continue;
            }
            match &node.kind {
                NodeKind::Call(expression) | NodeKind::Await(expression) => {
                    if let Some(&anchor) = analysis
                        .root
                        .discarded_expressions
                        .get(&std::ptr::from_ref(*expression))
                    {
                        if work.charge(128).is_err() {
                            return true;
                        }
                        if select(expression) {
                            if pair_discarded {
                                discarded.push((id, *expression));
                            } else {
                                visit(
                                    expression,
                                    None,
                                    root.optional
                                        || analysis
                                            .root
                                            .optional_expressions
                                            .contains(&std::ptr::from_ref(*expression)),
                                    Some(anchor),
                                );
                            }
                        }
                    }
                    if let Some((_, anchor)) =
                        root_tail.filter(|(tail, _)| std::ptr::eq(*tail, *expression))
                    {
                        if work.charge(128).is_err() {
                            return true;
                        }
                        if success(expression) {
                            exits.push((id, *expression, Some(anchor)));
                        }
                    }
                }
                NodeKind::Return(expression) => {
                    if work.charge(128).is_err() {
                        return true;
                    }
                    if success(expression) {
                        exits.push((id, *expression, None));
                    }
                }
                NodeKind::Bind(local) => {
                    let Some(init) = local.init.as_ref().filter(|init| init.diverge.is_none())
                    else {
                        continue;
                    };
                    if work.charge(128).is_err() {
                        return true;
                    }
                    if !select(&init.expr) {
                        continue;
                    }
                    if matches!(&local.pat, syn::Pat::Wild(value) if value.attrs.is_empty()) {
                        if pair_discarded {
                            discarded.push((id, init.expr.as_ref()));
                        } else {
                            visit(
                                &init.expr,
                                None,
                                root.optional
                                    || analysis
                                        .root
                                        .optional_expressions
                                        .contains(&std::ptr::from_ref(init.expr.as_ref())),
                                None,
                            );
                        }
                    } else {
                        if work.charge(128).is_err() {
                            return true;
                        }
                        if direct_pattern(&local.pat, 128).is_some() {
                            definitions.push((id, init.expr.as_ref()));
                        }
                    }
                }
                _ => {}
            }
        }
        if pair_discarded {
            for (node, expression) in discarded {
                let reached = match analysis.graph.reachable(node, None, &mut work) {
                    Ok(reached) => reached,
                    Err(_) => return true,
                };
                for &(exit, exit_expression, exit_anchor) in &exits {
                    if work.charge(1).is_err() {
                        return true;
                    }
                    if !reached[exit.0] {
                        continue;
                    }
                    match analysis.graph.dominates(node, exit, &mut work) {
                        Ok(true) => {}
                        Ok(false) => continue,
                        Err(_) => return true,
                    }
                    match analysis
                        .graph
                        .hidden_consumer_on_route(node, exit, &reached, &mut work)
                    {
                        Ok(false) => {
                            if work.charge(128).is_err() {
                                return true;
                            }
                            let excluded_calls = selected_call_expression(exit_expression)
                                .into_iter()
                                .collect::<Vec<_>>();
                            match analysis.graph.barrier_on_route(
                                node,
                                exit,
                                &analysis.barriers,
                                &excluded_calls,
                                true,
                                &mut work,
                            ) {
                                Ok(false) => visit(
                                    expression,
                                    Some(exit_expression),
                                    root.optional
                                        || analysis
                                            .root
                                            .optional_expressions
                                            .contains(&std::ptr::from_ref(expression))
                                        || analysis
                                            .root
                                            .optional_expressions
                                            .contains(&std::ptr::from_ref(exit_expression)),
                                    exit_anchor,
                                ),
                                Ok(true) => {}
                                Err(_) => return true,
                            }
                        }
                        Ok(true) => incomplete = true,
                        Err(_) => return true,
                    }
                }
            }
        }
        if exits.is_empty() || definitions.is_empty() {
            continue;
        }
        // Index exact declaration identities, not names or source positions.
        if work.charge(analysis.definitions.len()).is_err() {
            return true;
        }
        let ids: BTreeMap<_, _> = analysis
            .definitions
            .iter()
            .enumerate()
            .filter(|(_, definition)| definition.kind == super::DefinitionKind::Declaration)
            .map(|(index, definition)| (definition.node, (DefinitionId(index), definition.binding)))
            .collect();
        for (node, expression) in definitions {
            let Some(&(definition, binding)) = ids.get(&node) else {
                incomplete = true;
                continue;
            };
            let reachable = match analysis.graph.reachable(node, None, &mut work) {
                Ok(reached) => reached,
                Err(_) => return true,
            };
            for &(exit, exit_expression, exit_anchor) in &exits {
                if work.charge(1).is_err() {
                    return true;
                }
                if !reachable[exit.0] {
                    continue;
                }
                match analysis.graph.dominates(node, exit, &mut work) {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(_) => return true,
                }
                let (reaching, _) = match analysis.reaching_at(exit, binding, &mut work) {
                    Ok(value) => value,
                    Err(_) => return true,
                };
                if reaching.len() != 1 || reaching[0] != definition {
                    continue;
                }
                // Any modeled consumer on a route to this success suppresses
                // the narrow candidate. We do not infer that a read enforces
                // validation. Unmapped reads prevent a complete query.
                let mut consumed = false;
                for (index, usage) in analysis.root.uses.iter().enumerate() {
                    if work.charge(1).is_err() {
                        return true;
                    }
                    if usage.resolution != Resolution::Local(binding)
                        || usage.access == Access::Write
                    {
                        continue;
                    }
                    let Some(use_node) = analysis.use_nodes[index] else {
                        incomplete = true;
                        consumed = true;
                        break;
                    };
                    if !reachable[use_node.0] {
                        continue;
                    }
                    match analysis.graph.may_reach(use_node, exit, &mut work) {
                        Ok(true) => {
                            consumed = true;
                            break;
                        }
                        Ok(false) => {}
                        Err(_) => return true,
                    }
                }
                if !consumed {
                    match analysis
                        .graph
                        .hidden_consumer_on_route(node, exit, &reachable, &mut work)
                    {
                        Ok(false) => {
                            if work.charge(128).is_err() {
                                return true;
                            }
                            let excluded_calls = selected_call_expression(exit_expression)
                                .into_iter()
                                .collect::<Vec<_>>();
                            match analysis.graph.barrier_on_route(
                                node,
                                exit,
                                &analysis.barriers,
                                &excluded_calls,
                                true,
                                &mut work,
                            ) {
                                Ok(false) => visit(
                                    expression,
                                    Some(exit_expression),
                                    root.optional
                                        || analysis
                                            .root
                                            .optional_expressions
                                            .contains(&std::ptr::from_ref(expression))
                                        || analysis
                                            .root
                                            .optional_expressions
                                            .contains(&std::ptr::from_ref(exit_expression)),
                                    exit_anchor,
                                ),
                                Ok(true) => {}
                                Err(_) => return true,
                            }
                        }
                        Ok(true) => incomplete = true,
                        Err(_) => return true,
                    }
                }
            }
        }
    }
    incomplete
}

/// Compare direct local operands of rule-selected rejecting ifs and
/// operations. A false continuation must dominate a later operation;
/// an earlier propagated operation must dominate the guard operand.
pub(crate) fn visit_ordered_targets(
    file: &syn::File,
    mut select_guard: impl for<'a> FnMut(&'a syn::ExprIf) -> Option<&'a syn::Expr>,
    mut select_decision: impl for<'a> FnMut(&'a syn::ExprIf) -> Option<&'a syn::Expr>,
    mut select_validation: impl for<'a> FnMut(&'a syn::Expr) -> Option<&'a syn::Expr>,
    mut select_operation: impl for<'a> FnMut(&'a syn::Expr) -> Option<&'a syn::Expr>,
    mut compatible_guard: impl FnMut(&syn::ExprIf, &syn::ExprIf) -> bool,
    mut visit: impl FnMut(&syn::ExprIf, &syn::Expr, TargetRelation, bool),
) -> bool {
    use super::NodeKind;
    let flow = FileFlow::analyze(file);
    let solved = FileSolutions::<()>::solve(&flow);
    let mut incomplete = solved.incomplete;
    let mut work = QueryBudget::default();
    for (root, solution) in flow.roots.iter().zip(&solved.roots) {
        let (Ok(analysis), Ok(solution)) = (&root.result, solution) else {
            continue;
        };
        if work.charge(analysis.root.uses.len()).is_err() {
            return true;
        }
        let paths: BTreeMap<_, _> = analysis
            .root
            .uses
            .iter()
            .enumerate()
            .map(|(index, usage)| (usage.path, index))
            .collect();
        enum OperandResolution {
            Proven((BindingId, DefinitionId, NodeId)),
            Unsupported,
            Incomplete,
        }
        let operand =
            |expr: &syn::Expr, work: &mut QueryBudget| -> Result<OperandResolution, super::Error> {
                work.charge(128)?;
                let Some(syn::Expr::Path(path)) = transparent(expr, 128) else {
                    return Ok(OperandResolution::Unsupported);
                };
                let Some(&index) = paths.get(&std::ptr::from_ref(path)) else {
                    return Ok(OperandResolution::Incomplete);
                };
                let usage = &analysis.root.uses[index];
                let binding = match usage.resolution {
                    Resolution::Local(binding) => binding,
                    Resolution::Unknown => return Ok(OperandResolution::Incomplete),
                    Resolution::Unbound => return Ok(OperandResolution::Unsupported),
                };
                if usage.access != Access::Value {
                    return Ok(OperandResolution::Unsupported);
                }
                let Some(node) = analysis.use_nodes[index] else {
                    return Ok(OperandResolution::Incomplete);
                };
                let (definitions, unknown) = analysis.reaching_at(node, binding, work)?;
                match definitions.as_slice() {
                    [definition] => {
                        let Some(origin) = analysis.definitions.get(definition.0) else {
                            return Ok(OperandResolution::Incomplete);
                        };
                        // A singleton definition is usable only when it dominates
                        // the read. Unknown effects on the route are checked by the
                        // rule-specific barrier walk; an uninitialized bypass is
                        // not a valid identity proof.
                        if unknown && !analysis.graph.dominates(origin.node, node, work)? {
                            Ok(OperandResolution::Unsupported)
                        } else {
                            Ok(OperandResolution::Proven((binding, *definition, node)))
                        }
                    }
                    [] if unknown => Ok(OperandResolution::Incomplete),
                    // Multiple known reaching definitions are a complete ambiguity,
                    // even when an earlier selected guard contributes an unknown
                    // effect to the backward may-analysis.
                    _ => Ok(OperandResolution::Unsupported),
                }
            };
        let mut guards = Vec::new();
        let mut operations = Vec::new();
        let mut unresolved_operations = false;
        for (index, node) in analysis.graph.nodes.iter().enumerate() {
            // Selector callbacks have bounded syntax walks; do not precharge them for every node.
            if work.charge(1).is_err() {
                return true;
            }
            let id = NodeId(index);
            if !solution.at(id).is_some_and(State::is_reachable) {
                continue;
            }
            match &node.kind {
                NodeKind::IfFalse(owner) => {
                    if work.charge(256).is_err() {
                        return true;
                    }
                    if let Some(target) = select_guard(owner) {
                        match operand(target, &mut work) {
                            Ok(OperandResolution::Proven(identity)) => {
                                guards.push((id, *owner, identity, id, false))
                            }
                            Ok(OperandResolution::Unsupported) => {}
                            Ok(OperandResolution::Incomplete) => incomplete = true,
                            Err(_) => return true,
                        }
                    } else {
                        if work.charge(256).is_err() {
                            return true;
                        }
                        if let Some(decision) = select_decision(owner) {
                            // Resolve the decision at its condition operand,
                            // then recover the original validation argument.
                            let (decision_binding, version, decision_node) =
                                match operand(decision, &mut work) {
                                    Ok(OperandResolution::Proven(identity)) => identity,
                                    Ok(OperandResolution::Unsupported) => continue,
                                    Ok(OperandResolution::Incomplete) => {
                                        incomplete = true;
                                        continue;
                                    }
                                    Err(_) => return true,
                                };
                            let Some(definition) = analysis.definitions.get(version.0) else {
                                return true;
                            };
                            if definition.kind != super::DefinitionKind::Declaration {
                                continue;
                            }
                            let Some(node) = analysis.graph.node(definition.node) else {
                                return true;
                            };
                            let Some(value) = rhs(&node.kind, definition.kind) else {
                                continue;
                            };
                            if work.charge(128).is_err() {
                                return true;
                            }
                            let Some(target) = select_validation(value) else {
                                continue;
                            };
                            let identity = match operand(target, &mut work) {
                                Ok(OperandResolution::Proven(identity)) => identity,
                                Ok(OperandResolution::Unsupported) => continue,
                                Ok(OperandResolution::Incomplete) => {
                                    incomplete = true;
                                    continue;
                                }
                                Err(_) => return true,
                            };
                            if identity.0 == decision_binding {
                                continue;
                            }
                            match analysis.graph.dominates(
                                definition.node,
                                decision_node,
                                &mut work,
                            ) {
                                Ok(true) => {
                                    guards.push((id, *owner, identity, definition.node, true))
                                }
                                Ok(false) => {}
                                Err(_) => return true,
                            }
                        }
                    }
                }
                NodeKind::Try(expression) | NodeKind::Call(expression) => {
                    if work.charge(128).is_err() {
                        return true;
                    }
                    let Some(target) = select_operation(expression) else {
                        continue;
                    };
                    match operand(target, &mut work) {
                        Ok(OperandResolution::Proven(identity)) => {
                            operations.push((id, *expression, identity))
                        }
                        Ok(OperandResolution::Unsupported) => {}
                        Ok(OperandResolution::Incomplete) => unresolved_operations = true,
                        Err(_) => return true,
                    }
                }
                _ => {}
            }
        }
        if !guards.is_empty() && unresolved_operations {
            incomplete = true;
        }
        for &(
            continuation,
            guard,
            (checked, checked_definition, check_node),
            validated_at,
            named,
        ) in &guards
        {
            for &(operation, expression, (target, target_definition, target_node)) in &operations {
                if work.charge(1).is_err() {
                    return true;
                }
                if !named
                    && checked == target
                    && checked_definition == target_definition
                    && matches!(expression, syn::Expr::Try(_))
                {
                    match analysis.graph.dominates(operation, check_node, &mut work) {
                        Ok(true) => {
                            // A later duplicate guard must not make a write
                            // appear unchecked when an earlier compatible
                            // guard already dominates it for the same version.
                            let mut previously_validated = false;
                            for &(prior, prior_guard, (binding, version, _), _, named) in &guards {
                                if work.charge(1).is_err() {
                                    return true;
                                }
                                if prior == continuation
                                    || named
                                    || binding != checked
                                    || version != checked_definition
                                {
                                    continue;
                                }
                                if work.charge(768).is_err() {
                                    return true;
                                }
                                if !compatible_guard(prior_guard, guard) {
                                    continue;
                                }
                                let Some(definition) = analysis.definitions.get(version.0) else {
                                    return true;
                                };
                                match analysis.graph.dominates(prior, operation, &mut work) {
                                    Ok(true) => {}
                                    Ok(false) => continue,
                                    Err(_) => return true,
                                }
                                match analysis.graph.definition_may_repeat(
                                    prior,
                                    definition.node,
                                    operation,
                                    &mut work,
                                ) {
                                    Ok(false) => {
                                        previously_validated = true;
                                        break;
                                    }
                                    Ok(true) => incomplete = true,
                                    Err(_) => return true,
                                }
                            }
                            if previously_validated {
                                continue;
                            }
                            let Some(definition) = analysis.definitions.get(checked_definition.0)
                            else {
                                return true;
                            };
                            match analysis.graph.definition_may_repeat(
                                operation,
                                definition.node,
                                check_node,
                                &mut work,
                            ) {
                                Ok(false) => visit(
                                    guard,
                                    expression,
                                    TargetRelation::OperationBeforeSameDefinition,
                                    root.optional
                                        || analysis
                                            .root
                                            .optional_expressions
                                            .contains(&std::ptr::from_ref(guard.cond.as_ref()))
                                        || analysis
                                            .root
                                            .optional_expressions
                                            .contains(&std::ptr::from_ref(expression)),
                                ),
                                Ok(true) => incomplete = true,
                                Err(_) => return true,
                            }
                        }
                        Ok(false) => {}
                        Err(_) => return true,
                    }
                } else if matches!(expression, syn::Expr::Try(_))
                    && checked_definition != target_definition
                    && (checked == target || analysis.root.shadows.get(&target) == Some(&checked))
                {
                    // An unknown effect on the successful route can rewrite
                    // the target after validation. Exclude the selected sink
                    // and its own call node: they are the operation being reviewed.
                    let mut interrupted = false;
                    if work.charge(128).is_err() {
                        return true;
                    }
                    let selected_sink_call = selected_call_expression(expression);
                    for (index, barrier) in analysis.barriers.iter().enumerate() {
                        if !barrier {
                            continue;
                        }
                        let effect = NodeId(index);
                        if effect == operation {
                            continue;
                        }
                        let selected_effect = match &analysis.graph.nodes[index].kind {
                            NodeKind::Call(call) => selected_sink_call
                                .is_some_and(|selected| std::ptr::eq(*call, selected)),
                            NodeKind::Await(awaited) => {
                                if work.charge(128).is_err() {
                                    return true;
                                }
                                selected_sink_call
                                    .zip(selected_call_expression(awaited))
                                    .is_some_and(|(selected, actual)| {
                                        std::ptr::eq(selected, actual)
                                    })
                            }
                            _ => false,
                        };
                        if selected_effect {
                            continue;
                        }
                        if work.charge(1).is_err() {
                            return true;
                        }
                        let after_guard =
                            match analysis.graph.may_reach(continuation, effect, &mut work) {
                                Ok(value) => value,
                                Err(_) => return true,
                            };
                        if !after_guard {
                            continue;
                        }
                        let before_operation =
                            match analysis.graph.may_reach(effect, operation, &mut work) {
                                Ok(value) => value,
                                Err(_) => return true,
                            };
                        if before_operation {
                            interrupted = true;
                            break;
                        }
                    }
                    if interrupted {
                        continue;
                    }
                    // Only explicit whole-binding replacements with a
                    // literal or a different resolved direct local qualify.
                    let Some(definition) = analysis.definitions.get(target_definition.0) else {
                        return true;
                    };
                    let Some(node) = analysis.graph.node(definition.node) else {
                        return true;
                    };
                    let Some(value) = rhs(&node.kind, definition.kind) else {
                        continue;
                    };
                    let replacement = if Literal::from_expr(value).is_some() {
                        true
                    } else {
                        match operand(value, &mut work) {
                            Ok(OperandResolution::Proven((source, _, _))) => {
                                source != checked && source != target
                            }
                            Ok(OperandResolution::Unsupported) => false,
                            Ok(OperandResolution::Incomplete) => {
                                incomplete = true;
                                false
                            }
                            Err(_) => return true,
                        }
                    };
                    if !replacement {
                        continue;
                    }
                    // Never emit from a branch-local replacement.
                    match (
                        analysis
                            .graph
                            .dominates(validated_at, definition.node, &mut work),
                        analysis
                            .graph
                            .dominates(definition.node, target_node, &mut work),
                        analysis.graph.dominates(continuation, operation, &mut work),
                    ) {
                        (Ok(true), Ok(true), Ok(true)) => {}
                        (Ok(_), Ok(_), Ok(_)) => continue,
                        _ => return true,
                    }
                    let mut rechecked = false;
                    for &(fresh, _, (binding, version, _), _, _) in &guards {
                        if work.charge(1).is_err() {
                            return true;
                        }
                        if binding != target || version != target_definition {
                            continue;
                        }
                        // A possible fresh check on a route to the operation
                        // suppresses this narrow stale candidate, even when
                        // the check is not unconditional.
                        match analysis.graph.may_reach(fresh, operation, &mut work) {
                            Ok(true) => {
                                rechecked = true;
                                break;
                            }
                            Ok(false) => {}
                            Err(_) => return true,
                        }
                    }
                    if !rechecked {
                        visit(
                            guard,
                            expression,
                            TargetRelation::GuardBeforeReplacement,
                            root.optional
                                || analysis
                                    .root
                                    .optional_expressions
                                    .contains(&std::ptr::from_ref(guard.cond.as_ref()))
                                || analysis
                                    .root
                                    .optional_expressions
                                    .contains(&std::ptr::from_ref(expression))
                                || analysis
                                    .root
                                    .optional_expressions
                                    .contains(&std::ptr::from_ref(value)),
                        );
                    }
                } else if !named && checked != target {
                    match analysis.graph.dominates(continuation, operation, &mut work) {
                        Ok(true) => {}
                        Ok(false) => continue,
                        Err(_) => return true,
                    }
                    let Some(state) = solution.at(target_node) else {
                        return true;
                    };
                    if work.charge(state.entries() + 1).is_err() {
                        return true;
                    }
                    let (checked_definitions, _) =
                        match analysis.reaching_at(target_node, checked, &mut work) {
                            Ok(value) => value,
                            Err(_) => return true,
                        };
                    if checked_definitions.len() != 1
                        || checked_definitions[0] != checked_definition
                    {
                        continue;
                    }
                    if state.observed_reference_overlap(checked, target) {
                        continue;
                    }
                    // A separate compatible rejecting check of the actual
                    // target can make the earlier different-target check
                    // irrelevant. Require the same current definition and
                    // dominance of the successful continuation, not merely
                    // a possible check on one path.
                    let Some(actual_definition) = analysis.definitions.get(target_definition.0)
                    else {
                        return true;
                    };
                    let mut matched = false;
                    for &(fresh, fresh_guard, (binding, version, _), _, fresh_named) in &guards {
                        if work.charge(1).is_err() {
                            return true;
                        }
                        if fresh_named || binding != target || version != target_definition {
                            continue;
                        }
                        if work.charge(768).is_err() {
                            return true;
                        }
                        if !compatible_guard(guard, fresh_guard) {
                            continue;
                        }
                        match analysis.graph.dominates(fresh, operation, &mut work) {
                            Ok(true) => {}
                            Ok(false) => continue,
                            Err(_) => return true,
                        }
                        match analysis.graph.definition_may_repeat(
                            fresh,
                            actual_definition.node,
                            target_node,
                            &mut work,
                        ) {
                            Ok(false) => {
                                matched = true;
                                break;
                            }
                            Ok(true) => incomplete = true,
                            Err(_) => return true,
                        }
                    }
                    if matched {
                        continue;
                    }
                    let Some(definition) = analysis.definitions.get(checked_definition.0) else {
                        return true;
                    };
                    match analysis.graph.definition_may_repeat(
                        continuation,
                        definition.node,
                        target_node,
                        &mut work,
                    ) {
                        Ok(false) => visit(
                            guard,
                            expression,
                            TargetRelation::GuardBeforeDifferentBinding,
                            root.optional
                                || analysis
                                    .root
                                    .optional_expressions
                                    .contains(&std::ptr::from_ref(guard.cond.as_ref()))
                                || analysis
                                    .root
                                    .optional_expressions
                                    .contains(&std::ptr::from_ref(expression)),
                        ),
                        Ok(true) => incomplete = true,
                        Err(_) => return true,
                    }
                }
            }
        }
    }
    incomplete
}

/// Compare an explicitly selected result declaration with a selected
/// whole-binding replacement. A shadow is only linked by traversal's
/// recorded lexical predecessor, never by comparing names.
pub(crate) fn visit_replaced_results(
    file: &syn::File,
    mut select: impl FnMut(&syn::Expr) -> bool,
    mut replacement: impl FnMut(&syn::Expr) -> bool,
    mut visit: impl FnMut(&syn::Expr, &syn::Expr, proc_macro2::Span, bool),
) -> bool {
    let flow = FileFlow::analyze(file);
    let solved = FileSolutions::<()>::solve(&flow);
    let mut incomplete = solved.incomplete;
    let mut work = QueryBudget::default();
    for (root, solution) in flow.roots.iter().zip(&solved.roots) {
        let (Ok(analysis), Ok(solution)) = (&root.result, solution) else {
            continue;
        };
        let mut sources = BTreeMap::new();
        let mut replacements = Vec::new();
        for (index, definition) in analysis.definitions.iter().enumerate() {
            if work.charge(129).is_err() {
                return true;
            }
            let Some(node) = analysis.graph.node(definition.node) else {
                return true;
            };
            if !solution
                .at(definition.node)
                .is_some_and(State::is_reachable)
            {
                continue;
            }
            let Some(value) = rhs(&node.kind, definition.kind) else {
                continue;
            };
            if definition.kind == super::DefinitionKind::Declaration && select(value) {
                sources.insert(DefinitionId(index), value);
            }
            if replacement(value) {
                let previous = match definition.kind {
                    super::DefinitionKind::Assignment => Some(definition.binding),
                    super::DefinitionKind::Declaration => analysis
                        .root
                        .shadows
                        .get(&definition.binding)
                        .copied()
                        .filter(|previous| {
                            // A nested declaration does not overwrite the
                            // outer decision; that binding survives its block.
                            analysis
                                .root
                                .bindings
                                .binding(*previous)
                                .zip(analysis.root.bindings.binding(definition.binding))
                                .is_some_and(|(old, new)| old.scope == new.scope)
                        }),
                    _ => None,
                };
                if let Some(previous) = previous {
                    let Some(anchor) = node.origin else {
                        incomplete = true;
                        continue;
                    };
                    replacements.push((definition.node, previous, value, anchor));
                }
            }
        }
        for (node, previous, value, anchor) in replacements {
            let (definitions, _) = match analysis.reaching_at(node, previous, &mut work) {
                Ok(value) => value,
                Err(_) => return true,
            };
            if definitions.len() != 1 {
                continue;
            }
            let id = definitions[0];
            let Some(&source) = sources.get(&id) else {
                continue;
            };
            let Some(definition) = analysis.definitions.get(id.0) else {
                return true;
            };
            match analysis.graph.dominates(definition.node, node, &mut work) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(_) => return true,
            }
            let mut consumed = false;
            // A potential read between source and replacement is sufficient
            // to suppress this narrow unconsumed-decision candidate.
            let reached = match analysis.graph.reachable(definition.node, None, &mut work) {
                Ok(reached) => reached,
                Err(_) => return true,
            };
            for (index, usage) in analysis.root.uses.iter().enumerate() {
                if work.charge(1).is_err() {
                    return true;
                }
                if usage.resolution != Resolution::Local(previous) || usage.access == Access::Write
                {
                    continue;
                }
                let Some(use_node) = analysis.use_nodes[index] else {
                    incomplete = true;
                    consumed = true;
                    break;
                };
                if !reached[use_node.0] {
                    continue;
                }
                match analysis.graph.may_reach(use_node, node, &mut work) {
                    Ok(true) => {
                        consumed = true;
                        break;
                    }
                    Ok(false) => {}
                    Err(_) => return true,
                }
            }
            if !consumed {
                match analysis.graph.hidden_consumer_on_route(
                    definition.node,
                    node,
                    &reached,
                    &mut work,
                ) {
                    Ok(false) => {
                        match analysis.graph.barrier_on_route(
                            definition.node,
                            node,
                            &analysis.barriers,
                            &[],
                            true,
                            &mut work,
                        ) {
                            Ok(true) => continue,
                            Ok(false) => {}
                            Err(_) => return true,
                        }
                        visit(
                            source,
                            value,
                            anchor,
                            root.optional
                                || analysis
                                    .root
                                    .optional_expressions
                                    .contains(&std::ptr::from_ref(source))
                                || analysis
                                    .root
                                    .optional_expressions
                                    .contains(&std::ptr::from_ref(value)),
                        );
                    }
                    Ok(true) => incomplete = true,
                    Err(_) => return true,
                }
            }
        }
    }
    incomplete
}

// D05.1: a selected derived binding is followed by a selected operation on
// the original definition. Names/operation semantics are rule-owned. Require
// structural dominance and an unconsumed derived binding; never infer that
// clone is deep, filter is pure, or the selected operation performs I/O.
#[cfg(test)]
pub(crate) fn visit_unused_derivation(
    file: &syn::File,
    mut select_source: impl for<'a> FnMut(&'a syn::Expr) -> Option<&'a syn::Expr>,
    mut select_sink: impl for<'a> FnMut(&'a syn::Expr) -> Option<&'a syn::Expr>,
    mut visit: impl FnMut(&syn::Expr, &syn::Expr, bool),
) -> bool {
    use super::NodeKind;
    let flow = FileFlow::analyze(file);
    let solved = FileSolutions::<()>::solve(&flow);
    let mut incomplete = solved.incomplete;
    let mut work = QueryBudget::default();
    for (root, solution) in flow.roots.iter().zip(&solved.roots) {
        let (Ok(analysis), Ok(solution)) = (&root.result, solution) else {
            continue;
        };
        if work.charge(analysis.root.uses.len()).is_err() {
            return true;
        }
        let paths: BTreeMap<_, _> = analysis
            .root
            .uses
            .iter()
            .enumerate()
            .map(|(index, usage)| (usage.path, index))
            .collect();
        let operand = |expr: &syn::Expr,
                       work: &mut QueryBudget|
         -> Result<Option<(BindingId, DefinitionId, NodeId)>, super::Error> {
            work.charge(128)?;
            let Some(syn::Expr::Path(path)) = transparent(expr, 128) else {
                return Ok(None);
            };
            let Some(&index) = paths.get(&std::ptr::from_ref(path)) else {
                return Ok(None);
            };
            let usage = &analysis.root.uses[index];
            let Resolution::Local(binding) = usage.resolution else {
                return Ok(None);
            };
            if usage.access != Access::Value {
                return Ok(None);
            }
            let Some(node) = analysis.use_nodes[index] else {
                return Ok(None);
            };
            let (definitions, _) = analysis.reaching_at(node, binding, work)?;
            if definitions.len() != 1 {
                return Ok(None);
            }
            Ok(Some((binding, definitions[0], node)))
        };
        let mut sources = Vec::new();
        let mut sinks = Vec::new();
        for (index, definition) in analysis.definitions.iter().enumerate() {
            if work.charge(129).is_err() {
                return true;
            }
            if definition.kind != super::DefinitionKind::Declaration
                || !solution
                    .at(definition.node)
                    .is_some_and(State::is_reachable)
            {
                continue;
            }
            let Some(node) = analysis.graph.node(definition.node) else {
                return true;
            };
            let Some(value) = rhs(&node.kind, definition.kind) else {
                continue;
            };
            let Some(original) = select_source(value) else {
                continue;
            };
            match operand(original, &mut work) {
                Ok(Some(identity)) if identity.0 != definition.binding => {
                    sources.push((DefinitionId(index), definition, value, identity))
                }
                Ok(Some(_)) => {}
                Ok(None) => incomplete = true,
                Err(_) => return true,
            }
        }
        if sources.is_empty() {
            continue;
        }
        for (index, node) in analysis.graph.nodes.iter().enumerate() {
            if work.charge(129).is_err() {
                return true;
            }
            let id = NodeId(index);
            if !solution.at(id).is_some_and(State::is_reachable) {
                continue;
            }
            let NodeKind::Try(expression) = &node.kind else {
                continue;
            };
            let Some(target) = select_sink(expression) else {
                continue;
            };
            match operand(target, &mut work) {
                Ok(Some(identity)) => sinks.push((id, *expression, identity)),
                Ok(None) => incomplete = true,
                Err(_) => return true,
            }
        }
        for (derived_id, derived, source, (original, version, _)) in sources {
            let reached = match analysis.graph.reachable(derived.node, None, &mut work) {
                Ok(reached) => reached,
                Err(_) => return true,
            };
            for &(sink_node, sink, (target, target_version, target_node)) in &sinks {
                if work.charge(1).is_err() {
                    return true;
                }
                if original != target || version != target_version || !reached[target_node.0] {
                    continue;
                }
                match analysis
                    .graph
                    .dominates(derived.node, target_node, &mut work)
                {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(_) => return true,
                }
                let Some(original_definition) = analysis.definitions.get(version.0) else {
                    return true;
                };
                match analysis.graph.definition_may_repeat(
                    derived.node,
                    original_definition.node,
                    target_node,
                    &mut work,
                ) {
                    Ok(false) => {}
                    Ok(true) => {
                        incomplete = true;
                        continue;
                    }
                    Err(_) => return true,
                }
                let Some(state) = solution.at(target_node) else {
                    return true;
                };
                if work.charge(state.entries() + 1).is_err() {
                    return true;
                }
                let (definitions, _) =
                    match analysis.reaching_at(target_node, derived.binding, &mut work) {
                        Ok(value) => value,
                        Err(_) => return true,
                    };
                if definitions.len() != 1 || definitions[0] != derived_id {
                    continue;
                }
                if state.observed_reference_overlap(original, derived.binding) {
                    continue;
                }
                let mut consumed = false;
                for (index, usage) in analysis.root.uses.iter().enumerate() {
                    if work.charge(1).is_err() {
                        return true;
                    }
                    if usage.resolution != Resolution::Local(derived.binding)
                        || usage.access == Access::Write
                    {
                        continue;
                    }
                    let Some(use_node) = analysis.use_nodes[index] else {
                        incomplete = true;
                        consumed = true;
                        break;
                    };
                    if !reached[use_node.0] {
                        continue;
                    }
                    match analysis.graph.may_reach(use_node, sink_node, &mut work) {
                        Ok(true) => {
                            consumed = true;
                            break;
                        }
                        Ok(false) => {}
                        Err(_) => return true,
                    }
                }
                if consumed {
                    continue;
                }
                match analysis.graph.hidden_consumer_on_route(
                    derived.node,
                    sink_node,
                    &reached,
                    &mut work,
                ) {
                    Ok(false) => {
                        let excluded_calls = selected_call_expression(sink)
                            .into_iter()
                            .collect::<Vec<_>>();
                        match analysis.graph.barrier_on_route(
                            derived.node,
                            sink_node,
                            &analysis.barriers,
                            &excluded_calls,
                            false,
                            &mut work,
                        ) {
                            Ok(false) => visit(
                                source,
                                sink,
                                root.optional
                                    || analysis
                                        .root
                                        .optional_expressions
                                        .contains(&std::ptr::from_ref(source))
                                    || analysis
                                        .root
                                        .optional_expressions
                                        .contains(&std::ptr::from_ref(sink)),
                            ),
                            Ok(true) => {}
                            Err(_) => return true,
                        }
                    }
                    Ok(true) => incomplete = true,
                    Err(_) => return true,
                }
            }
        }
    }
    incomplete
}

// Report a named input with no modeled read on a route to the selected
// delegation. The rule owns the wrapper/call shape. A read through an
// alias or preparation expression suppresses the candidate; it is not
// proof that the delegate receives the input or preserves its semantics.
#[cfg(test)]
pub(crate) fn visit_unread_delegation_inputs(
    file: &syn::File,
    mut select: impl for<'a> FnMut(&'a syn::Signature, &'a syn::Block) -> Option<&'a syn::Expr>,
    mut visit: impl FnMut(&syn::Signature, &syn::Ident, &syn::Expr, bool),
) -> bool {
    use super::NodeKind;
    use crate::dataflow::traversal::{Body, direct_pattern};
    let flow = FileFlow::analyze(file);
    let solved = FileSolutions::<()>::solve(&flow);
    let mut incomplete = solved.incomplete;
    let mut work = QueryBudget::default();
    for (root, solution) in flow.roots.iter().zip(&solved.roots) {
        let (Ok(analysis), Ok(solution)) = (&root.result, solution) else {
            continue;
        };
        let Body::Function(signature, block) = root.body else {
            continue;
        };
        if work
            .charge(analysis.graph.nodes.len() + signature.inputs.len() + block.stmts.len())
            .is_err()
        {
            return true;
        }
        let Some(sink) = select(signature, block) else {
            continue;
        };
        let Some(sink_node) = analysis
            .graph
            .nodes
            .iter()
            .enumerate()
            .find_map(|(index, node)| match &node.kind {
                NodeKind::Call(expr) if std::ptr::eq(*expr, sink) => Some(NodeId(index)),
                _ => None,
            })
        else {
            incomplete = true;
            continue;
        };
        if !solution.at(sink_node).is_some_and(State::is_reachable) {
            continue;
        }
        let reached = match analysis
            .graph
            .reachable(analysis.graph.entry, None, &mut work)
        {
            Ok(reached) => reached,
            Err(_) => return true,
        };
        match analysis.graph.hidden_consumer_on_route(
            analysis.graph.entry,
            sink_node,
            &reached,
            &mut work,
        ) {
            Ok(false) => {}
            Ok(true) => {
                incomplete = true;
                continue;
            }
            Err(_) => return true,
        }
        for argument in &signature.inputs {
            if work.charge(129).is_err() {
                return true;
            }
            let syn::FnArg::Typed(argument) = argument else {
                continue;
            };
            let Some(name) = direct_pattern(&argument.pat, 128) else {
                continue;
            };
            let Some([binding]) = analysis
                .root
                .pattern_defs
                .get(&std::ptr::from_ref(argument.pat.as_ref()))
                .map(Vec::as_slice)
            else {
                incomplete = true;
                continue;
            };
            let mut used = false;
            for (index, usage) in analysis.root.uses.iter().enumerate() {
                if work.charge(1).is_err() {
                    return true;
                }
                if usage.resolution != Resolution::Local(*binding) || usage.access == Access::Write
                {
                    continue;
                }
                let Some(node) = analysis.use_nodes[index] else {
                    incomplete = true;
                    used = true;
                    break;
                };
                if !reached[node.0] {
                    continue;
                }
                match analysis.graph.may_reach(node, sink_node, &mut work) {
                    Ok(true) => {
                        used = true;
                        break;
                    }
                    Ok(false) => {}
                    Err(_) => return true,
                }
            }
            if !used {
                visit(
                    signature,
                    name,
                    sink,
                    root.optional
                        || analysis
                            .root
                            .optional_expressions
                            .contains(&std::ptr::from_ref(sink)),
                );
            }
        }
    }
    incomplete
}

// D05.1: trace a selected returned value or call operand through local definitions in
// its selected match arm. The caller supplies AST identities, not spans or
// names. A single reaching definition is required at each alias step; an
// opaque effect, merged origin or exhausted walk is not a mapping proof.
#[cfg(test)]
pub(crate) fn visit_matched_value_origins<'ast>(
    file: &'ast syn::File,
    pairs: &[(&'ast syn::Pat, &'ast syn::Expr, &'ast syn::Expr)],
    mut classify: impl FnMut(&syn::Expr) -> bool,
    mut visit: impl FnMut(&syn::Pat, &syn::Expr, &syn::Expr, bool),
) -> bool {
    use super::NodeKind;
    let flow = FileFlow::analyze(file);
    let solved = FileSolutions::<()>::solve(&flow);
    let mut incomplete = solved.incomplete;
    let mut work = QueryBudget::default();
    let mut seen = BTreeSet::new();
    for (root, solution) in flow.roots.iter().zip(&solved.roots) {
        let (Ok(analysis), Ok(solution)) = (&root.result, solution) else {
            continue;
        };
        if work
            .charge(analysis.root.uses.len() + analysis.graph.nodes.len())
            .is_err()
        {
            return true;
        }
        let paths: BTreeMap<_, _> = analysis
            .root
            .uses
            .iter()
            .enumerate()
            .map(|(index, usage)| (usage.path, index))
            .collect();
        let mut patterns = BTreeMap::new();
        let mut values = BTreeMap::new();
        for (index, node) in analysis.graph.nodes.iter().enumerate() {
            match &node.kind {
                NodeKind::PatternBind(pattern) => {
                    patterns.insert(std::ptr::from_ref(*pattern), NodeId(index));
                }
                NodeKind::Call(expr) | NodeKind::Evaluate(expr) => {
                    values.insert(std::ptr::from_ref(*expr), NodeId(index));
                }
                _ => {}
            }
        }
        for (pair_index, &(pattern, call, argument)) in pairs.iter().enumerate() {
            if work.charge(1).is_err() {
                return true;
            }
            let Some(&arm) = patterns.get(&std::ptr::from_ref(pattern)) else {
                continue;
            };
            let Some(&sink) = values.get(&std::ptr::from_ref(call)) else {
                incomplete = true;
                continue;
            };
            seen.insert(pair_index);
            if !solution.at(sink).is_some_and(State::is_reachable) {
                continue;
            }
            match analysis.graph.dominates(arm, sink, &mut work) {
                Ok(true) => {}
                Ok(false) => {
                    incomplete = true;
                    continue;
                }
                Err(_) => return true,
            }
            let mut current = argument;
            let mut visited = BTreeSet::new();
            let mut finished = false;
            for _ in 0..128 {
                if work.charge(128).is_err() {
                    return true;
                }
                let Some(expr) = transparent(current, 128) else {
                    incomplete = true;
                    break;
                };
                if classify(expr) {
                    visit(
                        pattern,
                        call,
                        expr,
                        root.optional
                            || analysis
                                .root
                                .optional_expressions
                                .contains(&std::ptr::from_ref(call))
                            || analysis
                                .root
                                .optional_expressions
                                .contains(&std::ptr::from_ref(expr)),
                    );
                    finished = true;
                    break;
                }
                let syn::Expr::Path(path) = expr else {
                    finished = true;
                    break;
                };
                let Some(&index) = paths.get(&std::ptr::from_ref(path)) else {
                    incomplete = true;
                    break;
                };
                let UseLink::Reached {
                    definitions,
                    unknown,
                } = &analysis.uses[index]
                else {
                    incomplete = true;
                    break;
                };
                if *unknown || definitions.len() != 1 {
                    incomplete = true;
                    break;
                }
                let definition_id = definitions[0];
                if !visited.insert(definition_id) {
                    incomplete = true;
                    break;
                }
                let Some(definition) = analysis.definitions.get(definition_id.0) else {
                    return true;
                };
                let Some(node) = analysis.graph.node(definition.node) else {
                    return true;
                };
                let Some(value) = rhs(&node.kind, definition.kind) else {
                    finished = true;
                    break;
                };
                // Do not import a same-named value from a different arm.
                match analysis.graph.dominates(arm, definition.node, &mut work) {
                    Ok(true) => {}
                    Ok(false) => {
                        finished = true;
                        break;
                    }
                    Err(_) => return true,
                }
                current = value;
            }
            if !finished {
                incomplete = true;
            }
        }
    }
    incomplete || seen.len() != pairs.len()
}

// D05.1: project a rule-owned syntactic identity role through exact
// local alias definitions. No property is transferred across arbitrary
// calls, merged definitions, or opaque effects. A named role is a review
// candidate, not a resolved type, principal or authorization contract.
#[cfg(test)]
pub(crate) fn visit_named_call_origins<P: Copy>(
    file: &syn::File,
    mut select: impl for<'a> FnMut(&'a syn::Expr) -> Option<&'a syn::Expr>,
    mut classify: impl FnMut(&syn::Expr) -> Option<P>,
    mut visit: impl FnMut(&syn::Expr, &syn::Expr, P, bool),
) -> bool {
    use super::NodeKind;
    let flow = FileFlow::analyze(file);
    let solved = FileSolutions::<()>::solve(&flow);
    let mut incomplete = solved.incomplete;
    let mut work = QueryBudget::default();
    for (root, solution) in flow.roots.iter().zip(&solved.roots) {
        let (Ok(analysis), Ok(solution)) = (&root.result, solution) else {
            continue;
        };
        if work.charge(analysis.root.uses.len()).is_err() {
            return true;
        }
        let paths: BTreeMap<_, _> = analysis
            .root
            .uses
            .iter()
            .enumerate()
            .map(|(index, usage)| (usage.path, index))
            .collect();
        for (index, node) in analysis.graph.nodes.iter().enumerate() {
            if work.charge(129).is_err() {
                return true;
            }
            let NodeKind::Call(call) = &node.kind else {
                continue;
            };
            if !solution.at(NodeId(index)).is_some_and(State::is_reachable) {
                continue;
            }
            let Some(mut current) = select(call) else {
                continue;
            };
            let mut visited = BTreeSet::new();
            let mut finished = false;
            for _ in 0..128 {
                if work.charge(128).is_err() {
                    return true;
                }
                let Some(expr) = transparent(current, 128) else {
                    break;
                };
                if let Some(role) = classify(expr) {
                    visit(
                        call,
                        expr,
                        role,
                        root.optional
                            || analysis
                                .root
                                .optional_expressions
                                .contains(&std::ptr::from_ref(*call))
                            || analysis
                                .root
                                .optional_expressions
                                .contains(&std::ptr::from_ref(expr)),
                    );
                    finished = true;
                    break;
                }
                let syn::Expr::Path(path) = expr else {
                    finished = true;
                    break;
                };
                let Some(&usage) = paths.get(&std::ptr::from_ref(path)) else {
                    break;
                };
                let UseLink::Reached {
                    definitions,
                    unknown,
                } = &analysis.uses[usage]
                else {
                    break;
                };
                if *unknown || definitions.len() != 1 {
                    break;
                }
                let id = definitions[0];
                if !visited.insert(id) {
                    break;
                }
                let Some(definition) = analysis.definitions.get(id.0) else {
                    return true;
                };
                let Some(node) = analysis.graph.node(definition.node) else {
                    return true;
                };
                let Some(value) = rhs(&node.kind, definition.kind) else {
                    finished = true;
                    break;
                };
                current = value;
            }
            if !finished {
                incomplete = true;
            }
        }
    }
    incomplete
}

/// A narrow single-use provenance query. Consumers select the sink, the
/// initializer and exact intervening call identities whose effects are
/// independently accounted for. The ordinary reaching links are unchanged.
/// An allowed call is not a general effect summary or a type/purity proof.
/// Do not allow a call that can hide or alias the selected local's value.
/// The selected operand may be a direct value or an explicit shared reference;
/// the corresponding access must match. Mutable/indirect places are excluded.
/// The query verifies one modeled root occurrence and checks hidden effects
/// on the route to the selected sink; it is not global liveness or a proof
/// about opaque effects after the sink or other execution roots. When
/// selected, roots must be exact file-level function or method bodies.
pub(crate) fn visit_single_use_call_origins<'ast>(
    file: &'ast syn::File,
    selected_roots: Option<&[&syn::Block]>,
    select: impl for<'a> FnMut(&'a syn::Expr) -> Option<crate::dataflow::SingleUseOperand<'a>>,
    classify: impl FnMut(&syn::Expr) -> bool,
    accounted_calls: &[&'ast syn::Expr],
    visit: impl FnMut(&syn::Expr, &syn::Expr),
) -> bool {
    if accounted_calls.len() > 128 || selected_roots.is_some_and(|roots| roots.len() > 64) {
        return true;
    }
    let flow = match selected_roots {
        Some([]) => return false,
        Some(roots) => FileFlow::selected_top_level_functions(file, roots),
        None => FileFlow::analyze(file),
    };
    let solved = FileSolutions::<()>::solve(&flow);
    let allowed: BTreeSet<_> = accounted_calls
        .iter()
        .map(|call| std::ptr::from_ref(*call))
        .collect();
    project_single_use_origins(
        &solved,
        &allowed,
        &mut QueryBudget::default(),
        select,
        classify,
        visit,
    )
}

fn project_single_use_origins(
    solved: &FileSolutions<'_, '_, ()>,
    allowed: &BTreeSet<*const syn::Expr>,
    work: &mut QueryBudget,
    mut select: impl for<'a> FnMut(&'a syn::Expr) -> Option<crate::dataflow::SingleUseOperand<'a>>,
    mut classify: impl FnMut(&syn::Expr) -> bool,
    mut visit: impl FnMut(&syn::Expr, &syn::Expr),
) -> bool {
    let mut incomplete = solved.incomplete;
    for (root, solution) in solved.flow.roots.iter().zip(&solved.roots) {
        let (Ok(analysis), Ok(solution)) = (&root.result, solution) else {
            continue;
        };
        let report = (|| -> Result<bool, Error> {
            // Dense binding identities are root-local. Build the occurrence
            // index once, saturating at two: a read, write or detached use
            // all disqualify a binding with another occurrence.
            work.charge(
                analysis.root.uses.len()
                    + analysis.root.bindings.len()
                    + analysis.graph.nodes.len(),
            )?;
            let mut occurrences = vec![0_u8; analysis.root.bindings.len()];
            let mut paths = BTreeMap::new();
            for (index, occurrence) in analysis.root.uses.iter().enumerate() {
                paths.insert(occurrence.path, index);
                if let Resolution::Local(binding) = occurrence.resolution {
                    let count = occurrences
                        .get_mut(binding.0)
                        .ok_or(super::GraphError::InvalidNode)?;
                    *count = (*count + 1).min(2);
                }
            }
            // Only explicitly supplied, exact Call-node identities change
            // this query's local barrier vector, never the shared state.
            let mut barriers = analysis.barriers.clone();
            for (index, node) in analysis.graph.nodes.iter().enumerate() {
                work.charge(1)?;
                if let NodeKind::Call(expr) = &node.kind
                    && allowed.contains(&std::ptr::from_ref(*expr))
                {
                    barriers[index] = false;
                }
            }
            let mut partial = false;
            for (index, node) in analysis.graph.nodes.iter().enumerate() {
                work.charge(1)?;
                let NodeKind::Call(call) = &node.kind else {
                    continue;
                };
                let sink = NodeId(index);
                if !solution.at(sink).is_some_and(State::is_reachable) {
                    continue;
                }
                let Some(selected) = select(call) else {
                    continue;
                };
                if selected.require_unbound_callee {
                    work.charge(128)?;
                    let syn::Expr::Call(invocation) = call else {
                        continue;
                    };
                    let Some(syn::Expr::Path(path)) = transparent(&invocation.func, 128) else {
                        continue;
                    };
                    if path.qself.is_some()
                        || path.path.leading_colon.is_some()
                        || path.path.get_ident().is_none()
                    {
                        continue;
                    }
                    let Some(&callee) = paths.get(&std::ptr::from_ref(path)) else {
                        partial = true;
                        continue;
                    };
                    let occurrence = &analysis.root.uses[callee];
                    // Unbound only excludes local/unknown callable bindings.
                    // The caller's rule owns root item and import admission.
                    if occurrence.resolution != Resolution::Unbound
                        || occurrence.optional
                        || occurrence.access != Access::Value
                    {
                        continue;
                    }
                }
                let expr = selected.expr;
                // Charge the bounded operand walk only for an admitted
                // call, not every unrelated CFG node.
                work.charge(128)?;
                let (path, expected_access) = match transparent(expr, 128) {
                    Some(syn::Expr::Path(path)) => (path, Access::Value),
                    Some(syn::Expr::Reference(reference))
                        if reference.attrs.is_empty() && reference.mutability.is_none() =>
                    {
                        work.charge(128)?;
                        let Some(syn::Expr::Path(path)) = transparent(&reference.expr, 128) else {
                            continue;
                        };
                        (path, Access::SharedBorrow)
                    }
                    _ => continue,
                };
                let Some(&usage) = paths.get(&std::ptr::from_ref(path)) else {
                    partial = true;
                    continue;
                };
                let occurrence = &analysis.root.uses[usage];
                let Resolution::Local(binding) = occurrence.resolution else {
                    partial = true;
                    continue;
                };
                if occurrence.access != expected_access || root.optional || occurrence.optional {
                    continue;
                }
                let Some(use_node) = analysis.use_nodes[usage] else {
                    partial = true;
                    continue;
                };
                // Count all modeled occurrences, including detached reads
                // and writes, rather than guessing the input's ownership.
                work.charge(1)?;
                if occurrences.get(binding.0) != Some(&1) {
                    continue;
                }
                let (definitions, unknown) = analysis.reaching(
                    use_node,
                    binding,
                    &analysis.at,
                    &barriers,
                    &analysis.reachable,
                    work,
                )?;
                let [definition] = definitions.as_slice() else {
                    partial = true;
                    continue;
                };
                let definition = &analysis.definitions[definition.0];
                if definition.kind != super::DefinitionKind::Declaration {
                    continue;
                }
                let Some(defined) = analysis.graph.node(definition.node) else {
                    return Err(super::GraphError::InvalidNode.into());
                };
                work.charge(128)?;
                let Some(origin) =
                    rhs(&defined.kind, definition.kind).and_then(|expr| transparent(expr, 128))
                else {
                    continue;
                };
                if !classify(origin) {
                    continue;
                }
                if unknown
                    || analysis
                        .root
                        .optional_expressions
                        .contains(&std::ptr::from_ref(origin))
                    || analysis
                        .root
                        .optional_expressions
                        .contains(&std::ptr::from_ref(*call))
                    || !analysis.graph.dominates(definition.node, use_node, work)?
                    || !analysis.graph.dominates(use_node, sink, work)?
                    || analysis.graph.hidden_consumer_on_route(
                        definition.node,
                        sink,
                        &analysis.reachable,
                        work,
                    )?
                {
                    partial = true;
                    continue;
                }
                visit(call, origin);
            }
            Ok(partial)
        })();
        match report {
            Ok(partial) => incomplete |= partial,
            Err(_) => return true,
        }
    }
    incomplete
}

// D05.1: resolve selected operand identities back to a single field-read
// expression. Do not equate two separately evaluated projections, even
// when their names are identical. Only linked local reads participate.
#[cfg(test)]
pub(crate) fn visit_selected_field_origins<'ast>(
    file: &'ast syn::File,
    operands: &[&'ast syn::Expr],
    mut visit: impl FnMut(usize, &'ast syn::Expr, bool),
) -> bool {
    let flow = FileFlow::analyze(file);
    let solved = FileSolutions::<()>::solve(&flow);
    let mut incomplete = solved.incomplete;
    let mut work = QueryBudget::default();
    let mut seen = BTreeSet::new();
    for (root, solution) in flow.roots.iter().zip(&solved.roots) {
        let (Ok(analysis), Ok(solution)) = (&root.result, solution) else {
            continue;
        };
        if work.charge(analysis.root.uses.len()).is_err() {
            return true;
        }
        let paths: BTreeMap<_, _> = analysis
            .root
            .uses
            .iter()
            .enumerate()
            .map(|(index, usage)| (usage.path, index))
            .collect();
        for (index, &operand) in operands.iter().enumerate() {
            if work.charge(129).is_err() {
                return true;
            }
            let Some(syn::Expr::Path(path)) = transparent(operand, 128) else {
                continue;
            };
            let Some(&usage) = paths.get(&std::ptr::from_ref(path)) else {
                continue;
            };
            seen.insert(index);
            let Some(node) = analysis.use_nodes[usage] else {
                incomplete = true;
                continue;
            };
            if !solution.at(node).is_some_and(State::is_reachable) {
                continue;
            }
            let mut current = operand;
            let mut visited = BTreeSet::new();
            let mut conditional = root.optional;
            let mut finished = false;
            for _ in 0..128 {
                if work.charge(128).is_err() {
                    return true;
                }
                let Some(expr) = transparent(current, 128) else {
                    break;
                };
                conditional |= analysis
                    .root
                    .optional_expressions
                    .contains(&std::ptr::from_ref(expr));
                if matches!(expr, syn::Expr::Field(field) if field.attrs.is_empty()) {
                    visit(index, expr, conditional);
                    finished = true;
                    break;
                }
                let syn::Expr::Path(path) = expr else {
                    finished = true;
                    break;
                };
                let Some(&usage) = paths.get(&std::ptr::from_ref(path)) else {
                    break;
                };
                if analysis.root.uses[usage].access != Access::Value {
                    break;
                }
                let UseLink::Reached {
                    definitions,
                    unknown,
                } = &analysis.uses[usage]
                else {
                    break;
                };
                if *unknown || definitions.len() != 1 {
                    break;
                }
                let id = definitions[0];
                if !visited.insert(id) {
                    break;
                }
                let Some(definition) = analysis.definitions.get(id.0) else {
                    return true;
                };
                let Some(node) = analysis.graph.node(definition.node) else {
                    return true;
                };
                let Some(value) = rhs(&node.kind, definition.kind) else {
                    finished = true;
                    break;
                };
                current = value;
            }
            if !finished {
                incomplete = true;
            }
        }
    }
    incomplete || seen.len() != operands.len()
}

#[cfg(test)]
type LocalPaths = BTreeMap<*const syn::ExprPath, usize>;

#[cfg(test)]
fn local_operand(
    analysis: &Analysis<'_>,
    paths: &LocalPaths,
    expr: &syn::Expr,
    access: Access,
    work: &mut QueryBudget,
) -> Result<Option<(BindingId, DefinitionId, NodeId)>, super::GraphError> {
    work.charge(128)?;
    let Some(syn::Expr::Path(path)) = transparent(expr, 128) else {
        return Ok(None);
    };
    let Some(&index) = paths.get(&std::ptr::from_ref(path)) else {
        return Ok(None);
    };
    let occurrence = &analysis.root.uses[index];
    let Resolution::Local(binding) = occurrence.resolution else {
        return Ok(None);
    };
    if occurrence.access != access {
        return Ok(None);
    }
    let Some(node) = analysis.use_nodes[index] else {
        return Ok(None);
    };
    let UseLink::Reached { definitions, .. } = &analysis.uses[index] else {
        return Ok(None);
    };
    let [definition] = definitions.as_slice() else {
        return Ok(None);
    };
    Ok(Some((binding, *definition, node)))
}

#[cfg(test)]
fn value_operand(
    analysis: &Analysis<'_>,
    paths: &LocalPaths,
    expr: &syn::Expr,
    work: &mut QueryBudget,
) -> Result<Option<(BindingId, DefinitionId, NodeId)>, super::GraphError> {
    local_operand(analysis, paths, expr, Access::Value, work)
}

/// Match a discarded, singly propagated await to its local origin.
/// The rule selects the await and initializer shapes; this does not
/// resolve types, model cancellation, or merge deferred execution roots.
#[cfg(test)]
pub(crate) fn visit_discarded_await_origins(
    file: &syn::File,
    mut select_handle: impl for<'a> FnMut(&'a syn::Expr) -> Option<&'a syn::Expr>,
    mut select_origin: impl FnMut(&syn::Expr) -> bool,
    mut visit: impl FnMut(&syn::Expr, &syn::Expr, proc_macro2::Span, bool),
) -> bool {
    use super::{DefinitionKind, NodeKind};

    let flow = FileFlow::analyze(file);
    let solved = FileSolutions::<()>::solve(&flow);
    let mut incomplete = solved.incomplete;
    let mut work = QueryBudget::default();
    for (root, solution) in flow.roots.iter().zip(&solved.roots) {
        let (Ok(analysis), Ok(solution)) = (&root.result, solution) else {
            continue;
        };
        let report = (|| -> Result<bool, super::GraphError> {
            work.charge(analysis.root.uses.len())?;
            let paths: LocalPaths = analysis
                .root
                .uses
                .iter()
                .enumerate()
                .map(|(index, usage)| (usage.path, index))
                .collect();
            let mut wildcard_discards = BTreeMap::new();
            for node in &analysis.graph.nodes {
                work.charge(1)?;
                let NodeKind::Bind(local) = &node.kind else {
                    continue;
                };
                if !local.attrs.is_empty()
                    || !matches!(&local.pat, syn::Pat::Wild(wildcard) if wildcard.attrs.is_empty())
                {
                    continue;
                }
                let Some(init) = local.init.as_ref().filter(|init| init.diverge.is_none()) else {
                    continue;
                };
                work.charge(128)?;
                if let Some(expr @ syn::Expr::Try(_)) = transparent(&init.expr, 128) {
                    wildcard_discards.insert(std::ptr::from_ref(expr), local.span());
                }
            }

            let mut partial = false;
            for (index, node) in analysis.graph.nodes.iter().enumerate() {
                work.charge(1)?;
                let NodeKind::Try(join) = &node.kind else {
                    continue;
                };
                if !solution.at(NodeId(index)).is_some_and(State::is_reachable) {
                    continue;
                }
                let pointer = std::ptr::from_ref(*join);
                let Some(&anchor) = analysis
                    .root
                    .discarded_expressions
                    .get(&pointer)
                    .or_else(|| wildcard_discards.get(&pointer))
                else {
                    continue;
                };
                work.charge(128)?;
                let Some(syn::Expr::Path(handle)) =
                    select_handle(join).and_then(|expr| transparent(expr, 128))
                else {
                    continue;
                };
                let Some(&usage) = paths.get(&std::ptr::from_ref(handle)) else {
                    partial = true;
                    continue;
                };
                if analysis.root.uses[usage].access != Access::Value {
                    continue;
                }
                let (
                    Some(use_node),
                    UseLink::Reached {
                        definitions,
                        unknown,
                    },
                ) = (analysis.use_nodes[usage], &analysis.uses[usage])
                else {
                    partial = true;
                    continue;
                };
                let [definition] = definitions.as_slice() else {
                    partial = true;
                    continue;
                };
                let definition = &analysis.definitions[definition.0];
                if definition.kind != DefinitionKind::Declaration {
                    continue;
                }
                let Some(defining_node) = analysis.graph.node(definition.node) else {
                    return Err(super::GraphError::InvalidNode);
                };
                work.charge(256)?;
                let Some(origin) = rhs(&defining_node.kind, definition.kind)
                    .and_then(|expr| transparent(expr, 128))
                    .filter(|origin| select_origin(origin))
                else {
                    continue;
                };
                if *unknown
                    || !analysis
                        .graph
                        .dominates(definition.node, use_node, &mut work)?
                    || !analysis
                        .graph
                        .dominates(use_node, NodeId(index), &mut work)?
                {
                    partial = true;
                    continue;
                }
                let conditional = root.optional
                    || [origin, *join].iter().any(|expr| {
                        analysis
                            .root
                            .optional_expressions
                            .contains(&std::ptr::from_ref(*expr))
                    });
                visit(origin, join, anchor, conditional);
            }
            Ok(partial)
        })();
        match report {
            Ok(partial) => incomplete |= partial,
            Err(_) => return true,
        }
    }
    incomplete
}

#[cfg(test)]
pub(crate) struct ReturnDeclaration<'ast> {
    pub(crate) exit: &'ast syn::Expr,
    pub(crate) initializer: Option<&'ast syn::Expr>,
    pub(crate) clear_after_call: bool,
    pub(crate) uncertain: bool,
    pub(crate) conditional: bool,
}

/// Observe the direct local declaration of a return reached after an
/// exact selected call. A singleton reaching definition is not proof
/// that unknown effects preserved its runtime value.
#[cfg(test)]
pub(crate) fn visit_returns_after_calls<'ast>(
    file: &'ast syn::File,
    calls: &[&'ast syn::Expr],
    mut visit: impl FnMut(usize, ReturnDeclaration<'ast>),
) -> bool {
    use super::{DefinitionKind, NodeKind};

    let call_indices: BTreeMap<_, _> = calls
        .iter()
        .enumerate()
        .map(|(index, call)| (std::ptr::from_ref(*call), index))
        .collect();
    if call_indices.len() != calls.len() {
        return true;
    }
    let flow = FileFlow::analyze(file);
    let solved = FileSolutions::<()>::solve(&flow);
    let mut incomplete = solved.incomplete;
    let mut work = QueryBudget::default();
    let mut seen = BTreeSet::new();
    for (root, solution) in flow.roots.iter().zip(&solved.roots) {
        let (Ok(analysis), Ok(solution)) = (&root.result, solution) else {
            continue;
        };
        let report = (|| -> Result<bool, super::GraphError> {
            let mut selected = Vec::new();
            for (index, node) in analysis.graph.nodes.iter().enumerate() {
                work.charge(1)?;
                let NodeKind::Call(expr) = &node.kind else {
                    continue;
                };
                let Some(&call) = call_indices.get(&std::ptr::from_ref(*expr)) else {
                    continue;
                };
                if solution.at(NodeId(index)).is_some_and(State::is_reachable) {
                    seen.insert(call);
                    selected.push((NodeId(index), call));
                }
            }
            if selected.is_empty() {
                return Ok(false);
            }
            work.charge(analysis.root.uses.len() + 128)?;
            let paths: LocalPaths = analysis
                .root
                .uses
                .iter()
                .enumerate()
                .map(|(index, usage)| (usage.path, index))
                .collect();
            let tail = root_tail(root.body).map(|(expr, _)| expr);
            let mut modeled_tail = tail.is_none();
            let mut exits = Vec::new();
            for (index, node) in analysis.graph.nodes.iter().enumerate() {
                work.charge(1)?;
                let id = NodeId(index);
                let (exit, value) = match &node.kind {
                    NodeKind::Return(exit) => {
                        let syn::Expr::Return(value) = *exit else {
                            continue;
                        };
                        (*exit, value.expr.as_deref())
                    }
                    NodeKind::Evaluate(exit) | NodeKind::Call(exit) | NodeKind::Await(exit)
                        if tail.is_some_and(|tail| std::ptr::eq(tail, *exit)) =>
                    {
                        (*exit, Some(*exit))
                    }
                    _ => continue,
                };
                modeled_tail |= tail.is_some_and(|tail| std::ptr::eq(tail, exit));
                if solution.at(id).is_some_and(State::is_reachable) {
                    exits.push((id, exit, value));
                }
            }
            let mut partial = !modeled_tail;
            for (anchor, index) in selected {
                let reached = analysis.graph.reachable(anchor, None, &mut work)?;
                for &(exit_node, exit, value) in &exits {
                    work.charge(1)?;
                    if !reached[exit_node.0] {
                        continue;
                    }
                    let mut observation = ReturnDeclaration {
                        exit,
                        initializer: None,
                        clear_after_call: false,
                        uncertain: true,
                        conditional: root.optional
                            || analysis
                                .root
                                .optional_expressions
                                .contains(&std::ptr::from_ref(exit))
                            || analysis
                                .root
                                .optional_expressions
                                .contains(&std::ptr::from_ref(calls[index])),
                    };
                    work.charge(128)?;
                    if let Some(syn::Expr::Path(path)) =
                        value.and_then(|expr| transparent(expr, 128))
                        && let Some(&use_index) = paths.get(&std::ptr::from_ref(path))
                        && analysis.root.uses[use_index].access == Access::Value
                        && let Some(use_node) = analysis.use_nodes[use_index]
                        && let UseLink::Reached {
                            definitions,
                            unknown,
                        } = &analysis.uses[use_index]
                        && let [definition] = definitions.as_slice()
                        && analysis.graph.dominates(anchor, use_node, &mut work)?
                    {
                        let definition = &analysis.definitions[definition.0];
                        if definition.kind == DefinitionKind::Declaration
                            && analysis
                                .graph
                                .dominates(definition.node, use_node, &mut work)?
                            && (!analysis
                                .graph
                                .dominates(definition.node, anchor, &mut work)?
                                || !analysis.graph.definition_may_repeat(
                                    anchor,
                                    definition.node,
                                    use_node,
                                    &mut work,
                                )?)
                        {
                            let node = analysis
                                .graph
                                .node(definition.node)
                                .ok_or(super::GraphError::InvalidNode)?;
                            observation.initializer = rhs(&node.kind, definition.kind);
                            observation.uncertain = *unknown;
                            if observation.initializer.is_some() {
                                observation.clear_after_call = !intervening_effect_on_route(
                                    analysis, anchor, use_node, &mut work,
                                )?;
                            }
                        }
                    }
                    partial |= observation.initializer.is_none();
                    visit(index, observation);
                }
            }
            Ok(partial)
        })();
        match report {
            Ok(partial) => incomplete |= partial,
            Err(_) => return true,
        }
    }
    incomplete || seen.len() != calls.len()
}

/// Project an awaited read and a direct if-check of two outputs of the
/// same local declaration. The consumer owns the expected tuple slots and
/// operation shapes. This yields syntactic provenance, not a proof that a
/// generation is current or that every return is guarded.
#[cfg(test)]
pub(crate) fn visit_rechecked_cache_reads(
    file: &syn::File,
    mut read_key: impl for<'a> FnMut(&'a syn::Expr) -> Option<&'a syn::Expr>,
    mut check_token: impl for<'a> FnMut(&'a syn::Expr) -> Option<&'a syn::Expr>,
    mut capture: impl FnMut(&syn::Local, &syn::Expr, &syn::Expr) -> bool,
    mut visit: impl FnMut(&syn::Local, &syn::Expr, &syn::Expr, bool),
) -> bool {
    use super::{DefinitionKind, NodeKind};

    let flow = FileFlow::analyze(file);
    let solved = FileSolutions::<()>::solve(&flow);
    let mut incomplete = solved.incomplete;
    let mut work = QueryBudget::default();
    for (root, solution) in flow.roots.iter().zip(&solved.roots) {
        let (Ok(analysis), Ok(solution)) = (&root.result, solution) else {
            continue;
        };
        let observed = (|| -> Result<bool, super::GraphError> {
            work.charge(analysis.root.uses.len())?;
            let paths: LocalPaths = analysis
                .root
                .uses
                .iter()
                .enumerate()
                .map(|(index, usage)| (usage.path, index))
                .collect();
            let mut reads = BTreeMap::<NodeId, Vec<_>>::new();
            let mut conditions = BTreeSet::new();
            let mut partial = false;
            for (index, node) in analysis.graph.nodes.iter().enumerate() {
                work.charge(1)?;
                let id = NodeId(index);
                match &node.kind {
                    NodeKind::IfFalse(owner) => {
                        work.charge(128)?;
                        if let Some(condition) = transparent(&owner.cond, 128) {
                            conditions.insert(std::ptr::from_ref(condition));
                        }
                    }
                    NodeKind::Await(awaited)
                        if solution.at(id).is_some_and(State::is_reachable) =>
                    {
                        work.charge(128)?;
                        let Some(key) = read_key(awaited) else {
                            continue;
                        };
                        let Some((binding, definition, usage)) =
                            local_operand(analysis, &paths, key, Access::SharedBorrow, &mut work)?
                        else {
                            partial = true;
                            continue;
                        };
                        let definition = &analysis.definitions[definition.0];
                        if definition.kind == DefinitionKind::Declaration {
                            reads
                                .entry(definition.node)
                                .or_default()
                                .push((id, *awaited, key, usage, binding));
                        }
                    }
                    _ => {}
                }
            }
            if reads.is_empty() {
                return Ok(partial);
            }
            for (index, node) in analysis.graph.nodes.iter().enumerate() {
                work.charge(1)?;
                let id = NodeId(index);
                let NodeKind::Condition(check) = &node.kind else {
                    continue;
                };
                if !conditions.contains(&std::ptr::from_ref(*check))
                    || !solution.at(id).is_some_and(State::is_reachable)
                {
                    continue;
                }
                work.charge(128)?;
                let Some(token) = check_token(check) else {
                    continue;
                };
                let Some((token_binding, definition, token_usage)) =
                    value_operand(analysis, &paths, token, &mut work)?
                else {
                    partial = true;
                    continue;
                };
                let definition = &analysis.definitions[definition.0];
                if definition.kind != DefinitionKind::Declaration {
                    continue;
                }
                let Some(from_capture) = reads.get(&definition.node) else {
                    continue;
                };
                let Some(node) = analysis.graph.node(definition.node) else {
                    return Err(super::GraphError::InvalidNode);
                };
                let NodeKind::Bind(local) = &node.kind else {
                    continue;
                };
                for &(read_node, awaited, key, key_usage, key_binding) in from_capture {
                    work.charge(128)?;
                    if token_binding == key_binding || !capture(local, key, token) {
                        continue;
                    }
                    if !analysis
                        .graph
                        .dominates(definition.node, key_usage, &mut work)?
                        || !analysis.graph.dominates(key_usage, read_node, &mut work)?
                        || !analysis
                            .graph
                            .dominates(read_node, token_usage, &mut work)?
                        || !analysis.graph.dominates(token_usage, id, &mut work)?
                        || analysis.graph.definition_may_repeat(
                            read_node,
                            definition.node,
                            token_usage,
                            &mut work,
                        )?
                    {
                        continue;
                    }
                    // Stop if another unmodeled effect separates this
                    // specific await from the token's use in the check.
                    if intervening_effect_on_route(analysis, read_node, token_usage, &mut work)? {
                        partial = true;
                        continue;
                    }
                    let conditional = root.optional
                        || [awaited, *check, key, token].iter().any(|expr| {
                            analysis
                                .root
                                .optional_expressions
                                .contains(&std::ptr::from_ref(*expr))
                        });
                    visit(local, awaited, check, conditional);
                }
            }
            Ok(partial)
        })();
        match observed {
            Ok(partial) => incomplete |= partial,
            Err(_) => return true,
        }
    }
    incomplete
}

// Restrict the gap to the last selected operation and the first use.
// Traversing beyond that use would incorrectly treat a check call or
// other next-iteration effects as intervening along a loop backedge.
#[cfg(test)]
fn intervening_effect_on_route(
    analysis: &Analysis<'_>,
    from: NodeId,
    to: NodeId,
    work: &mut QueryBudget,
) -> Result<bool, super::GraphError> {
    let before_check = analysis.graph.reachable(from, Some(to), work)?;
    work.charge(analysis.graph.nodes.len())?;
    let mut seen = vec![false; analysis.graph.nodes.len()];
    let mut pending = vec![to];
    seen[to.0] = true;
    while let Some(node) = pending.pop() {
        work.charge(1)?;
        if node == from {
            continue;
        }
        if node != to
            && (analysis.barriers[node.0]
                || matches!(&analysis.graph.nodes[node.0].kind, NodeKind::FieldAssign(_)))
        {
            return Ok(true);
        }
        for edge in analysis.graph.predecessors(node)? {
            work.charge(1)?;
            let previous = edge.target;
            if before_check[previous.0] && !seen[previous.0] {
                seen[previous.0] = true;
                pending.push(previous);
            }
        }
    }
    Ok(false)
}

#[cfg(test)]
struct OrderedPair<'a, 'ast> {
    analysis: &'a Analysis<'ast>,
    solution: &'a Solution<()>,
    paths: &'a LocalPaths,
    first: &'ast syn::Expr,
    second: &'ast syn::Expr,
    second_node: NodeId,
    second_entry: NodeId,
    target: BindingId,
    first_receiver: Option<BindingId>,
    second_receiver: Option<BindingId>,
    same_receiver: bool,
    conditional: bool,
    tail: Option<&'ast syn::Expr>,
}

// D05.2: pair rule-selected propagated operations on the same syntactic target
// definition. A singleton reaching definition is a may-identity even
// across the selected first effect; it is not proof of value preservation.
// Stop at intervening effects and cyclic order rather than infer purity.
#[cfg(test)]
pub(crate) fn visit_ordered_operations(
    file: &syn::File,
    select: impl for<'a> FnMut(&'a syn::Expr) -> Option<(&'a syn::Expr, Option<&'a syn::Expr>)>,
    mut visit: impl FnMut(&syn::Expr, &syn::Expr, bool, bool),
) -> bool {
    project_ordered_operations(file, select, |pair, _| {
        visit(
            pair.first,
            pair.second,
            pair.same_receiver,
            pair.conditional,
        );
        Ok(false)
    })
}

#[cfg(test)]
fn project_ordered_operations(
    file: &syn::File,
    mut select: impl for<'a> FnMut(&'a syn::Expr) -> Option<(&'a syn::Expr, Option<&'a syn::Expr>)>,
    mut visit: impl FnMut(OrderedPair<'_, '_>, &mut QueryBudget) -> Result<bool, super::GraphError>,
) -> bool {
    use super::NodeKind;
    let flow = FileFlow::analyze(file);
    let solved = FileSolutions::<()>::solve(&flow);
    let mut incomplete = solved.incomplete;
    let mut work = QueryBudget::default();
    for (root, solution) in flow.roots.iter().zip(&solved.roots) {
        let (Ok(analysis), Ok(solution)) = (&root.result, solution) else {
            continue;
        };
        if work.charge(analysis.root.uses.len()).is_err() {
            return true;
        }
        let paths: BTreeMap<_, _> = analysis
            .root
            .uses
            .iter()
            .enumerate()
            .map(|(index, usage)| (usage.path, index))
            .collect();
        let mut operations = Vec::new();
        for (index, node) in analysis.graph.nodes.iter().enumerate() {
            if work.charge(1).is_err() {
                return true;
            }
            let id = NodeId(index);
            if !solution.at(id).is_some_and(State::is_reachable) {
                continue;
            }
            let NodeKind::Try(expression) = &node.kind else {
                continue;
            };
            if work.charge(128).is_err() {
                return true;
            }
            let Some((target, receiver)) = select(expression) else {
                continue;
            };
            let target = match value_operand(analysis, &paths, target, &mut work) {
                Ok(Some(target)) => target,
                Ok(None) => {
                    incomplete = true;
                    continue;
                }
                Err(_) => return true,
            };
            let receiver = match receiver {
                Some(receiver) => match value_operand(analysis, &paths, receiver, &mut work) {
                    Ok(Some(receiver)) => Some(receiver),
                    Ok(None) => {
                        incomplete = true;
                        continue;
                    }
                    Err(_) => return true,
                },
                None => None,
            };
            operations.push((id, *expression, target, receiver));
        }

        if work.charge(128).is_err() {
            return true;
        }
        let tail = root_tail(root.body).map(|(expression, _)| expression);
        for &(first_node, first, (binding, definition, _), receiver) in &operations {
            let reached = match analysis.graph.reachable(first_node, None, &mut work) {
                Ok(reached) => reached,
                Err(_) => return true,
            };
            for &(second_node, second, (other, version, target_node), other_receiver) in &operations
            {
                if work.charge(1).is_err() {
                    return true;
                }
                if first_node == second_node || binding != other || definition != version {
                    continue;
                }
                let entry = other_receiver.map_or(target_node, |(_, _, node)| node);
                if !reached[entry.0] {
                    continue;
                }
                match analysis.graph.dominates(first_node, entry, &mut work) {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(_) => return true,
                }
                match analysis.graph.may_reach(second_node, first_node, &mut work) {
                    Ok(false) => {}
                    Ok(true) => {
                        incomplete = true;
                        continue;
                    }
                    Err(_) => return true,
                }
                // A potential intervening effect on any route prevents
                // treating these as consecutive effects, even if the
                // source code happens to contain only two selected calls.
                if work.charge(analysis.graph.nodes.len()).is_err() {
                    return true;
                }
                let mut pending = vec![entry];
                let mut seen = vec![false; analysis.graph.nodes.len()];
                seen[entry.0] = true;
                let mut intervening = false;
                while let Some(node) = pending.pop() {
                    if work.charge(1).is_err() {
                        return true;
                    }
                    if node == first_node || !reached[node.0] {
                        continue;
                    }
                    let Some(value) = analysis.graph.node(node) else {
                        return true;
                    };
                    if node != entry
                        && matches!(
                            &value.kind,
                            NodeKind::Call(_)
                                | NodeKind::Await(_)
                                | NodeKind::Try(_)
                                | NodeKind::Opaque
                                | NodeKind::OpaqueMacro(_)
                                | NodeKind::Deferred
                                | NodeKind::Compound(_)
                                | NodeKind::IteratorNext
                                | NodeKind::FieldAssign(_)
                        )
                    {
                        intervening = true;
                        break;
                    }
                    let Ok(edges) = analysis.graph.predecessors(node) else {
                        return true;
                    };
                    for edge in edges {
                        if work.charge(1).is_err() {
                            return true;
                        }
                        if reached[edge.target.0] && !seen[edge.target.0] {
                            seen[edge.target.0] = true;
                            pending.push(edge.target);
                        }
                    }
                }
                if intervening {
                    continue;
                }
                let same_receiver = match (receiver, other_receiver) {
                    (None, None) => true,
                    (Some((left, left_version, _)), Some((right, right_version, _))) => {
                        if left == right && left_version != right_version {
                            continue;
                        }
                        if left != right {
                            let Some(state) = solution.at(entry) else {
                                return true;
                            };
                            if work.charge(state.entries() + 1).is_err() {
                                return true;
                            }
                            if state.observed_reference_overlap(left, right) {
                                continue;
                            }
                        }
                        left == right && left_version == right_version
                    }
                    _ => false,
                };
                let pair = OrderedPair {
                    analysis,
                    solution,
                    paths: &paths,
                    first,
                    second,
                    second_node,
                    second_entry: entry,
                    target: binding,
                    first_receiver: receiver.map(|(binding, _, _)| binding),
                    second_receiver: other_receiver.map(|(binding, _, _)| binding),
                    same_receiver,
                    conditional: root.optional
                        || analysis
                            .root
                            .optional_expressions
                            .contains(&std::ptr::from_ref(first))
                        || analysis
                            .root
                            .optional_expressions
                            .contains(&std::ptr::from_ref(second)),
                    tail,
                };
                match visit(pair, &mut work) {
                    Ok(partial) => incomplete |= partial,
                    Err(_) => return true,
                }
            }
        }
    }
    incomplete
}

// D05.2: extend an ordered operation pair to a returned local. Only the
// exact declaration initialized by the first operation can be the source.
#[cfg(test)]
pub(crate) fn visit_ordered_operations_returning_local(
    file: &syn::File,
    select: impl for<'a> FnMut(&'a syn::Expr) -> Option<(&'a syn::Expr, Option<&'a syn::Expr>)>,
    mut accept_pair: impl FnMut(&syn::Expr, &syn::Expr, bool) -> bool,
    mut return_operand: impl for<'a> FnMut(&'a syn::Expr) -> Option<&'a syn::Expr>,
    mut visit: impl FnMut(&syn::Expr, &syn::Expr, &syn::Expr, bool),
) -> bool {
    project_ordered_operations(file, select, |pair, work| {
        work.charge(256)?;
        if !accept_pair(pair.first, pair.second, pair.same_receiver) {
            return Ok(false);
        }
        let analysis = pair.analysis;
        let mut incomplete = false;
        let effect_bindings = [Some(pair.target), pair.first_receiver, pair.second_receiver];
        let reached = analysis.graph.reachable(pair.second_node, None, work)?;
        for (index, node) in analysis.graph.nodes.iter().enumerate() {
            work.charge(1)?;
            if !reached[index] {
                continue;
            }
            let exit = match &node.kind {
                NodeKind::Return(exit) => *exit,
                NodeKind::Call(exit) if pair.tail.is_some_and(|tail| std::ptr::eq(tail, *exit)) => {
                    *exit
                }
                _ => continue,
            };
            work.charge(128)?;
            let Some(operand) = return_operand(exit) else {
                continue;
            };
            let Some((binding, definition, usage)) =
                value_operand(analysis, pair.paths, operand, work)?
            else {
                incomplete = true;
                continue;
            };
            let origin = &analysis.definitions[definition.0];
            work.charge(128)?;
            if origin.kind != super::DefinitionKind::Declaration
                || !rhs(&analysis.graph.nodes[origin.node.0].kind, origin.kind)
                    .and_then(|expr| transparent(expr, 128))
                    .is_some_and(|init| std::ptr::eq(init, pair.first))
                || effect_bindings
                    .into_iter()
                    .flatten()
                    .any(|operand| operand == binding)
            {
                continue;
            }
            if !reached[usage.0]
                || !analysis
                    .graph
                    .dominates(origin.node, pair.second_entry, work)?
                || !analysis.graph.dominates(pair.second_node, usage, work)?
                || analysis.graph.may_reach(usage, pair.second_node, work)?
            {
                continue;
            }
            let Some(state) = pair.solution.at(pair.second_entry) else {
                return Err(super::GraphError::InvalidNode);
            };
            work.charge(3 * (state.entries() + 1))?;
            if effect_bindings
                .into_iter()
                .flatten()
                .any(|operand| state.observed_reference_overlap(binding, operand))
            {
                continue;
            }
            if analysis
                .graph
                .hidden_consumer_on_route(pair.second_node, usage, &reached, work)?
                || analysis.graph.barrier_on_route(
                    pair.second_node,
                    usage,
                    &analysis.barriers,
                    &[],
                    false,
                    work,
                )?
            {
                incomplete = true;
                continue;
            }
            visit(
                pair.first,
                pair.second,
                exit,
                pair.conditional
                    || analysis
                        .root
                        .optional_expressions
                        .contains(&std::ptr::from_ref(exit))
                    || analysis
                        .root
                        .optional_expressions
                        .contains(&std::ptr::from_ref(operand)),
            );
        }
        Ok(incomplete)
    })
}

// D05.2: a direct success-shaped field write followed by a fallible
// mutation on a distinct, non-overlapping local receiver. Direct field
// writes are represented as place effects; this query does not infer that
// the named field or mutation method has any particular runtime semantics.
#[cfg(test)]
pub(crate) fn visit_success_before_mutations(
    file: &syn::File,
    mut select_success: impl for<'a> FnMut(&'a syn::ExprAssign) -> Option<&'a syn::Expr>,
    mut select_mutation: impl for<'a> FnMut(
        &'a syn::Expr,
    ) -> Option<(
        &'a syn::Expr,
        Option<&'a syn::Expr>,
        Option<&'a syn::Expr>,
    )>,
    mut visit: impl FnMut(&syn::ExprAssign, &syn::Expr, bool),
) -> bool {
    let flow = FileFlow::analyze(file);
    let solved = FileSolutions::<()>::solve(&flow);
    let mut incomplete = solved.incomplete;
    let mut work = QueryBudget::default();

    for (root, solution) in flow.roots.iter().zip(&solved.roots) {
        let (Ok(analysis), Ok(solution)) = (&root.result, solution) else {
            continue;
        };
        if work
            .charge(analysis.root.uses.len() + analysis.graph.nodes.len())
            .is_err()
        {
            return true;
        }
        let paths: BTreeMap<_, _> = analysis
            .root
            .uses
            .iter()
            .enumerate()
            .map(|(index, usage)| (usage.path, index))
            .collect();
        let mut call_nodes = BTreeMap::new();
        let mut await_nodes = BTreeMap::new();
        for (index, node) in analysis.graph.nodes.iter().enumerate() {
            if work.charge(1).is_err() {
                return true;
            }
            match &node.kind {
                NodeKind::Call(expression) => {
                    let _previous =
                        call_nodes.insert(std::ptr::from_ref(*expression), NodeId(index));
                }
                NodeKind::Await(expression) => {
                    let _previous =
                        await_nodes.insert(std::ptr::from_ref(*expression), NodeId(index));
                }
                _ => {}
            }
        }

        let mut sources = Vec::new();
        for (index, node) in analysis.graph.nodes.iter().enumerate() {
            if work.charge(1).is_err() {
                return true;
            }
            let source_node = NodeId(index);
            if !solution.at(source_node).is_some_and(State::is_reachable) {
                continue;
            }
            let NodeKind::FieldAssign(assign) = &node.kind else {
                continue;
            };
            let Some(base) = select_success(assign) else {
                continue;
            };
            let Some(syn::Expr::Path(path)) = transparent(base, 128) else {
                incomplete = true;
                continue;
            };
            let Some(&usage_index) = paths.get(&std::ptr::from_ref(path)) else {
                incomplete = true;
                continue;
            };
            let usage = &analysis.root.uses[usage_index];
            if usage.access != Access::IndirectPlace {
                incomplete = true;
                continue;
            }
            let Resolution::Local(binding) = usage.resolution else {
                incomplete = true;
                continue;
            };
            let Some(state) = solution.at(source_node) else {
                return true;
            };
            if work.charge(state.entries() + 1).is_err() {
                return true;
            }
            let Some(origins) = state.origins_for(binding) else {
                incomplete = true;
                continue;
            };
            if origins.known().is_none() {
                incomplete = true;
                continue;
            }
            sources.push((source_node, *assign, binding, base));
        }

        let mut sinks = Vec::new();
        for (index, node) in analysis.graph.nodes.iter().enumerate() {
            if work.charge(1).is_err() {
                return true;
            }
            let sink_node = NodeId(index);
            if !solution.at(sink_node).is_some_and(State::is_reachable) {
                continue;
            }
            let NodeKind::Try(expression) = &node.kind else {
                continue;
            };
            let Some((call, awaited, receiver)) = select_mutation(expression) else {
                continue;
            };
            let Some(call_node) = call_nodes.get(&std::ptr::from_ref(call)).copied() else {
                incomplete = true;
                continue;
            };
            let awaited_node = if let Some(awaited) = awaited {
                let Some(node) = await_nodes.get(&std::ptr::from_ref(awaited)).copied() else {
                    incomplete = true;
                    continue;
                };
                Some(node)
            } else {
                None
            };
            let receiver = if let Some(receiver) = receiver {
                let Some(syn::Expr::Path(path)) = transparent(receiver, 128) else {
                    incomplete = true;
                    continue;
                };
                let Some(&usage_index) = paths.get(&std::ptr::from_ref(path)) else {
                    incomplete = true;
                    continue;
                };
                let usage = &analysis.root.uses[usage_index];
                let Resolution::Local(binding) = usage.resolution else {
                    incomplete = true;
                    continue;
                };
                if usage.access != Access::Value {
                    incomplete = true;
                    continue;
                }
                let Some(use_node) = analysis.use_nodes[usage_index] else {
                    incomplete = true;
                    continue;
                };
                let UseLink::Reached {
                    definitions,
                    unknown: false,
                } = &analysis.uses[usage_index]
                else {
                    incomplete = true;
                    continue;
                };
                if definitions.len() != 1 {
                    incomplete = true;
                    continue;
                }
                Some((binding, definitions[0], use_node))
            } else {
                None
            };
            sinks.push((sink_node, *expression, call_node, awaited_node, receiver));
        }

        for &(source_node, source, base_binding, source_base) in &sources {
            let reached = match analysis.graph.reachable(source_node, None, &mut work) {
                Ok(reached) => reached,
                Err(_) => return true,
            };
            for &(sink_node, sink, call_node, awaited_node, receiver) in &sinks {
                if work.charge(1).is_err() {
                    return true;
                }
                if !reached[sink_node.0] {
                    continue;
                }
                match analysis.graph.dominates(source_node, sink_node, &mut work) {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(_) => return true,
                }

                let Some(source_state) = solution.at(source_node) else {
                    return true;
                };
                if let Some((receiver_binding, receiver_definition, _)) = receiver {
                    if receiver_binding == base_binding {
                        continue;
                    }
                    if work.charge(source_state.entries() + 1).is_err() {
                        return true;
                    }
                    let Some(origins) = source_state.origins_for(receiver_binding) else {
                        continue;
                    };
                    if origins.known() != Some(receiver_definition)
                        || !source_state.observed_reference_disjoint(base_binding, receiver_binding)
                    {
                        continue;
                    }
                }

                // Rebinding the success receiver means the field write no
                // longer necessarily describes the object seen at the sink.
                let mut base_replaced = false;
                for definition in &analysis.definitions {
                    if work.charge(1).is_err() {
                        return true;
                    }
                    if definition.binding != base_binding || definition.node == source_node {
                        continue;
                    }
                    let after_source =
                        match analysis
                            .graph
                            .may_reach(source_node, definition.node, &mut work)
                        {
                            Ok(value) => value,
                            Err(_) => return true,
                        };
                    if !after_source {
                        continue;
                    }
                    match analysis
                        .graph
                        .may_reach(definition.node, sink_node, &mut work)
                    {
                        Ok(true) => {
                            base_replaced = true;
                            break;
                        }
                        Ok(false) => {}
                        Err(_) => return true,
                    }
                }
                if base_replaced {
                    continue;
                }

                // Every path from the field write to the selected mutation
                // must be free of another call, suspension, opaque operation,
                // field write or fallible operation. The selected call/await
                // itself is the only allowed effect at the sink.
                let mut pending = vec![sink_node];
                let mut seen = vec![false; analysis.graph.nodes.len()];
                seen[sink_node.0] = true;
                let mut intervening = false;
                while let Some(current) = pending.pop() {
                    if work.charge(1).is_err() {
                        return true;
                    }
                    if current == source_node || !reached[current.0] {
                        continue;
                    }
                    if current != sink_node && current != call_node && Some(current) != awaited_node
                    {
                        let Some(value) = analysis.graph.node(current) else {
                            return true;
                        };
                        if matches!(
                            &value.kind,
                            NodeKind::Call(_)
                                | NodeKind::Await(_)
                                | NodeKind::Try(_)
                                | NodeKind::Opaque
                                | NodeKind::OpaqueMacro(_)
                                | NodeKind::Deferred
                                | NodeKind::Compound(_)
                                | NodeKind::IteratorNext
                                | NodeKind::FieldAssign(_)
                        ) {
                            intervening = true;
                            break;
                        }
                    }
                    let Ok(predecessors) = analysis.graph.predecessors(current) else {
                        return true;
                    };
                    for edge in predecessors {
                        if work.charge(1).is_err() {
                            return true;
                        }
                        if reached[edge.target.0] && !seen[edge.target.0] {
                            seen[edge.target.0] = true;
                            pending.push(edge.target);
                        }
                    }
                }
                if intervening {
                    continue;
                }

                visit(
                    source,
                    sink,
                    root.optional
                        || analysis
                            .root
                            .optional_expressions
                            .contains(&std::ptr::from_ref(source_base))
                        || analysis
                            .root
                            .optional_expressions
                            .contains(&std::ptr::from_ref(sink)),
                );
            }
        }
    }
    incomplete
}

// D05.2: link a mutation result declaration to a direct is_err guard and
// a same-operation retry in that guard's then branch. The exact result
// binding and both operation operands must retain singleton local origins.
#[cfg(test)]
pub(crate) fn visit_unclassified_retries(
    file: &syn::File,
    mut select_initial: impl for<'a> FnMut(
        &'a syn::Expr,
    ) -> Option<(&'a syn::Expr, Option<&'a syn::Expr>)>,
    mut select_guard: impl for<'a> FnMut(&'a syn::ExprIf) -> Option<&'a syn::Expr>,
    mut select_retry: impl for<'a> FnMut(
        &'a syn::Expr,
    ) -> Option<(&'a syn::Expr, Option<&'a syn::Expr>)>,
    mut visit: impl FnMut(&syn::Expr, &syn::Expr, bool, bool, bool),
) -> bool {
    use super::{DefinitionKind, NodeKind};
    use crate::dataflow::traversal::direct_pattern;
    let flow = FileFlow::analyze(file);
    let solved = FileSolutions::<()>::solve(&flow);
    let mut incomplete = solved.incomplete;
    let mut work = QueryBudget::default();
    for (root, solution) in flow.roots.iter().zip(&solved.roots) {
        let (Ok(analysis), Ok(solution)) = (&root.result, solution) else {
            continue;
        };
        if work
            .charge(analysis.root.uses.len() + analysis.definitions.len())
            .is_err()
        {
            return true;
        }
        let paths: BTreeMap<_, _> = analysis
            .root
            .uses
            .iter()
            .enumerate()
            .map(|(index, usage)| (usage.path, index))
            .collect();
        let operand = |expr: &syn::Expr,
                       work: &mut QueryBudget|
         -> Result<
            Option<(BindingId, DefinitionId, NodeId, usize)>,
            super::GraphError,
        > {
            work.charge(128)?;
            let Some(syn::Expr::Path(path)) = transparent(expr, 128) else {
                return Ok(None);
            };
            let Some(&index) = paths.get(&std::ptr::from_ref(path)) else {
                return Ok(None);
            };
            let usage = &analysis.root.uses[index];
            let Resolution::Local(binding) = usage.resolution else {
                return Ok(None);
            };
            if usage.access == Access::Write {
                return Ok(None);
            }
            let Some(node) = analysis.use_nodes[index] else {
                return Ok(None);
            };
            let UseLink::Reached { definitions, .. } = &analysis.uses[index] else {
                return Ok(None);
            };
            if definitions.len() != 1 {
                return Ok(None);
            }
            Ok(Some((binding, definitions[0], node, index)))
        };
        let mut sources = Vec::new();
        for (index, node) in analysis.graph.nodes.iter().enumerate() {
            if work.charge(129).is_err() {
                return true;
            }
            let id = NodeId(index);
            if !solution.at(id).is_some_and(State::is_reachable) {
                continue;
            }
            let NodeKind::Bind(local) = &node.kind else {
                continue;
            };
            let Some(init) = local.init.as_ref().filter(|init| init.diverge.is_none()) else {
                continue;
            };
            let Some((target, receiver)) = select_initial(&init.expr) else {
                continue;
            };
            if direct_pattern(&local.pat, 128).is_none() {
                continue;
            }
            let Some([binding]) = analysis
                .root
                .pattern_defs
                .get(&std::ptr::from_ref(&local.pat))
                .map(Vec::as_slice)
            else {
                incomplete = true;
                continue;
            };
            let Some((definition_index, _definition)) = analysis
                .definitions
                .iter()
                .enumerate()
                .find(|(_, definition)| {
                    definition.node == id
                        && definition.binding == *binding
                        && definition.kind == DefinitionKind::Declaration
                })
            else {
                incomplete = true;
                continue;
            };
            let Some(mut source_call) = transparent(&init.expr, 128) else {
                incomplete = true;
                continue;
            };
            if let syn::Expr::Await(awaited) = source_call {
                if !awaited.attrs.is_empty() {
                    incomplete = true;
                    continue;
                }
                let Some(inner) = transparent(&awaited.base, 128) else {
                    incomplete = true;
                    continue;
                };
                source_call = inner;
            }
            let Some(call_node) = analysis.graph.nodes.iter().enumerate().find_map(
                |(call_index, node)| {
                    matches!(&node.kind, NodeKind::Call(call) if std::ptr::eq(*call, source_call))
                        .then_some(NodeId(call_index))
                },
            ) else {
                incomplete = true;
                continue;
            };
            let target = match operand(target, &mut work) {
                Ok(Some(value)) => value,
                Ok(None) => {
                    incomplete = true;
                    continue;
                }
                Err(_) => return true,
            };
            let receiver = match receiver {
                Some(receiver) => match operand(receiver, &mut work) {
                    Ok(Some(value)) => Some(value),
                    Ok(None) => {
                        incomplete = true;
                        continue;
                    }
                    Err(_) => return true,
                },
                None => None,
            };
            sources.push((
                call_node,
                id,
                DefinitionId(definition_index),
                *binding,
                init.expr.as_ref(),
                target,
                receiver,
            ));
        }
        for (index, node) in analysis.graph.nodes.iter().enumerate() {
            if work.charge(129).is_err() {
                return true;
            }
            let NodeKind::IfFalse(owner) = &node.kind else {
                continue;
            };
            if !solution.at(NodeId(index)).is_some_and(State::is_reachable)
                || !owner.attrs.is_empty()
                || owner.else_branch.is_some()
                || owner.then_branch.stmts.len() != 1
            {
                continue;
            }
            let Some(checked_expr) = select_guard(owner) else {
                continue;
            };
            let checked = match operand(checked_expr, &mut work) {
                Ok(Some(value)) => value,
                Ok(None) => {
                    incomplete = true;
                    continue;
                }
                Err(_) => return true,
            };
            let [syn::Stmt::Expr(retry_expr, Some(_))] = owner.then_branch.stmts.as_slice() else {
                continue;
            };
            let Some((retry_target_expr, retry_receiver_expr)) = select_retry(retry_expr) else {
                continue;
            };
            let Some(retry_core) = transparent(retry_expr, 128) else {
                incomplete = true;
                continue;
            };
            let Some(retry_node) = analysis.graph.nodes.iter().enumerate().find_map(|(retry_index, node)| {
                matches!(&node.kind, NodeKind::Try(expression) if std::ptr::eq(*expression, retry_core))
                    .then_some(NodeId(retry_index))
            }) else { incomplete = true; continue; };
            let retry_target = match operand(retry_target_expr, &mut work) {
                Ok(Some(value)) => value,
                Ok(None) => {
                    incomplete = true;
                    continue;
                }
                Err(_) => return true,
            };
            let retry_receiver = match retry_receiver_expr {
                Some(receiver) => match operand(receiver, &mut work) {
                    Ok(Some(value)) => Some(value),
                    Ok(None) => {
                        incomplete = true;
                        continue;
                    }
                    Err(_) => return true,
                },
                None => None,
            };
            for &(
                source_call,
                definition_node,
                definition,
                result_binding,
                source_expr,
                source_target,
                source_receiver,
            ) in &sources
            {
                if work.charge(1).is_err() {
                    return true;
                }
                if checked.0 != result_binding || checked.1 != definition {
                    continue;
                }
                let target_same =
                    source_target.0 == retry_target.0 && source_target.1 == retry_target.1;
                let receiver_same = match (source_receiver, retry_receiver) {
                    (None, None) => true,
                    (Some(left), Some(right)) => left.0 == right.0 && left.1 == right.1,
                    _ => false,
                };
                if !target_same || !receiver_same {
                    continue;
                }
                match (
                    analysis
                        .graph
                        .dominates(source_call, definition_node, &mut work),
                    analysis
                        .graph
                        .dominates(definition_node, checked.2, &mut work),
                    analysis.graph.dominates(checked.2, retry_node, &mut work),
                ) {
                    (Ok(true), Ok(true), Ok(true)) => {}
                    (Ok(_), Ok(_), Ok(_)) => continue,
                    _ => return true,
                }
                // The error result must be used only by this is_err check.
                let mut other_read = false;
                for (use_index, usage) in analysis.root.uses.iter().enumerate() {
                    if work.charge(1).is_err() {
                        return true;
                    }
                    if usage.resolution == Resolution::Local(result_binding)
                        && usage.access != Access::Write
                        && use_index != checked.3
                    {
                        other_read = true;
                        break;
                    }
                }
                if other_read {
                    continue;
                }
                let reached = match analysis.graph.reachable(source_call, None, &mut work) {
                    Ok(reached) => reached,
                    Err(_) => return true,
                };
                match analysis.graph.hidden_consumer_on_route(
                    source_call,
                    checked.2,
                    &reached,
                    &mut work,
                ) {
                    Ok(false) => {}
                    Ok(true) => {
                        incomplete = true;
                        continue;
                    }
                    Err(_) => return true,
                }
                let excluded_calls = [
                    selected_call_expression(&owner.cond),
                    selected_call_expression(retry_core),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>();
                match analysis.graph.barrier_on_route(
                    source_call,
                    retry_node,
                    &analysis.barriers,
                    &excluded_calls,
                    false,
                    &mut work,
                ) {
                    Ok(false) => {}
                    Ok(true) => continue,
                    Err(_) => return true,
                }
                visit(
                    source_expr,
                    retry_expr,
                    target_same,
                    receiver_same,
                    root.optional
                        || analysis
                            .root
                            .optional_expressions
                            .contains(&std::ptr::from_ref(source_expr))
                        || analysis
                            .root
                            .optional_expressions
                            .contains(&std::ptr::from_ref(checked_expr))
                        || analysis
                            .root
                            .optional_expressions
                            .contains(&std::ptr::from_ref(retry_expr)),
                );
            }
        }
    }
    incomplete
}

#[cfg(test)]
mod tests {
    use super::super::NodeKind;
    use super::*;
    use crate::dataflow::{bindings::BindingId, facts::Constant, traversal::Body};

    type Solved = Solution<&'static str>;

    fn analysis(item: &syn::ItemFn) -> Analysis<'_> {
        Analysis::build(
            Body::Function(&item.sig, &item.block),
            false,
            &mut QueryBudget::default(),
        )
        .unwrap()
    }

    fn solve(analysis: &Analysis<'_>) -> Solved {
        Solved::solve(analysis, Limits::default(), &mut Budget::file()).unwrap()
    }

    fn read(analysis: &Analysis<'_>, name: &str) -> (NodeId, BindingId) {
        let (index, _) = analysis.graph.nodes.iter().enumerate().rev().find(|(_, node)| {
            matches!(&node.kind, NodeKind::Evaluate(syn::Expr::Path(path)) if path.path.is_ident(name))
        }).unwrap();
        let binding = analysis
            .root
            .uses
            .iter()
            .zip(&analysis.use_nodes)
            .find_map(|(usage, id)| {
                if *id == Some(NodeId(index))
                    && let crate::dataflow::bindings::Resolution::Local(binding) = usage.resolution
                {
                    return Some(binding);
                }
                None
            })
            .unwrap();
        (NodeId(index), binding)
    }

    fn select_single_use_sink(expr: &syn::Expr) -> Option<crate::dataflow::SingleUseOperand<'_>> {
        let syn::Expr::Call(call) = expr else {
            return None;
        };
        matches!(&*call.func, syn::Expr::Path(path) if path.path.is_ident("sink"))
            .then(|| call.args.first())
            .flatten()
            .map(crate::dataflow::SingleUseOperand::direct)
    }

    fn is_single_use_source(expr: &syn::Expr) -> bool {
        matches!(expr, syn::Expr::Call(call)
            if matches!(&*call.func, syn::Expr::Path(path) if path.path.is_ident("source")))
    }

    #[test]
    fn single_use_projection_budgets_selected_calls_not_unrelated_nodes() {
        // A batch where every root has one candidate but most CFG nodes
        // do not participate. The old 129-unit per-node charge would
        // exhaust the common query budget before reviewing every root.
        let mut source = String::new();
        for index in 0..48 {
            source.push_str(&format!("fn root_{index}() {{"));
            source.push_str(&"1;".repeat(100));
            source.push_str("let value = source(); sink(value); }");
        }
        let file = syn::parse_file(&source).unwrap();
        let blocks: Vec<_> = file
            .items
            .iter()
            .filter_map(|item| {
                let syn::Item::Fn(function) = item else {
                    return None;
                };
                Some(function.block.as_ref())
            })
            .collect();
        let flow = FileFlow::selected_top_level_functions(&file, &blocks);
        let solved = FileSolutions::<()>::solve(&flow);
        assert!(!solved.incomplete);
        let graph_nodes: usize = flow
            .roots
            .iter()
            .map(|root| root.result.as_ref().unwrap().graph.nodes.len())
            .sum();
        assert!(129 * graph_nodes > QueryBudget::default().remaining);
        let mut work = QueryBudget::default();
        let mut observed = 0;
        assert!(!project_single_use_origins(
            &solved,
            &BTreeSet::new(),
            &mut work,
            select_single_use_sink,
            is_single_use_source,
            |_, _| observed += 1,
        ));
        assert_eq!(observed, 48);
        assert!(work.remaining > 0);
        let used = QueryBudget::default().remaining - work.remaining;
        assert!(used < 150_000, "nodes={graph_nodes}, query work={used}");
        let mut seen = 0;
        assert!(project_single_use_origins(
            &solved,
            &BTreeSet::new(),
            &mut QueryBudget { remaining: 1 },
            select_single_use_sink,
            is_single_use_source,
            |_, _| seen += 1,
        ));
        assert_eq!(seen, 0);
    }

    #[test]
    fn single_use_projection_requires_unbound_callee_when_requested() {
        let file = syn::parse_file(
            r#"
fn unbound() { let v = source(); sink(&v); }
fn local() { let sink = other; let v = source(); sink(&v); }
fn parameter(sink: FnPtr) { let v = source(); sink(&v); }
fn conditional() { #[cfg(feature = "other")] let sink = other; let v = source(); sink(&v); }
fn opaque() { declare!(); let v = source(); sink(&v); }
"#,
        )
        .unwrap();
        let flow = FileFlow::analyze(&file);
        let solved = FileSolutions::<()>::solve(&flow);
        let mut origins = Vec::new();
        project_single_use_origins(
            &solved,
            &BTreeSet::new(),
            &mut QueryBudget::default(),
            |expr| {
                select_single_use_sink(expr)
                    .map(|selected| crate::dataflow::SingleUseOperand::unbound_call(selected.expr))
            },
            is_single_use_source,
            |_, origin| origins.push(origin.span().start().line),
        );
        assert_eq!(origins, [2]);
    }

    #[test]
    fn single_use_projection_counts_writes_detached_reads_and_shadowed_bindings() {
        let file = syn::parse_file(
            r#"
fn plain() { let v = source(); sink(v); }
fn borrowed() { let v = source(); sink(&v); }
fn shadowed() { let v = source(); sink(v); let v = other(); use_it(v); }
fn reused() { let v = source(); sink(&v); use_it(v); }
fn rewritten() { let mut v = source(); v = other(); sink(v); }
fn detached() { let v = source(); sink(&v); return; use_it(v); }
fn mutable() { let mut v = source(); sink(&mut v); }
"#,
        )
        .unwrap();
        let flow = FileFlow::analyze(&file);
        let solved = FileSolutions::<()>::solve(&flow);
        let mut origins = Vec::new();
        assert!(!project_single_use_origins(
            &solved,
            &BTreeSet::new(),
            &mut QueryBudget::default(),
            select_single_use_sink,
            is_single_use_source,
            |_, origin| origins.push(origin.span().start().line),
        ));
        assert_eq!(origins, [2, 3, 4]);
    }

    #[test]
    fn branches_merge_equal_literals_but_not_conflicting_values() {
        for (rhs, expected) in [
            ("true", Constant::Known(Literal::Bool(true))),
            ("false", Constant::Unknown),
        ] {
            let item = syn::parse_str(&format!(
                "fn f(flag: bool) {{ let mut x = true; if flag {{ x = {rhs}; }} x; }}"
            ))
            .unwrap();
            let analysis = analysis(&item);
            let solution = solve(&analysis);
            let (node, binding) = read(&analysis, "x");
            let facts = solution.at(node).unwrap().get(binding).unwrap();
            assert_eq!(facts.constant(), &expected);
            assert_eq!(facts.origins().candidates().unwrap().len(), 2);
        }
    }

    #[test]
    fn parenthesized_write_replaces_only_the_resolved_local() {
        let item = syn::parse_str("fn f() { let mut x = false; let y = true; (x) = true; x; y; }")
            .unwrap();
        let analysis = analysis(&item);
        let solution = solve(&analysis);
        for name in ["x", "y"] {
            let (node, binding) = read(&analysis, name);
            let facts = solution.at(node).unwrap().get(binding).unwrap();
            assert_eq!(facts.constant(), &Constant::Known(Literal::Bool(true)));
            assert!(facts.origins().known().is_some());
        }
    }

    #[test]
    fn missing_pattern_identity_is_an_unknown_effect_not_a_noop() {
        let item: syn::ItemFn =
            syn::parse_str("fn f() { let x = true; let y = false; x; }").unwrap();
        let body = Body::Function(&item.sig, &item.block);
        let mut root = crate::dataflow::traversal::Root::for_body(
            body,
            false,
            crate::dataflow::bindings::Limits::default(),
        )
        .unwrap();
        let syn::Stmt::Local(local) = &item.block.stmts[1] else {
            panic!("fixture");
        };
        assert!(
            root.pattern_defs
                .remove(&std::ptr::from_ref(&local.pat))
                .is_some()
        );
        let analysis = Analysis::from_root(body, root, &mut QueryBudget::default()).unwrap();
        let solution = solve(&analysis);
        let (node, binding) = read(&analysis, "x");
        assert!(analysis.barriers.iter().any(|barrier| *barrier));
        assert!(
            solution
                .at(node)
                .unwrap()
                .get(binding)
                .unwrap()
                .origins()
                .has_unknown()
        );
        assert_eq!(
            solution.at(node).unwrap().get(binding).unwrap().constant(),
            &Constant::Unknown
        );
    }

    #[test]
    fn copied_unknown_rhs_remains_uncertain_after_fixpoint() {
        let item = syn::parse_str("fn f() { let x = opaque(); let y = x; y; }").unwrap();
        let analysis = analysis(&item);
        let solution = solve(&analysis);
        let (node, binding) = read(&analysis, "y");
        let facts = solution.at(node).unwrap().get(binding).unwrap();
        assert!(facts.origins().has_unknown());
        assert_eq!(facts.origins().candidates().unwrap().len(), 1);
        assert_eq!(facts.constant(), &Constant::Unknown);
    }

    #[test]
    fn loop_converges_with_zero_iteration_and_backedge_alternatives() {
        let item =
            syn::parse_str("fn f(flag: bool) { let mut x = true; while flag { x = false; } x; }")
                .unwrap();
        let analysis = analysis(&item);
        let solution = solve(&analysis);
        let (node, binding) = read(&analysis, "x");
        let facts = solution.at(node).unwrap().get(binding).unwrap();
        assert_eq!(facts.constant(), &Constant::Unknown);
        assert_eq!(facts.origins().candidates().unwrap().len(), 2);
        assert!(solution.visits > 0 && solution.visits <= ROOT_VISITS);
        assert!(solution.work <= ROOT_WORK && solution.retained <= MAX_FACT_ENTRIES);
    }

    #[test]
    fn dead_code_never_contributes_to_a_reachable_join() {
        let item =
            syn::parse_str("fn f() { let mut x = true; if false { x = false; } x; return; x; }")
                .unwrap();
        let analysis = analysis(&item);
        let solution = solve(&analysis);
        let (dead, binding) = read(&analysis, "x");
        assert!(!solution.at(dead).unwrap().is_reachable());
        let live = analysis.use_nodes.iter().flatten().copied().filter(|id| *id != dead)
            .find(|id| matches!(&analysis.graph.nodes[id.0].kind, NodeKind::Evaluate(syn::Expr::Path(path)) if path.path.is_ident("x"))).unwrap();
        assert_eq!(
            solution.at(live).unwrap().get(binding).unwrap().constant(),
            &Constant::Known(Literal::Bool(true))
        );
    }

    #[test]
    fn root_limits_return_errors_not_partial_proofs() {
        let item = syn::parse_str("fn f() { let x = true; x; }").unwrap();
        let analysis = analysis(&item);
        assert!(matches!(
            Solved::solve(
                &analysis,
                Limits {
                    visits: 1,
                    ..Limits::default()
                },
                &mut Budget::file()
            ),
            Err(SolveError::RootVisits)
        ));
        assert!(matches!(
            Solved::solve(
                &analysis,
                Limits {
                    work: 1,
                    ..Limits::default()
                },
                &mut Budget::file()
            ),
            Err(SolveError::RootWork)
        ));
        assert!(matches!(
            Solved::solve(
                &analysis,
                Limits {
                    retained: 1,
                    ..Limits::default()
                },
                &mut Budget::file()
            ),
            Err(SolveError::Retained)
        ));
    }

    #[test]
    fn worklist_order_agrees_for_branches_loops_and_alias_widening() {
        for source in [
            "fn f(flag: bool) { let mut x = true; if flag { x = false; } x; }",
            "fn f(flag: bool) { let mut x = true; while flag { x = false; } x; }",
            "fn f(flag: bool) { let x = true; let mut y = &x; let z = &y; if flag { y = unknown(); } let w = x; z; w; }",
            "fn f(flag: bool) { let mut x = true; while flag { let y = &mut x; if flag { continue; } y; break; } x; }",
        ] {
            let item = syn::parse_str(source).unwrap();
            let analysis = analysis(&item);
            let fifo = solve(&analysis);
            let lifo = Solved::solve_ordered(
                &analysis,
                Limits::default(),
                &mut Budget::file(),
                Order::Lifo,
            )
            .unwrap();
            assert_eq!(fifo.incoming, lifo.incoming, "{source}");
            assert_eq!(fifo.retained, lifo.retained, "{source}");
        }
    }

    #[test]
    fn file_retention_limit_preserves_completed_roots() {
        let file =
            syn::parse_file("fn a() { let x = true; x; } fn b() { let y = true; y; }").unwrap();
        let flow = FileFlow::analyze(&file);
        let first = flow.roots[0].result.as_ref().unwrap();
        let retained = solve(first).retained;
        assert!(retained > 0);
        let result = FileSolutions::<&str>::bounded_retained(
            &flow,
            Limits::default(),
            &mut Budget::file(),
            retained,
        );
        assert!(result.incomplete);
        assert!(result.roots[0].is_ok());
        assert!(matches!(&result.roots[1], Err(SolveError::FileRetained)));
    }

    #[test]
    fn evidence_requires_a_completed_root_not_a_partial_fixpoint() {
        let file =
            syn::parse_file("fn a() { let x = true; x; } fn b() { let y = false; y; } fn c() {}")
                .unwrap();
        let flow = FileFlow::analyze(&file);
        let first = solve(flow.roots[0].result.as_ref().unwrap());
        let solved = FileSolutions::<&str>::bounded(
            &flow,
            Limits::default(),
            &mut Budget {
                visits: first.visits + 1,
                work: FILE_WORK,
            },
        );
        assert!(solved.incomplete);
        assert!(solved.evidence(0, 0, &mut QueryBudget::default()).is_ok());
        assert!(matches!(
            solved.evidence(1, 0, &mut QueryBudget::default()),
            Err(EvidenceError::RootUnavailable)
        ));
        assert!(matches!(
            solved.evidence(2, 0, &mut QueryBudget::default()),
            Err(EvidenceError::RootUnexamined)
        ));
    }

    // Exercise the real completed-call consumer rather than treating a
    // successful low-level solve as evidence of projection coverage.
    #[test]
    fn completed_call_projection_retains_prefix_on_query_exhaustion() {
        fn select(expr: &syn::Expr) -> Option<&syn::Expr> {
            let syn::Expr::Call(call) = expr else {
                return None;
            };
            let syn::Expr::Path(path) = call.func.as_ref() else {
                return None;
            };
            if path.path.is_ident("sink") {
                call.args.first()
            } else {
                None
            }
        }
        fn classify(expr: &syn::Expr) -> Classification<&'static str> {
            if matches!(expr, syn::Expr::Lit(_)) {
                Classification::Candidate("literal")
            } else {
                Classification::Unknown
            }
        }
        let first = syn::parse_file("fn a() { sink(1); }").unwrap();
        let first_flow = FileFlow::analyze(&first);
        let first_solved = FileSolutions::<&str>::solve(&first_flow);
        let mut budget = QueryBudget::default();
        let initial = budget.remaining;
        let mut seen = 0;
        assert!(
            project_completed_calls(&first_solved, &mut budget, classify, select, |_, _, _| {
                seen += 1
            })
            .is_empty()
        );
        assert_eq!(seen, 1);
        let used = initial - budget.remaining;
        let file = syn::parse_file("fn a() { sink(1); } fn b() { sink(2); }").unwrap();
        let flow = FileFlow::analyze(&file);
        let solved = FileSolutions::<&str>::solve(&flow);
        let mut seen = 0;
        let stages = project_completed_calls(
            &solved,
            &mut QueryBudget { remaining: used },
            classify,
            select,
            |_, _, _| seen += 1,
        );
        assert!(stages.contains("completed-call-query-budget"), "{stages:?}");
        assert_eq!(seen, 1);
    }

    #[test]
    fn file_limits_retain_completed_roots_and_report_incomplete() {
        let file = syn::parse_file("fn a() {} fn b() {} fn c() {}").unwrap();
        let flow = FileFlow::analyze(&file);
        let solved = FileSolutions::<&str>::bounded(
            &flow,
            Limits::default(),
            &mut Budget {
                visits: 3,
                work: FILE_WORK,
            },
        );
        assert!(solved.incomplete);
        assert!(solved.roots[0].is_ok());
        assert!(matches!(&solved.roots[1], Err(SolveError::FileVisits)));
        assert_eq!(solved.roots.len(), 2);
        let complete = FileSolutions::<&str>::solve(&flow);
        assert!(!complete.incomplete);
        assert_eq!(complete.roots.len(), 3);
    }
}
