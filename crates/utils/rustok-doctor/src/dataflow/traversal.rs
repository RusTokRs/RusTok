//! Bounded syntactic traversal of one execution root.
//!
//! This resolves local path occurrences, syntactic access modes and direct
//! transfer candidates, not resolved types, ownership or CFG reachability.
//! Nested execution roots are discovered separately and never inherit local IDs.

use std::collections::{BTreeMap, BTreeSet};

use proc_macro2::{Ident, Span};
use syn::{
    Attribute, BinOp, Block, Expr, FnArg, Pat, Signature, Stmt,
    spanned::Spanned,
    visit::{self, Visit},
};

use super::bindings::{BindingId, Bindings, Limit, Limits, Resolution, ScopeId};
use crate::syntax::{
    conditional_attributes as conditional, expression_attributes, is_test_item,
    statement_attributes,
};

const MAX_TRAVERSAL_NODES: usize = 8_192;
const MAX_FILE_WORK: usize = 500_000;

/// A value use may copy or move; without type information neither is proven.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Access {
    Value,
    Write,
    ReadWrite,
    SharedBorrow,
    MutableBorrow,
    IndirectPlace,
}

pub(super) struct Occurrence {
    #[cfg(test)]
    pub(super) origin: Span,
    // Identity only, never dereferenced. Link construction uses the same live AST.
    pub(super) path: *const syn::ExprPath,
    pub(super) resolution: Resolution,
    pub(super) access: Access,
    pub(super) optional: bool,
}

/// Syntactic transfer shape only. A clone candidate is not a proven
/// identity-preserving operation; a borrow may alias its source place.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TransferKind {
    Value,
    SharedBorrow,
    MutableBorrow,
    CloneCandidate,
}

#[cfg(test)]
struct Transfer {
    origin: Span,
    source: BindingId,
    destination: BindingId,
    kind: TransferKind,
}

/// Identity of an AST-owned lexical scope, shared with CFG lowering.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ScopeKey {
    Block(*const Block),
    If(*const syn::ExprIf),
    While(*const syn::ExprWhile),
    For(*const syn::ExprForLoop),
    Arm(*const syn::Arm),
}

pub(super) struct Root {
    pub(super) bindings: Bindings,
    pub(super) uses: Vec<Occurrence>,
    // Exact AST identities of visited expressions inside conditional compilation.
    // Bounded by the same traversal node budget as ordinary occurrences.
    pub(super) optional_expressions: BTreeSet<*const Expr>,
    // Whole discarded expression identity after transparent wrappers, with
    // the original statement expression span for diagnostic projection.
    pub(super) discarded_expressions: BTreeMap<*const Expr, Span>,
    pub(super) pattern_defs: BTreeMap<*const Pat, Vec<BindingId>>,
    // Unconditional direct declaration shadows, including nested scopes.
    // Records lexical predecessor identity, not a value transfer. Consumers
    // distinguish same-scope replacement from a nested shadow.
    pub(super) shadows: BTreeMap<BindingId, BindingId>,
    pub(super) parameter_count: usize,
    pub(super) scopes: BTreeMap<ScopeKey, ScopeId>,
    #[cfg(test)]
    transfers: Vec<Transfer>,
    opaque: Vec<Span>,
    remaining: usize,
    depth: usize,
    nesting: usize,
    external: bool,
    optional: bool,
    optional_binding: bool,
    failure: Option<Limit>,
}

// Strip only transparent, attribute-free wrappers. Limit the helper walk
// independently of the main visitor.
pub(super) fn transparent(mut expression: &Expr, limit: usize) -> Option<&Expr> {
    for _ in 0..limit {
        match expression {
            Expr::Paren(value) if value.attrs.is_empty() => expression = &value.expr,
            Expr::Group(value) if value.attrs.is_empty() => expression = &value.expr,
            _ => return Some(expression),
        }
    }
    None
}

#[cfg(test)]
fn direct_ident(expression: &Expr, limit: usize) -> Option<&Ident> {
    let Expr::Path(path) = transparent(expression, limit)? else {
        return None;
    };
    if path.qself.is_some() || !path.attrs.is_empty() {
        return None;
    }
    path.path.get_ident()
}

// Syn 3 represents a match guard inside the arm pattern. Use the
// same inner pattern reference for binding discovery and CFG construction;
// pointer identity, not the span of the wrapper, links the two.
pub(super) fn match_arm_pattern(arm: &syn::Arm) -> (&Pat, Option<&Expr>) {
    match &arm.pat {
        Pat::Guard(guard) => (guard.pat.as_ref(), Some(guard.guard.as_ref())),
        pattern => (pattern, None),
    }
}

pub(super) fn direct_pattern(mut pattern: &Pat, limit: usize) -> Option<&Ident> {
    for _ in 0..limit {
        match pattern {
            Pat::Type(value) if value.attrs.is_empty() => pattern = &value.pat,
            Pat::Paren(value) if value.attrs.is_empty() => pattern = &value.pat,
            Pat::Ident(value)
                if value.attrs.is_empty() && value.by_ref.is_none() && value.subpat.is_none() =>
            {
                return Some(&value.ident);
            }
            _ => return None,
        }
    }
    None
}

fn compound(op: &BinOp) -> bool {
    matches!(
        op,
        BinOp::AddAssign(_)
            | BinOp::SubAssign(_)
            | BinOp::MulAssign(_)
            | BinOp::DivAssign(_)
            | BinOp::RemAssign(_)
            | BinOp::BitXorAssign(_)
            | BinOp::BitAndAssign(_)
            | BinOp::BitOrAssign(_)
            | BinOp::ShlAssign(_)
            | BinOp::ShrAssign(_)
    )
}

impl Root {
    fn new(limits: Limits, nodes: usize) -> Self {
        Self {
            bindings: Bindings::new(limits),
            uses: Vec::new(),
            optional_expressions: BTreeSet::new(),
            discarded_expressions: BTreeMap::new(),
            pattern_defs: BTreeMap::new(),
            shadows: BTreeMap::new(),
            parameter_count: 0,
            scopes: BTreeMap::new(),
            #[cfg(test)]
            transfers: Vec::new(),
            opaque: Vec::new(),
            remaining: nodes,
            depth: 0,
            nesting: limits.nesting,
            external: false,
            optional: false,
            optional_binding: false,
            failure: None,
        }
    }

    #[cfg(test)]
    fn function(sig: &Signature, block: &Block, limits: Limits) -> Result<Self, Limit> {
        Self::for_body(Body::Function(sig, block), false, limits)
    }

