//! Local syntactic binding identity. Not type or name resolution for Rust items.
//!
//! The initial D01 slices are exercised by unit tests before production
//! integration. Unknown declarations must never expose an older
//! same-named binding as if its identity were established.

use std::collections::BTreeMap;

use proc_macro2::Ident;
#[cfg(test)]
use proc_macro2::Span;
use syn::Pat;

const MAX_BINDINGS: usize = 4_096;
const MAX_SCOPES: usize = 4_096;
const MAX_NESTING: usize = 128;
const MAX_PATTERN_NODES: usize = 8_192;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct BindingId(pub(super) usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct ScopeId(usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Resolution {
    Local(BindingId),
    Unknown,
    Unbound,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Limit {
    Bindings,
    Scopes,
    Nesting,
    PatternNodes,
    TraversalNodes,
    FileWork,
}

#[derive(Clone, Copy)]
pub(super) struct Limits {
    bindings: usize,
    scopes: usize,
    pub(super) nesting: usize,
    pattern_nodes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            bindings: MAX_BINDINGS,
            scopes: MAX_SCOPES,
            nesting: MAX_NESTING,
            pattern_nodes: MAX_PATTERN_NODES,
        }
    }
}

pub(super) struct Binding {
    pub(super) scope: ScopeId,
    #[cfg(test)]
    pub(super) origin: Span,
}

struct Scope {
    id: ScopeId,
    names: BTreeMap<String, Resolution>,
    opaque: bool,
}

impl Scope {
    fn new(id: ScopeId) -> Self {
        Self {
            id,
            names: BTreeMap::new(),
            opaque: false,
        }
    }
}

/// IDs are dense within one execution root and never reused on scope exit.
pub(super) struct Bindings {
    scopes: Vec<Scope>,
    declarations: Vec<Binding>,
    next_scope: usize,
    limits: Limits,
}

impl Bindings {
    pub(super) fn new(limits: Limits) -> Self {
        Self {
            scopes: vec![Scope::new(ScopeId(0))],
            declarations: Vec::new(),
            next_scope: 1,
            limits,
        }
    }

    pub(super) fn enter(&mut self) -> Result<ScopeId, Limit> {
        if self.next_scope >= self.limits.scopes {
            return Err(Limit::Scopes);
        }
        if self.scopes.len() >= self.limits.nesting {
            return Err(Limit::Nesting);
        }
        let id = ScopeId(self.next_scope);
        self.next_scope += 1;
        self.scopes.push(Scope::new(id));
        Ok(id)
    }

    /// The execution root cannot be popped.
    pub(super) fn exit(&mut self) -> bool {
        if self.scopes.len() == 1 {
            return false;
        }
        self.scopes.pop().is_some()
    }

    pub(super) fn len(&self) -> usize {
        self.declarations.len()
    }

    pub(super) fn ids_from(&self, start: usize) -> impl Iterator<Item = BindingId> + '_ {
        (start..self.len()).map(BindingId)
    }

    pub(super) fn binding(&self, id: BindingId) -> Option<&Binding> {
        self.declarations.get(id.0)
    }

    pub(super) fn resolve(&self, ident: &Ident) -> Resolution {
        let name = spelling(ident);
        for scope in self.scopes.iter().rev() {
            if let Some(resolution) = scope.names.get(&name) {
                return *resolution;
            }
            if scope.opaque {
                return Resolution::Unknown;
            }
        }
        Resolution::Unbound
    }

    /// Call only after evaluating the initializer, and only on the success
    /// continuation of a refutable declaration. A conditional shadow is
    /// unknown rather than an unconditional reference to either binding.
    #[cfg(test)]
    pub(super) fn declare_pattern(
        &mut self,
        pattern: &Pat,
        conditional: bool,
    ) -> Result<(), Limit> {
        let mut remaining = self.limits.pattern_nodes;
        self.declare_bounded(pattern, conditional, false, &mut remaining)
    }

    /// Refutable bare identifiers may denote constants or unit variants.
    /// Charge examined pattern nodes to the root budget, including failures.
    pub(super) fn declare_bounded(
        &mut self,
        pattern: &Pat,
        conditional: bool,
        refutable: bool,
        remaining: &mut usize,
    ) -> Result<(), Limit> {
        let allowance = self.limits.pattern_nodes.min(*remaining);
        let mut budget = allowance;
        let names = pattern_names(pattern, self.limits.nesting, &mut budget);
        *remaining -= allowance - budget;
        match names {
            Ok(Some(names)) => self.declare_names(names, conditional, refutable),
            Ok(None) => {
                self.opaque_declaration();
                Ok(())
            }
            Err(Limit::PatternNodes) if allowance < self.limits.pattern_nodes => {
                Err(Limit::TraversalNodes)
            }
            Err(limit) => Err(limit),
        }
    }

    pub(super) fn declare_ident(&mut self, ident: &Ident, conditional: bool) -> Result<(), Limit> {
        self.declare_names(
            Names::from([(
                spelling(ident),
                PatternName {
                    #[cfg(test)]
                    origin: ident.span(),
                    explicit: true,
                },
            )]),
            conditional,
            false,
        )
    }

    fn declare_names(
        &mut self,
        names: Names,
        conditional: bool,
        refutable: bool,
    ) -> Result<(), Limit> {
        // Check the entire declaration before changing scope state. Even a
        // conditional name consumes budget: repeated cfg shadows must not
        // grow an unbounded map while allocating no binding identities.
        if names.len() > self.limits.bindings.saturating_sub(self.declarations.len()) {
            return Err(Limit::Bindings);
        }
        // INVARIANT: construction creates the root and exit never removes it.
        let scope = self.scopes.last_mut().expect("execution root exists");
        for (name, pattern) in names {
            let id = BindingId(self.declarations.len());
            self.declarations.push(Binding {
                scope: scope.id,
                #[cfg(test)]
                origin: pattern.origin,
            });
            let resolution = if conditional || (refutable && !pattern.explicit) {
                Resolution::Unknown
            } else {
                Resolution::Local(id)
            };
            scope.names.insert(name, resolution);
        }
        Ok(())
    }

    /// An opaque pattern may introduce an arbitrary shadow. Forget visible
    /// names in this scope, and stop resolution at its barrier. Later explicit
    /// declarations can establish fresh local identities; outer scopes are
    /// restored when this scope exits.
    pub(super) fn opaque_declaration(&mut self) {
        // INVARIANT: the execution root cannot be popped.
        let scope = self.scopes.last_mut().expect("execution root exists");
        scope.names.clear();
        scope.opaque = true;
    }
}

