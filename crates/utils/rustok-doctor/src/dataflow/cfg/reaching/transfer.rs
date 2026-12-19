//! Map CFG nodes and edges to the shared transfer primitives. No solver or
//! semantic call summaries live here. Unsupported effects remain explicit.

use std::collections::{BTreeMap, BTreeSet};

use super::{Analysis, DefinitionId, DefinitionKind, Error, NodeId, NodeKind, QueryBudget};
use crate::dataflow::{
    Classification, MutationPolicy,
    bindings::{BindingId, Resolution, ScopeId},
    facts::{
        FactError, State,
        transfer::{Effect, Literal, Value},
    },
    traversal::{Access, ScopeKey, direct_pattern, transparent},
};

const DEPTH: usize = 128;

pub(super) enum Mutation<P> {
    Append {
        target: BindingId,
        source: Option<BindingId>,
        property: Option<P>,
    },
    Reset(BindingId),
}

enum Operation {
    Assign(BindingId, DefinitionId, Value),
    Mutate(BindingId),
    Unknown,
}

/// Definitions and scope membership are derived from the same live AST as
/// reaching definitions. Operations are built once, never on each iteration.
pub(super) struct Transfers {
    nodes: Vec<Vec<Operation>>,
    scopes: BTreeMap<ScopeKey, Vec<BindingId>>,
    parameters: Vec<BindingId>,
}

impl Transfers {
    pub(super) fn build(analysis: &Analysis<'_>, work: &mut QueryBudget) -> Result<Self, Error> {
        work.charge(analysis.graph.nodes.len())?;
        let mut result = Self {
            nodes: (0..analysis.graph.nodes.len())
                .map(|_| Vec::new())
                .collect(),
            scopes: BTreeMap::new(),
            parameters: Vec::new(),
        };
        let mut paths = BTreeMap::new();
        for usage in &analysis.root.uses {
            work.charge(1)?;
            // Conditional execution is represented by CFG edges. A
            // resolved local on the enabled path keeps its identity; an
            // ambiguous conditional shadow still resolves as Unknown.
            if let Resolution::Local(binding) = usage.resolution {
                let _previous = paths.insert(usage.path, (binding, usage.access));
            }
        }
        let mut scope_bindings: BTreeMap<ScopeId, Vec<BindingId>> = BTreeMap::new();
        for binding in analysis.root.bindings.ids_from(0) {
            work.charge(1)?;
            let declaration = analysis
                .root
                .bindings
                .binding(binding)
                .ok_or(Error::Identity)?;
            scope_bindings
                .entry(declaration.scope)
                .or_default()
                .push(binding);
        }
        for (&key, scope) in &analysis.root.scopes {
            work.charge(1)?;
            let bindings = scope_bindings.remove(scope).unwrap_or_default();
            let _previous = result.scopes.insert(key, bindings);
        }
        result.parameters = analysis
            .root
            .bindings
            .ids_from(0)
            .take(analysis.root.parameter_count)
            .collect();
        work.charge(result.parameters.len())?;
        for (index, definition) in analysis.definitions.iter().enumerate() {
            work.charge(1)?;
            let node = analysis
                .graph
                .node(definition.node)
                .ok_or(Error::Identity)?;
            let value =
                rhs(&node.kind, definition.kind).map_or(Value::Unknown, |expr| value(expr, &paths));
            result.nodes[definition.node.0].push(Operation::Assign(
                definition.binding,
                DefinitionId(index),
                value,
            ));
        }
        for (index, node) in analysis.graph.nodes.iter().enumerate() {
            work.charge(1)?;
            let operation = match &node.kind {
                NodeKind::Borrow(reference) if reference.mutability.is_some() => {
                    local(&reference.expr, &paths, Access::MutableBorrow)
                        .map_or(Operation::Unknown, Operation::Mutate)
                }
                NodeKind::FieldAssign(assign) => match transparent(&assign.left, DEPTH) {
                    Some(syn::Expr::Field(field)) if field.attrs.is_empty() => {
                        local(&field.base, &paths, Access::IndirectPlace)
                            .map_or(Operation::Unknown, Operation::Mutate)
                    }
                    _ => Operation::Unknown,
                },
                // Reuse the identity/link pass's uncertainty boundaries.
                // In particular unresolved writes and unmapped patterns
                // must not silently become no-ops in the forward solver.
                // No escape/summary model bounds arbitrary call effects yet.
                _ if analysis.barriers[index] => Operation::Unknown,
                _ => continue,
            };
            result.nodes[index].push(operation);
        }
        Ok(result)
    }

