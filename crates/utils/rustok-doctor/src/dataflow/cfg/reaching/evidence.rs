//! On-demand diagnostic provenance over root-local identities. These are
//! bounded supporting sites, not an enumeration of paths or a safety proof.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Range;

use proc_macro2::Span;
use syn::Expr;

use super::{Analysis, DefinitionId, DefinitionKind, NodeId, NodeKind, QueryBudget, UseLink};
use crate::dataflow::{
    bindings::{BindingId, Resolution},
    positions::SourceMap,
    traversal::{Access, direct_pattern, transparent},
};
use super::super::{EdgeKind, GraphError};

const MAX_SITES: usize = 8;
const DEPTH: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Site {
    Definition(DefinitionId),
    Transfer { definition: DefinitionId, source_use: usize },
    PotentialInvalidation(NodeId),
    // Rule-selected candidate, not a claim about guard semantics or outcome.
    Guard { node: NodeId, successor: NodeId },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Reached,
    Unresolved,
    Unmapped,
    Unreachable,
    Write,
}

#[derive(Debug, PartialEq, Eq)]
enum EvidenceError {
    InvalidIdentity,
    Graph(GraphError),
}

impl From<GraphError> for EvidenceError {
    fn from(error: GraphError) -> Self { Self::Graph(error) }
}

/// The sink is retained separately from the eight supporting sites. Unknown
/// provenance, alternatives and omitted evidence have independent meanings.
#[derive(Debug, PartialEq, Eq)]
struct Evidence {
    sink: usize,
    status: Status,
    sites: Vec<Site>,
    unknown: bool,
    alternatives: bool,
    truncated: bool,
}

impl Evidence {
    fn push(&mut self, site: Site) -> bool {
        if self.sites.contains(&site) { return true; }
        if self.sites.len() == MAX_SITES {
            self.truncated = true;
            return false;
        }
        self.sites.push(site);
        true
    }

    /// Collect only evidence for the requested use. All walks share the
    /// caller's budget; a failed walk returns no partial evidence object.
    fn collect(
        analysis: &Analysis<'_>, sink: usize, work: &mut QueryBudget,
    ) -> Result<Self, EvidenceError> {
        let link = analysis.uses.get(sink).ok_or(EvidenceError::InvalidIdentity)?;
        let status = match link {
            UseLink::Reached { .. } => Status::Reached,
            UseLink::Unresolved => Status::Unresolved,
            UseLink::Unmapped => Status::Unmapped,
            UseLink::Unreachable => Status::Unreachable,
            UseLink::Write => Status::Write,
        };
        let mut result = Self {
            sink, status, sites: Vec::new(),
            unknown: matches!(status, Status::Unresolved | Status::Unmapped),
            alternatives: false, truncated: false,
        };
        if status != Status::Reached { return Ok(result); }

        // Build small indices once per evidence request, not per solver node.
        work.charge(analysis.root.uses.len())?;
        let paths: BTreeMap<_, _> = analysis.root.uses.iter().enumerate()
            .map(|(index, usage)| (usage.path, index)).collect();
        work.charge(analysis.definitions.len())?;
        let at: BTreeSet<_> = analysis.definitions.iter()
            .map(|definition| (definition.node, definition.binding)).collect();
        let reachable = analysis.graph.reachable(analysis.graph.entry, None, work)?;

        let mut pending = VecDeque::from([sink]);
        let mut seen = BTreeSet::from([sink]);
        while let Some(usage) = pending.pop_front() {
            work.charge(1)?;
            let link = analysis.uses.get(usage).ok_or(EvidenceError::InvalidIdentity)?;
            let UseLink::Reached { definitions, unknown } = link else {
                result.unknown = true;
                continue;
            };
            result.unknown |= *unknown;
            result.alternatives |= definitions.len() > 1;
            for &id in definitions {
                work.charge(1)?;
                if !result.push(Site::Definition(id)) { return Ok(result); }
                let definition = analysis.definitions.get(id.0).ok_or(EvidenceError::InvalidIdentity)?;
                if let Some(source_use) = source(analysis, id, &paths, work)? {
                    if !result.push(Site::Transfer { definition: id, source_use }) {
                        return Ok(result);
                    }
                    if seen.insert(source_use) { pending.push_back(source_use); }
                }
                result.unknown |= definition.kind == DefinitionKind::Uninitialized;
            }
            if *unknown {
                result.invalidations(analysis, usage, &at, &reachable, work)?;
                if result.truncated { return Ok(result); }
            }
        }
        Ok(result)
    }

