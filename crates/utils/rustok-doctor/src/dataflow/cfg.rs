//! Bounded, root-local control-flow graph. Edges represent possible paths
//! through supported syntax, not proofs of runtime feasibility.

use proc_macro2::Span;
use syn::{Block, Expr, Local, Stmt, spanned::Spanned};

use crate::syntax::{conditional_attributes, expression_attributes, is_test_item, statement_attributes};

const MAX_NODES: usize = 8_192;
const MAX_EDGES: usize = 32_768;
const MAX_DEPTH: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct NodeId(usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EdgeKind {
    Normal,
    CfgEnabled,
    CfgDisabled,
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
    Bind(&'ast Local),
    Deferred(&'ast Expr),
    Cfg,
    Join,
    /// The operation may have effects or internal control flow not modeled
    /// by this graph. No must-fact may be justified by passing this node.
    Opaque,
}

struct Node<'ast> {
    kind: NodeKind<'ast>,
    origin: Option<Span>,
    successors: Vec<Edge>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GraphError {
    Nodes,
    Edges,
    Nesting,
    InvalidNode,
}

#[derive(Clone, Copy)]
struct Limits {
    nodes: usize,
    edges: usize,
    depth: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            nodes: MAX_NODES,
            edges: MAX_EDGES,
            depth: MAX_DEPTH,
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

impl<'ast> Graph<'ast> {
    fn new(limits: Limits) -> Result<Self, GraphError> {
        if limits.nodes < 2 {
            return Err(GraphError::Nodes);
        }
        Ok(Self {
            nodes: vec![
                Node { kind: NodeKind::Entry, origin: None, successors: Vec::new() },
                Node { kind: NodeKind::Exit, origin: None, successors: Vec::new() },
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
        self.nodes.push(Node { kind, origin, successors: Vec::new() });
        Ok(id)
    }

    fn connect(&mut self, from: NodeId, to: NodeId, kind: EdgeKind) -> Result<(), GraphError> {
        if from.0 >= self.nodes.len() || to.0 >= self.nodes.len() || from == self.exit {
            return Err(GraphError::InvalidNode);
        }
        if self.edge_count >= self.limits.edges {
            return Err(GraphError::Edges);
        }
        self.nodes[from.0].successors.push(Edge { target: to, kind });
        self.edge_count += 1;
        Ok(())
    }

    fn node(&self, id: NodeId) -> Option<&Node<'ast>> {
        self.nodes.get(id.0)
    }
}

/// The initial lowering supports straight-line blocks, simple expressions,
/// local declarations and cfg alternatives. Unsupported control-flow shapes
/// are opaque, with a possible normal continuation AND an unknown exit.
/// A later slice expands these into explicit branches and terminators.
struct Lower<'ast> {
    graph: Graph<'ast>,
}

impl<'ast> Lower<'ast> {
    fn block(block: &'ast Block, limits: Limits) -> Result<Graph<'ast>, GraphError> {
        let mut lower = Self { graph: Graph::new(limits)? };
        let entry = lower.graph.entry;
        let tail = lower.statements(block, entry, limits.depth)?;
        let exit = lower.graph.exit;
        lower.graph.connect(tail, exit, EdgeKind::Normal)?;
        Ok(lower.graph)
    }

    fn expression(expression: &'ast Expr, limits: Limits) -> Result<Graph<'ast>, GraphError> {
        let mut lower = Self { graph: Graph::new(limits)? };
        let entry = lower.graph.entry;
        let tail = lower.expr(expression, entry, limits.depth)?;
        let exit = lower.graph.exit;
        lower.graph.connect(tail, exit, EdgeKind::Normal)?;
        Ok(lower.graph)
    }

    fn append(
        &mut self,
        from: NodeId,
        kind: NodeKind<'ast>,
        origin: Span,
    ) -> Result<NodeId, GraphError> {
        let next = self.graph.add(kind, Some(origin))?;
        self.graph.connect(from, next, EdgeKind::Normal)?;
        Ok(next)
    }

    fn opaque(&mut self, from: NodeId, origin: Span) -> Result<NodeId, GraphError> {
        let node = self.append(from, NodeKind::Opaque, origin)?;
        let exit = self.graph.exit;
        self.graph.connect(node, exit, EdgeKind::UnknownExit)?;
        Ok(node)
    }

    fn optional(
        &mut self,
        from: NodeId,
        origin: Span,
        lower: impl FnOnce(&mut Self, NodeId) -> Result<NodeId, GraphError>,
    ) -> Result<NodeId, GraphError> {
        let branch = self.append(from, NodeKind::Cfg, origin)?;
        let enabled = self.graph.add(NodeKind::Join, Some(origin))?;
        let join = self.graph.add(NodeKind::Join, Some(origin))?;
        self.graph.connect(branch, enabled, EdgeKind::CfgEnabled)?;
        self.graph.connect(branch, join, EdgeKind::CfgDisabled)?;
        let tail = lower(self, enabled)?;
        self.graph.connect(tail, join, EdgeKind::Normal)?;
        Ok(join)
    }

    fn statements(&mut self, block: &'ast Block, mut tail: NodeId, depth: usize) -> Result<NodeId, GraphError> {
        let depth = depth.checked_sub(1).ok_or(GraphError::Nesting)?;
        for statement in &block.stmts {
            tail = self.statement(statement, tail, depth)?;
        }
        Ok(tail)
    }

    fn statement(&mut self, stmt: &'ast Stmt, from: NodeId, depth: usize) -> Result<NodeId, GraphError> {
        let depth = depth.checked_sub(1).ok_or(GraphError::Nesting)?;
        match stmt {
            Stmt::Expr(expr, _) => self.expr(expr, from, depth),
            Stmt::Local(local) => {
                if is_test_item(&local.attrs) {
                    return Ok(from);
                }
                if conditional_attributes(&local.attrs) {
                    self.optional(from, local.span(), |this, start| this.local(local, start, depth))
                } else {
                    self.local(local, from, depth)
                }
            }
            Stmt::Item(_) | Stmt::Macro(_) => {
                if is_test_item(statement_attributes(stmt)) {
                    return Ok(from);
                }
                if conditional_attributes(statement_attributes(stmt)) {
                    self.optional(from, stmt.span(), |this, start| this.opaque(start, stmt.span()))
                } else {
                    self.opaque(from, stmt.span())
                }
            }
        }
    }

    fn local(&mut self, local: &'ast Local, mut tail: NodeId, depth: usize) -> Result<NodeId, GraphError> {
        if let Some(init) = &local.init {
            if init.diverge.is_some() {
                return self.opaque(tail, local.span());
            }
            tail = self.expr(&init.expr, tail, depth)?;
        }
        self.append(tail, NodeKind::Bind(local), local.span())
    }

    fn expr(&mut self, expr: &'ast Expr, from: NodeId, depth: usize) -> Result<NodeId, GraphError> {
        let depth = depth.checked_sub(1).ok_or(GraphError::Nesting)?;
        let attrs = expression_attributes(expr);
        if is_test_item(attrs) {
            return Ok(from);
        }
        if conditional_attributes(attrs) {
            self.optional(from, expr.span(), |this, start| this.expr_body(expr, start, depth))
        } else {
            self.expr_body(expr, from, depth)
        }
    }

    fn expr_body(&mut self, expr: &'ast Expr, from: NodeId, depth: usize) -> Result<NodeId, GraphError> {
        match expr {
            Expr::Block(value) if value.label.is_none() => self.statements(&value.block, from, depth),
            Expr::Paren(value) => self.expr(&value.expr, from, depth),
            Expr::Group(value) => self.expr(&value.expr, from, depth),
            Expr::Lit(_) | Expr::Path(_) => self.append(from, NodeKind::Evaluate(expr), expr.span()),
            Expr::Closure(_) | Expr::Async(_) => self.append(from, NodeKind::Deferred(expr), expr.span()),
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
            assert_eq!(node.successors, [Edge { target: NodeId(expected), kind: EdgeKind::Normal }]);
            next = node.successors[0].target;
        }
        assert!(matches!(&graph.nodes[0].kind, NodeKind::Entry));
        assert!(matches!(&graph.nodes[1].kind, NodeKind::Exit));
        assert!(graph.nodes[1].successors.is_empty());
        let NodeKind::Bind(local) = &graph.nodes[3].kind else { panic!("binding node"); };
        let Stmt::Local(original) = &block.stmts[0] else { panic!("local fixture"); };
        assert!(std::ptr::eq(*local, original));
        let NodeKind::Evaluate(expr) = &graph.nodes[4].kind else { panic!("evaluation node"); };
        assert_eq!(expr.span().start().line, 3);
        assert_eq!(graph.nodes[6].origin.unwrap().start().line, 4);
    }

    #[test]
    fn cfg_has_enabled_and_bypass_edges_and_excludes_test_only_code() {
        let block = block("{\n #[cfg(test)] let hidden = 1;\n #[cfg(feature = \"extra\")] let a = 2;\n 3\n}");
        let graph = Lower::block(&block, Limits::default()).unwrap_or_else(|e| panic!("{e:?}"));
        assert!(graph.nodes.iter().all(|node| node.origin.is_none_or(|span| span.start().line != 2)));
        assert!(matches!(&graph.nodes[2].kind, NodeKind::Cfg));
        assert_eq!(graph.nodes[2].successors, [
            Edge { target: NodeId(3), kind: EdgeKind::CfgEnabled },
            Edge { target: NodeId(4), kind: EdgeKind::CfgDisabled },
        ]);
        assert_eq!(graph.nodes[6].successors, [Edge { target: NodeId(4), kind: EdgeKind::Normal }]);
        assert_eq!(graph.nodes[4].successors, [Edge { target: NodeId(7), kind: EdgeKind::Normal }]);
    }

    #[test]
    fn unsupported_flow_has_unknown_exit_but_deferred_body_is_not_executed() {
        let block = block("{\n let f = || { return 1; };\n if flag { return; }\n 2\n}");
        let graph = Lower::block(&block, Limits::default()).unwrap_or_else(|e| panic!("{e:?}"));
        let NodeKind::Deferred(expr) = &graph.nodes[2].kind else { panic!("deferred node"); };
        assert!(matches!(expr, Expr::Closure(_)));
        assert!(matches!(&graph.nodes[4].kind, NodeKind::Opaque));
        assert_eq!(graph.nodes[4].successors, [
            Edge { target: graph.exit, kind: EdgeKind::UnknownExit },
            Edge { target: NodeId(5), kind: EdgeKind::Normal },
        ]);
        assert_eq!(graph.nodes.len(), 6);
    }

    #[test]
    fn graph_limits_and_endpoint_validation_fail_explicitly() {
        let block = block("{ let a = 1; a }");
        assert!(matches!(Lower::block(&block, Limits { nodes: 1, ..Limits::default() }), Err(GraphError::Nodes)));
        assert!(matches!(Lower::block(&block, Limits { nodes: 4, ..Limits::default() }), Err(GraphError::Nodes)));
        assert!(matches!(Lower::block(&block, Limits { edges: 1, ..Limits::default() }), Err(GraphError::Edges)));
        assert!(matches!(Lower::block(&block, Limits { depth: 1, ..Limits::default() }), Err(GraphError::Nesting)));
        let mut graph = Graph::new(Limits::default()).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(graph.connect(graph.entry, NodeId(9), EdgeKind::Normal), Err(GraphError::InvalidNode));
        assert_eq!(graph.connect(graph.exit, graph.entry, EdgeKind::Normal), Err(GraphError::InvalidNode));
        assert_eq!(graph.edge_count, 0);
        let expr: Expr = syn::parse_str("1").unwrap();
        let graph = Lower::expression(&expr, Limits::default()).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(graph.nodes.len(), 3);
        assert_eq!(graph.edge_count, 2);
    }
}