    #[cfg(test)]
    pub(super) fn for_body(body: Body<'_>, external: bool, limits: Limits) -> Result<Self, Limit> {
        let mut root = Self::new(limits, MAX_TRAVERSAL_NODES);
        root.external = external;
        root.visit_body(body);
        match root.failure {
            Some(limit) => Err(limit),
            None => Ok(root),
        }
    }

    fn visit_body(&mut self, body: Body<'_>) {
        match body {
            Body::Function(sig, block) => {
                self.parameters(sig);
                self.parameter_count = self.bindings.len();
                self.visit_block(block);
            }
            Body::Closure(closure) => {
                for parameter in &closure.inputs {
                    if !self.charge() {
                        break;
                    }
                    self.declare(parameter, false, false);
                }
                self.parameter_count = self.bindings.len();
                self.visit_expr(&closure.body);
            }
            Body::Block(block) => self.visit_block(block),
            Body::Expression(expression) => self.visit_expr(expression),
        }
    }

    fn parameters(&mut self, sig: &Signature) {
        for argument in &sig.inputs {
            if !self.charge() {
                break;
            }
            match argument {
                FnArg::Receiver(receiver) => {
                    if is_test_item(&receiver.attrs) {
                        continue;
                    }
                    let name = Ident::new("self", receiver.span());
                    let result = self
                        .bindings
                        .declare_ident(&name, conditional(&receiver.attrs));
                    self.record(result);
                }
                FnArg::Typed(argument) => {
                    if !is_test_item(&argument.attrs) {
                        self.declare(&argument.pat, conditional(&argument.attrs), false);
                    }
                }
            }
        }
    }

    fn with_attrs(&mut self, attrs: &[Attribute], run: impl FnOnce(&mut Self)) {
        if self.failure.is_some() || is_test_item(attrs) {
            return;
        }
        let previous = self.optional;
        let previous_binding = self.optional_binding;
        let optional = conditional(attrs);
        self.optional |= optional;
        self.optional_binding |= optional;
        run(self);
        self.optional = previous;
        self.optional_binding = previous_binding;
    }

    fn record(&mut self, result: Result<(), Limit>) {
        if let Err(limit) = result {
            let _previous = self.failure.get_or_insert(limit);
        }
    }

    fn charge(&mut self) -> bool {
        if self.failure.is_some() {
            return false;
        }
        let Some(remaining) = self.remaining.checked_sub(1) else {
            self.failure = Some(Limit::TraversalNodes);
            return false;
        };
        self.remaining = remaining;
        true
    }

    fn nested(&mut self, run: impl FnOnce(&mut Self)) {
        if !self.charge() {
            return;
        }
        if self.depth >= self.nesting {
            self.failure = Some(Limit::Nesting);
            return;
        }
        self.depth += 1;
        run(self);
        self.depth -= 1;
    }

    fn scoped(&mut self, key: ScopeKey, run: impl FnOnce(&mut Self)) {
        if self.failure.is_some() {
            return;
        }
        let scope = match self.bindings.enter() {
            Ok(scope) => scope,
            Err(limit) => {
                self.failure = Some(limit);
                return;
            }
        };
        let _previous = self.scopes.insert(key, scope);
        // A new lexical scope only exists on the paths that enter it. An
        // enclosing cfg does not by itself make declarations in it optional
        // relative to uses in the same scope.
        let previous_binding = std::mem::take(&mut self.optional_binding);
        run(self);
        self.optional_binding = previous_binding;
        // INVARIANT: this scope was successfully entered above.
        let _exited = self.bindings.exit();
    }

    fn declare(&mut self, pattern: &Pat, optional: bool, refutable: bool) {
        if self.failure.is_some() {
            return;
        }
        let start = self.bindings.len();
        let previous = if !optional && !self.optional_binding && !refutable {
            direct_pattern(pattern, self.nesting).and_then(|name| {
                match self.bindings.resolve(name) {
                    Resolution::Local(binding) => Some(binding),
                    _ => None,
                }
            })
        } else {
            None
        };
        let result = self.bindings.declare_bounded(
            pattern,
            optional || self.optional_binding,
            refutable,
            &mut self.remaining,
        );
        if result.is_ok() {
            let ids: Vec<_> = self.bindings.ids_from(start).collect();
            if let (Some(previous), [current]) = (previous, ids.as_slice()) {
                // Lexical shadows can cross block boundaries. CFG reachability
                // still decides whether the new binding reaches a later sink.
                let _previous = self.shadows.insert(*current, previous);
            }
            let _previous = self.pattern_defs.insert(std::ptr::from_ref(pattern), ids);
        }
        self.record(result);
    }

    fn opaque(&mut self, origin: Span) {
        if self.failure.is_none() {
            self.opaque.push(origin);
        }
    }

    fn path_access(&mut self, path: &syn::ExprPath, access: Access) {
        let resolution = if path.qself.is_none() && !conditional(&path.attrs) {
            path.path
                .get_ident()
                .map_or(Resolution::Unknown, |name| self.bindings.resolve(name))
        } else {
            Resolution::Unknown
        };
        let resolution = if self.external && resolution == Resolution::Unbound {
            // Could be a capture, item, or unresolved name. Never reuse a
            // parent root's BindingId or assert a capture without resolution.
            Resolution::Unknown
        } else {
            resolution
        };
        self.uses.push(Occurrence {
            #[cfg(test)]
            origin: path.span(),
            path: std::ptr::from_ref(path),
            resolution,
            access,
            optional: self.optional || conditional(&path.attrs),
        });
    }

    // Projections are not whole-binding replacements. The index is a value
    // use; a dereference or arbitrary place remains an opaque effect.
    fn place(&mut self, expression: &Expr, access: Access) {
        self.with_attrs(expression_attributes(expression), |this| {
            this.nested(|this| match expression {
                Expr::Path(path) => this.path_access(path, access),
                Expr::Paren(value) if value.attrs.is_empty() => this.place(&value.expr, access),
                Expr::Group(value) if value.attrs.is_empty() => this.place(&value.expr, access),
                Expr::Field(value) => {
                    this.opaque(expression.span());
                    this.place(&value.base, Access::IndirectPlace);
                }
                Expr::Index(value) => {
                    this.opaque(expression.span());
                    this.place(&value.expr, Access::IndirectPlace);
                    this.visit_expr(&value.index);
                }
                _ => {
                    this.opaque(expression.span());
                    this.visit_expr(expression);
                }
            })
        });
    }

