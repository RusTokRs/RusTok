//! Review JSON buffers whose only visible consumer is a byte count.
use super::{
    conditional_attributes, expression_attributes, local_path_name, path_matches, plain_binding,
    single_argument_call, statement_attributes, strip_parens,
};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{BinOp, Block, Expr, ExprMethodCall, Ident, Stmt};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Encoding {
    Vec,
    String,
}

fn encoding(expression: &Expr) -> Option<Encoding> {
    if single_argument_call(expression, &["serde_json::to_vec"]) {
        Some(Encoding::Vec)
    } else if single_argument_call(expression, &["serde_json::to_string"]) {
        Some(Encoding::String)
    } else {
        None
    }
}

// Direct encoded length consumers only: no inference through a named buffer,
// arbitrary adapters, side-effectful closures or serialization aliases.
pub(super) fn direct_length(call: &ExprMethodCall) -> Option<(usize, Encoding)> {
    if !call.attrs.is_empty() || call.turbofish.is_some() {
        return None;
    }
    let (serializer, kind) = if call.method == "len" && call.args.is_empty() {
        propagated_encoding(&call.receiver)?
    } else if (call.method == "map" && call.args.len() == 1)
        || (call.method == "map_or" && call.args.len() == 2)
    {
        let receiver = strip_parens(&call.receiver);
        let kind = encoding(receiver)?;
        let Expr::Closure(closure) = strip_parens(call.args.last()?) else {
            return None;
        };
        if !closure.attrs.is_empty() || closure.asyncness.is_some() || closure.inputs.len() != 1 {
            return None;
        }
        let binding = plain_binding(closure.inputs.first()?)?;
        let Expr::MethodCall(length) = strip_parens(&closure.body) else {
            return None;
        };
        if length.method != "len"
            || !length.args.is_empty()
            || length.turbofish.is_some()
            || !length.attrs.is_empty()
            || local_path_name(&length.receiver) != Some(binding)
        {
            return None;
        }
        (receiver, kind)
    } else {
        return None;
    };
    Some((serializer.span().start().line, kind))
}

// Keep the digest matcher restricted to its previously verified to_vec input.
pub(super) fn propagated_serializer(expression: &Expr) -> Option<&Expr> {
    let (serializer, kind) = propagated_encoding(expression)?;
    (kind == Encoding::Vec).then_some(serializer)
}

fn propagated_encoding(expression: &Expr) -> Option<(&Expr, Encoding)> {
    let Expr::Try(propagated) = strip_parens(expression) else {
        return None;
    };
    if !propagated.attrs.is_empty() {
        return None;
    }
    let serializer = match strip_parens(&propagated.expr) {
        Expr::MethodCall(mapped)
            if mapped.method == "map_err"
                && mapped.args.len() == 1
                && mapped.turbofish.is_none()
                && mapped.attrs.is_empty() =>
        {
            strip_parens(&mapped.receiver)
        }
        expression => expression,
    };
    Some((serializer, encoding(serializer)?))
}

fn is_length(call: &ExprMethodCall, binding: &Ident) -> bool {
    call.method == "len"
        && call.args.is_empty()
        && call.turbofish.is_none()
        && call.attrs.is_empty()
        && local_path_name(&call.receiver) == Some(binding)
}

fn upper_size_check(expression: &Expr, binding: &Ident) -> bool {
    let Expr::Binary(comparison) = strip_parens(expression) else {
        return false;
    };
    matches!(comparison.op, BinOp::Gt(_))
        && matches!(strip_parens(&comparison.left), Expr::MethodCall(call) if is_length(call, binding))
        && matches!(
            strip_parens(&comparison.right),
            Expr::Lit(_) | Expr::Path(_)
        )
}

/// Require a known serializer, an adjacent rejecting length guard and a
/// bounded, complete review of the remaining lexical block. An unknown use
/// of the buffer must not become evidence that its bytes are unnecessary.
pub(super) fn guarded_length(block: &Block, index: usize) -> Option<(usize, Encoding)> {
    let Stmt::Local(local) = block.stmts.get(index)? else {
        return None;
    };
    if !local.attrs.is_empty() {
        return None;
    }
    let binding = plain_binding(&local.pat)?;
    let init = local.init.as_ref()?;
    if init.diverge.is_some() {
        return None;
    }
    let (serializer, kind) = propagated_encoding(&init.expr)?;
    let suffix = block.stmts.get(index + 1..)?;
    let [Stmt::Expr(Expr::If(guard), _), ..] = suffix else {
        return None;
    };
    if suffix.len() > 32
        || guard.else_branch.is_some()
        || !matches!(
            guard.then_branch.stmts.as_slice(),
            [Stmt::Expr(Expr::Return(_), _)]
        )
    {
        return None;
    }
    let checked = upper_size_check(&guard.cond, binding)
        || matches!(strip_parens(&guard.cond), Expr::Binary(combined)
            if matches!(combined.op, BinOp::Or(_))
                && (upper_size_check(&combined.left, binding) || upper_size_check(&combined.right, binding)));
    if !checked {
        return None;
    }
    let name = binding.to_string();
    // Avoid guessing how a raw identifier is spelled in implicit format captures.
    if name.starts_with("r#") {
        return None;
    }
    let mut uses = LengthUses {
        binding,
        name,
        remaining: 512,
        length: false,
        unknown: false,
    };
    for statement in suffix {
        uses.visit_stmt(statement);
        if uses.unknown {
            return None;
        }
    }
    uses.length
        .then_some((serializer.span().start().line, kind))
}