    /// Compute rule-owned RHS candidates once, against the same definition
    /// identities and direct-pattern policy as ordinary transfer lowering.
    pub(super) fn seed_properties<P: Clone + Ord>(
        analysis: &Analysis<'_>,
        work: &mut QueryBudget,
        classify: &mut impl FnMut(&syn::Expr) -> Classification<P>,
    ) -> Result<BTreeMap<DefinitionId, Classification<P>>, Error> {
        let mut seeds = BTreeMap::new();
        for (index, definition) in analysis.definitions.iter().enumerate() {
            work.charge(1)?;
            let node = analysis
                .graph
                .node(definition.node)
                .ok_or(Error::Identity)?;
            if let Some(expr) = rhs(&node.kind, definition.kind) {
                let classification = classify(expr);
                if !matches!(&classification, Classification::Unknown) {
                    let _previous = seeds.insert(DefinitionId(index), classification);
                }
            }
        }
        Ok(seeds)
    }

    /// Lower selected append shapes once. Compound assignments retain their
    /// opaque ordering; restrict the source to direct value/borrow or a
    /// rule-classified expression, never invent a nested evaluation result.
    pub(super) fn seed_mutations<P: Clone + Ord>(
        analysis: &Analysis<'_>,
        work: &mut QueryBudget,
        classify: &mut impl FnMut(&syn::Expr) -> Classification<P>,
        policy: MutationPolicy,
    ) -> Result<BTreeMap<NodeId, Mutation<P>>, Error> {
        let mut paths = BTreeMap::new();
        for usage in &analysis.root.uses {
            work.charge(1)?;
            if let Resolution::Local(binding) = usage.resolution {
                let _previous = paths.insert(usage.path, (binding, usage.access));
            }
        }
        let mut reset_locals = BTreeSet::new();
        for definition in &analysis.definitions {
            work.charge(1)?;
            let node = analysis
                .graph
                .node(definition.node)
                .ok_or(Error::Identity)?;
            if let NodeKind::Bind(local) = &node.kind
                && direct_pattern(&local.pat, DEPTH).is_some()
                && (policy.reset_pattern)(&local.pat)
            {
                reset_locals.insert(definition.binding);
            }
        }
        let mut mutations = BTreeMap::new();
        for (index, node) in analysis.graph.nodes.iter().enumerate() {
            work.charge(1)?;
            let (expression, access) = match &node.kind {
                NodeKind::Call(expr) => (*expr, Access::Value),
                NodeKind::Compound(expr) => (*expr, Access::ReadWrite),
                _ => continue,
            };
            let Some((target, source)) = (policy.select)(expression) else {
                continue;
            };
            let Some(source) = source else {
                // A direct method receiver or explicitly borrowed local,
                // never a projection, dereference or untyped alias.
                if !matches!(&node.kind, NodeKind::Call(_)) {
                    continue;
                }
                let binding =
                    local(target, &paths, Access::Value).or_else(|| match value(target, &paths) {
                        Value::Borrow {
                            target,
                            mutable: true,
                        } => Some(target),
                        _ => None,
                    });
                if let Some(binding) = binding
                    && reset_locals.contains(&binding)
                {
                    let _previous = mutations.insert(NodeId(index), Mutation::Reset(binding));
                }
                continue;
            };
            let Some(target) = local(target, &paths, access) else {
                continue;
            };
            let property = classify(source).candidate();
            let source = match value(source, &paths) {
                Value::Local(binding)
                | Value::CloneCandidate(binding)
                | Value::Borrow {
                    target: binding,
                    mutable: false,
                } => Some(binding),
                _ => None,
            };
            if property.is_some() || source.is_some() {
                let _previous = mutations.insert(
                    NodeId(index),
                    Mutation::Append {
                        target,
                        source,
                        property,
                    },
                );
            }
        }
        Ok(mutations)
    }