    #[cfg(test)]
    fn transfer_source(&self, expression: &Expr) -> Option<(BindingId, TransferKind)> {
        if self.optional {
            return None;
        }
        let expression = transparent(expression, self.nesting)?;
        let (operand, kind) = match expression {
            Expr::Reference(value) if value.attrs.is_empty() => (
                value.expr.as_ref(),
                if value.mutability.is_some() {
                    TransferKind::MutableBorrow
                } else {
                    TransferKind::SharedBorrow
                },
            ),
            Expr::MethodCall(value)
                if value.attrs.is_empty()
                    && value.method == "clone"
                    && value.args.is_empty()
                    && value.turbofish.is_none() =>
            {
                (value.receiver.as_ref(), TransferKind::CloneCandidate)
            }
            _ => (expression, TransferKind::Value),
        };
        let Resolution::Local(id) = self.bindings.resolve(direct_ident(operand, self.nesting)?)
        else {
            return None;
        };
        Some((id, kind))
    }

    #[cfg(test)]
    fn transfer(
        &mut self,
        origin: Span,
        source: Option<(BindingId, TransferKind)>,
        destination: Option<&Ident>,
    ) {
        if self.failure.is_some() {
            return;
        }
        if let (Some((source, kind)), Some(destination)) = (source, destination)
            && let Resolution::Local(destination) = self.bindings.resolve(destination)
        {
            self.transfers.push(Transfer {
                origin,
                source,
                destination,
                kind,
            });
        }
    }

    // Let chains expose bindings only on the successful continuation of
    // each && operand. No declaration escapes a then/while scope.
    fn condition(&mut self, expression: &Expr) {
        self.with_attrs(expression_attributes(expression), |this| {
            this.nested(|this| match expression {
                Expr::Let(value) => {
                    this.visit_expr(&value.expr);
                    this.declare(&value.pat, conditional(&value.attrs), true);
                }
                Expr::Binary(value) if matches!(&value.op, BinOp::And(_)) => {
                    this.condition(&value.left);
                    this.condition(&value.right);
                }
                Expr::Paren(value) => this.condition(&value.expr),
                Expr::Group(value) => this.condition(&value.expr),
                _ => this.visit_expr(expression),
            })
        });
    }
}

impl<'ast> Visit<'ast> for Root {
    fn visit_block(&mut self, block: &'ast Block) {
        self.nested(|this| {
            this.scoped(ScopeKey::Block(std::ptr::from_ref(block)), |this| {
                for statement in &block.stmts {
                    if this.failure.is_some() {
                        break;
                    }
                    this.visit_stmt(statement);
                }
            })
        });
    }

    fn visit_stmt(&mut self, statement: &'ast Stmt) {
        if !self.charge() {
            return;
        }
        self.with_attrs(statement_attributes(statement), |this| match statement {
            Stmt::Local(local) => {
                #[cfg(test)]
                let mut source = None;
                if let Some(init) = &local.init {
                    this.visit_expr(&init.expr);
                    if let Some((_, diverge)) = &init.diverge {
                        this.visit_expr(diverge);
                    } else {
                        #[cfg(test)]
                        if !conditional(&local.attrs) {
                            // Resolve the old name before introducing the shadow.
                            source = this.transfer_source(&init.expr);
                        }
                    }
                }
                // The diverging else block cannot see the new pattern.
                this.declare(
                    &local.pat,
                    conditional(&local.attrs),
                    local
                        .init
                        .as_ref()
                        .is_some_and(|init| init.diverge.is_some()),
                );
                #[cfg(test)]
                this.transfer(
                    local.span(),
                    source,
                    direct_pattern(&local.pat, this.nesting),
                );
            }
            Stmt::Expr(expression, semi) => {
                if semi.is_some()
                    && let Some(value) = transparent(expression, this.nesting)
                {
                    this.discarded_expressions
                        .insert(std::ptr::from_ref(value), expression.span());
                }
                this.visit_expr(expression);
            }
            Stmt::Item(item) => this.visit_item(item),
            Stmt::Macro(item) => {
                this.opaque(item.span());
                // A statement macro can introduce new local declarations.
                this.bindings.opaque_declaration();
            }
        });
    }

    fn visit_expr(&mut self, expression: &'ast Expr) {
        self.with_attrs(expression_attributes(expression), |this| {
            this.nested(|this| {
                if this.optional {
                    this.optional_expressions
                        .insert(std::ptr::from_ref(expression));
                }
                match expression {
                    Expr::Path(path) => this.visit_expr_path(path),
                    Expr::If(value) => {
                        this.scoped(ScopeKey::If(std::ptr::from_ref(value)), |this| {
                            this.condition(&value.cond);
                            this.visit_block(&value.then_branch);
                        });
                        if let Some((_, alternative)) = &value.else_branch {
                            this.visit_expr(alternative);
                        }
                    }
                    Expr::While(value) => {
                        this.scoped(ScopeKey::While(std::ptr::from_ref(value)), |this| {
                            this.condition(&value.cond);
                            this.visit_block(&value.body);
                        })
                    }
                    Expr::ForLoop(value) => {
                        this.visit_expr(&value.expr);
                        this.scoped(ScopeKey::For(std::ptr::from_ref(value)), |this| {
                            this.declare(&value.pat, false, false);
                            this.visit_block(&value.body);
                        });
                    }
                    Expr::Match(value) => {
                        this.visit_expr(&value.expr);
                        for arm in &value.arms {
                            if !this.charge() {
                                break;
                            }
                            this.with_attrs(&arm.attrs, |this| {
                                this.scoped(ScopeKey::Arm(std::ptr::from_ref(arm)), |this| {
                                    let (pattern, guard) = match_arm_pattern(arm);
                                    this.declare(pattern, false, true);
                                    if let Some(guard) = guard {
                                        this.condition(guard);
                                    }
                                    this.visit_expr(&arm.body);
                                })
                            });
                        }
                    }
                    // Simple assignment evaluates RHS before the destination place.
                    Expr::Assign(value) => {
                        this.visit_expr(&value.right);
                        #[cfg(test)]
                        let source = if value.attrs.is_empty() {
                            this.transfer_source(&value.right)
                        } else {
                            None
                        };
                        this.place(&value.left, Access::Write);
                        #[cfg(test)]
                        {
                            let destination = direct_ident(&value.left, this.nesting);
                            this.transfer(value.span(), source, destination);
                        }
                    }
                    Expr::Binary(value) if compound(&value.op) => {
                        // Primitive and overloaded compound assignments can differ
                        // in evaluation order. Record syntactic accesses, but mark
                        // the whole effect opaque rather than prove either order.
                        this.opaque(expression.span());
                        this.place(&value.left, Access::ReadWrite);
                        this.visit_expr(&value.right);
                    }
                    Expr::Reference(value) => {
                        let access = if value.mutability.is_some() {
                            Access::MutableBorrow
                        } else {
                            Access::SharedBorrow
                        };
                        this.place(&value.expr, access);
                    }
                    Expr::Call(_) | Expr::MethodCall(_) => visit::visit_expr(this, expression),
                    Expr::Closure(_) | Expr::Async(_) | Expr::Const(_) => {
                        this.opaque(expression.span())
                    }
                    Expr::Macro(_) | Expr::Let(_) => this.opaque(expression.span()),
                    // Reuse Syn child traversal only for supported expression shapes.
                    // Types, item paths and patterns are deliberately not traversed.
                    Expr::Array(_)
                    | Expr::Await(_)
                    | Expr::Binary(_)
                    | Expr::Block(_)
                    | Expr::Break(_)
                    | Expr::Cast(_)
                    | Expr::Continue(_)
                    | Expr::Field(_)
                    | Expr::Group(_)
                    | Expr::Index(_)
                    | Expr::Lit(_)
                    | Expr::Loop(_)
                    | Expr::Paren(_)
                    | Expr::Range(_)
                    | Expr::Repeat(_)
                    | Expr::Return(_)
                    | Expr::Struct(_)
                    | Expr::Try(_)
                    | Expr::Tuple(_)
                    | Expr::Unary(_)
                    | Expr::Unsafe(_) => visit::visit_expr(this, expression),
                    // Future Syn variants and unsupported constructs
                    // are opaque instead of being traversed under the wrong root.
                    _ => this.opaque(expression.span()),
                }
            })
        });
    }

