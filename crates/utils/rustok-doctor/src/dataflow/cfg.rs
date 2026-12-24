//! Bounded, root-local control-flow graph. Edges represent possible paths
//! through supported syntax, not proofs of runtime feasibility.

pub(super) mod reaching;

use proc_macro2::Span;
use syn::{BinOp, Block, Expr, Local, Pat, Stmt, spanned::Spanned};

use super::traversal::{ScopeKey, match_arm_pattern, transparent};

use crate::syntax::{
    conditional_attributes, expression_attributes, is_test_item, statement_attributes,
};

const MAX_NODES: usize = 8_192;
const MAX_EDGES: usize = 32_768;
const MAX_DEPTH: usize = 128;
const MAX_LOWERING_WORK: usize = 65_536;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct NodeId(usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EdgeKind {
    Normal,
    CfgEnabled,
    CfgDisabled,
    True,
    False,
    Match,
    NoMatch,
    TrySuccess,
    TryResidual,
    Return,
    Break,
    Continue,
    Backedge,
    IteratorItem,
    IteratorExhausted,
    UnknownExit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Edge {
    target: NodeId,
    kind: EdgeKind,
}

enum NodeKind<'ast> {
    Entry,
    Exit,
    Evaluate(&'ast Expr),
    /// Operands have already been evaluated; call effects are unresolved.
    Call(&'ast Expr),
    /// Await the evaluated operand; suspension and poll effects are unknown.
    Await(&'ast Expr),
    /// Direct syntactic local-place write after evaluating the RHS.
    Assign(&'ast syn::ExprAssign),
    /// Direct named-field write through a local base after evaluating the RHS.
    FieldAssign(&'ast syn::ExprAssign),
    Bind(&'ast Local),
    Borrow(&'ast syn::ExprReference),
    Deferred,
    Condition(&'ast Expr),
    Pattern,
    PatternBind(&'ast Pat),
    Return(&'ast Expr),
    Try(&'ast Expr),
    /// The condition's false continuation, with its exact if owner.
    IfFalse(&'ast syn::ExprIf),
    LoopHeader,
    IteratorNext,
    Break,
    Continue,
    Cfg,
    Join,
    /// The operation may have effects or internal control flow not modeled
    /// by this graph. No must-fact may be justified by passing this node.
    Opaque,
    /// Macro syntax retains its token stream for exact hidden-consumer classification.
    OpaqueMacro(&'ast syn::Macro),
    /// Retain AST identity for selected compound-assignment candidates,
    /// while preserving the opaque control-flow and effect boundary.
    Compound(&'ast Expr),
}

struct Node<'ast> {
    kind: NodeKind<'ast>,
    origin: Option<Span>,
    successors: Vec<Edge>,
    predecessors: Vec<Edge>,
    scopes: Vec<ScopeKey>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GraphError {
    Nodes,
    Edges,
    Nesting,
    InvalidNode,
    QueryWork,
    LoweringWork,
}

#[derive(Clone, Copy)]
struct Limits {
    nodes: usize,
    edges: usize,
    depth: usize,
    work: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            nodes: MAX_NODES,
            edges: MAX_EDGES,
            depth: MAX_DEPTH,
            work: MAX_LOWERING_WORK,
        }
    }
}

struct Graph<'ast> {
    nodes: Vec<Node<'ast>>,
    entry: NodeId,
    exit: NodeId,
    edge_count: usize,
    limits: Limits,
}

fn selected_call_matches(expression: &syn::Expr, selected: &syn::Expr) -> bool {
    match expression {
        syn::Expr::Call(_) | syn::Expr::MethodCall(_) => std::ptr::eq(expression, selected),
        syn::Expr::Paren(value) => selected_call_matches(&value.expr, selected),
        syn::Expr::Group(value) => selected_call_matches(&value.expr, selected),
        syn::Expr::Try(value) => selected_call_matches(&value.expr, selected),
        syn::Expr::Await(value) => selected_call_matches(&value.base, selected),
        syn::Expr::Unary(value) => selected_call_matches(&value.expr, selected),
        _ => false,
    }
}

impl<'ast> Graph<'ast> {
    fn new(limits: Limits) -> Result<Self, GraphError> {
        if limits.nodes < 2 {
            return Err(GraphError::Nodes);
        }
        Ok(Self {
            nodes: vec![
                Node {
                    kind: NodeKind::Entry,
                    origin: None,
                    successors: Vec::new(),
                    predecessors: Vec::new(),
                    scopes: Vec::new(),
                },
                Node {
                    kind: NodeKind::Exit,
                    origin: None,
                    successors: Vec::new(),
                    predecessors: Vec::new(),
                    scopes: Vec::new(),
                },
            ],
            entry: NodeId(0),
            exit: NodeId(1),
            edge_count: 0,
            limits,
        })
    }

    fn add(&mut self, kind: NodeKind<'ast>, origin: Option<Span>) -> Result<NodeId, GraphError> {
        if self.nodes.len() >= self.limits.nodes {
            return Err(GraphError::Nodes);
        }
        let id = NodeId(self.nodes.len());
        self.nodes.push(Node {
            kind,
            origin,
            successors: Vec::new(),
            predecessors: Vec::new(),
            scopes: Vec::new(),
        });
        Ok(id)
    }

    fn connect(&mut self, from: NodeId, to: NodeId, kind: EdgeKind) -> Result<(), GraphError> {
        if from.0 >= self.nodes.len() || to.0 >= self.nodes.len() || from == self.exit {
            return Err(GraphError::InvalidNode);
        }
        if self.edge_count >= self.limits.edges {
            return Err(GraphError::Edges);
        }
        self.nodes[from.0]
            .successors
            .push(Edge { target: to, kind });
        self.nodes[to.0]
            .predecessors
            .push(Edge { target: from, kind });
        self.edge_count += 1;
        Ok(())
    }

    fn node(&self, id: NodeId) -> Option<&Node<'ast>> {
        self.nodes.get(id.0)
    }

    fn successors(&self, id: NodeId) -> Result<&[Edge], GraphError> {
        self.node(id)
            .map(|node| node.successors.as_slice())
            .ok_or(GraphError::InvalidNode)
    }

    /// In the reverse adjacency list Edge::target is the predecessor.
    fn predecessors(&self, id: NodeId) -> Result<&[Edge], GraphError> {
        self.node(id)
            .map(|node| node.predecessors.as_slice())
            .ok_or(GraphError::InvalidNode)
    }

    /// Walk the modeled may-paths, including unknown exits. Nodes are marked
    /// when queued, so cycles and fan-in never inflate the pending stack.
    /// The caller owns a shared budget across related queries.
    fn reachable(
        &self,
        start: NodeId,
        omitted: Option<NodeId>,
        work: &mut QueryBudget,
    ) -> Result<Vec<bool>, GraphError> {
        self.reachable_excluding(start, omitted, None, work)
    }

    fn reachable_excluding(
        &self,
        start: NodeId,
        omitted: Option<NodeId>,
        omitted_edge: Option<(NodeId, Edge)>,
        work: &mut QueryBudget,
    ) -> Result<Vec<bool>, GraphError> {
        if self.node(start).is_none() || omitted.is_some_and(|id| self.node(id).is_none()) {
            return Err(GraphError::InvalidNode);
        }
        // Account for initialization as well as traversal. No uncharged
        // O(N) allocation for every query on an exhausted budget.
        work.charge(self.nodes.len())?;
        let mut reached = vec![false; self.nodes.len()];
        if omitted == Some(start) {
            return Ok(reached);
        }
        let mut pending = vec![start];
        reached[start.0] = true;
        while let Some(id) = pending.pop() {
            work.charge(1)?;
            for edge in self.successors(id)? {
                work.charge(1)?;
                if omitted_edge == Some((id, *edge))
                    || omitted == Some(edge.target)
                    || reached[edge.target.0]
                {
                    continue;
                }
                reached[edge.target.0] = true;
                pending.push(edge.target);
            }
        }
        Ok(reached)
    }

    /// Is there a modeled path, not necessarily a feasible runtime path?
    fn may_reach(
        &self,
        from: NodeId,
        to: NodeId,
        work: &mut QueryBudget,
    ) -> Result<bool, GraphError> {
        if self.node(to).is_none() {
            return Err(GraphError::InvalidNode);
        }
        Ok(self.reachable(from, None, work)?[to.0])
    }

    /// A static definition can execute again between a check and a use
    /// without revisiting the check. Equal definition IDs then do not
    /// identify the same dynamic instance. Only modeled paths are queried.
    fn definition_may_repeat(
        &self,
        check: NodeId,
        definition: NodeId,
        usage: NodeId,
        work: &mut QueryBudget,
    ) -> Result<bool, GraphError> {
        if self.node(usage).is_none()
            || self.node(check).is_none()
            || self.node(definition).is_none()
        {
            return Err(GraphError::InvalidNode);
        }
        if definition == check || !self.may_reach(check, definition, work)? {
            return Ok(false);
        }
        Ok(self.reachable(definition, Some(check), work)?[usage.0])
    }

    /// Find any modeled effect barrier on a path from `from` to `to`.
    /// Selected endpoint calls can be excluded because their own effects are
    /// part of the rule's operation, not an intervening mutation.
    fn barrier_on_route(
        &self,
        from: NodeId,
        to: NodeId,
        barriers: &[bool],
        excluded_calls: &[&syn::Expr],
        ignore_calls: bool,
        work: &mut QueryBudget,
    ) -> Result<bool, GraphError> {
        let count = self.nodes.len();
        if barriers.len() != count || self.node(from).is_none() || self.node(to).is_none() {
            return Err(GraphError::InvalidNode);
        }
        work.charge(count)?;
        let mut reaches_to = vec![false; count];
        let mut pending = vec![to];
        reaches_to[to.0] = true;
        while let Some(node) = pending.pop() {
            work.charge(1)?;
            for edge in self.predecessors(node)? {
                work.charge(1)?;
                if !reaches_to[edge.target.0] {
                    reaches_to[edge.target.0] = true;
                    pending.push(edge.target);
                }
            }
        }
        if !reaches_to[from.0] {
            return Ok(false);
        }
        let mut seen = vec![false; count];
        let mut pending = vec![from];
        seen[from.0] = true;
        while let Some(node) = pending.pop() {
            work.charge(1)?;
            if node != from && node != to && barriers[node.0] {
                let selected_effect = match &self.nodes[node.0].kind {
                    NodeKind::Call(call) => {
                        ignore_calls
                            || excluded_calls
                                .iter()
                                .any(|excluded| std::ptr::eq(*call, *excluded))
                    }
                    NodeKind::Await(awaited) => excluded_calls
                        .iter()
                        .any(|excluded| selected_call_matches(awaited, excluded)),
                    _ => false,
                };
                if !selected_effect {
                    return Ok(true);
                }
            }
            for edge in &self.nodes[node.0].successors {
                work.charge(1)?;
                let next = edge.target;
                if reaches_to[next.0] && !seen[next.0] {
                    seen[next.0] = true;
                    pending.push(next);
                }
            }
        }
        Ok(false)
    }

    /// A macro with tokens can mention a local that is invisible to
    /// ordinary traversal. A zero-token macro is instead handled as an
    /// effect barrier by `barrier_on_route`.
    fn hidden_consumer_on_route(
        &self,
        from: NodeId,
        to: NodeId,
        reached: &[bool],
        work: &mut QueryBudget,
    ) -> Result<bool, GraphError> {
        if reached.len() != self.nodes.len() || self.node(from).is_none() || self.node(to).is_none()
        {
            return Err(GraphError::InvalidNode);
        }
        work.charge(self.nodes.len())?;
        let mut seen = vec![false; self.nodes.len()];
        let mut pending = vec![to];
        seen[to.0] = true;
        while let Some(id) = pending.pop() {
            work.charge(1)?;
            if !reached[id.0] || id == from {
                continue;
            }
            if id != to {
                let hidden = match &self.nodes[id.0].kind {
                    NodeKind::Opaque => true,
                    NodeKind::OpaqueMacro(value) => !value.tokens.is_empty(),
                    NodeKind::Deferred | NodeKind::Compound(_) => true,
                    _ => false,
                };
                if hidden {
                    return Ok(true);
                }
            }
            for edge in self.predecessors(id)? {
                work.charge(1)?;
                if !seen[edge.target.0] && reached[edge.target.0] {
                    seen[edge.target.0] = true;
                    pending.push(edge.target);
                }
            }
        }
        Ok(false)
    }

    /// A shared successor can dominate a use without its incoming edge
    /// dominating that use (notably short-circuit boolean joins).
    fn edge_dominates(
        &self,
        from: NodeId,
        edge: Edge,
        usage: NodeId,
        work: &mut QueryBudget,
    ) -> Result<bool, GraphError> {
        let node = self.node(from).ok_or(GraphError::InvalidNode)?;
        if self.node(usage).is_none() {
            return Err(GraphError::InvalidNode);
        }
        work.charge(node.successors.len())?;
        if !node.successors.contains(&edge) {
            return Err(GraphError::InvalidNode);
        }
        let reached = self.reachable(self.entry, None, work)?;
        if !reached[usage.0] || !reached[from.0] {
            return Ok(false);
        }
        Ok(!self.reachable_excluding(self.entry, None, Some((from, edge)), work)?[usage.0])
    }

    /// Structural domination only: every modeled entry-to-use path visits
    /// candidate. An unreachable use is never vacuously dominated. This does
    /// not establish a guard outcome or preserved value across opaque effects.
    /// No dense all-pairs dominator matrix: one bounded exclusion walk is
    /// enough for a focused candidate/use query.
    fn dominates(
        &self,
        candidate: NodeId,
        usage: NodeId,
        work: &mut QueryBudget,
    ) -> Result<bool, GraphError> {
        if self.node(candidate).is_none() || self.node(usage).is_none() {
            return Err(GraphError::InvalidNode);
        }
        let reached = self.reachable(self.entry, None, work)?;
        if !reached[usage.0] || !reached[candidate.0] {
            return Ok(false);
        }
        if candidate == usage || candidate == self.entry {
            return Ok(true);
        }
        Ok(!self.reachable(self.entry, Some(candidate), work)?[usage.0])
    }
}

/// Initial query budget, independent of graph construction limits.
/// Share one instance across a root's queries, not one per candidate.
const MAX_QUERY_WORK: usize = 500_000;

struct QueryBudget {
    remaining: usize,
}

impl Default for QueryBudget {
    fn default() -> Self {
        Self {
            remaining: MAX_QUERY_WORK,
        }
    }
}

impl QueryBudget {
    fn charge(&mut self, units: usize) -> Result<(), GraphError> {
        match self.remaining.checked_sub(units) {
            Some(remaining) => {
                self.remaining = remaining;
                Ok(())
            }
            None => {
                self.remaining = 0;
                Err(GraphError::QueryWork)
            }
        }
    }
}

/// Lower supported syntax into possible execution paths. Unsupported effects
/// retain a possible normal continuation and an unknown exit. A detached
/// continuation after a terminator preserves source nodes without making them
/// reachable from that terminator.
#[derive(Clone, Copy)]
struct Target<'ast> {
    label: Option<&'ast syn::Lifetime>,
    exit: NodeId,
    // Labeled blocks allow break, but not continue.
    header: Option<NodeId>,
}

struct Lower<'ast> {
    graph: Graph<'ast>,
    targets: Vec<Target<'ast>>,
    scopes: Vec<ScopeKey>,
    remaining: usize,
}

impl<'ast> Lower<'ast> {
    #[cfg(test)]
    fn block(block: &'ast Block, limits: Limits) -> Result<Graph<'ast>, GraphError> {
        Self::build(limits, |lower, entry| {
            lower.statements(block, entry, limits.depth)
        })
    }

    #[cfg(test)]
    fn build(
        limits: Limits,
        lower_body: impl FnOnce(&mut Self, NodeId) -> Result<NodeId, GraphError>,
    ) -> Result<Graph<'ast>, GraphError> {
        let mut lower = Self {
            graph: Graph::new(limits)?,
            targets: Vec::new(),
            scopes: Vec::new(),
            remaining: limits.work,
        };
        let entry = lower.graph.entry;
        let tail = lower_body(&mut lower, entry)?;
        let exit = lower.graph.exit;
        lower.graph.connect(tail, exit, EdgeKind::Normal)?;
        Ok(lower.graph)
    }

    #[cfg(test)]
    fn expression(expression: &'ast Expr, limits: Limits) -> Result<Graph<'ast>, GraphError> {
        Self::build(limits, |lower, entry| {
            lower.expr(expression, entry, limits.depth)
        })
    }

    /// Charge actual lowering work even when a root fails. Node/edge creation
    /// is bounded independently, then charged by the caller before retention.
    fn bounded(
        body: super::traversal::Body<'ast>,
        work: &mut QueryBudget,
    ) -> Result<Graph<'ast>, GraphError> {
        use super::traversal::Body;
        let limits = Limits {
            work: work.remaining.min(MAX_LOWERING_WORK),
            ..Limits::default()
        };
        work.charge(1)?;
        let mut lower = Self {
            graph: Graph::new(limits)?,
            targets: Vec::new(),
            scopes: Vec::new(),
            remaining: limits.work,
        };
        let entry = lower.graph.entry;
        let tail = match body {
            Body::Function(_, block) | Body::Block(block) => {
                lower.statements(block, entry, limits.depth)
            }
            Body::Closure(closure) => lower.expr(&closure.body, entry, limits.depth),
            Body::Expression(expression) => lower.expr(expression, entry, limits.depth),
        };
        work.charge(limits.work - lower.remaining)?;
        let exit = lower.graph.exit;
        let result = tail.and_then(|tail| lower.graph.connect(tail, exit, EdgeKind::Normal));
        work.charge(lower.graph.nodes.len())?;
        work.charge(lower.graph.edge_count)?;
        result?;
        Ok(lower.graph)
    }

    fn charge(&mut self) -> Result<(), GraphError> {
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or(GraphError::LoweringWork)?;
        Ok(())
    }

    fn append(
        &mut self,
        from: NodeId,
        kind: NodeKind<'ast>,
        origin: Span,
    ) -> Result<NodeId, GraphError> {
        let next = self.add(kind, origin)?;
        self.graph.connect(from, next, EdgeKind::Normal)?;
        Ok(next)
    }

    fn add(&mut self, kind: NodeKind<'ast>, origin: Span) -> Result<NodeId, GraphError> {
        // Charge scope metadata before allocation; the bounded lowering
        // caller accounts for consumed work even on failure.
        self.remaining = self
            .remaining
            .checked_sub(self.scopes.len())
            .ok_or(GraphError::LoweringWork)?;
        let id = self.graph.add(kind, Some(origin))?;
        self.graph.nodes[id.0].scopes.clone_from(&self.scopes);
        Ok(id)
    }

    fn with_scope<R>(
        &mut self,
        key: ScopeKey,
        lower: impl FnOnce(&mut Self) -> Result<R, GraphError>,
    ) -> Result<R, GraphError> {
        if self.scopes.len() >= self.graph.limits.depth {
            return Err(GraphError::Nesting);
        }
        self.scopes.push(key);
        let result = lower(self);
        let _popped = self.scopes.pop();
        result
    }

    fn opaque(&mut self, from: NodeId, origin: Span) -> Result<NodeId, GraphError> {
        self.opaque_kind(from, NodeKind::Opaque, origin)
    }

    fn opaque_macro(
        &mut self,
        from: NodeId,
        mac: &'ast syn::Macro,
        origin: Span,
    ) -> Result<NodeId, GraphError> {
        self.opaque_kind(from, NodeKind::OpaqueMacro(mac), origin)
    }

    fn opaque_kind(
        &mut self,
        from: NodeId,
        kind: NodeKind<'ast>,
        origin: Span,
    ) -> Result<NodeId, GraphError> {
        let node = self.append(from, kind, origin)?;
        let exit = self.graph.exit;
        self.graph.connect(node, exit, EdgeKind::UnknownExit)?;
        // Opaque syntax may contain a hidden transfer to an enclosing
        // loop or block. Do not prove an infinite loop from missing detail.
        for target in &self.targets {
            self.graph
                .connect(node, target.exit, EdgeKind::UnknownExit)?;
            if let Some(header) = target.header {
                self.graph.connect(node, header, EdgeKind::UnknownExit)?;
            }
        }
        Ok(node)
    }

    fn call_effect(&mut self, from: NodeId, expr: &'ast Expr) -> Result<NodeId, GraphError> {
        let node = self.append(from, NodeKind::Call(expr), expr.span())?;
        // The callee may diverge or unwind but cannot perform a lexical
        // break/continue in its caller. Operand transfers were lowered above.
        self.graph
            .connect(node, self.graph.exit, EdgeKind::UnknownExit)?;
        Ok(node)
    }

    fn join(&mut self, origin: Span) -> Result<NodeId, GraphError> {
        self.add(NodeKind::Join, origin)
    }

    fn terminate(
        &mut self,
        from: NodeId,
        kind: EdgeKind,
        origin: Span,
    ) -> Result<NodeId, GraphError> {
        self.jump(from, self.graph.exit, kind, origin)
    }

    fn jump(
        &mut self,
        from: NodeId,
        target: NodeId,
        kind: EdgeKind,
        origin: Span,
    ) -> Result<NodeId, GraphError> {
        self.graph.connect(from, target, kind)?;
        // No edge to the detached continuation. It can only become reachable
        // through another genuine predecessor in later lowering.
        self.join(origin)
    }

    fn with_target(
        &mut self,
        target: Target<'ast>,
        lower: impl FnOnce(&mut Self) -> Result<NodeId, GraphError>,
    ) -> Result<NodeId, GraphError> {
        if self.targets.len() >= self.graph.limits.depth {
            return Err(GraphError::Nesting);
        }
        self.targets.push(target);
        let result = lower(self);
        let _popped = self.targets.pop();
        result
    }

    fn resolve_target(&self, label: Option<&syn::Lifetime>, continuing: bool) -> Option<NodeId> {
        let target = if let Some(label) = label {
            // A matching block label shadows a loop label too. It must
            // not be skipped when resolving an invalid continue.
            self.targets.iter().rev().find(|target| {
                target
                    .label
                    .is_some_and(|candidate| candidate.ident == label.ident)
            })
        } else {
            self.targets
                .iter()
                .rev()
                .find(|target| target.header.is_some())
        }?;
        if continuing {
            target.header
        } else {
            Some(target.exit)
        }
    }

    fn control_transfer(
        &mut self,
        from: NodeId,
        label: Option<&syn::Lifetime>,
        continuing: bool,
        origin: Span,
    ) -> Result<NodeId, GraphError> {
        let kind = if continuing {
            NodeKind::Continue
        } else {
            NodeKind::Break
        };
        let node = self.append(from, kind, origin)?;
        if let Some(target) = self.resolve_target(label, continuing) {
            let edge = if continuing {
                EdgeKind::Continue
            } else {
                EdgeKind::Break
            };
            self.jump(node, target, edge, origin)
        } else {
            self.terminate(node, EdgeKind::UnknownExit, origin)
        }
    }

    fn optional(
        &mut self,
        from: NodeId,
        origin: Span,
        lower: impl FnOnce(&mut Self, NodeId) -> Result<NodeId, GraphError>,
    ) -> Result<NodeId, GraphError> {
        let branch = self.append(from, NodeKind::Cfg, origin)?;
        let enabled = self.add(NodeKind::Join, origin)?;
        let join = self.add(NodeKind::Join, origin)?;
        self.graph.connect(branch, enabled, EdgeKind::CfgEnabled)?;
        self.graph.connect(branch, join, EdgeKind::CfgDisabled)?;
        let tail = lower(self, enabled)?;
        self.graph.connect(tail, join, EdgeKind::Normal)?;
        Ok(join)
    }

    fn statements(
        &mut self,
        block: &'ast Block,
        mut tail: NodeId,
        depth: usize,
    ) -> Result<NodeId, GraphError> {
        self.charge()?;
        let depth = depth.checked_sub(1).ok_or(GraphError::Nesting)?;
        self.with_scope(ScopeKey::Block(std::ptr::from_ref(block)), |this| {
            for statement in &block.stmts {
                tail = this.statement(statement, tail, depth)?;
            }
            Ok(tail)
        })
    }

    fn statement(
        &mut self,
        stmt: &'ast Stmt,
        from: NodeId,
        depth: usize,
    ) -> Result<NodeId, GraphError> {
        self.charge()?;
        let depth = depth.checked_sub(1).ok_or(GraphError::Nesting)?;
        match stmt {
            Stmt::Expr(expr, _) => self.expr(expr, from, depth),
            Stmt::Local(local) => {
                if is_test_item(&local.attrs) {
                    return Ok(from);
                }
                if conditional_attributes(&local.attrs) {
                    self.optional(from, local.span(), |this, start| {
                        this.local(local, start, depth)
                    })
                } else {
                    self.local(local, from, depth)
                }
            }
            Stmt::Item(_) => {
                if is_test_item(statement_attributes(stmt)) {
                    return Ok(from);
                }
                if conditional_attributes(statement_attributes(stmt)) {
                    self.optional(from, stmt.span(), |this, start| {
                        this.opaque(start, stmt.span())
                    })
                } else {
                    self.opaque(from, stmt.span())
                }
            }
            Stmt::Macro(value) => {
                if is_test_item(statement_attributes(stmt)) {
                    return Ok(from);
                }
                if conditional_attributes(statement_attributes(stmt)) {
                    self.optional(from, stmt.span(), |this, start| {
                        this.opaque_macro(start, &value.mac, stmt.span())
                    })
                } else {
                    self.opaque_macro(from, &value.mac, stmt.span())
                }
            }
        }
    }

    fn local(
        &mut self,
        local: &'ast Local,
        mut tail: NodeId,
        depth: usize,
    ) -> Result<NodeId, GraphError> {
        if let Some(init) = &local.init {
            tail = self.expr(&init.expr, tail, depth)?;
            if let Some((_, alternative)) = &init.diverge {
                let success = self.join(local.span())?;
                let failure = self.join(alternative.span())?;
                self.pattern(&local.pat, tail, success, failure)?;
                let failed_tail = self.expr(alternative, failure, depth)?;
                // Valid Rust requires this branch to diverge. If the
                // syntax-only model cannot establish how, never let it
                // reach the successful binding.
                let exit = self.graph.exit;
                self.graph
                    .connect(failed_tail, exit, EdgeKind::UnknownExit)?;
                tail = success;
            }
        }
        self.append(tail, NodeKind::Bind(local), local.span())
    }

    fn expr(&mut self, expr: &'ast Expr, from: NodeId, depth: usize) -> Result<NodeId, GraphError> {
        self.charge()?;
        let depth = depth.checked_sub(1).ok_or(GraphError::Nesting)?;
        let attrs = expression_attributes(expr);
        if is_test_item(attrs) {
            return Ok(from);
        }
        if conditional_attributes(attrs) {
            self.optional(from, expr.span(), |this, start| {
                this.expr_body(expr, start, depth)
            })
        } else {
            self.expr_body(expr, from, depth)
        }
    }

    fn pattern(
        &mut self,
        pat: &'ast Pat,
        from: NodeId,
        success: NodeId,
        failure: NodeId,
    ) -> Result<(), GraphError> {
        let test = self.append(from, NodeKind::Pattern, pat.span())?;
        self.graph.connect(test, success, EdgeKind::Match)?;
        // A plain wildcard cannot reject a value. Other patterns may
        // require type/item resolution, so preserve both alternatives.
        if !matches!(pat, Pat::Wild(wild) if wild.attrs.is_empty()) {
            self.graph.connect(test, failure, EdgeKind::NoMatch)?;
        }
        Ok(())
    }

    fn condition(
        &mut self,
        expr: &'ast Expr,
        from: NodeId,
        yes: NodeId,
        no: NodeId,
        depth: usize,
    ) -> Result<(), GraphError> {
        self.charge()?;
        let depth = depth.checked_sub(1).ok_or(GraphError::Nesting)?;
        let attrs = expression_attributes(expr);
        if is_test_item(attrs) || conditional_attributes(attrs) {
            // Removal of a condition or its operands is configuration
            // dependent. Neither truth value nor a binding is established.
            let unknown = self.opaque(from, expr.span())?;
            self.graph.connect(unknown, yes, EdgeKind::True)?;
            return self.graph.connect(unknown, no, EdgeKind::False);
        }
        match expr {
            Expr::Paren(value) => self.condition(&value.expr, from, yes, no, depth),
            Expr::Group(value) => self.condition(&value.expr, from, yes, no, depth),
            Expr::Binary(value) if matches!(&value.op, BinOp::And(_) | BinOp::Or(_)) => {
                let rhs = self.join(value.right.span())?;
                if matches!(&value.op, BinOp::And(_)) {
                    self.condition(&value.left, from, rhs, no, depth)?;
                } else {
                    self.condition(&value.left, from, yes, rhs, depth)?;
                }
                self.condition(&value.right, rhs, yes, no, depth)
            }
            Expr::Let(value) => {
                let tail = self.expr(&value.expr, from, depth)?;
                let matched = self.join(value.pat.span())?;
                self.pattern(&value.pat, tail, matched, no)?;
                let bound =
                    self.append(matched, NodeKind::PatternBind(&value.pat), value.pat.span())?;
                self.graph.connect(bound, yes, EdgeKind::Normal)
            }
            _ => {
                let tail = self.expr(expr, from, depth)?;
                let test = self.append(tail, NodeKind::Condition(expr), expr.span())?;
                // Prune only supported literal truth, never a name or call.
                if let Expr::Lit(value) = expr
                    && let syn::Lit::Bool(value) = &value.lit
                {
                    if value.value {
                        self.graph.connect(test, yes, EdgeKind::True)
                    } else {
                        self.graph.connect(test, no, EdgeKind::False)
                    }
                } else {
                    self.graph.connect(test, yes, EdgeKind::True)?;
                    self.graph.connect(test, no, EdgeKind::False)
                }
            }
        }
    }

    fn match_arms(
        &mut self,
        value: &'ast syn::ExprMatch,
        from: NodeId,
        depth: usize,
    ) -> Result<NodeId, GraphError> {
        let mut next = self.expr(&value.expr, from, depth)?;
        let join = self.join(value.span())?;
        for arm in &value.arms {
            self.charge()?;
            if is_test_item(&arm.attrs) {
                continue;
            }
            let rejected = self.join(arm.span())?;
            self.with_scope(ScopeKey::Arm(std::ptr::from_ref(arm)), |this| {
                let (pattern, guard) = match_arm_pattern(arm);
                let matched = this.join(pattern.span())?;
                let start = if conditional_attributes(&arm.attrs) {
                    let cfg = this.append(next, NodeKind::Cfg, arm.span())?;
                    let enabled = this.join(arm.span())?;
                    this.graph.connect(cfg, enabled, EdgeKind::CfgEnabled)?;
                    this.graph.connect(cfg, rejected, EdgeKind::CfgDisabled)?;
                    enabled
                } else {
                    next
                };
                this.pattern(pattern, start, matched, rejected)?;
                let bound = this.append(matched, NodeKind::PatternBind(pattern), pattern.span())?;
                let body_start = if let Some(guard) = guard {
                    let accepted = this.join(arm.body.span())?;
                    this.condition(guard, bound, accepted, rejected, depth)?;
                    accepted
                } else {
                    bound
                };
                let tail = this.expr(&arm.body, body_start, depth)?;
                this.graph.connect(tail, join, EdgeKind::Normal)
            })?;
            next = rejected;
        }
        // Exhaustiveness generally requires type resolution. Do not
        // pretend an unmatched path successfully evaluated the match.
        let exit = self.graph.exit;
        self.graph.connect(next, exit, EdgeKind::UnknownExit)?;
        Ok(join)
    }

    fn loop_body(
        &mut self,
        body: &'ast Block,
        start: NodeId,
        target: Target<'ast>,
        depth: usize,
    ) -> Result<NodeId, GraphError> {
        let tail = self.with_target(target, |this| this.statements(body, start, depth))?;
        let header = target.header.ok_or(GraphError::InvalidNode)?;
        self.graph.connect(tail, header, EdgeKind::Backedge)?;
        Ok(target.exit)
    }

    fn expr_body(
        &mut self,
        expr: &'ast Expr,
        from: NodeId,
        depth: usize,
    ) -> Result<NodeId, GraphError> {
        match expr {
            Expr::Block(value) => {
                if let Some(label) = &value.label {
                    let exit = self.join(expr.span())?;
                    let target = Target {
                        label: Some(&label.name),
                        exit,
                        header: None,
                    };
                    let tail = self
                        .with_target(target, |this| this.statements(&value.block, from, depth))?;
                    self.graph.connect(tail, exit, EdgeKind::Normal)?;
                    Ok(exit)
                } else {
                    self.statements(&value.block, from, depth)
                }
            }
            Expr::Loop(value) => {
                let header = self.append(from, NodeKind::LoopHeader, expr.span())?;
                let exit = self.join(expr.span())?;
                let target = Target {
                    label: value.label.as_ref().map(|label| &label.name),
                    exit,
                    header: Some(header),
                };
                self.loop_body(&value.body, header, target, depth)
            }
            Expr::While(value) => {
                let header = self.append(from, NodeKind::LoopHeader, expr.span())?;
                let exit = self.join(expr.span())?;
                let target = Target {
                    label: value.label.as_ref().map(|label| &label.name),
                    exit,
                    header: Some(header),
                };
                let tail = self.with_target(target, |this| {
                    this.with_scope(ScopeKey::While(std::ptr::from_ref(value)), |this| {
                        let body = this.join(value.body.span())?;
                        this.condition(&value.cond, header, body, exit, depth)?;
                        this.statements(&value.body, body, depth)
                    })
                })?;
                self.graph.connect(tail, header, EdgeKind::Backedge)?;
                Ok(exit)
            }
            Expr::ForLoop(value) => {
                // Evaluate the iterable once; continue advances next().
                let tail = self.expr(&value.expr, from, depth)?;
                let header = self.append(tail, NodeKind::LoopHeader, expr.span())?;
                let exit = self.join(expr.span())?;
                let next = self.append(header, NodeKind::IteratorNext, expr.span())?;
                self.graph
                    .connect(next, exit, EdgeKind::IteratorExhausted)?;
                // IteratorNext represents unknown iterator effects too.
                self.graph
                    .connect(next, self.graph.exit, EdgeKind::UnknownExit)?;
                let target = Target {
                    label: value.label.as_ref().map(|label| &label.name),
                    exit,
                    header: Some(header),
                };
                self.with_scope(ScopeKey::For(std::ptr::from_ref(value)), |this| {
                    let item = this.join(value.pat.span())?;
                    this.graph.connect(next, item, EdgeKind::IteratorItem)?;
                    let body =
                        this.append(item, NodeKind::PatternBind(&value.pat), value.pat.span())?;
                    this.loop_body(&value.body, body, target, depth)
                })
            }
            Expr::Break(value) => {
                let tail = if let Some(operand) = &value.expr {
                    self.expr(operand, from, depth)?
                } else {
                    from
                };
                self.control_transfer(tail, value.label.as_ref(), false, expr.span())
            }
            Expr::Continue(value) => {
                self.control_transfer(from, value.label.as_ref(), true, expr.span())
            }
            Expr::Paren(value) => self.expr(&value.expr, from, depth),
            Expr::Group(value) => self.expr(&value.expr, from, depth),
            Expr::Lit(_) | Expr::Path(_) => {
                self.append(from, NodeKind::Evaluate(expr), expr.span())
            }
            // The unit tuple has no hidden operands or user-defined
            // operator effects. In particular Ok(()) must not introduce a
            // spurious opaque consumer of a preceding local result.
            Expr::Tuple(value) if value.elems.is_empty() => {
                self.append(from, NodeKind::Evaluate(expr), expr.span())
            }
            Expr::Call(value) => {
                let mut tail = self.expr(&value.func, from, depth)?;
                for argument in &value.args {
                    tail = self.expr(argument, tail, depth)?;
                }
                self.call_effect(tail, expr)
            }
            Expr::MethodCall(value) => {
                let mut tail = self.expr(&value.receiver, from, depth)?;
                for argument in &value.args {
                    tail = self.expr(argument, tail, depth)?;
                }
                self.call_effect(tail, expr)
            }
            Expr::Macro(value) => self.opaque_macro(from, &value.mac, expr.span()),
            Expr::Await(value) => {
                let tail = self.expr(&value.base, from, depth)?;
                self.opaque_kind(tail, NodeKind::Await(expr), expr.span())
            }
            // The operand is evaluated even when Not is overloaded. Keep
            // its effects and the opaque operator boundary; never infer
            // arbitrary Not implementations are pure boolean inversions.
            Expr::Unary(value) if matches!(&value.op, syn::UnOp::Not(_)) => {
                let tail = self.expr(&value.expr, from, depth)?;
                self.opaque(tail, expr.span())
            }
            Expr::Assign(value)
                if matches!(transparent(&value.left, MAX_DEPTH),
                Some(Expr::Path(path)) if path.qself.is_none() && path.path.get_ident().is_some() && path.attrs.is_empty()) =>
            {
                let tail = self.expr(&value.right, from, depth)?;
                self.append(tail, NodeKind::Assign(value), expr.span())
            }
            Expr::Assign(value)
                if matches!(transparent(&value.left, MAX_DEPTH),
                Some(Expr::Field(field)) if field.attrs.is_empty()
                    && matches!(&field.member, syn::Member::Named(_))
                    && matches!(transparent(&field.base, MAX_DEPTH),
                        Some(Expr::Path(path)) if path.qself.is_none()
                            && path.path.get_ident().is_some() && path.attrs.is_empty())) =>
            {
                let tail = self.expr(&value.right, from, depth)?;
                let Some(Expr::Field(field)) = transparent(&value.left, MAX_DEPTH) else {
                    return self.opaque(tail, expr.span());
                };
                let tail = self.expr(&field.base, tail, depth)?;
                self.append(tail, NodeKind::FieldAssign(value), expr.span())
            }
            Expr::Reference(value)
                if matches!(transparent(&value.expr, MAX_DEPTH),
                Some(Expr::Path(path)) if path.qself.is_none() && path.path.get_ident().is_some() && path.attrs.is_empty()) =>
            {
                self.append(from, NodeKind::Borrow(value), expr.span())
            }
            Expr::Closure(_) | Expr::Async(_) => self.append(from, NodeKind::Deferred, expr.span()),
            Expr::If(value) => {
                let no = self.add(NodeKind::IfFalse(value), value.span())?;
                let join = self.join(value.span())?;
                let then_tail =
                    self.with_scope(ScopeKey::If(std::ptr::from_ref(value)), |this| {
                        let yes = this.join(value.then_branch.span())?;
                        this.condition(&value.cond, from, yes, no, depth)?;
                        this.statements(&value.then_branch, yes, depth)
                    })?;
                self.graph.connect(then_tail, join, EdgeKind::Normal)?;
                let else_tail = if let Some((_, alternative)) = &value.else_branch {
                    self.expr(alternative, no, depth)?
                } else {
                    no
                };
                self.graph.connect(else_tail, join, EdgeKind::Normal)?;
                Ok(join)
            }
            Expr::Binary(value) if matches!(&value.op, BinOp::And(_) | BinOp::Or(_)) => {
                let yes = self.join(expr.span())?;
                let no = self.join(expr.span())?;
                let join = self.join(expr.span())?;
                self.condition(expr, from, yes, no, depth)?;
                self.graph.connect(yes, join, EdgeKind::Normal)?;
                self.graph.connect(no, join, EdgeKind::Normal)?;
                Ok(join)
            }
            // Preserve operand evaluation for comparisons without claiming
            // overloaded PartialEq/PartialOrd are pure or known truth.
            Expr::Binary(value)
                if matches!(
                    &value.op,
                    BinOp::Eq(_)
                        | BinOp::Ne(_)
                        | BinOp::Lt(_)
                        | BinOp::Le(_)
                        | BinOp::Gt(_)
                        | BinOp::Ge(_)
                ) =>
            {
                let tail = self.expr(&value.left, from, depth)?;
                let tail = self.expr(&value.right, tail, depth)?;
                self.opaque(tail, expr.span())
            }
            // The value is evaluated before a cast. Keep its effects but
            // leave conversion behavior/type validity opaque.
            Expr::Cast(value) => {
                let tail = self.expr(&value.expr, from, depth)?;
                self.opaque(tail, expr.span())
            }
            Expr::Struct(value) if value.fields.iter().all(|field| field.attrs.is_empty()) => {
                let mut tail = from;
                for field in &value.fields {
                    tail = self.expr(&field.expr, tail, depth)?;
                }
                if let Some(rest) = &value.rest {
                    tail = self.expr(rest, tail, depth)?;
                }
                self.opaque(tail, expr.span())
            }
            Expr::Binary(value) if matches!(&value.op, BinOp::AddAssign(_)) => {
                self.opaque_kind(from, NodeKind::Compound(expr), expr.span())
            }
            Expr::Match(value) => self.match_arms(value, from, depth),
            Expr::Return(value) => {
                let tail = if let Some(operand) = &value.expr {
                    self.expr(operand, from, depth)?
                } else {
                    from
                };
                let returned = self.append(tail, NodeKind::Return(expr), expr.span())?;
                self.terminate(returned, EdgeKind::Return, expr.span())
            }
            Expr::Try(value) => {
                let tail = self.expr(&value.expr, from, depth)?;
                let tried = self.append(tail, NodeKind::Try(expr), expr.span())?;
                let success = self.join(expr.span())?;
                self.graph.connect(tried, success, EdgeKind::TrySuccess)?;
                let exit = self.graph.exit;
                self.graph.connect(tried, exit, EdgeKind::TryResidual)?;
                Ok(success)
            }
            _ => self.opaque(from, expr.span()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(source: &str) -> Block {
        syn::parse_str(source).expect("block fixture")
    }

    #[test]
    fn straight_line_nodes_keep_ast_identity_and_source_order() {
        let block = block("{\n let a = 1;\n let b = a;\n b\n}");
        let graph = Lower::block(&block, Limits::default()).expect("bounded graph");
        assert_eq!(graph.nodes.len(), 7);
        assert_eq!(graph.edge_count, 6);
        let mut next = graph.entry;
        for expected in [2, 3, 4, 5, 6, 1] {
            let node = graph.node(next).unwrap();
            assert_eq!(
                node.successors,
                [Edge {
                    target: NodeId(expected),
                    kind: EdgeKind::Normal
                }]
            );
            next = node.successors[0].target;
        }
        assert!(matches!(&graph.nodes[0].kind, NodeKind::Entry));
        assert!(matches!(&graph.nodes[1].kind, NodeKind::Exit));
        assert!(graph.nodes[1].successors.is_empty());
        let NodeKind::Bind(local) = &graph.nodes[3].kind else {
            panic!("binding node");
        };
        let Stmt::Local(original) = &block.stmts[0] else {
            panic!("local fixture");
        };
        assert!(std::ptr::eq(*local, original));
        let NodeKind::Evaluate(expr) = &graph.nodes[4].kind else {
            panic!("evaluation node");
        };
        assert_eq!(expr.span().start().line, 3);
        assert_eq!(graph.nodes[6].origin.unwrap().start().line, 4);
    }

    #[test]
    fn cfg_has_enabled_and_bypass_edges_and_excludes_test_only_code() {
        let block = block(
            "{\n #[cfg(test)] let hidden = 1;\n #[cfg(feature = \"extra\")] let a = 2;\n 3\n}",
        );
        let graph = Lower::block(&block, Limits::default()).unwrap_or_else(|e| panic!("{e:?}"));
        assert!(
            graph
                .nodes
                .iter()
                .all(|node| node.origin.is_none_or(|span| span.start().line != 2))
        );
        assert!(matches!(&graph.nodes[2].kind, NodeKind::Cfg));
        assert_eq!(
            graph.nodes[2].successors,
            [
                Edge {
                    target: NodeId(3),
                    kind: EdgeKind::CfgEnabled
                },
                Edge {
                    target: NodeId(4),
                    kind: EdgeKind::CfgDisabled
                },
            ]
        );
        assert_eq!(
            graph.nodes[6].successors,
            [Edge {
                target: NodeId(4),
                kind: EdgeKind::Normal
            }]
        );
        assert_eq!(
            graph.nodes[4].successors,
            [Edge {
                target: NodeId(7),
                kind: EdgeKind::Normal
            }]
        );
    }

    #[test]
    fn unsupported_flow_has_unknown_exit_but_deferred_body_is_not_executed() {
        let block = block("{\n let f = || { return 1; };\n unsupported!();\n 2\n}");
        let graph = Lower::block(&block, Limits::default()).unwrap_or_else(|e| panic!("{e:?}"));
        assert!(matches!(&graph.nodes[2].kind, NodeKind::Deferred));
        assert!(matches!(&graph.nodes[4].kind, NodeKind::OpaqueMacro(_)));
        assert_eq!(
            graph.nodes[4].successors,
            [
                Edge {
                    target: graph.exit,
                    kind: EdgeKind::UnknownExit
                },
                Edge {
                    target: NodeId(5),
                    kind: EdgeKind::Normal
                },
            ]
        );
        assert_eq!(graph.nodes.len(), 6);
    }

    fn reachable_from(graph: &Graph<'_>, start: NodeId) -> Vec<bool> {
        graph
            .reachable(start, None, &mut QueryBudget::default())
            .expect("bounded fixture walk")
    }

    fn evaluation(graph: &Graph<'_>, name: &str) -> NodeId {
        graph
            .nodes
            .iter()
            .enumerate()
            .find_map(|(index, node)| match &node.kind {
                NodeKind::Evaluate(Expr::Path(path)) if path.path.is_ident(name) => {
                    Some(NodeId(index))
                }
                _ => None,
            })
            .expect("named evaluation fixture")
    }

    #[test]
    fn terminating_branches_do_not_reach_following_code() {
        let source = block("{ if flag { return left; } else { return right; } after; }");
        let graph = Lower::block(&source, Limits::default()).expect("graph");
        let reached = reachable_from(&graph, graph.entry);
        assert!(reached[evaluation(&graph, "left").0]);
        assert!(reached[evaluation(&graph, "right").0]);
        assert!(!reached[evaluation(&graph, "after").0]);
        let source = block("{ if flag { return left; } after; }");
        let graph = Lower::block(&source, Limits::default()).expect("graph");
        assert!(reachable_from(&graph, graph.entry)[evaluation(&graph, "after").0]);
        for node in &graph.nodes {
            if matches!(&node.kind, NodeKind::Return(_)) {
                assert_eq!(
                    node.successors,
                    [Edge {
                        target: graph.exit,
                        kind: EdgeKind::Return
                    }]
                );
            }
        }
    }

    #[test]
    fn short_circuit_routes_only_the_required_operand() {
        for (operator, rhs_edge) in [("&&", EdgeKind::True), ("||", EdgeKind::False)] {
            let source = block(&format!(
                "{{ if lhs {operator} rhs {{ yes; }} else {{ no; }} }}"
            ));
            let graph = Lower::block(&source, Limits::default()).expect("graph");
            let lhs = evaluation(&graph, "lhs");
            let rhs = evaluation(&graph, "rhs");
            let test = graph.nodes[lhs.0].successors[0].target;
            assert!(matches!(&graph.nodes[test.0].kind, NodeKind::Condition(_)));
            for edge in &graph.nodes[test.0].successors {
                assert_eq!(
                    reachable_from(&graph, edge.target)[rhs.0],
                    edge.kind == rhs_edge
                );
            }
        }
    }

    #[test]
    fn match_guard_rejection_reaches_next_arm_not_the_guarded_body() {
        let source = block("{ match input { Some(x) if guard => chosen, _ => fallback }; after; }");
        let graph = Lower::block(&source, Limits::default()).expect("graph");
        let guard = evaluation(&graph, "guard");
        let test = graph.nodes[guard.0].successors[0].target;
        let rejection = graph.nodes[test.0]
            .successors
            .iter()
            .find(|edge| edge.kind == EdgeKind::False)
            .unwrap();
        let reached = reachable_from(&graph, rejection.target);
        assert!(!reached[evaluation(&graph, "chosen").0]);
        assert!(reached[evaluation(&graph, "fallback").0]);
        assert!(reached[evaluation(&graph, "after").0]);
        let success = graph.nodes[test.0]
            .successors
            .iter()
            .find(|edge| edge.kind == EdgeKind::True)
            .unwrap();
        assert!(!reachable_from(&graph, success.target)[evaluation(&graph, "fallback").0]);
    }

    #[test]
    fn let_else_and_question_mark_preserve_success_and_failure_paths() {
        let source = block(
            "{ let Some(value) = input else { return failure; }; let result = value?; after; }",
        );
        let graph = Lower::block(&source, Limits::default()).expect("graph");
        let pattern = graph
            .nodes
            .iter()
            .find(|node| matches!(&node.kind, NodeKind::Pattern))
            .unwrap();
        let failure = pattern
            .successors
            .iter()
            .find(|edge| edge.kind == EdgeKind::NoMatch)
            .unwrap();
        let reached = reachable_from(&graph, failure.target);
        assert!(reached[evaluation(&graph, "failure").0]);
        assert!(!reached[evaluation(&graph, "after").0]);
        let tried = graph
            .nodes
            .iter()
            .find(|node| matches!(&node.kind, NodeKind::Try(_)))
            .unwrap();
        let residual = tried
            .successors
            .iter()
            .find(|edge| edge.kind == EdgeKind::TryResidual)
            .unwrap();
        assert_eq!(residual.target, graph.exit);
        let success = tried
            .successors
            .iter()
            .find(|edge| edge.kind == EdgeKind::TrySuccess)
            .unwrap();
        assert!(reachable_from(&graph, success.target)[evaluation(&graph, "after").0]);
    }

    #[test]
    fn cfg_return_retains_bypass_and_let_chain_binds_only_on_match() {
        let source = block(
            "{ #[cfg(feature = \"extra\")] return; if let Some(x) = input && guard { yes; } else { no; } after; }",
        );
        let graph = Lower::block(&source, Limits::default()).expect("graph");
        let cfg = graph
            .nodes
            .iter()
            .find(|node| matches!(&node.kind, NodeKind::Cfg))
            .unwrap();
        for edge in &cfg.successors {
            assert_eq!(
                reachable_from(&graph, edge.target)[evaluation(&graph, "after").0],
                edge.kind == EdgeKind::CfgDisabled
            );
        }
        let pattern = graph
            .nodes
            .iter()
            .find(|node| matches!(&node.kind, NodeKind::Pattern))
            .unwrap();
        let rejected = pattern
            .successors
            .iter()
            .find(|edge| edge.kind == EdgeKind::NoMatch)
            .unwrap();
        assert!(!reachable_from(&graph, rejected.target)[evaluation(&graph, "guard").0]);
        assert!(
            graph
                .nodes
                .iter()
                .any(|node| matches!(&node.kind, NodeKind::PatternBind(_)))
        );
    }

    #[test]
    fn loops_preserve_zero_iteration_paths_and_literal_infinite_loops() {
        let source = block("{ while false { never; } after; }");
        let graph = Lower::block(&source, Limits::default()).expect("graph");
        let reached = reachable_from(&graph, graph.entry);
        assert!(!reached[evaluation(&graph, "never").0]);
        assert!(reached[evaluation(&graph, "after").0]);
        let source = block("{ loop { body; } after; }");
        let graph = Lower::block(&source, Limits::default()).expect("graph");
        let reached = reachable_from(&graph, graph.entry);
        assert!(reached[evaluation(&graph, "body").0]);
        assert!(!reached[evaluation(&graph, "after").0]);
        assert!(!reached[graph.exit.0]);
        assert!(graph.nodes.iter().any(|node| {
            node.successors
                .iter()
                .any(|edge| edge.kind == EdgeKind::Backedge)
        }));
    }

    #[test]
    fn nested_labeled_transfers_reach_the_correct_target() {
        let source = block(
            "{ 'outer: loop { loop { if flag { continue 'outer; } break 'outer; } skipped; } after; }",
        );
        let graph = Lower::block(&source, Limits::default()).expect("graph");
        let headers: Vec<_> = graph
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(index, node)| {
                matches!(&node.kind, NodeKind::LoopHeader).then_some(NodeId(index))
            })
            .collect();
        assert_eq!(headers.len(), 2);
        let continued = graph
            .nodes
            .iter()
            .find(|node| matches!(&node.kind, NodeKind::Continue))
            .unwrap();
        assert_eq!(
            continued.successors,
            [Edge {
                target: headers[0],
                kind: EdgeKind::Continue
            }]
        );
        let broken = graph
            .nodes
            .iter()
            .find(|node| matches!(&node.kind, NodeKind::Break))
            .unwrap();
        assert_eq!(broken.successors.len(), 1);
        assert_eq!(broken.successors[0].kind, EdgeKind::Break);
        let reached = reachable_from(&graph, broken.successors[0].target);
        assert!(reached[evaluation(&graph, "after").0]);
        assert!(!reached[evaluation(&graph, "skipped").0]);
        assert!(!reached[headers[0].0]);
    }

    #[test]
    fn for_continue_does_not_reevaluate_iterable_and_exhaustion_bypasses_body() {
        let source = block("{ for item in items { body; continue; skipped; } after; }");
        let graph = Lower::block(&source, Limits::default()).expect("graph");
        let iterator = graph
            .nodes
            .iter()
            .find(|node| matches!(&node.kind, NodeKind::IteratorNext))
            .unwrap();
        let exhausted = iterator
            .successors
            .iter()
            .find(|edge| edge.kind == EdgeKind::IteratorExhausted)
            .unwrap();
        let reached = reachable_from(&graph, exhausted.target);
        assert!(reached[evaluation(&graph, "after").0]);
        assert!(!reached[evaluation(&graph, "body").0]);
        let continued = graph
            .nodes
            .iter()
            .find(|node| matches!(&node.kind, NodeKind::Continue))
            .unwrap();
        let reached = reachable_from(&graph, continued.successors[0].target);
        assert!(reached[evaluation(&graph, "body").0]);
        assert!(!reached[evaluation(&graph, "items").0]);
        assert!(!reached[evaluation(&graph, "skipped").0]);
    }

    #[test]
    fn labeled_block_break_and_while_let_continue_are_separate_targets() {
        let source = block(
            "{ 'done: { while let Some(item) = input { if flag { break 'done; } continue; } fallback; } after; }",
        );
        let graph = Lower::block(&source, Limits::default()).expect("graph");
        let broken = graph
            .nodes
            .iter()
            .find(|node| matches!(&node.kind, NodeKind::Break))
            .unwrap();
        let reached = reachable_from(&graph, broken.successors[0].target);
        assert!(reached[evaluation(&graph, "after").0]);
        assert!(!reached[evaluation(&graph, "fallback").0]);
        let continued = graph
            .nodes
            .iter()
            .find(|node| matches!(&node.kind, NodeKind::Continue))
            .unwrap();
        let reached = reachable_from(&graph, continued.successors[0].target);
        assert!(reached[evaluation(&graph, "input").0]);
        assert!(reached[evaluation(&graph, "fallback").0]);
    }

    #[test]
    fn opaque_loop_effect_and_conditional_break_do_not_prove_infinite_execution() {
        let source = block("{ loop { unknown!(); } after; }");
        let graph = Lower::block(&source, Limits::default()).expect("graph");
        assert!(reachable_from(&graph, graph.entry)[evaluation(&graph, "after").0]);
        let source = block("{ loop { #[cfg(feature = \"extra\")] break; body; } after; }");
        let graph = Lower::block(&source, Limits::default()).expect("graph");
        let reached = reachable_from(&graph, graph.entry);
        assert!(reached[evaluation(&graph, "body").0]);
        assert!(reached[evaluation(&graph, "after").0]);
    }

    #[test]
    fn reverse_edges_preserve_kind_and_include_detached_predecessors() {
        let source = block("{ if flag { return left; } else { right; } after; }");
        let graph = Lower::block(&source, Limits::default()).expect("graph");
        let mut reverse_count = 0;
        for (index, node) in graph.nodes.iter().enumerate() {
            let from = NodeId(index);
            for edge in graph.successors(from).unwrap() {
                assert!(graph.predecessors(edge.target).unwrap().contains(&Edge {
                    target: from,
                    kind: edge.kind,
                }));
            }
            reverse_count += node.predecessors.len();
        }
        assert_eq!(reverse_count, graph.edge_count);
        assert_eq!(
            graph.predecessors(NodeId(usize::MAX)),
            Err(GraphError::InvalidNode)
        );
        assert_eq!(
            graph.successors(NodeId(usize::MAX)),
            Err(GraphError::InvalidNode)
        );
    }

    #[test]
    fn domination_requires_all_entry_paths_and_a_reachable_use() {
        let source =
            block("{ if flag { return reject; } guard; if other { branch; } sink; return; dead; }");
        let graph = Lower::block(&source, Limits::default()).expect("graph");
        let mut budget = QueryBudget::default();
        let guard = evaluation(&graph, "guard");
        let branch = evaluation(&graph, "branch");
        let sink = evaluation(&graph, "sink");
        let dead = evaluation(&graph, "dead");
        assert_eq!(graph.dominates(guard, sink, &mut budget), Ok(true));
        assert_eq!(graph.dominates(branch, sink, &mut budget), Ok(false));
        assert_eq!(graph.dominates(sink, sink, &mut budget), Ok(true));
        assert_eq!(graph.dominates(graph.entry, sink, &mut budget), Ok(true));
        assert_eq!(graph.dominates(graph.entry, dead, &mut budget), Ok(false));
        assert_eq!(graph.dominates(dead, dead, &mut budget), Ok(false));
        assert_eq!(graph.may_reach(graph.entry, dead, &mut budget), Ok(false));
    }

    #[test]
    fn cfg_bypass_and_opaque_loop_edges_are_not_discarded() {
        let source = block(
            "{ #[cfg(feature = \"extra\")] guard; loop { unknown!(); checked; break; } sink; }",
        );
        let graph = Lower::block(&source, Limits::default()).expect("graph");
        let mut budget = QueryBudget::default();
        let guard = evaluation(&graph, "guard");
        let checked = evaluation(&graph, "checked");
        let sink = evaluation(&graph, "sink");
        assert_eq!(graph.dominates(guard, sink, &mut budget), Ok(false));
        assert_eq!(graph.dominates(checked, sink, &mut budget), Ok(false));
        assert_eq!(graph.may_reach(graph.entry, sink, &mut budget), Ok(true));
    }

    #[test]
    fn repeated_definition_between_guard_and_use_is_a_distinct_instance() {
        let mut graph = Graph::new(Limits::default()).unwrap();
        let definition = graph.add(NodeKind::Join, None).unwrap();
        let check = graph.add(NodeKind::Join, None).unwrap();
        let usage = graph.add(NodeKind::Join, None).unwrap();
        graph
            .connect(graph.entry, definition, EdgeKind::Normal)
            .unwrap();
        graph.connect(definition, check, EdgeKind::Normal).unwrap();
        graph
            .connect(check, definition, EdgeKind::Backedge)
            .unwrap();
        graph.connect(definition, usage, EdgeKind::Normal).unwrap();
        let mut work = QueryBudget::default();
        assert_eq!(
            graph.definition_may_repeat(check, definition, usage, &mut work),
            Ok(true)
        );

        // Rechecking before the use prevents this particular stale path.
        let checked_use = graph.add(NodeKind::Join, None).unwrap();
        graph.connect(check, checked_use, EdgeKind::Normal).unwrap();
        assert_eq!(
            graph.definition_may_repeat(check, definition, checked_use, &mut work),
            Ok(false)
        );
    }

    #[test]
    fn query_budget_accounts_for_initialization_and_cycles_without_partial_answers() {
        let source = block("{ loop { if flag { break; } body; } after; }");
        let graph = Lower::block(&source, Limits::default()).expect("graph");
        let mut budget = QueryBudget {
            remaining: graph.nodes.len() - 1,
        };
        assert!(matches!(
            graph.reachable(graph.entry, None, &mut budget),
            Err(GraphError::QueryWork)
        ));
        assert_eq!(budget.remaining, 0);
        let mut budget = QueryBudget {
            remaining: graph.nodes.len(),
        };
        assert_eq!(
            graph.may_reach(graph.entry, graph.exit, &mut budget),
            Err(GraphError::QueryWork)
        );
        assert_eq!(budget.remaining, 0);
        let mut budget = QueryBudget::default();
        let reached = graph.reachable(graph.entry, None, &mut budget).unwrap();
        let visited = reached.iter().filter(|&&value| value).count();
        let edges: usize = graph
            .nodes
            .iter()
            .zip(&reached)
            .filter(|(_, reached)| **reached)
            .map(|(node, _)| node.successors.len())
            .sum();
        assert_eq!(
            MAX_QUERY_WORK - budget.remaining,
            graph.nodes.len() + visited + edges
        );
        assert!(reached[graph.exit.0]);
        let mut budget = QueryBudget { remaining: 0 };
        assert_eq!(
            graph.dominates(graph.entry, graph.exit, &mut budget),
            Err(GraphError::QueryWork)
        );
        assert_eq!(
            graph.may_reach(graph.entry, NodeId(usize::MAX), &mut budget),
            Err(GraphError::InvalidNode)
        );
    }

    #[test]
    fn relational_and_cast_operands_preserve_order_and_opaque_effects() {
        for comparison in ["<", "<=", ">", ">="] {
            let source = block(&format!(
                "{{ if (left()? as u64) {comparison} right() {{ accepted; }} else {{ rejected; }} }}"
            ));
            let graph = Lower::block(&source, Limits::default()).expect("graph");
            let left = evaluation(&graph, "left");
            let right = evaluation(&graph, "right");
            let mut budget = QueryBudget::default();
            assert_eq!(graph.dominates(left, right, &mut budget), Ok(true));
            for branch in ["accepted", "rejected"] {
                assert_eq!(
                    graph.dominates(right, evaluation(&graph, branch), &mut budget),
                    Ok(true)
                );
            }
            assert!(
                graph
                    .nodes
                    .iter()
                    .filter(|node| matches!(node.kind, NodeKind::Opaque))
                    .count()
                    >= 2
            );
            assert!(
                graph
                    .nodes
                    .iter()
                    .any(|node| matches!(node.kind, NodeKind::Try(_))
                        && node.successors.contains(&Edge {
                            target: graph.exit,
                            kind: EdgeKind::TryResidual
                        }))
            );
        }
        let source = block("{ ({ return stopped; } as u64) > unreachable_rhs(); after; }");
        let graph = Lower::block(&source, Limits::default()).expect("graph");
        let reached = reachable_from(&graph, graph.entry);
        assert!(reached[evaluation(&graph, "stopped").0]);
        assert!(!reached[evaluation(&graph, "unreachable_rhs").0]);
        assert!(!reached[evaluation(&graph, "after").0]);
    }

    #[test]
    fn call_operands_preserve_early_returns_and_question_mark_order() {
        let source = block("{ invoke(first?, { return rejected; }, last); after; }");
        let graph = Lower::block(&source, Limits::default()).expect("graph");
        let reached = reachable_from(&graph, graph.entry);
        assert!(reached[evaluation(&graph, "first").0]);
        assert!(reached[evaluation(&graph, "rejected").0]);
        assert!(!reached[evaluation(&graph, "last").0]);
        assert!(!reached[evaluation(&graph, "after").0]);
        let tried = graph
            .nodes
            .iter()
            .find(|node| matches!(&node.kind, NodeKind::Try(_)))
            .unwrap();
        assert!(tried.successors.contains(&Edge {
            target: graph.exit,
            kind: EdgeKind::TryResidual
        }));
        let source = block("{ receiver.method(input?, last); after; }");
        let graph = Lower::block(&source, Limits::default()).expect("graph");
        let mut budget = QueryBudget::default();
        assert_eq!(
            graph.dominates(
                evaluation(&graph, "receiver"),
                evaluation(&graph, "input"),
                &mut budget
            ),
            Ok(true)
        );
        assert_eq!(
            graph.dominates(
                evaluation(&graph, "input"),
                evaluation(&graph, "last"),
                &mut budget
            ),
            Ok(true)
        );
    }

    #[test]
    fn calls_cannot_lexically_break_the_callers_loop_but_arguments_can() {
        let source = block("{ loop { invoke(); } after; }");
        let graph = Lower::block(&source, Limits::default()).expect("graph");
        assert!(!reachable_from(&graph, graph.entry)[evaluation(&graph, "after").0]);
        let source = block("{ loop { invoke({ break; }); } after; }");
        let graph = Lower::block(&source, Limits::default()).expect("graph");
        assert!(reachable_from(&graph, graph.entry)[evaluation(&graph, "after").0]);
    }

    #[test]
    fn direct_assignment_is_reached_only_after_rhs_completes() {
        let source = block("{ target = input?; after; }");
        let graph = Lower::block(&source, Limits::default()).expect("graph");
        let assignment = graph
            .nodes
            .iter()
            .position(|node| matches!(&node.kind, NodeKind::Assign(_)))
            .unwrap();
        let tried = graph
            .nodes
            .iter()
            .find(|node| matches!(&node.kind, NodeKind::Try(_)))
            .unwrap();
        let residual = tried
            .successors
            .iter()
            .find(|edge| edge.kind == EdgeKind::TryResidual)
            .unwrap();
        assert!(!reachable_from(&graph, residual.target)[assignment]);
        let success = tried
            .successors
            .iter()
            .find(|edge| edge.kind == EdgeKind::TrySuccess)
            .unwrap();
        assert!(reachable_from(&graph, success.target)[assignment]);
        let source = block("{ target = { return rejected; }; after; }");
        let graph = Lower::block(&source, Limits::default()).expect("graph");
        let reached = reachable_from(&graph, graph.entry);
        assert!(!reached[evaluation(&graph, "after").0]);
        assert!(
            graph
                .nodes
                .iter()
                .zip(reached)
                .all(|(node, reachable)| !matches!(&node.kind, NodeKind::Assign(_)) || !reachable)
        );
    }

    #[test]
    fn direct_field_assignment_is_reached_only_after_rhs_completes() {
        let source = block("{ state.saved = input?; after; }");
        let graph = Lower::block(&source, Limits::default()).expect("graph");
        let field = graph
            .nodes
            .iter()
            .position(|node| matches!(&node.kind, NodeKind::FieldAssign(_)))
            .unwrap();
        let tried = graph
            .nodes
            .iter()
            .find(|node| matches!(&node.kind, NodeKind::Try(_)))
            .unwrap();
        let residual = tried
            .successors
            .iter()
            .find(|edge| edge.kind == EdgeKind::TryResidual)
            .unwrap();
        let success = tried
            .successors
            .iter()
            .find(|edge| edge.kind == EdgeKind::TrySuccess)
            .unwrap();
        assert!(!reachable_from(&graph, residual.target)[field]);
        assert!(reachable_from(&graph, success.target)[field]);
    }

    #[test]
    fn skipped_statements_and_match_arms_consume_lowering_budget() {
        let source = block("{ #[cfg(test)] hidden; #[cfg(test)] hidden; #[cfg(test)] hidden; }");
        assert!(matches!(
            Lower::block(
                &source,
                Limits {
                    work: 3,
                    ..Limits::default()
                }
            ),
            Err(GraphError::LoweringWork)
        ));
        let source = block(
            "{ match input { #[cfg(test)] _ => hidden, #[cfg(test)] _ => hidden, _ => visible } }",
        );
        assert!(matches!(
            Lower::block(
                &source,
                Limits {
                    work: 6,
                    ..Limits::default()
                }
            ),
            Err(GraphError::LoweringWork)
        ));
    }

    #[test]
    fn large_branch_and_loop_graphs_obey_production_limits() {
        let region = "#[cfg(feature = \"optional\")] if flag { while condition { if quit { break; } step; } } else { alternate; } ";
        let source = block(&format!("{{ {} after; }}", region.repeat(128)));
        let graph = Lower::block(&source, Limits::default()).expect("admitted dense graph");
        let reached = reachable_from(&graph, graph.entry);
        assert!(reached[evaluation(&graph, "after").0]);
        assert!(reached[graph.exit.0]);
        let cfg_nodes = graph
            .nodes
            .iter()
            .filter(|node| matches!(node.kind, NodeKind::Cfg))
            .count();
        let backedges = graph
            .nodes
            .iter()
            .flat_map(|node| &node.successors)
            .filter(|edge| edge.kind == EdgeKind::Backedge)
            .count();
        assert_eq!(cfg_nodes, 128);
        assert_eq!(backedges, 128);
        assert!(graph.nodes.len() > 1_000);
        assert!(graph.edge_count > graph.nodes.len());

        // Exercise the real configured ceiling, not a tiny artificial test
        // limit. No partially lowered graph is returned for the oversized root.
        let oversized = block(&format!("{{ {} after; }}", region.repeat(1024)));
        assert!(matches!(
            Lower::block(&oversized, Limits::default()),
            Err(GraphError::Nodes)
        ));
    }

    #[test]
    fn graph_limits_and_endpoint_validation_fail_explicitly() {
        let block = block("{ let a = 1; a }");
        assert!(matches!(
            Lower::block(
                &block,
                Limits {
                    nodes: 1,
                    ..Limits::default()
                }
            ),
            Err(GraphError::Nodes)
        ));
        assert!(matches!(
            Lower::block(
                &block,
                Limits {
                    nodes: 4,
                    ..Limits::default()
                }
            ),
            Err(GraphError::Nodes)
        ));
        assert!(matches!(
            Lower::block(
                &block,
                Limits {
                    edges: 1,
                    ..Limits::default()
                }
            ),
            Err(GraphError::Edges)
        ));
        assert!(matches!(
            Lower::block(
                &block,
                Limits {
                    depth: 1,
                    ..Limits::default()
                }
            ),
            Err(GraphError::Nesting)
        ));
        let mut graph = Graph::new(Limits::default()).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(
            graph.connect(graph.entry, NodeId(9), EdgeKind::Normal),
            Err(GraphError::InvalidNode)
        );
        assert_eq!(
            graph.connect(graph.exit, graph.entry, EdgeKind::Normal),
            Err(GraphError::InvalidNode)
        );
        assert_eq!(graph.edge_count, 0);
        let expr: Expr = syn::parse_str("1").unwrap();
        let graph = Lower::expression(&expr, Limits::default()).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(graph.nodes.len(), 3);
        assert_eq!(graph.edge_count, 2);
    }
}