    fn invalidations(
        &mut self, analysis: &Analysis<'_>, usage: usize,
        at: &BTreeSet<(NodeId, BindingId)>, reachable: &[bool],
        work: &mut QueryBudget,
    ) -> Result<(), EvidenceError> {
        let occurrence = analysis.root.uses.get(usage).ok_or(EvidenceError::InvalidIdentity)?;
        let Resolution::Local(binding) = occurrence.resolution else { return Ok(()); };
        let Some(node) = analysis.use_nodes.get(usage).copied().flatten() else { return Ok(()); };
        let graph = &analysis.graph;
        work.charge(graph.nodes.len())?;
        let mut seen = vec![false; graph.nodes.len()];
        let mut pending = VecDeque::new();
        for edge in graph.predecessors(node)? {
            work.charge(1)?;
            if reachable[edge.target.0] && !seen[edge.target.0] {
                seen[edge.target.0] = true;
                pending.push_back(edge.target);
            }
        }
        while let Some(previous) = pending.pop_front() {
            work.charge(1)?;
            // Do not attribute a barrier before the last whole-binding
            // definition to the newly assigned value.
            if at.contains(&(previous, binding)) { continue; }
            let kind = &graph.node(previous).ok_or(EvidenceError::InvalidIdentity)?.kind;
            let barrier = match kind {
                NodeKind::Call(_) | NodeKind::Opaque | NodeKind::IteratorNext
                | NodeKind::Deferred(_) | NodeKind::Try => true,
                NodeKind::Borrow(reference) => reference.mutability.is_some(),
                _ => false,
            };
            if barrier && !self.push(Site::PotentialInvalidation(previous)) { break; }
            for edge in graph.predecessors(previous)? {
                work.charge(1)?;
                if reachable[edge.target.0] && !seen[edge.target.0] {
                    seen[edge.target.0] = true;
                    pending.push_back(edge.target);
                }
            }
        }
        Ok(())
    }

    /// A rule may supply a specific branch it recognizes. Validate the
    /// structural relevance, not the semantic guard or its must property.
    fn add_guard(
        &mut self, analysis: &Analysis<'_>, node: NodeId, successor: NodeId,
        work: &mut QueryBudget,
    ) -> Result<bool, EvidenceError> {
        if self.status != Status::Reached { return Ok(false); }
        let graph = &analysis.graph;
        let guard = graph.node(node).ok_or(EvidenceError::InvalidIdentity)?;
        let sink = analysis.use_nodes.get(self.sink).copied().flatten()
            .ok_or(EvidenceError::InvalidIdentity)?;
        work.charge(guard.successors.len())?;
        if !matches!(&guard.kind, NodeKind::Condition(_) | NodeKind::Pattern(_))
            || !guard.successors.iter().any(|edge| edge.target == successor
                && matches!(edge.kind, EdgeKind::True | EdgeKind::False | EdgeKind::Match | EdgeKind::NoMatch))
            || !graph.may_reach(graph.entry, node, work)?
            || !graph.may_reach(successor, sink, work)?
        {
            return Ok(false);
        }
        Ok(self.push(Site::Guard { node, successor }))
    }