fn spelling(ident: &Ident) -> String {
    let name = ident.to_string();
    match name.strip_prefix("r#") {
        Some(raw) => raw.to_owned(),
        None => name,
    }
}

#[derive(Clone, Copy)]
struct PatternName {
    #[cfg(test)]
    origin: Span,
    explicit: bool,
}

type Names = BTreeMap<String, PatternName>;

fn merge_names(into: &mut Names, from: Names) -> bool {
    for (name, origin) in from {
        if into.insert(name, origin).is_some() {
            return false;
        }
    }
    true
}

fn collect_patterns<'a>(
    patterns: impl IntoIterator<Item = &'a Pat>,
    depth: usize,
    budget: &mut usize,
) -> Result<Option<Names>, Limit> {
    let mut names = Names::new();
    for pattern in patterns {
        let Some(next) = pattern_names(pattern, depth, budget)? else {
            return Ok(None);
        };
        if !merge_names(&mut names, next) {
            return Ok(None);
        }
    }
    Ok(Some(names))
}

/// Recognize only known pattern shapes; macro and future Syn variants are
/// opaque. Bare PatIdent is syntactic binding evidence, not proof that Rust
/// resolves an ambiguous refutable identifier as a variable rather than an
/// item/constant. Execution-root traversal must keep that distinction.
fn pattern_names(pattern: &Pat, depth: usize, budget: &mut usize) -> Result<Option<Names>, Limit> {
    if depth == 0 {
        return Err(Limit::Nesting);
    }
    *budget = budget.checked_sub(1).ok_or(Limit::PatternNodes)?;
    let child_depth = depth - 1;
    match pattern {
        Pat::Ident(value) if value.attrs.is_empty() => {
            let mut names = Names::from([(
                spelling(&value.ident),
                PatternName {
                    #[cfg(test)]
                    origin: value.ident.span(),
                    explicit: value.by_ref.is_some()
                        || value.mutability.is_some()
                        || value.subpat.is_some(),
                },
            )]);
            if let Some((_, subpat)) = &value.subpat {
                let Some(nested) = pattern_names(subpat, child_depth, budget)? else {
                    return Ok(None);
                };
                if !merge_names(&mut names, nested) {
                    return Ok(None);
                }
            }
            Ok(Some(names))
        }
        Pat::Tuple(value) if value.attrs.is_empty() => {
            collect_patterns(&value.elems, child_depth, budget)
        }
        Pat::TupleStruct(value) if value.attrs.is_empty() => {
            collect_patterns(&value.elems, child_depth, budget)
        }
        Pat::Slice(value) if value.attrs.is_empty() => {
            collect_patterns(&value.elems, child_depth, budget)
        }
        Pat::Struct(value)
            if value.attrs.is_empty()
                && value.fields.iter().all(|field| field.attrs.is_empty()) =>
        {
            collect_patterns(
                value.fields.iter().map(|field| field.pat.as_ref()),
                child_depth,
                budget,
            )
        }
        Pat::Paren(value) if value.attrs.is_empty() => {
            pattern_names(&value.pat, child_depth, budget)
        }
        Pat::Reference(value) if value.attrs.is_empty() => {
            pattern_names(&value.pat, child_depth, budget)
        }
        Pat::Type(value) if value.attrs.is_empty() => {
            pattern_names(&value.pat, child_depth, budget)
        }
        Pat::Or(value) if value.attrs.is_empty() => {
            let mut alternatives = value.cases.iter();
            let Some(first) = alternatives.next() else {
                return Ok(None);
            };
            let Some(mut names) = pattern_names(first, child_depth, budget)? else {
                return Ok(None);
            };
            for alternative in alternatives {
                let Some(other) = pattern_names(alternative, child_depth, budget)? else {
                    return Ok(None);
                };
                if !names.keys().eq(other.keys()) {
                    return Ok(None);
                }
                for (name, candidate) in &mut names {
                    candidate.explicit &= other.get(name).is_some_and(|value| value.explicit);
                }
            }
            Ok(Some(names))
        }
        Pat::Wild(value) if value.attrs.is_empty() => Ok(Some(Names::new())),
        Pat::Rest(value) if value.attrs.is_empty() => Ok(Some(Names::new())),
        Pat::Lit(value) if value.attrs.is_empty() => Ok(Some(Names::new())),
        Pat::Path(value) if value.attrs.is_empty() => Ok(Some(Names::new())),
        Pat::Range(value) if value.attrs.is_empty() => Ok(Some(Names::new())),
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use syn::parse_quote;

    fn ident(name: &str) -> Ident {
        syn::parse_str(name).expect("test identifier")
    }

    fn local(bindings: &Bindings, name: &str) -> BindingId {
        let Resolution::Local(id) = bindings.resolve(&ident(name)) else {
            panic!("expected local binding: {name}");
        };
        id
    }

    #[test]
    fn identities_are_dense_and_shadowing_restores_outer_scope() {
        let mut bindings = Bindings::new(Limits::default());
        let name = ident("value");
        assert_eq!(bindings.resolve(&name), Resolution::Unbound);
        bindings.declare_ident(&name, false).unwrap();
        let outer = local(&bindings, "value");
        assert_eq!(outer, BindingId(0));
        let scope = bindings.enter().unwrap();
        // The caller reads the initializer before declaring the new pattern.
        assert_eq!(bindings.resolve(&name), Resolution::Local(outer));
        bindings.declare_ident(&name, false).unwrap();
        let inner = local(&bindings, "value");
        assert_eq!(inner, BindingId(1));
        assert_eq!(bindings.binding(inner).unwrap().scope, scope);
        bindings.declare_ident(&name, false).unwrap();
        assert_eq!(local(&bindings, "value"), BindingId(2));
        assert!(bindings.exit());
        assert_eq!(local(&bindings, "value"), outer);
        assert!(!bindings.exit());
        assert_ne!(bindings.enter().unwrap(), scope);
        bindings.declare_ident(&name, false).unwrap();
        assert_eq!(local(&bindings, "value"), BindingId(3));
    }

    #[test]
    fn collects_destructuring_and_shared_alternative_names() {
        let mut bindings = Bindings::new(Limits::default());
        let pattern: Pat = parse_quote!((r#type, [first, tail @ ..], Record { value: field, .. }));
        bindings.declare_pattern(&pattern, false).unwrap();
        for name in ["r#type", "first", "tail", "field"] {
            let _id = local(&bindings, name);
        }
        let scope = bindings.enter().unwrap();
        let pattern: Pat = parse_quote!(Some((x, y)) | Other(y, x));
        bindings.declare_pattern(&pattern, false).unwrap();
        assert_ne!(local(&bindings, "x"), local(&bindings, "y"));
        assert_eq!(
            bindings.binding(local(&bindings, "x")).unwrap().scope,
            scope
        );
        assert!(bindings.exit());
        assert_eq!(bindings.resolve(&ident("x")), Resolution::Unbound);
    }

    #[test]
    fn conditional_or_opaque_declarations_do_not_reveal_outer_identity() {
        let mut bindings = Bindings::new(Limits::default());
        bindings.declare_ident(&ident("value"), false).unwrap();
        bindings.declare_ident(&ident("other"), false).unwrap();
        let outer = local(&bindings, "value");
        bindings.enter().unwrap();
        bindings.declare_ident(&ident("value"), true).unwrap();
        assert_eq!(bindings.resolve(&ident("value")), Resolution::Unknown);
        let _id = local(&bindings, "other");
        let pattern: Pat = parse_quote!(Some(value) | Other(unrelated));
        bindings.declare_pattern(&pattern, false).unwrap();
        assert_eq!(bindings.resolve(&ident("other")), Resolution::Unknown);
        bindings.declare_ident(&ident("value"), false).unwrap();
        assert_ne!(local(&bindings, "value"), outer);
        assert!(bindings.exit());
        assert_eq!(local(&bindings, "value"), outer);
    }

    #[test]
    fn raw_identifiers_and_source_origin_are_preserved() {
        let mut bindings = Bindings::new(Limits::default());
        let function: syn::ItemFn =
            syn::parse_str("fn f() {\n let café = 1;\n let r#value = café;\n}").unwrap();
        for statement in &function.block.stmts {
            let syn::Stmt::Local(local) = statement else {
                panic!("expected local");
            };
            bindings.declare_pattern(&local.pat, false).unwrap();
        }
        let id = local(&bindings, "café");
        assert_eq!(bindings.binding(id).unwrap().origin.start().line, 2);
        assert_eq!(local(&bindings, "value"), local(&bindings, "r#value"));
    }

    #[test]
    fn declaration_and_scope_limits_are_checked_without_partial_state() {
        let mut bindings = Bindings::new(Limits {
            bindings: 2,
            scopes: 2,
            nesting: 128,
            pattern_nodes: 8,
        });
        bindings.declare_ident(&ident("outer"), false).unwrap();
        let pattern: Pat = parse_quote!((a, b));
        assert_eq!(
            bindings.declare_pattern(&pattern, false),
            Err(Limit::Bindings)
        );
        assert_eq!(bindings.resolve(&ident("a")), Resolution::Unbound);
        assert_eq!(bindings.resolve(&ident("b")), Resolution::Unbound);
        bindings.enter().unwrap();
        assert_eq!(bindings.enter(), Err(Limit::Scopes));
        assert!(bindings.exit());
        assert_eq!(bindings.enter(), Err(Limit::Scopes));

        let mut bindings = Bindings::new(Limits {
            nesting: 1,
            pattern_nodes: 1,
            ..Limits::default()
        });
        assert_eq!(bindings.enter(), Err(Limit::Nesting));
        assert_eq!(
            bindings.declare_pattern(&pattern, false),
            Err(Limit::Nesting)
        );
        let mut bindings = Bindings::new(Limits {
            pattern_nodes: 1,
            ..Limits::default()
        });
        assert_eq!(
            bindings.declare_pattern(&pattern, false),
            Err(Limit::PatternNodes)
        );
        assert_eq!(bindings.resolve(&ident("a")), Resolution::Unbound);
    }
}
