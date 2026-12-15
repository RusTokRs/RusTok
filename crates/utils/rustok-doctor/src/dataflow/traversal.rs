//! Bounded syntactic traversal of one execution root.
//!
//! This resolves local path occurrences, not values, moves, types or CFG
//! reachability. Nested execution roots are intentionally not walked here.

use proc_macro2::{Ident, Span};
use syn::{Attribute, BinOp, Block, Expr, FnArg, Pat, Signature, Stmt, spanned::Spanned, visit::{self, Visit}};

use super::bindings::{Bindings, Limit, Limits, Resolution};

const MAX_TRAVERSAL_NODES: usize = 8_192;

struct Occurrence {
    origin: Span,
    resolution: Resolution,
}

struct Root {
    bindings: Bindings,
    uses: Vec<Occurrence>,
    opaque: Vec<Span>,
    remaining: usize,
    depth: usize,
    nesting: usize,
    failure: Option<Limit>,
}

fn conditional(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| attr.path().is_ident("cfg") || attr.path().is_ident("cfg_attr"))
}

impl Root {
    fn new(limits: Limits, nodes: usize) -> Self {
        Self {
            bindings: Bindings::new(limits),
            uses: Vec::new(),
            opaque: Vec::new(),
            remaining: nodes,
            depth: 0,
            nesting: limits.nesting,
            failure: None,
        }
    }

    fn function(sig: &Signature, block: &Block, limits: Limits) -> Result<Self, Limit> {
        let mut root = Self::new(limits, MAX_TRAVERSAL_NODES);
        for argument in &sig.inputs {
            if !root.charge() {
                break;
            }
            match argument {
                FnArg::Receiver(receiver) => {
                    let name = Ident::new("self", receiver.span());
                    let result = root.bindings.declare_ident(&name, conditional(&receiver.attrs));
                    root.record(result);
                }
                FnArg::Typed(argument) => {
                    root.declare(&argument.pat, conditional(&argument.attrs), false);
                }
            }
        }
        root.visit_block(block);
        match root.failure {
            Some(limit) => Err(limit),
            None => Ok(root),
        }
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

    fn scoped(&mut self, run: impl FnOnce(&mut Self)) {
        if self.failure.is_some() {
            return;
        }
        if let Err(limit) = self.bindings.enter() {
            self.failure = Some(limit);
            return;
        }
        run(self);
        // INVARIANT: this scope was successfully entered above.
        let _exited = self.bindings.exit();
    }

    fn declare(&mut self, pattern: &Pat, optional: bool, refutable: bool) {
        if self.failure.is_some() {
            return;
        }
        let result = if refutable {
            self.bindings.declare_refutable(pattern, optional)
        } else {
            self.bindings.declare_pattern(pattern, optional)
        };
        self.record(result);
    }

    fn opaque(&mut self, origin: Span) {
        if self.failure.is_none() {
            self.opaque.push(origin);
        }
    }

    // Let chains expose bindings only on the successful continuation of
    // each && operand. No declaration escapes a then/while scope.
    fn condition(&mut self, expression: &Expr) {
        self.nested(|this| match expression {
            Expr::Let(value) => {
                this.visit_expr(&value.expr);
                this.declare(&value.pat, conditional(&value.attrs), true);
            }
            Expr::Binary(value) if matches!(&value.op, BinOp::And(_)) && !conditional(&value.attrs) => {
                this.condition(&value.left);
                this.condition(&value.right);
            }
            Expr::Paren(value) if !conditional(&value.attrs) => this.condition(&value.expr),
            Expr::Group(value) if !conditional(&value.attrs) => this.condition(&value.expr),
            _ => this.visit_expr(expression),
        });
    }
}

impl<'ast> Visit<'ast> for Root {
    fn visit_block(&mut self, block: &'ast Block) {
        self.nested(|this| this.scoped(|this| {
            for statement in &block.stmts {
                if this.failure.is_some() {
                    break;
                }
                this.visit_stmt(statement);
            }
        }));
    }

    fn visit_stmt(&mut self, statement: &'ast Stmt) {
        if !self.charge() {
            return;
        }
        match statement {
            Stmt::Local(local) => {
                if let Some(init) = &local.init {
                    self.visit_expr(&init.expr);
                    if let Some((_, diverge)) = &init.diverge {
                        self.visit_expr(diverge);
                    }
                }
                // The diverging else block cannot see the new pattern.
                self.declare(&local.pat, conditional(&local.attrs),
                    local.init.as_ref().is_some_and(|init| init.diverge.is_some()));
            }
            Stmt::Expr(expression, _) => self.visit_expr(expression),
            Stmt::Item(item) => self.visit_item(item),
            Stmt::Macro(item) => {
                self.opaque(item.span());
                // A statement macro can introduce new local declarations.
                self.bindings.opaque_declaration();
            }
        }
    }