    fn sink_range(&self, analysis: &Analysis<'_>, map: &SourceMap<'_>) -> Option<Range<usize>> {
        map.range(analysis.root.uses.get(self.sink)?.origin)
    }
}

impl Site {
    fn span(self, analysis: &Analysis<'_>) -> Option<Span> {
        match self {
            Self::Definition(id) => {
                let definition = analysis.definitions.get(id.0)?;
                if definition.kind == DefinitionKind::Parameter {
                    Some(analysis.root.bindings.binding(definition.binding)?.origin)
                } else {
                    analysis.graph.node(definition.node)?.origin
                }
            }
            Self::Transfer { source_use, .. } => Some(analysis.root.uses.get(source_use)?.origin),
            Self::PotentialInvalidation(node) | Self::Guard { node, .. } =>
                analysis.graph.node(node)?.origin,
        }
    }

    fn range(self, analysis: &Analysis<'_>, map: &SourceMap<'_>) -> Option<Range<usize>> {
        map.range(self.span(analysis)?)
    }
}

/// Trace only direct syntactic transfers whose source occurrence was
/// resolved and mapped by D01/D03.1. An unknown clone is not a copy proof.
fn source(
    analysis: &Analysis<'_>, id: DefinitionId,
    paths: &BTreeMap<*const syn::ExprPath, usize>, work: &mut QueryBudget,
) -> Result<Option<usize>, EvidenceError> {
    let definition = analysis.definitions.get(id.0).ok_or(EvidenceError::InvalidIdentity)?;
    let node = analysis.graph.node(definition.node).ok_or(EvidenceError::InvalidIdentity)?;
    let rhs = match &node.kind {
        NodeKind::Bind(local) if definition.kind == DefinitionKind::Declaration
            && direct_pattern(&local.pat, DEPTH).is_some() =>
            local.init.as_ref().filter(|init| init.diverge.is_none()).map(|init| init.expr.as_ref()),
        NodeKind::Assign(assign) => Some(assign.right.as_ref()),
        _ => None,
    };
    let Some(rhs) = rhs else { return Ok(None); };
    // Transparent wrapper walks are independently bounded.
    work.charge(DEPTH)?;
    let Some(Expr::Path(path)) = transparent(rhs, DEPTH) else { return Ok(None); };
    let Some(&index) = paths.get(&std::ptr::from_ref(path)) else { return Ok(None); };
    let occurrence = &analysis.root.uses[index];
    if occurrence.optional || occurrence.access != Access::Value
        || !matches!(occurrence.resolution, Resolution::Local(_))
        || !matches!(analysis.uses.get(index), Some(UseLink::Reached { .. }))
    {
        return Ok(None);
    }
    Ok(Some(index))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dataflow::traversal::Body;

    fn function(file: &syn::File) -> Analysis<'_> {
        let syn::Item::Fn(item) = &file.items[0] else { panic!("function"); };
        Analysis::build(Body::Function(&item.sig, &item.block), false, &mut QueryBudget::default()).unwrap()
    }

    fn last_read(analysis: &Analysis<'_>) -> usize {
        analysis.root.uses.iter().rposition(|usage| usage.access == Access::Value).unwrap()
    }

    #[test]
    fn direct_copy_evidence_maps_to_original_utf8_source() {
        let text = "\u{feff}fn f() {\r\n let café = true; let result = café; result;\r\n}";
        let file = syn::parse_file(text).unwrap();
        let analysis = function(&file);
        let evidence = Evidence::collect(&analysis, last_read(&analysis), &mut QueryBudget::default()).unwrap();
        assert_eq!(evidence.status, Status::Reached);
        assert!(!evidence.unknown && !evidence.alternatives && !evidence.truncated);
        let map = SourceMap::new(text, &file).unwrap();
        assert_eq!(&text[evidence.sink_range(&analysis, &map).unwrap()], "result");
        assert_eq!(evidence.sites.len(), 3);
        let transfer = evidence.sites.iter().find(|site| matches!(site, Site::Transfer { .. })).unwrap();
        assert_eq!(&text[transfer.range(&analysis, &map).unwrap()], "café");
    }

    #[test]
    fn alternative_definitions_are_not_a_single_proven_chain() {
        let file = syn::parse_file("fn f(flag: bool) { let mut x = true; if flag { x = false; } x; }").unwrap();
        let analysis = function(&file);
        let evidence = Evidence::collect(&analysis, last_read(&analysis), &mut QueryBudget::default()).unwrap();
        assert!(evidence.alternatives);
        assert_eq!(evidence.sites.iter().filter(|site| matches!(site, Site::Definition(_))).count(), 2);
    }

    #[test]
    fn potential_invalidation_stops_at_replacement() {
        let file = syn::parse_file("fn f() { let mut x = true; unknown(); x = false; opaque(); x; }").unwrap();
        let analysis = function(&file);
        let evidence = Evidence::collect(&analysis, last_read(&analysis), &mut QueryBudget::default()).unwrap();
        assert!(evidence.unknown);
        let invalidations: Vec<_> = evidence.sites.iter().filter_map(|site| match site {
            Site::PotentialInvalidation(node) => Some(*node),
            _ => None,
        }).collect();
        assert_eq!(invalidations.len(), 1);
        let map = SourceMap::new("fn f() { let mut x = true; unknown(); x = false; opaque(); x; }", &file).unwrap();
        let range = Site::PotentialInvalidation(invalidations[0]).range(&analysis, &map).unwrap();
        assert_eq!(&"fn f() { let mut x = true; unknown(); x = false; opaque(); x; }"[range], "opaque()");
    }

    #[test]
    fn bounded_evidence_and_budget_failure_are_explicit() {
        let file = syn::parse_file("fn f() { let a = true; let b = a; let c = b; let d = c; let e = d; let f = e; f; }").unwrap();
        let analysis = function(&file);
        let sink = last_read(&analysis);
        let evidence = Evidence::collect(&analysis, sink, &mut QueryBudget::default()).unwrap();
        assert_eq!(evidence.sites.len(), MAX_SITES);
        assert!(evidence.truncated);
        assert_eq!(Evidence::collect(&analysis, sink, &mut QueryBudget { remaining: 1 }),
            Err(EvidenceError::Graph(GraphError::QueryWork)));
    }

    #[test]
    fn selected_guard_is_relevant_but_not_a_must_proof() {
        let file = syn::parse_file("fn f(flag: bool) { let x = true; if flag { x; } }").unwrap();
        let analysis = function(&file);
        let mut evidence = Evidence::collect(&analysis, last_read(&analysis), &mut QueryBudget::default()).unwrap();
        let (index, node) = analysis.graph.nodes.iter().enumerate()
            .find(|(_, node)| matches!(&node.kind, NodeKind::Condition(_))).unwrap();
        let yes = node.successors.iter().find(|edge| edge.kind == EdgeKind::True).unwrap().target;
        let no = node.successors.iter().find(|edge| edge.kind == EdgeKind::False).unwrap().target;
        assert!(evidence.add_guard(&analysis, NodeId(index), yes, &mut QueryBudget::default()).unwrap());
        assert!(!evidence.add_guard(&analysis, NodeId(index), no, &mut QueryBudget::default()).unwrap());
    }

    #[test]
    fn unreachable_and_unmapped_uses_have_no_fabricated_sites() {
        for (source, status) in [
            ("fn f(x: bool) { return; x; }", Status::Unreachable),
            ("fn f(x: bool) { x + 1; }", Status::Unmapped),
        ] {
            let file = syn::parse_file(source).unwrap();
            let analysis = function(&file);
            let evidence = Evidence::collect(&analysis, last_read(&analysis), &mut QueryBudget::default()).unwrap();
            assert_eq!(evidence.status, status);
            assert!(evidence.sites.is_empty());
        }
    }
}