    fn visit_expr_path(&mut self, path: &'ast syn::ExprPath) {
        self.path_access(path, Access::Value);
    }

    fn visit_item(&mut self, item: &'ast syn::Item) {
        if !is_test_item(item_attrs(item)) {
            self.opaque(item.span());
        }
    }

    fn visit_field_value(&mut self, field: &'ast syn::FieldValue) {
        self.with_attrs(&field.attrs, |this| this.visit_expr(&field.expr));
    }

    fn visit_pat(&mut self, _: &'ast Pat) {}
    fn visit_type(&mut self, _: &'ast syn::Type) {}
    fn visit_path(&mut self, _: &'ast syn::Path) {}
    fn visit_attribute(&mut self, _: &'ast Attribute) {}
}

/// A root index is stable within this file, not across source revisions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RootKind {
    Function,
    Method,
    Closure,
    Async,
    Const,
    Static,
    InlineConst,
}

#[derive(Clone, Copy)]
pub(super) enum Body<'ast> {
    Function(&'ast Signature, &'ast Block),
    Closure(&'ast syn::ExprClosure),
    Block(&'ast Block),
    Expression(&'ast Expr),
}

fn item_attrs(item: &syn::Item) -> &[Attribute] {
    match item {
        syn::Item::Fn(value) => &value.attrs,
        syn::Item::Const(value) => &value.attrs,
        syn::Item::Static(value) => &value.attrs,
        syn::Item::Mod(value) => &value.attrs,
        syn::Item::Impl(value) => &value.attrs,
        syn::Item::Trait(value) => &value.attrs,
        _ => &[],
    }
}

struct Spec<'ast> {
    kind: RootKind,
    #[cfg(test)]
    origin: Span,
    #[cfg(test)]
    parent: Option<usize>,
    optional: bool,
    body: Body<'ast>,
}

struct Discovery<'ast> {
    roots: Vec<Spec<'ast>>,
    selected_top_level: Option<BTreeSet<*const Block>>,
    #[cfg(test)]
    parent: Option<usize>,
    remaining: usize,
    depth: usize,
    nesting: usize,
    optional: bool,
    failure: Option<Limit>,
}

impl<'ast> Discovery<'ast> {
    fn with_attrs(&mut self, attrs: &[Attribute], run: impl FnOnce(&mut Self)) {
        if self.failure.is_some() || is_test_item(attrs) {
            return;
        }
        let previous = self.optional;
        self.optional |= conditional(attrs);
        run(self);
        self.optional = previous;
    }

    fn nested(&mut self, run: impl FnOnce(&mut Self)) {
        if self.failure.is_some() {
            return;
        }
        let Some(remaining) = self.remaining.checked_sub(1) else {
            self.failure = Some(Limit::FileWork);
            return;
        };
        self.remaining = remaining;
        if self.depth >= self.nesting {
            self.failure = Some(Limit::Nesting);
            return;
        }
        self.depth += 1;
        run(self);
        self.depth -= 1;
    }

    fn root(&mut self, kind: RootKind, _origin: Span, body: Body<'ast>) {
        self.nested(|this| {
            if let Some(selected) = &this.selected_top_level
                && !matches!(body, Body::Function(_, block)
                    if selected.contains(&std::ptr::from_ref(block)))
            {
                return;
            }
            #[cfg(test)]
            let previous = this.parent;
            #[cfg(test)]
            let index = this.roots.len();
            this.roots.push(Spec {
                kind,
                #[cfg(test)]
                origin: _origin,
                #[cfg(test)]
                parent: previous,
                optional: this.optional,
                body,
            });
            // The selected query only admits file-level function/method
            // identities. Binding analysis of each selected root still
            // visits its body with ordinary local limits and opaque effects.
            if this.selected_top_level.is_some() {
                return;
            }
            #[cfg(test)]
            {
                this.parent = Some(index);
            }
            match body {
                Body::Function(_, block) | Body::Block(block) => this.visit_block(block),
                Body::Closure(closure) => this.visit_expr(&closure.body),
                Body::Expression(expression) => this.visit_expr(expression),
            }
            #[cfg(test)]
            {
                this.parent = previous;
            }
        });
    }
}

impl<'ast> Visit<'ast> for Discovery<'ast> {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        self.with_attrs(item_attrs(item), |this| {
            this.nested(|this| match item {
                syn::Item::Fn(value) => this.root(
                    RootKind::Function,
                    value.span(),
                    Body::Function(&value.sig, &value.block),
                ),
                syn::Item::Const(value) => {
                    this.root(RootKind::Const, value.span(), Body::Expression(&value.expr))
                }
                syn::Item::Static(value) => this.root(
                    RootKind::Static,
                    value.span(),
                    Body::Expression(&value.expr),
                ),
                syn::Item::Mod(value) => {
                    if this.selected_top_level.is_some()
                        || matches!(value.ident.to_string().as_str(), "test" | "tests")
                    {
                        return;
                    }
                    if let Some((_, items)) = &value.content {
                        for item in items {
                            if this.failure.is_some() {
                                break;
                            }
                            this.visit_item(item);
                        }
                    }
                }
                syn::Item::Impl(value) => {
                    for item in &value.items {
                        if this.failure.is_some() {
                            break;
                        }
                        this.nested(|this| match item {
                            syn::ImplItem::Fn(value) => this.with_attrs(&value.attrs, |this| {
                                this.root(
                                    RootKind::Method,
                                    value.span(),
                                    Body::Function(&value.sig, &value.block),
                                )
                            }),
                            syn::ImplItem::Const(value) => this.with_attrs(&value.attrs, |this| {
                                this.root(
                                    RootKind::Const,
                                    value.span(),
                                    Body::Expression(&value.expr),
                                )
                            }),
                            _ => {}
                        });
                    }
                }
                syn::Item::Trait(value) => {
                    for item in &value.items {
                        if this.failure.is_some() {
                            break;
                        }
                        this.nested(|this| match item {
                            syn::TraitItem::Fn(value) => this.with_attrs(&value.attrs, |this| {
                                if let Some(block) = &value.default {
                                    this.root(
                                        RootKind::Method,
                                        value.span(),
                                        Body::Function(&value.sig, block),
                                    );
                                }
                            }),
                            syn::TraitItem::Const(value) => this.with_attrs(&value.attrs, |this| {
                                if let Some((_, expression)) = &value.default {
                                    this.root(
                                        RootKind::Const,
                                        value.span(),
                                        Body::Expression(expression),
                                    );
                                }
                            }),
                            _ => {}
                        });
                    }
                }
                _ => {}
            })
        });
    }

    fn visit_block(&mut self, block: &'ast Block) {
        self.nested(|this| {
            for statement in &block.stmts {
                if this.failure.is_some() {
                    break;
                }
                this.nested(|this| {
                    this.with_attrs(statement_attributes(statement), |this| {
                        visit::visit_stmt(this, statement)
                    })
                });
            }
        });
    }

    fn visit_expr(&mut self, expression: &'ast Expr) {
        self.with_attrs(expression_attributes(expression), |this| {
            this.nested(|this| match expression {
                Expr::Closure(value) => {
                    this.root(RootKind::Closure, value.span(), Body::Closure(value))
                }
                Expr::Async(value) => {
                    this.root(RootKind::Async, value.span(), Body::Block(&value.block))
                }
                Expr::Const(value) => this.root(
                    RootKind::InlineConst,
                    value.span(),
                    Body::Block(&value.block),
                ),
                _ => visit::visit_expr(this, expression),
            })
        });
    }

    fn visit_arm(&mut self, arm: &'ast syn::Arm) {
        self.with_attrs(&arm.attrs, |this| visit::visit_arm(this, arm));
    }

    fn visit_field_value(&mut self, field: &'ast syn::FieldValue) {
        self.with_attrs(&field.attrs, |this| this.visit_expr(&field.expr));
    }

    // Macro tokens, type-level expressions and patterns are outside the
    // supported execution-root model.
    fn visit_pat(&mut self, _: &'ast Pat) {}
    fn visit_type(&mut self, _: &'ast syn::Type) {}
    fn visit_path(&mut self, _: &'ast syn::Path) {}
    fn visit_attribute(&mut self, _: &'ast Attribute) {}
    fn visit_macro(&mut self, _: &'ast syn::Macro) {}
}

pub(super) struct AnalyzedRoot<'ast> {
    #[cfg(test)]
    pub(super) kind: RootKind,
    #[cfg(test)]
    pub(super) origin: Span,
    #[cfg(test)]
    pub(super) parent: Option<usize>,
    pub(super) optional: bool,
    pub(super) body: Body<'ast>,
    pub(super) result: Result<Root, Limit>,
}

pub(super) struct FileAnalysis<'ast> {
    pub(super) roots: Vec<AnalyzedRoot<'ast>>,
    /// Discovery or aggregate exhaustion can leave further roots unexamined.
    pub(super) incomplete: Option<Limit>,
}

impl<'ast> FileAnalysis<'ast> {
    pub(super) fn analyze(file: &'ast syn::File, limits: Limits) -> Self {
        Self::bounded(file, limits, MAX_FILE_WORK)
    }

    fn bounded(file: &'ast syn::File, limits: Limits, work: usize) -> Self {
        Self::bounded_selected(file, limits, work, None)
    }

    // Selected consumers admit exact file-level functions or methods of
    // file-level impl/trait items. Skip unrelated bodies and inline modules,
    // but preserve their enclosing cfg/test context for the selected roots.
    pub(super) fn selected_top_level_functions(
        file: &'ast syn::File,
        limits: Limits,
        blocks: &[&syn::Block],
    ) -> Self {
        Self::bounded_selected(file, limits, MAX_FILE_WORK, Some(blocks))
    }

    fn bounded_selected(
        file: &'ast syn::File,
        limits: Limits,
        work: usize,
        selected_top_level: Option<&[&syn::Block]>,
    ) -> Self {
        let mut discovery = Discovery {
            roots: Vec::new(),
            selected_top_level: selected_top_level.map(|blocks| {
                blocks
                    .iter()
                    .map(|block| std::ptr::from_ref(*block))
                    .collect()
            }),
            #[cfg(test)]
            parent: None,
            remaining: work,
            depth: 0,
            nesting: limits.nesting,
            optional: false,
            failure: None,
        };
        discovery.with_attrs(&file.attrs, |this| {
            for item in &file.items {
                if this.failure.is_some() {
                    break;
                }
                this.visit_item(item);
            }
        });
        let mut remaining = discovery.remaining;
        let mut result = Self {
            roots: Vec::new(),
            incomplete: discovery.failure,
        };
        for spec in discovery.roots {
            if remaining == 0 {
                result.incomplete = Some(Limit::FileWork);
                break;
            }
            let allowance = remaining.min(MAX_TRAVERSAL_NODES);
            let mut root = Root::new(limits, allowance);
            root.external = matches!(spec.kind, RootKind::Closure | RootKind::Async);
            root.visit_body(spec.body);
            remaining -= allowance - root.remaining;
            let analysis = match root.failure {
                Some(Limit::TraversalNodes) if allowance < MAX_TRAVERSAL_NODES => {
                    result.incomplete = Some(Limit::FileWork);
                    Err(Limit::FileWork)
                }
                Some(limit) => Err(limit),
                None => Ok(root),
            };
            result.roots.push(AnalyzedRoot {
                #[cfg(test)]
                kind: spec.kind,
                #[cfg(test)]
                origin: spec.origin,
                #[cfg(test)]
                parent: spec.parent,
                optional: spec.optional,
                body: spec.body,
                result: analysis,
            });
            if result.incomplete == Some(Limit::FileWork) {
                break;
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(source: &str) -> Root {
        let item: syn::ItemFn = syn::parse_str(source).expect("function fixture");
        Root::function(&item.sig, &item.block, Limits::default()).expect("bounded fixture")
    }

    fn declaration_lines(root: &Root, line: usize) -> Vec<Option<usize>> {
        root.uses
            .iter()
            .filter(|usage| usage.origin.start().line == line)
            .map(|usage| match usage.resolution {
                Resolution::Local(id) => root
                    .bindings
                    .binding(id)
                    .map(|binding| binding.origin.start().line),
                Resolution::Unknown | Resolution::Unbound => None,
            })
            .collect()
    }

    #[test]
    fn initializer_and_let_else_resolve_before_shadowing() {
        let root = resolve(
            r#"fn run(value: Option<u8>) {
    let value = value;
    {
        let Some(mut value) = value else { observe(value); return; };
        observe(value);
    }
    observe(value);
}"#,
        );
        assert_eq!(declaration_lines(&root, 2), [Some(1)]);
        assert_eq!(declaration_lines(&root, 4), [Some(2), None, Some(2)]);
        assert_eq!(declaration_lines(&root, 5), [None, Some(4)]);
        assert_eq!(declaration_lines(&root, 7), [None, Some(2)]);
    }

    #[test]
    fn branch_bindings_and_loop_patterns_have_local_visibility() {
        let root = resolve(
            r#"fn run(value: Option<u8>, items: Vec<u8>) {
    if let Some(mut value) = value && check(value) {
        observe(value);
    } else {
        observe(value);
    }
    match value {
        Some(mut value) if check(value) => observe(value),
        _ => observe(value),
    }
    for value in items {
        observe(value);
    }
    while let Some(mut value) = value {
        observe(value);
    }
    observe(value);
}"#,
        );
        assert_eq!(declaration_lines(&root, 2), [Some(1), None, Some(2)]);
        assert_eq!(declaration_lines(&root, 3), [None, Some(2)]);
        assert_eq!(declaration_lines(&root, 5), [None, Some(1)]);
        assert_eq!(declaration_lines(&root, 8), [None, Some(8), None, Some(8)]);
        assert_eq!(declaration_lines(&root, 9), [None, Some(1)]);
        assert_eq!(declaration_lines(&root, 11), [Some(1)]);
        assert_eq!(declaration_lines(&root, 12), [None, Some(11)]);
        assert_eq!(declaration_lines(&root, 14), [Some(1)]);
        assert_eq!(declaration_lines(&root, 15), [None, Some(14)]);
        assert_eq!(declaration_lines(&root, 17), [None, Some(1)]);
    }

    #[test]
    fn unknown_shadows_and_deferred_roots_do_not_claim_outer_identity() {
        let root = resolve(
            r#"fn run(value: Option<u8>) {
    #[cfg(feature = "other")]
    let value = other();
    observe(value);
    let value = 1;
    if let Some(value) = other() { observe(value); }
    let later = || observe(value);
    let future = async { observe(value); };
    fn nested() { observe(value); }
    observe(value);
    introduce_names!();
    observe(value);
}"#,
        );
        let at = |line| {
            root.uses
                .iter()
                .filter(|usage| usage.origin.start().line == line)
                .map(|usage| usage.resolution)
                .collect::<Vec<_>>()
        };
        assert_eq!(at(4), [Resolution::Unbound, Resolution::Unknown]);
        assert_eq!(
            at(6),
            [
                Resolution::Unbound,
                Resolution::Unbound,
                Resolution::Unknown
            ]
        );
        assert!(at(7).is_empty() && at(8).is_empty() && at(9).is_empty());
        assert_eq!(
            root.opaque
                .iter()
                .map(|span| span.start().line)
                .collect::<Vec<_>>(),
            [7, 8, 9, 11]
        );
        assert_eq!(declaration_lines(&root, 10), [None, Some(5)]);
        assert_eq!(at(12), [Resolution::Unknown, Resolution::Unknown]);
    }

    #[test]
    fn expression_macro_preserves_existing_local_resolution() {
        let root = resolve(
            r#"fn run(value: Option<u8>) {
    let _ = opaque!();
    observe(value);
}"#,
        );
        assert_eq!(declaration_lines(&root, 3), [None, Some(1)]);
    }

    #[test]
    fn receiver_and_qualified_paths_are_distinguished() {
        let item: syn::ImplItemFn = syn::parse_str("fn run(&self, value: u8) {\n observe(self);\n observe(value);\n observe(crate::value);\n}").unwrap();
        let root = Root::function(&item.sig, &item.block, Limits::default())
            .unwrap_or_else(|limit| panic!("{limit:?}"));
        assert_eq!(declaration_lines(&root, 2), [None, Some(1)]);
        assert_eq!(declaration_lines(&root, 3), [None, Some(1)]);
        assert_eq!(declaration_lines(&root, 4), [None, None]);
        let receiver = root
            .uses
            .iter()
            .find(|usage| {
                usage.origin.start().line == 2 && matches!(usage.resolution, Resolution::Local(_))
            })
            .unwrap();
        let Resolution::Local(id) = receiver.resolution else {
            panic!("expected receiver");
        };
        let binding = root.bindings.binding(id).unwrap();
        assert_eq!(binding.origin.start().line, 1);
    }

    fn accesses(root: &Root, line: usize) -> Vec<Access> {
        root.uses
            .iter()
            .filter(|usage| usage.origin.start().line == line)
            .map(|usage| usage.access)
            .collect()
    }

    #[test]
    fn distinguishes_direct_writes_borrows_and_indirect_places() {
        let root = resolve(
            r#"fn run(mut value: u8, source: u8, mut items: Vec<u8>, index: usize, mut pointer: &mut u8) {
    value = source;
    value += source;
    let shared = &value;
    let unique = &mut value;
    items[index] = source;
    *pointer = source;
    observe(value);
}"#,
        );
        assert_eq!(accesses(&root, 2), [Access::Value, Access::Write]);
        assert_eq!(accesses(&root, 3), [Access::ReadWrite, Access::Value]);
        assert_eq!(accesses(&root, 4), [Access::SharedBorrow]);
        assert_eq!(accesses(&root, 5), [Access::MutableBorrow]);
        assert_eq!(
            accesses(&root, 6),
            [Access::Value, Access::IndirectPlace, Access::Value]
        );
        assert_eq!(accesses(&root, 7), [Access::Value, Access::Value]);
        assert_eq!(accesses(&root, 8), [Access::Value, Access::Value]);
        assert_eq!(
            root.opaque
                .iter()
                .map(|span| span.start().line)
                .collect::<Vec<_>>(),
            [3, 6, 7]
        );
        assert_eq!(
            root.transfers
                .iter()
                .map(|transfer| transfer.kind)
                .collect::<Vec<_>>(),
            [
                TransferKind::Value,
                TransferKind::SharedBorrow,
                TransferKind::MutableBorrow
            ]
        );
    }

    #[test]
    fn transfers_preserve_shadow_identity_and_do_not_prove_clone_semantics() {
        let root = resolve(
            r#"fn run(mut value: String) {
    let value = value;
    let copy = value.clone();
    let borrowed = &value;
    let mut target = copy;
    target = value;
    target = compute(value);
    let (a, b) = target;
    let other = crate::VALUE;
}"#,
        );
        let transfers: Vec<_> = root
            .transfers
            .iter()
            .map(|transfer| {
                (
                    transfer.origin.start().line,
                    root.bindings
                        .binding(transfer.source)
                        .unwrap()
                        .origin
                        .start()
                        .line,
                    root.bindings
                        .binding(transfer.destination)
                        .unwrap()
                        .origin
                        .start()
                        .line,
                    transfer.kind,
                )
            })
            .collect();
        assert_eq!(
            transfers,
            [
                (2, 1, 2, TransferKind::Value),
                (3, 2, 3, TransferKind::CloneCandidate),
                (4, 2, 4, TransferKind::SharedBorrow),
                (5, 3, 5, TransferKind::Value),
                (6, 2, 5, TransferKind::Value),
            ]
        );
        assert_ne!(root.transfers[0].source, root.transfers[0].destination);
    }

    #[test]
    fn same_line_order_and_unknown_destinations_do_not_invent_transfers() {
        let root = resolve(
            r#"fn run(mut value: u8, other: u8) {
    value = other; let value = value; observe(value);
    #[cfg(feature = "other")] let value = other;
    let target = value;
    let copy = other.clone_with(1);
}"#,
        );
        assert_eq!(
            accesses(&root, 2),
            [
                Access::Value,
                Access::Write,
                Access::Value,
                Access::Value,
                Access::Value
            ]
        );
        assert_eq!(root.transfers.len(), 2);
        assert_eq!(root.transfers[0].destination, root.transfers[1].source);
        assert_ne!(root.transfers[1].source, root.transfers[1].destination);
        assert_eq!(
            root.uses
                .iter()
                .find(|usage| usage.origin.start().line == 4)
                .unwrap()
                .resolution,
            Resolution::Unknown
        );
    }

    #[test]
    fn file_roots_isolate_captures_and_nested_declarations() {
        let file = syn::parse_file(
            r#"fn outer(value: u8) {
    let closure = |local: u8| { observe(value); observe(local); };
    let future = async { observe(value); let local = 1; observe(local); };
    fn nested(value: u8) { observe(value); }
    const C: u8 = { let value = 1; value };
    static S: u8 = 1;
    let inline = const { let value = 2; value };
    observe(value);
}
struct Object;
impl Object {
    fn method(&self) { observe(self); }
    const C: u8 = 1;
}
trait Contract {
    fn default(&self) { observe(self); }
    const C: u8 = 1;
}"#,
        )
        .unwrap();
        let file = FileAnalysis::analyze(&file, Limits::default());
        assert_eq!(file.incomplete, None);
        let kinds: Vec<_> = file.roots.iter().map(|root| root.kind).collect();
        assert_eq!(
            kinds,
            [
                RootKind::Function,
                RootKind::Closure,
                RootKind::Async,
                RootKind::Function,
                RootKind::Const,
                RootKind::Static,
                RootKind::InlineConst,
                RootKind::Method,
                RootKind::Const,
                RootKind::Method,
                RootKind::Const
            ]
        );
        assert_eq!(file.roots[0].parent, None);
        assert!(file.roots[1..7].iter().all(|root| root.parent == Some(0)));
        assert!(file.roots[7..].iter().all(|root| root.parent.is_none()));
        let outer = file.roots[0].result.as_ref().unwrap();
        assert_eq!(declaration_lines(outer, 8), [None, Some(1)]);
        let closure = file.roots[1].result.as_ref().unwrap();
        assert_eq!(closure.uses[1].resolution, Resolution::Unknown);
        assert_eq!(declaration_lines(closure, 2), [None, None, None, Some(2)]);
        let nested = file.roots[3].result.as_ref().unwrap();
        assert_eq!(declaration_lines(nested, 4), [None, Some(4)]);
        assert_eq!(file.roots[6].origin.start().line, 7);
    }

    #[test]
    fn nested_deferred_roots_are_discovered_once_in_preorder() {
        let file = syn::parse_file("fn run() { let f = || async { let g = || 1; }; }").unwrap();
        let analysis = FileAnalysis::analyze(&file, Limits::default());
        assert_eq!(analysis.incomplete, None);
        assert_eq!(
            analysis
                .roots
                .iter()
                .map(|root| (root.kind, root.parent))
                .collect::<Vec<_>>(),
            [
                (RootKind::Function, None),
                (RootKind::Closure, Some(0)),
                (RootKind::Async, Some(1)),
                (RootKind::Closure, Some(2))
            ]
        );
    }

    #[test]
    fn selected_function_analysis_preserves_cfg_context_and_identity() {
        let file = syn::parse_file(
            r#"fn ignored() { let x = a(); let deferred = || x; }
#[cfg(feature = "extra")]
impl Owner { fn selected(&self) { let bytes = a(); sink(bytes); } }
#[cfg(test)]
fn excluded() {}"#,
        )
        .unwrap();
        let syn::Item::Impl(owner) = &file.items[1] else {
            panic!("impl");
        };
        let syn::ImplItem::Fn(method) = &owner.items[0] else {
            panic!("method");
        };
        let syn::Item::Fn(test) = &file.items[2] else {
            panic!("test");
        };
        let clone = method.block.clone();
        let analysis = FileAnalysis::selected_top_level_functions(
            &file,
            Limits::default(),
            &[&method.block, &test.block, &clone],
        );
        assert_eq!(analysis.incomplete, None);
        assert_eq!(analysis.roots.len(), 1);
        let selected = &analysis.roots[0];
        assert!(selected.optional);
        assert!(
            matches!(selected.body, Body::Function(_, body) if std::ptr::eq(body, &method.block))
        );
        assert!(selected.result.is_ok());
    }

    #[test]
    fn selected_top_level_analysis_does_not_spend_depth_on_unrelated_roots() {
        let file = syn::parse_file(
            "fn ignored() { let nested = { { { { { { { { 0 } } } } } } } }; } fn selected() {}",
        )
        .unwrap();
        let mut limits = Limits::default();
        limits.nesting = 8;
        assert_eq!(
            FileAnalysis::analyze(&file, limits).incomplete,
            Some(Limit::Nesting)
        );
        let syn::Item::Fn(selected) = &file.items[1] else {
            panic!("selected function");
        };
        let analysis =
            FileAnalysis::selected_top_level_functions(&file, limits, &[&selected.block]);
        assert_eq!(analysis.incomplete, None);
        assert_eq!(analysis.roots.len(), 1);
        assert!(analysis.roots[0].result.is_ok());
        assert!(matches!(analysis.roots[0].body, Body::Function(_, block)
            if std::ptr::eq(block, selected.block.as_ref())));
        let syn::Item::Fn(deep) = &file.items[0] else {
            panic!("deep function");
        };
        // If the deep root itself is selected, its ordinary local limit
        // still applies and does not poison independent later roots.
        let both = FileAnalysis::selected_top_level_functions(
            &file,
            limits,
            &[&deep.block, &selected.block],
        );
        assert_eq!(both.roots.len(), 2);
        assert!(matches!(&both.roots[0].result, Err(Limit::Nesting)));
        assert!(both.roots[1].result.is_ok());
    }

    #[test]
    fn aggregate_budget_preserves_completed_roots_and_marks_incomplete_work() {
        let file =
            syn::parse_file("fn first() {} fn second() { let (a, b, c) = (1, 2, 3); }").unwrap();
        let mut discovery = Discovery {
            roots: Vec::new(),
            selected_top_level: None,
            parent: None,
            remaining: 1000,
            depth: 0,
            nesting: Limits::default().nesting,
            optional: false,
            failure: None,
        };
        for item in &file.items {
            discovery.visit_item(item);
        }
        assert_eq!(discovery.failure, None);
        let work = 1000 - discovery.remaining + 3;
        let analysis = FileAnalysis::bounded(&file, Limits::default(), work);
        assert_eq!(analysis.incomplete, Some(Limit::FileWork));
        assert_eq!(analysis.roots.len(), 2);
        assert!(analysis.roots[0].result.is_ok());
        assert!(matches!(&analysis.roots[1].result, Err(Limit::FileWork)));
    }

    #[test]
    fn pattern_work_consumes_the_same_root_budget() {
        let item: syn::ItemFn = syn::parse_str("fn run((a, b): (u8, u8)) {}").unwrap();
        let mut root = Root::new(Limits::default(), 3);
        root.parameters(&item.sig);
        assert_eq!(root.failure, Some(Limit::TraversalNodes));
        assert_eq!(root.remaining, 0);
    }

    #[test]
    fn cfg_test_roots_and_statements_are_excluded_without_hiding_outer_names() {
        let file = syn::parse_file(
            r#"fn run(value: u8) {
    #[cfg(test)] let value = 1;
    observe(value);
    #[cfg(all(test, feature = "extra"))] { observe(value); let f = || 0; }
    #[cfg(any(test, feature = "extra"))] { observe(value); let f = || 1; }
    observe(value);
    #[cfg(feature = "extra")] let value = 2;
    observe(value);
}
#[cfg(test)] mod fixtures { fn hidden() {} }
#[cfg(feature = "extra")] mod optional { fn shown() {} }
"#,
        )
        .unwrap();
        let analysis = FileAnalysis::analyze(&file, Limits::default());
        assert_eq!(analysis.incomplete, None);
        assert_eq!(
            analysis
                .roots
                .iter()
                .map(|r| (r.kind, r.optional))
                .collect::<Vec<_>>(),
            [
                (RootKind::Function, false),
                (RootKind::Closure, true),
                (RootKind::Function, true)
            ]
        );
        let root = analysis.roots[0].result.as_ref().unwrap();
        assert_eq!(declaration_lines(root, 3), [None, Some(1)]);
        assert!(declaration_lines(root, 4).is_empty());
        assert!(
            root.uses
                .iter()
                .filter(|u| u.origin.start().line == 5)
                .all(|u| u.optional)
        );
        assert!(
            root.uses
                .iter()
                .filter(|u| u.origin.start().line == 6)
                .all(|u| !u.optional)
        );
        assert_eq!(
            root.uses
                .iter()
                .rfind(|u| u.origin.start().line == 8)
                .unwrap()
                .resolution,
            Resolution::Unknown
        );
    }

    #[test]
    fn cfg_optional_assignment_is_not_an_unconditional_transfer() {
        let root = resolve(
            r#"fn run(mut value: u8, other: u8) {
    #[cfg(feature = "extra")] { value = other; }
    value = other;
    match value {
        #[cfg(test)] _ => observe(other),
        #[cfg_attr(feature = "extra", cfg(test))] _ => observe(other),
        _ => observe(value),
    }
}"#,
        );
        assert_eq!(root.transfers.len(), 1);
        assert_eq!(root.transfers[0].origin.start().line, 3);
        assert!(
            root.uses
                .iter()
                .filter(|u| u.origin.start().line == 2)
                .all(|u| u.optional)
        );
        assert!(declaration_lines(&root, 5).is_empty());
        assert!(
            root.uses
                .iter()
                .filter(|u| u.origin.start().line == 6)
                .all(|u| u.optional)
        );
    }

    #[test]
    fn cfg_enclosing_scope_does_not_make_its_local_bindings_ambiguous() {
        let root = resolve(
            r#"fn run(value: u8) {
    #[cfg(feature = "extra")] {
        let value = 1;
        observe(value);
        #[cfg(feature = "nested")] let value = 2;
        observe(value);
        let value = 3;
        observe(value);
    }
    observe(value);
    match value {
        #[cfg(feature = "extra")] mut value => observe(value),
        _ => observe(value),
    }
}"#,
        );
        assert_eq!(declaration_lines(&root, 4), [None, Some(3)]);
        assert_eq!(declaration_lines(&root, 6), [None, None]);
        assert_eq!(declaration_lines(&root, 8), [None, Some(7)]);
        assert_eq!(declaration_lines(&root, 10), [None, Some(1)]);
        assert_eq!(declaration_lines(&root, 12), [None, Some(12)]);
        assert_eq!(declaration_lines(&root, 13), [None, Some(1)]);
        assert!(
            root.uses
                .iter()
                .filter(|u| u.origin.start().line == 4)
                .all(|u| u.optional)
        );
        assert!(
            root.uses
                .iter()
                .filter(|u| u.origin.start().line == 12)
                .all(|u| u.optional)
        );
        assert!(
            root.uses
                .iter()
                .filter(|u| u.origin.start().line == 13)
                .all(|u| !u.optional)
        );
    }

    #[test]
    fn node_budget_stops_before_returning_partial_resolution() {
        let item: syn::ItemFn = syn::parse_str("fn run(value: u8) { observe(value); }").unwrap();
        let mut root = Root::new(Limits::default(), 2);
        root.visit_block(&item.block);
        assert_eq!(root.failure, Some(Limit::TraversalNodes));
        assert!(root.uses.is_empty());
    }
}