    #[cfg(test)]
    pub(super) fn apply_node<P: Clone + Ord>(
        &self,
        node: NodeId,
        state: &mut State<Literal, P>,
    ) -> Result<(), FactError> {
        self.apply_node_metered(node, state, &mut |_| Ok(()))
    }

    #[cfg(test)]
    pub(super) fn apply_node_metered<P: Clone + Ord, E: From<FactError>>(
        &self,
        node: NodeId,
        state: &mut State<Literal, P>,
        charge: &mut impl FnMut(usize) -> Result<(), E>,
    ) -> Result<(), E> {
        self.apply_node_seeded(node, state, &BTreeMap::new(), &BTreeMap::new(), charge)
    }

    pub(super) fn apply_node_seeded<P: Clone + Ord, E: From<FactError>>(
        &self,
        node: NodeId,
        state: &mut State<Literal, P>,
        seeds: &BTreeMap<DefinitionId, Classification<P>>,
        mutations: &BTreeMap<NodeId, Mutation<P>>,
        charge: &mut impl FnMut(usize) -> Result<(), E>,
    ) -> Result<(), E> {
        charge(state.entries() + 1)?;
        let mut next = state.clone();
        if let Some(Mutation::Append {
            target,
            source,
            property,
        }) = mutations.get(&node)
        {
            next.append_candidate(*target, *source, node.0, property.clone(), charge)?;
        }
        for operation in &self.nodes[node.0] {
            // Account for nested snapshots, alias scans and property copies
            // before the operation. Units are abstract fact work, not time.
            charge(8 * (next.entries() + 4))?;
            match operation {
                Operation::Assign(binding, definition, value) => {
                    let classification = seeds
                        .get(definition)
                        .cloned()
                        .unwrap_or(Classification::Unknown);
                    let value = if matches!(&classification, Classification::Independent(_))
                        && matches!(value, Value::Unknown)
                    {
                        Value::Independent
                    } else {
                        value.clone()
                    };
                    next.assign_with_property(
                        *binding,
                        *definition,
                        value,
                        classification.candidate(),
                    )?;
                }
                Operation::Mutate(binding) => next.effect(Effect::Places(&[*binding]))?,
                Operation::Unknown => next.effect(Effect::Unknown)?,
            }
        }
        if let Some(Mutation::Reset(binding)) = mutations.get(&node) {
            charge(8 * (next.entries() + 4))?;
            next.reset_properties(*binding)?;
        }
        *state = next;
        Ok(())
    }

    /// Drop locals from scopes actually left by this edge (including early
    /// exits and loop backedges). The common prefix remains in scope.
    #[cfg(test)]
    pub(super) fn apply_edge<P: Clone + Ord>(
        &self,
        analysis: &Analysis<'_>,
        from: NodeId,
        to: NodeId,
        state: &mut State<Literal, P>,
    ) -> Result<(), FactError> {
        self.apply_edge_metered(analysis, from, to, state, &mut |_| Ok(()))
    }