struct LengthUses<'a> {
    binding: &'a Ident,
    name: String,
    remaining: usize,
    length: bool,
    unknown: bool,
}

impl LengthUses<'_> {
    fn spend(&mut self) -> bool {
        if self.unknown || self.remaining == 0 {
            self.unknown = true;
            return false;
        }
        self.remaining -= 1;
        true
    }
}

impl<'ast> Visit<'ast> for LengthUses<'_> {
    fn visit_stmt(&mut self, stmt: &'ast Stmt) {
        if !self.spend() || conditional_attributes(statement_attributes(stmt)) {
            self.unknown = true;
            return;
        }
        visit::visit_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'ast Expr) {
        if !self.spend() || conditional_attributes(expression_attributes(expr)) {
            self.unknown = true;
            return;
        }
        // Bound child enumeration as well as expression visits. Unknown
        // constructs (including loops, matches, deferred roots and macros
        // with unparsed arguments) cannot establish length-only usage.
        let supported = match expr {
            Expr::Call(call) => call.args.len() <= self.remaining,
            Expr::MethodCall(call) => call.turbofish.is_none() && call.args.len() <= self.remaining,
            Expr::Tuple(tuple) => tuple.elems.len() <= self.remaining,
            Expr::Array(array) => array.elems.len() <= self.remaining,
            Expr::Struct(value) => value.fields.len() <= self.remaining,
            Expr::Path(_)
            | Expr::Lit(_)
            | Expr::Binary(_)
            | Expr::Unary(_)
            | Expr::Reference(_)
            | Expr::Return(_)
            | Expr::Try(_)
            | Expr::Paren(_)
            | Expr::Group(_)
            | Expr::Await(_)
            | Expr::Assign(_)
            | Expr::Field(_)
            | Expr::If(_)
            | Expr::Block(_)
            | Expr::Index(_)
            | Expr::Macro(_) => true,
            _ => false,
        };
        if !supported {
            self.unknown = true;
            return;
        }
        visit::visit_expr(self, expr);
    }

    fn visit_block(&mut self, block: &'ast Block) {
        if !self.spend() || block.stmts.len() > self.remaining {
            self.unknown = true;
            return;
        }
        for stmt in &block.stmts {
            self.visit_stmt(stmt);
            if self.unknown {
                break;
            }
        }
    }

    fn visit_pat(&mut self, pat: &'ast syn::Pat) {
        if !self.spend()
            || !matches!(pat, syn::Pat::Ident(value) if value.subpat.is_none() && value.attrs.is_empty() )
                && !matches!(pat, syn::Pat::Wild(_))
        {
            self.unknown = true;
            return;
        }
        visit::visit_pat(self, pat);
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        if !self.spend()
            || path.segments.len() > self.remaining
            || path
                .segments
                .iter()
                .any(|segment| !matches!(segment.arguments, syn::PathArguments::None))
        {
            self.unknown = true;
        }
    }

    fn visit_type(&mut self, _: &'ast syn::Type) {
        self.unknown = true;
    }

    fn visit_local(&mut self, local: &'ast syn::Local) {
        if conditional_attributes(&local.attrs) {
            self.unknown = true;
            return;
        }
        visit::visit_local(self, local);
    }

    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        if is_length(call, self.binding) {
            self.length = true;
        } else {
            visit::visit_expr_method_call(self, call);
        }
    }

    fn visit_expr_path(&mut self, path: &'ast syn::ExprPath) {
        if path.qself.is_none() && path.path.is_ident(self.binding) {
            self.unknown = true;
        } else {
            visit::visit_expr_path(self, path);
        }
    }

    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        if &pat.ident == self.binding {
            self.unknown = true;
        } else {
            visit::visit_pat_ident(self, pat);
        }
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        // The real rejecting guards use literal-only format! messages. Decode
        // the literal and reject even possible implicit captures. All other
        // macros and explicit format arguments remain unknown.
        if !self.spend()
            || !path_matches(&mac.path, &["format", "std::format", "alloc::format"])
            || mac.tokens.clone().into_iter().take(2).count() != 1
        {
            self.unknown = true;
            return;
        }
        match syn::parse2::<syn::LitStr>(mac.tokens.clone()) {
            Ok(literal) => {
                let value = literal.value();
                self.unknown = value.len() > 4096 || value.contains(&self.name);
            }
            Err(_) => self.unknown = true,
        }
    }

    fn visit_item(&mut self, _: &'ast syn::Item) {
        self.unknown = true;
    }
    fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {
        self.unknown = true;
    }
    fn visit_expr_async(&mut self, _: &'ast syn::ExprAsync) {
        self.unknown = true;
    }
}
