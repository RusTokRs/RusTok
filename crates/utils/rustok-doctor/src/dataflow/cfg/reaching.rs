//! Root-local reaching definitions for the modeled CFG. These are syntactic
//! may-origins, never a proof of value preservation or Rust initialization.
//! A bounded reverse walk stops at whole-binding definitions; unknown effects
//! remain visible and never erase uncertainty from the returned answer.

#[cfg(test)]
mod evidence;
mod solver;

#[cfg(test)]
pub(crate) use solver::visit_completed_calls;
pub(crate) use solver::{
    visit_completed_calls_with_unresolved, visit_guarded_receivers, visit_ordered_targets,
    visit_replaced_results, visit_result_lifecycle, visit_single_use_call_origins,
};
#[cfg(test)]
pub(crate) use solver::{
    visit_discarded_await_origins, visit_matched_value_origins, visit_named_call_origins,
    visit_ordered_operations, visit_ordered_operations_returning_local,
    visit_rechecked_cache_reads, visit_results_before_success, visit_returns_after_calls,
    visit_selected_field_origins, visit_success_before_mutations, visit_unclassified_retries,
    visit_unread_delegation_inputs, visit_unused_derivation,
};
mod transfer;

use std::collections::{BTreeMap, BTreeSet};

use super::{Graph, GraphError, Lower, MAX_QUERY_WORK, NodeId, NodeKind, QueryBudget};
use crate::dataflow::{
    bindings::{BindingId, Limit, Limits as BindingLimits, Resolution},
    traversal::{Access, Body, FileAnalysis, Root},
};
#[cfg(test)]
use crate::dataflow::{facts::Origins, traversal::RootKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::dataflow) struct DefinitionId(pub(in crate::dataflow) usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DefinitionKind {
    Parameter,
    Declaration,
    Uninitialized,
    Pattern,
    Assignment,
}

struct Definition {
    binding: BindingId,
    node: NodeId,
    kind: DefinitionKind,
}

#[derive(Debug, PartialEq, Eq)]
enum UseLink {
    Write,
    Unresolved,
    Unmapped,
    Unreachable,
    Reached {
        definitions: Vec<DefinitionId>,
        unknown: bool,
    },
}

impl UseLink {
    /// Project bounded origin facts without truncating the diagnostic links.
    /// An unreachable use has no incoming state; a write is not a read.
    #[cfg(test)]
    fn origins(&self) -> Option<Origins> {
        match self {
            Self::Reached {
                definitions,
                unknown,
            } => Some(Origins::from_definitions(
                definitions.iter().copied(),
                *unknown,
            )),
            Self::Unresolved | Self::Unmapped => Some(Origins::unknown()),
            Self::Unreachable | Self::Write => None,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Error {
    Binding(Limit),
    Graph(GraphError),
    Identity,
}

impl From<GraphError> for Error {
    fn from(error: GraphError) -> Self {
        Self::Graph(error)
    }
}

/// Indices in uses and reverse links refer to Root::uses. Definition IDs
/// are dense in this root only. Keep the graph and binding table together.
struct Analysis<'ast> {
    root: Root,
    graph: Graph<'ast>,
    definitions: Vec<Definition>,
    uses: Vec<UseLink>,
    use_nodes: Vec<Option<NodeId>>,
    def_uses: Vec<Vec<usize>>,
    // Binding identity is queried from reaching definitions, separately
    // from Origins, which models value and alias provenance.
    at: Vec<BTreeMap<BindingId, DefinitionId>>,
    reachable: Vec<bool>,
    // The reverse walk, forward solver and evidence collector share the
    // same uncertainty boundaries. A barrier is potential, not proof of
    // a particular mutation.
    barriers: Vec<bool>,
}

impl<'ast> Analysis<'ast> {
    #[cfg(test)]
    fn build(body: Body<'ast>, external: bool, work: &mut QueryBudget) -> Result<Self, Error> {
        let root =
            Root::for_body(body, external, BindingLimits::default()).map_err(Error::Binding)?;
        Self::from_root(body, root, work)
    }

    fn from_root(body: Body<'ast>, root: Root, work: &mut QueryBudget) -> Result<Self, Error> {
        let graph = Lower::bounded(body, work)?;
        let mut result = Self {
            root,
            graph,
            definitions: Vec::new(),
            uses: Vec::new(),
            use_nodes: Vec::new(),
            def_uses: Vec::new(),
            at: Vec::new(),
            reachable: Vec::new(),
            barriers: Vec::new(),
        };
        result.link(work)?;
        Ok(result)
    }

    fn define(
        &mut self,
        at: &mut [BTreeMap<BindingId, DefinitionId>],
        binding: BindingId,
        node: NodeId,
        kind: DefinitionKind,
        work: &mut QueryBudget,
    ) -> Result<(), Error> {
        work.charge(1)?;
        let id = DefinitionId(self.definitions.len());
        if at[node.0].insert(binding, id).is_some() {
            return Err(Error::Identity);
        }
        self.definitions.push(Definition {
            binding,
            node,
            kind,
        });
        self.def_uses.push(Vec::new());
        Ok(())
    }

    fn link(&mut self, work: &mut QueryBudget) -> Result<(), Error> {
        let count = self.graph.nodes.len();
        work.charge(count)?;
        work.charge(self.root.uses.len())?;
        let mut at = vec![BTreeMap::new(); count];
        let mut barrier = vec![false; count];
        self.use_nodes = vec![None; self.root.uses.len()];
        // Pointers are only equality keys within the exact AST used to build
        // both structures. No span, spelling, allocation order or dereference
        // participates in matching an occurrence to its CFG node.
        let mut paths = BTreeMap::new();
        for (index, usage) in self.root.uses.iter().enumerate() {
            if paths.insert(usage.path, index).is_some() {
                return Err(Error::Identity);
            }
        }

        let parameters: Vec<_> = self
            .root
            .bindings
            .ids_from(0)
            .take(self.root.parameter_count)
            .collect();
        for binding in parameters {
            self.define(
                &mut at,
                binding,
                self.graph.entry,
                DefinitionKind::Parameter,
                work,
            )?;
        }

        for index in 0..count {
            work.charge(1)?;
            let node = NodeId(index);
            let (pattern, kind) = match &self.graph.nodes[index].kind {
                NodeKind::Bind(local) => (
                    Some(&local.pat),
                    if local.init.is_some() {
                        DefinitionKind::Declaration
                    } else {
                        DefinitionKind::Uninitialized
                    },
                ),
                NodeKind::PatternBind(pattern) => (Some(*pattern), DefinitionKind::Pattern),
                NodeKind::Evaluate(syn::Expr::Path(path)) => {
                    if let Some(&usage) = paths.get(&std::ptr::from_ref(path)) {
                        self.attach(usage, node)?;
                    } else {
                        barrier[index] = true;
                    }
                    continue;
                }
                NodeKind::Borrow(reference) => {
                    let Some(syn::Expr::Path(path)) =
                        super::transparent(&reference.expr, super::MAX_DEPTH)
                    else {
                        return Err(Error::Identity);
                    };
                    let mutable = reference.mutability.is_some();
                    if let Some(&usage) = paths.get(&std::ptr::from_ref(path)) {
                        self.attach(usage, node)?;
                        barrier[index] = mutable;
                    } else {
                        barrier[index] = true;
                    }
                    continue;
                }
                NodeKind::Assign(assignment) => {
                    let Some(syn::Expr::Path(path)) =
                        super::transparent(&assignment.left, super::MAX_DEPTH)
                    else {
                        return Err(Error::Identity);
                    };
                    if let Some(&usage) = paths.get(&std::ptr::from_ref(path)) {
                        self.attach(usage, node)?;
                        let occurrence = &self.root.uses[usage];
                        if let (Access::Write, Resolution::Local(binding)) =
                            (occurrence.access, occurrence.resolution)
                        {
                            self.define(&mut at, binding, node, DefinitionKind::Assignment, work)?;
                        } else {
                            barrier[index] = true;
                        }
                    } else {
                        barrier[index] = true;
                    }
                    continue;
                }
                NodeKind::Call(_)
                | NodeKind::Await(_)
                | NodeKind::Opaque
                | NodeKind::OpaqueMacro(_)
                | NodeKind::Compound(_)
                | NodeKind::IteratorNext
                | NodeKind::Deferred
                | NodeKind::Try(_) => {
                    barrier[index] = true;
                    continue;
                }
                _ => continue,
            };
            if let Some(pattern) = pattern {
                if let Some(bindings) = self.root.pattern_defs.get(&std::ptr::from_ref(pattern)) {
                    let bindings = bindings.clone();
                    for binding in bindings {
                        self.define(&mut at, binding, node, kind, work)?;
                    }
                } else {
                    barrier[index] = true;
                }
            }
        }

        let reachable = self.graph.reachable(self.graph.entry, None, work)?;
        for index in 0..self.root.uses.len() {
            work.charge(1)?;
            let occurrence = &self.root.uses[index];
            let link = match (
                occurrence.access,
                occurrence.resolution,
                self.use_nodes[index],
            ) {
                (_, Resolution::Unknown | Resolution::Unbound, _) => UseLink::Unresolved,
                (_, Resolution::Local(_), None) => UseLink::Unmapped,
                (_, Resolution::Local(_), Some(node)) if !reachable[node.0] => UseLink::Unreachable,
                (Access::Write, Resolution::Local(_), Some(_)) => UseLink::Write,
                (_, Resolution::Local(binding), Some(node)) => {
                    let (definitions, unknown) =
                        self.reaching(node, binding, &at, &barrier, &reachable, work)?;
                    for definition in &definitions {
                        work.charge(1)?;
                        self.def_uses[definition.0].push(index);
                    }
                    UseLink::Reached {
                        definitions,
                        unknown: unknown || occurrence.optional,
                    }
                }
            };
            self.uses.push(link);
        }
        self.at = at;
        self.reachable = reachable;
        self.barriers = barrier;
        Ok(())
    }

    fn attach(&mut self, usage: usize, node: NodeId) -> Result<(), Error> {
        if self.use_nodes[usage].replace(node).is_some() {
            return Err(Error::Identity);
        }
        Ok(())
    }

    fn reaching(
        &self,
        usage: NodeId,
        binding: BindingId,
        at: &[BTreeMap<BindingId, DefinitionId>],
        barrier: &[bool],
        reachable: &[bool],
        work: &mut QueryBudget,
    ) -> Result<(Vec<DefinitionId>, bool), Error> {
        work.charge(self.graph.nodes.len())?;
        let mut visited = vec![false; self.graph.nodes.len()];
        let mut pending = Vec::new();
        let mut definitions = BTreeSet::new();
        let mut unknown = false;
        // Read the incoming state, not a definition performed at the use.
        for edge in self.graph.predecessors(usage)? {
            work.charge(1)?;
            if reachable[edge.target.0] && !visited[edge.target.0] {
                visited[edge.target.0] = true;
                pending.push(edge.target);
            }
        }
        while let Some(node) = pending.pop() {
            work.charge(1)?;
            if let Some(&definition) = at[node.0].get(&binding) {
                definitions.insert(definition);
                unknown |= self.definitions[definition.0].kind == DefinitionKind::Uninitialized;
                continue;
            }
            unknown |= barrier[node.0] || node == self.graph.entry;
            for edge in self.graph.predecessors(node)? {
                work.charge(1)?;
                let previous = edge.target;
                if reachable[previous.0] && !visited[previous.0] {
                    visited[previous.0] = true;
                    pending.push(previous);
                }
            }
        }
        unknown |= definitions.is_empty();
        Ok((definitions.into_iter().collect(), unknown))
    }

    fn reaching_at(
        &self,
        node: NodeId,
        binding: BindingId,
        work: &mut QueryBudget,
    ) -> Result<(Vec<DefinitionId>, bool), Error> {
        self.reaching(
            node,
            binding,
            &self.at,
            &self.barriers,
            &self.reachable,
            work,
        )
    }
}

/// Root metadata stays separate from local identity. Failed roots are explicit;
/// completed roots remain usable for local evidence, never as a complete scan.
struct RootAnalysis<'ast> {
    #[cfg(test)]
    kind: RootKind,
    #[cfg(test)]
    parent: Option<usize>,
    optional: bool,
    body: Body<'ast>,
    result: Result<Analysis<'ast>, Error>,
}

struct FileFlow<'ast> {
    roots: Vec<RootAnalysis<'ast>>,
    discovery_incomplete: Option<Limit>,
    flow_incomplete: bool,
}

impl<'ast> FileFlow<'ast> {
    fn analyze(file: &'ast syn::File) -> Self {
        Self::bounded(file, MAX_QUERY_WORK)
    }

    fn bounded(file: &'ast syn::File, budget: usize) -> Self {
        Self::from_discovered(
            FileAnalysis::analyze(file, BindingLimits::default()),
            budget,
        )
    }

    fn selected_top_level_functions(file: &'ast syn::File, blocks: &[&syn::Block]) -> Self {
        Self::from_discovered(
            FileAnalysis::selected_top_level_functions(file, BindingLimits::default(), blocks),
            MAX_QUERY_WORK,
        )
    }

    fn from_discovered(discovered: FileAnalysis<'ast>, budget: usize) -> Self {
        let mut result = Self {
            roots: Vec::new(),
            discovery_incomplete: discovered.incomplete,
            flow_incomplete: false,
        };
        let mut work = QueryBudget { remaining: budget };
        for entry in discovered.roots {
            // Charge even failed binding roots and stop rather than presenting
            // an unbounded series of root-local budget failures.
            if work.charge(1).is_err() {
                result.flow_incomplete = true;
                break;
            }
            let analysis = entry
                .result
                .map_err(Error::Binding)
                .and_then(|root| Analysis::from_root(entry.body, root, &mut work));
            let exhausted = matches!(&analysis, Err(Error::Graph(GraphError::QueryWork)));
            result.flow_incomplete |= analysis.is_err();
            result.roots.push(RootAnalysis {
                #[cfg(test)]
                kind: entry.kind,
                #[cfg(test)]
                parent: entry.parent,
                optional: entry.optional,
                body: entry.body,
                result: analysis,
            });
            if exhausted {
                result.flow_incomplete = true;
                break;
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn function(item: &syn::ItemFn) -> Analysis<'_> {
        Analysis::build(
            Body::Function(&item.sig, &item.block),
            false,
            &mut QueryBudget::default(),
        )
        .unwrap()
    }

    fn read<'a>(analysis: &'a Analysis<'_>, line: usize) -> (usize, &'a UseLink) {
        analysis
            .root
            .uses
            .iter()
            .enumerate()
            .find(|(_, usage)| {
                usage.origin.start().line == line
                    && usage.access == Access::Value
                    && matches!(usage.resolution, Resolution::Local(_))
            })
            .map(|(index, _)| (index, &analysis.uses[index]))
            .unwrap()
    }

    fn kinds(analysis: &Analysis<'_>, link: &UseLink) -> (Vec<DefinitionKind>, bool) {
        let UseLink::Reached {
            definitions,
            unknown,
        } = link
        else {
            panic!("expected reached use");
        };
        (
            definitions
                .iter()
                .map(|id| analysis.definitions[id.0].kind)
                .collect(),
            *unknown,
        )
    }

    #[test]
    fn shadowing_and_reassignment_preserve_both_link_directions() {
        let item = syn::parse_str("fn f(x: u8) {\n let mut x = x;\n x = x;\n x\n}").unwrap();
        let analysis = function(&item);
        assert_eq!(
            kinds(&analysis, read(&analysis, 2).1),
            (vec![DefinitionKind::Parameter], false)
        );
        assert_eq!(
            kinds(&analysis, read(&analysis, 3).1),
            (vec![DefinitionKind::Declaration], false)
        );
        let (usage, link) = read(&analysis, 4);
        assert_eq!(
            kinds(&analysis, link),
            (vec![DefinitionKind::Assignment], false)
        );
        let UseLink::Reached { definitions, .. } = link else {
            panic!("reached");
        };
        assert_eq!(analysis.def_uses[definitions[0].0], [usage]);
        assert_ne!(
            analysis.definitions[0].binding,
            analysis.definitions[definitions[0].0].binding
        );
    }

    #[test]
    fn guarded_match_binds_the_same_pattern_in_cfg_and_resolution() {
        let item = syn::parse_str("fn f(input: Option<bool>) {\n match input {\n Some(value @ true) if value => {\n value;\n }\n _ => {}\n }\n}").unwrap();
        let analysis = function(&item);
        let (_, guard) = read(&analysis, 3);
        let (_, body) = read(&analysis, 4);
        for link in [guard, body] {
            assert_eq!(kinds(&analysis, link).0, [DefinitionKind::Pattern]);
        }
        let (
            UseLink::Reached {
                definitions: guard, ..
            },
            UseLink::Reached {
                definitions: body, ..
            },
        ) = (guard, body)
        else {
            panic!("guard and body must reach the matched binding");
        };
        assert_eq!(guard, body);
    }

    #[test]
    fn parenthesized_local_assignment_is_a_whole_binding_definition() {
        let item = syn::parse_str("fn f() {\n let mut x = false;\n (x) = true;\n x;\n}").unwrap();
        let analysis = function(&item);
        assert_eq!(
            kinds(&analysis, read(&analysis, 4).1),
            (vec![DefinitionKind::Assignment], false)
        );
        assert_eq!(analysis.definitions.len(), 2);
    }

    #[test]
    fn joins_exclude_unreachable_definitions_and_keep_both_branch_origins() {
        let item = syn::parse_str("fn f(flag: bool) {\n let mut x = 0;\n if flag { x = 1; } else { x = 2; }\n if false { x = 3; }\n x\n}").unwrap();
        let analysis = function(&item);
        assert_eq!(
            kinds(&analysis, read(&analysis, 5).1),
            (
                vec![DefinitionKind::Assignment, DefinitionKind::Assignment],
                false
            )
        );
        let item = syn::parse_str("fn f(x: u8) {\n return;\n x\n}").unwrap();
        assert_eq!(read(&function(&item), 3).1, &UseLink::Unreachable);
    }

    #[test]
    fn loop_backedges_and_zero_iterations_both_reach_the_use() {
        let item =
            syn::parse_str("fn f(flag: bool) {\n let mut x = 0;\n while flag { x = 1; }\n x\n}")
                .unwrap();
        let analysis = function(&item);
        let (_, link) = read(&analysis, 4);
        assert_eq!(
            kinds(&analysis, link),
            (
                vec![DefinitionKind::Declaration, DefinitionKind::Assignment],
                false
            )
        );
        let origins = link.origins().unwrap();
        assert_eq!(origins.known(), None);
        assert_eq!(origins.candidates().unwrap().len(), 2);
    }

    #[test]
    fn unknown_effects_and_uninitialized_locals_are_not_proofs() {
        let item = syn::parse_str(
            "fn f() {\n let mut x = 0;\n opaque();\n x;\n x = 2;\n x;\n let y: u8;\n y\n}",
        )
        .unwrap();
        let analysis = function(&item);
        assert_eq!(
            kinds(&analysis, read(&analysis, 4).1),
            (vec![DefinitionKind::Declaration], true)
        );
        assert_eq!(
            kinds(&analysis, read(&analysis, 6).1),
            (vec![DefinitionKind::Assignment], false)
        );
        assert_eq!(
            kinds(&analysis, read(&analysis, 8).1),
            (vec![DefinitionKind::Uninitialized], true)
        );
    }

    #[test]
    fn unsupported_expression_reads_are_unmapped_and_budget_failure_is_atomic() {
        let item: syn::ItemFn = syn::parse_str("fn f(x: u8) { x + 1; }").unwrap();
        let analysis = function(&item);
        assert_eq!(analysis.uses, [UseLink::Unmapped]);
        let mut work = QueryBudget { remaining: 1 };
        assert!(matches!(
            Analysis::build(Body::Function(&item.sig, &item.block), false, &mut work),
            Err(Error::Graph(GraphError::QueryWork))
        ));
    }

    #[test]
    fn file_flow_preserves_root_order_optional_metadata_and_capture_isolation() {
        let file = syn::parse_file("fn f(x: u8) { let y = |z: u8| { x; z }; } #[cfg(feature = \"extra\")] fn g(x: u8) { x; } #[cfg(test)] fn ignored() {}").unwrap();
        let flow = FileFlow::analyze(&file);
        assert_eq!(flow.discovery_incomplete, None);
        assert!(!flow.flow_incomplete);
        assert_eq!(flow.roots.len(), 3);
        assert_eq!(flow.roots[1].kind, RootKind::Closure);
        assert_eq!(flow.roots[1].parent, Some(0));
        assert!(flow.roots[2].optional);
        let closure = flow.roots[1].result.as_ref().unwrap();
        assert_eq!(closure.uses[0], UseLink::Unresolved);
        assert_eq!(
            kinds(closure, &closure.uses[1]),
            (vec![DefinitionKind::Parameter], false)
        );
    }

    #[test]
    fn file_flow_budget_is_shared_and_preserves_completed_prefix() {
        let file = syn::parse_file("fn a() {} fn b() {} fn c() {}").unwrap();
        let single = syn::parse_file("fn a() {}").unwrap();
        let allowance = (1..100)
            .find(|&budget| {
                let flow = FileFlow::bounded(&single, budget);
                !flow.flow_incomplete && flow.roots.len() == 1 && flow.roots[0].result.is_ok()
            })
            .unwrap();
        let flow = FileFlow::bounded(&file, allowance);
        assert!(flow.flow_incomplete);
        assert!(flow.roots[0].result.is_ok());
        assert!(flow.roots.len() < 3);
        assert!(FileFlow::bounded(&file, 0).roots.is_empty());
    }

    #[test]
    fn conditional_write_keeps_bypass_definition_and_opaque_write_marks_uncertainty() {
        let item = syn::parse_str("fn f() {\n let mut x = 0;\n #[cfg(feature = \"extra\")] { x = 1; }\n x;\n x += 2;\n x\n}").unwrap();
        let analysis = function(&item);
        assert_eq!(
            kinds(&analysis, read(&analysis, 4).1),
            (
                vec![DefinitionKind::Declaration, DefinitionKind::Assignment],
                false
            )
        );
        assert_eq!(
            kinds(&analysis, read(&analysis, 6).1),
            (
                vec![DefinitionKind::Declaration, DefinitionKind::Assignment],
                true
            )
        );
    }

    #[test]
    fn closure_parameters_and_pattern_definitions_stay_root_local() {
        let expression: syn::Expr =
            syn::parse_str("|x: u8| {\n let y = x;\n for z in items {\n z;\n }\n y\n}").unwrap();
        let syn::Expr::Closure(closure) = &expression else {
            panic!("closure");
        };
        let analysis =
            Analysis::build(Body::Closure(closure), true, &mut QueryBudget::default()).unwrap();
        assert_eq!(
            kinds(&analysis, read(&analysis, 2).1),
            (vec![DefinitionKind::Parameter], false)
        );
        assert_eq!(
            kinds(&analysis, read(&analysis, 4).1),
            (vec![DefinitionKind::Pattern], false)
        );
        assert_eq!(
            kinds(&analysis, read(&analysis, 6).1),
            (vec![DefinitionKind::Declaration], true)
        );
    }
}