    pub(super) fn apply_edge_metered<P: Clone + Ord, E: From<FactError>>(
        &self,
        analysis: &Analysis<'_>,
        from: NodeId,
        to: NodeId,
        state: &mut State<Literal, P>,
        charge: &mut impl FnMut(usize) -> Result<(), E>,
    ) -> Result<(), E> {
        let exits_root = to == analysis.graph.exit;
        let from = &analysis.graph.nodes[from.0].scopes;
        let to = &analysis.graph.nodes[to.0].scopes;
        charge(from.len() + to.len() + state.entries() + 1)?;
        let common = from.iter().zip(to).take_while(|(a, b)| a == b).count();
        let mut next = state.clone();
        for key in from[common..].iter().rev() {
            if let Some(bindings) = self.scopes.get(key) {
                for &binding in bindings.iter().rev() {
                    charge(8 * (next.entries() + 4))?;
                    next.effect(Effect::ScopeExit(binding))?;
                }
            }
        }
        if exits_root {
            for &binding in self.parameters.iter().rev() {
                charge(8 * (next.entries() + 4))?;
                next.effect(Effect::ScopeExit(binding))?;
            }
        }
        *state = next;
        Ok(())
    }
}

pub(super) fn rhs<'ast>(
    kind: &NodeKind<'ast>,
    definition: DefinitionKind,
) -> Option<&'ast syn::Expr> {
    match kind {
        NodeKind::Bind(local)
            if definition == DefinitionKind::Declaration
                && direct_pattern(&local.pat, DEPTH).is_some() =>
        {
            local
                .init
                .as_ref()
                .filter(|init| init.diverge.is_none())
                .map(|init| init.expr.as_ref())
        }
        NodeKind::Assign(assign) => Some(assign.right.as_ref()),
        _ => None,
    }
}

type Paths = BTreeMap<*const syn::ExprPath, (BindingId, Access)>;

fn local(expr: &syn::Expr, paths: &Paths, access: Access) -> Option<BindingId> {
    let syn::Expr::Path(path) = transparent(expr, DEPTH)? else {
        return None;
    };
    let &(binding, actual) = paths.get(&std::ptr::from_ref(path))?;
    (actual == access).then_some(binding)
}