    fn visit_expr(&mut self, expression: &'ast Expr) {
        self.nested(|this| match expression {
            Expr::Path(path) => this.visit_expr_path(path),
            Expr::If(value) => {
                this.scoped(|this| {
                    this.condition(&value.cond);
                    this.visit_block(&value.then_branch);
                });
                if let Some((_, alternative)) = &value.else_branch {
                    this.visit_expr(alternative);
                }
            }
            Expr::While(value) => this.scoped(|this| {
                this.condition(&value.cond);
                this.visit_block(&value.body);
            }),
            Expr::ForLoop(value) => {
                this.visit_expr(&value.expr);
                this.scoped(|this| {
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
                    this.scoped(|this| {
                        this.declare(&arm.pat, conditional(&arm.attrs), true);
                        if let Some((_, guard)) = &arm.guard {
                            this.visit_expr(guard);
                        }
                        this.visit_expr(&arm.body);
                    });
                }
            }
            // Assignment evaluates its RHS before the place expression.
            // Read/write classification belongs to D01.2.
            Expr::Assign(value) => {
                this.visit_expr(&value.right);
                this.visit_expr(&value.left);
            }
            Expr::Closure(_) | Expr::Async(_) => this.opaque(expression.span()),
            Expr::Macro(_) | Expr::Let(_) => this.opaque(expression.span()),
            // Reuse Syn child traversal only for supported expression shapes.
            // Types, item paths and patterns are deliberately not traversed.
            Expr::Array(_) | Expr::Await(_) | Expr::Binary(_) | Expr::Block(_)
            | Expr::Break(_) | Expr::Call(_) | Expr::Cast(_) | Expr::Continue(_)
            | Expr::Field(_) | Expr::Group(_) | Expr::Index(_) | Expr::Lit(_)
            | Expr::Loop(_) | Expr::MethodCall(_) | Expr::Paren(_) | Expr::Range(_)
            | Expr::Reference(_) | Expr::Repeat(_) | Expr::Return(_) | Expr::Struct(_)
            | Expr::Try(_) | Expr::Tuple(_) | Expr::Unary(_) | Expr::Unsafe(_) =>
                visit::visit_expr(this, expression),
            // Future Syn variants, inline const and unsupported constructs
            // are opaque instead of being traversed under the wrong root.
            _ => this.opaque(expression.span()),
        });
    }

    fn visit_expr_path(&mut self, path: &'ast syn::ExprPath) {
        let resolution = if path.qself.is_none() {
            path.path.get_ident().map_or(Resolution::Unknown, |name| self.bindings.resolve(name))
        } else {
            Resolution::Unknown
        };
        self.uses.push(Occurrence { origin: path.span(), resolution });
    }

    fn visit_item(&mut self, item: &'ast syn::Item) {
        self.opaque(item.span());
    }

    fn visit_pat(&mut self, _: &'ast Pat) {}
    fn visit_type(&mut self, _: &'ast syn::Type) {}
    fn visit_path(&mut self, _: &'ast syn::Path) {}
    fn visit_attribute(&mut self, _: &'ast Attribute) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(source: &str) -> Root {
        let item: syn::ItemFn = syn::parse_str(source).expect("function fixture");
        Root::function(&item.sig, &item.block, Limits::default()).expect("bounded fixture")
    }

    fn declaration_lines(root: &Root, line: usize) -> Vec<Option<usize>> {
        root.uses.iter().filter(|usage| usage.origin.start().line == line)
            .map(|usage| match usage.resolution {
                Resolution::Local(id) => root.bindings.binding(id).map(|binding| binding.origin.start().line),
                Resolution::Unknown | Resolution::Unbound => None,
            }).collect()
    }

    #[test]
    fn initializer_and_let_else_resolve_before_shadowing() {
        let root = resolve(r#"fn run(value: Option<u8>) {
    let value = value;
    {
        let Some(mut value) = value else { observe(value); return; };
        observe(value);
    }
    observe(value);
}"#);
        assert_eq!(declaration_lines(&root, 2), [Some(1)]);
        assert_eq!(declaration_lines(&root, 4), [Some(2), None, Some(2)]);
        assert_eq!(declaration_lines(&root, 5), [None, Some(4)]);
        assert_eq!(declaration_lines(&root, 7), [None, Some(2)]);
    }

    #[test]
    fn branch_bindings_and_loop_patterns_have_local_visibility() {
        let root = resolve(r#"fn run(value: Option<u8>, items: Vec<u8>) {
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
}"#);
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
        let root = resolve(r#"fn run(value: Option<u8>) {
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
}"#);
        let at = |line| root.uses.iter().filter(|usage| usage.origin.start().line == line)
            .map(|usage| usage.resolution).collect::<Vec<_>>();
        assert_eq!(at(4), [Resolution::Unbound, Resolution::Unknown]);
        assert_eq!(at(6), [Resolution::Unbound, Resolution::Unbound, Resolution::Unknown]);
        assert!(at(7).is_empty() && at(8).is_empty() && at(9).is_empty());
        assert_eq!(root.opaque.iter().map(|span| span.start().line).collect::<Vec<_>>(), [7, 8, 9, 11]);
        assert_eq!(declaration_lines(&root, 10), [None, Some(5)]);
        assert_eq!(at(12), [Resolution::Unknown, Resolution::Unknown]);
    }

    #[test]
    fn receiver_and_qualified_paths_are_distinguished() {
        let item: syn::ImplItemFn = syn::parse_str("fn run(&self, value: u8) {\n observe(self);\n observe(value);\n observe(crate::value);\n}").unwrap();
        let root = Root::function(&item.sig, &item.block, Limits::default()).unwrap_or_else(|limit| panic!("{limit:?}"));
        assert_eq!(declaration_lines(&root, 2), [None, Some(1)]);
        assert_eq!(declaration_lines(&root, 3), [None, Some(1)]);
        assert_eq!(declaration_lines(&root, 4), [None, None]);
        let receiver = root.uses.iter().find(|usage| usage.origin.start().line == 2 && matches!(usage.resolution, Resolution::Local(_))).unwrap();
        let Resolution::Local(id) = receiver.resolution else { panic!("expected receiver"); };
        let binding = root.bindings.binding(id).unwrap();
        assert_eq!(binding.origin.start().line, 1);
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