fn value(expr: &syn::Expr, paths: &Paths) -> Value {
    if let Some(literal) = Literal::from_expr(expr) {
        return Value::Literal(literal);
    }
    let Some(expr) = transparent(expr, DEPTH) else {
        return Value::Unknown;
    };
    match expr {
        syn::Expr::Reference(reference) if reference.attrs.is_empty() => {
            let mutable = reference.mutability.is_some();
            let access = if mutable {
                Access::MutableBorrow
            } else {
                Access::SharedBorrow
            };
            local(&reference.expr, paths, access)
                .map_or(Value::Unknown, |target| Value::Borrow { target, mutable })
        }
        syn::Expr::MethodCall(call)
            if call.attrs.is_empty()
                && call.method == "clone"
                && call.args.is_empty()
                && call.turbofish.is_none() =>
        {
            local(&call.receiver, paths, Access::Value)
                .map_or(Value::Unknown, Value::CloneCandidate)
        }
        _ => local(expr, paths, Access::Value).map_or(Value::Unknown, Value::Local),
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::EdgeKind;
    use super::*;
    use crate::dataflow::{
        facts::{Aliases, Constant},
        traversal::Body,
    };

    type Flow = State<Literal, &'static str>;

    fn build(item: &syn::ItemFn) -> (Analysis<'_>, Transfers) {
        let mut work = QueryBudget::default();
        let analysis =
            Analysis::build(Body::Function(&item.sig, &item.block), false, &mut work).unwrap();
        let transfers = Transfers::build(&analysis, &mut work).unwrap();
        (analysis, transfers)
    }

    fn run_linear(analysis: &Analysis<'_>, transfers: &Transfers) -> Flow {
        let mut state = Flow::entry();
        let mut current = analysis.graph.entry;
        while current != analysis.graph.exit {
            transfers.apply_node(current, &mut state).unwrap();
            let edges = &analysis.graph.nodes[current.0].successors;
            let edge = edges
                .iter()
                .find(|edge| edge.kind == EdgeKind::Normal)
                .unwrap();
            if edge.target == analysis.graph.exit {
                break;
            }
            transfers
                .apply_edge(analysis, current, edge.target, &mut state)
                .unwrap();
            current = edge.target;
        }
        state
    }

    #[test]
    fn direct_literal_copy_and_shadowed_binding_map_to_definitions() {
        let item = syn::parse_str("fn f() { let x = true; let x = x; let y = x; y; }").unwrap();
        let (analysis, transfers) = build(&item);
        let state = run_linear(&analysis, &transfers);
        for definition in &analysis.definitions {
            assert_eq!(
                state.get(definition.binding).unwrap().constant(),
                &Constant::Known(Literal::Bool(true))
            );
        }
    }

    #[test]
    fn mutable_borrow_keeps_local_alias_and_opaque_mutation_weakens_facts() {
        let item = syn::parse_str("fn f() { let mut x = true; let y = &mut x; y; }").unwrap();
        let (analysis, transfers) = build(&item);
        let state = run_linear(&analysis, &transfers);
        let x = analysis.definitions[0].binding;
        let y = analysis.definitions[1].binding;
        assert_eq!(state.get(x).unwrap().constant(), &Constant::Unknown);
        assert_eq!(state.get(y).unwrap().aliases(), &Aliases::local(x));
        let item = syn::parse_str("fn f() { let mut x = true; x += true; x; }").unwrap();
        let (analysis, transfers) = build(&item);
        assert_eq!(
            run_linear(&analysis, &transfers)
                .get(analysis.definitions[0].binding)
                .unwrap()
                .constant(),
            &Constant::Unknown
        );
    }

    #[test]
    fn block_exit_removes_only_inner_binding() {
        let item = syn::parse_str("fn f() { let x = true; { let y = false; y; } x; }").unwrap();
        let (analysis, transfers) = build(&item);
        let state = run_linear(&analysis, &transfers);
        assert_eq!(
            state
                .get(analysis.definitions[0].binding)
                .unwrap()
                .constant(),
            &Constant::Known(Literal::Bool(true))
        );
        assert_eq!(
            state
                .get(analysis.definitions[1].binding)
                .unwrap()
                .constant(),
            &Constant::Unknown
        );
        assert_eq!(
            state
                .get(analysis.definitions[1].binding)
                .unwrap()
                .origins()
                .known(),
            None
        );
    }

    #[test]
    fn root_exit_clears_parameters_even_without_a_body_scope() {
        let item = syn::parse_str("fn f(x: bool) {}").unwrap();
        let (analysis, transfers) = build(&item);
        let binding = analysis.definitions[0].binding;
        let mut state = Flow::entry();
        transfers
            .apply_node(analysis.graph.entry, &mut state)
            .unwrap();
        assert!(
            state
                .get(binding)
                .unwrap()
                .origins()
                .candidates()
                .unwrap()
                .contains(&DefinitionId(0))
        );
        transfers
            .apply_edge(
                &analysis,
                analysis.graph.entry,
                analysis.graph.exit,
                &mut state,
            )
            .unwrap();
        assert!(
            state
                .get(binding)
                .unwrap()
                .origins()
                .candidates()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn break_continue_and_return_edges_leave_lexical_scopes() {
        for (source, kind) in [
            ("fn f() { loop { let x = true; break; } }", EdgeKind::Break),
            (
                "fn f() { loop { let x = true; continue; } }",
                EdgeKind::Continue,
            ),
            ("fn f() { { let x = true; return; } }", EdgeKind::Return),
        ] {
            let item = syn::parse_str(source).unwrap();
            let (analysis, transfers) = build(&item);
            let definition = &analysis.definitions[0];
            let mut state = Flow::entry();
            transfers.apply_node(definition.node, &mut state).unwrap();
            let (from, to) = analysis
                .graph
                .nodes
                .iter()
                .enumerate()
                .find_map(|(index, node)| {
                    node.successors
                        .iter()
                        .find(|edge| edge.kind == kind)
                        .map(|edge| (NodeId(index), edge.target))
                })
                .unwrap();
            transfers
                .apply_edge(&analysis, from, to, &mut state)
                .unwrap();
            assert_eq!(
                state.get(definition.binding).unwrap().origins().known(),
                None
            );
        }
    }
}
