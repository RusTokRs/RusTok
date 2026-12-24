//! Source evidence for the RusToK GraphQL error-message boundary. The
//! internal-error code does not sanitize its public message.
use super::{AstFinding, Severity, binding, ident, imports, path_matches};
use crate::catalog::rule::RUST_GRAPHQL_INTERNAL_ERROR_DISCLOSURE;
use crate::syntax::{conditional_attributes, expression_attributes, is_test_item};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Expr, Item, Pat, Stmt};

struct Symbols {
    error: bool,
    field_error: bool,
    graphql_error: bool,
    entity: bool,
}

impl Symbols {
    fn from_file(file: &syn::File) -> Self {
        let imported = |path: &[&str]| {
            file.items.iter().any(|item| {
                matches!(item, Item::Use(item)
                    if !conditional_attributes(&item.attrs) && imports(&item.tree, path))
            })
        };
        Self {
            error: imported(&["async_graphql", "Error"]),
            field_error: imported(&["async_graphql", "FieldError"]),
            graphql_error: imported(&["rustok_api", "graphql", "GraphQLError"]),
            entity: imported(&["sea_orm", "EntityTrait"]),
        }
    }

    fn graphql_type(&self, path: &syn::Path) -> bool {
        path_matches(path, &["async_graphql", "Error"])
            || path_matches(path, &["async_graphql", "FieldError"])
            || (self.error && path.is_ident("Error"))
            || (self.field_error && path.is_ident("FieldError"))
    }

    fn graphql_constructor(&self, path: &syn::Path, method: &str) -> bool {
        path_matches(path, &["async_graphql", "Error", method])
            || path_matches(path, &["async_graphql", "FieldError", method])
            || (self.error && path_matches(path, &["Error", method]))
            || (self.field_error && path_matches(path, &["FieldError", method]))
    }

    fn sink(&self, call: &syn::ExprCall) -> Option<Sink> {
        if call.args.len() != 1 || conditional_attributes(&call.attrs) {
            return None;
        }
        let Expr::Path(path) = direct(&call.func)? else {
            return None;
        };
        if let Some(qself) = &path.qself {
            let syn::Type::Path(ty) = qself.ty.as_ref() else {
                return None;
            };
            if ty.qself.is_none()
                && self.graphql_type(&ty.path)
                && qself.as_token.is_some()
                && qself.position + 1 == path.path.segments.len()
                && (path_matches(
                    &path.path,
                    &["rustok_api", "graphql", "GraphQLError", "internal_error"],
                ) || (self.graphql_error
                    && path_matches(&path.path, &["GraphQLError", "internal_error"])))
            {
                return Some(Sink::Internal);
            }
            return None;
        }
        if self.graphql_error && self.graphql_constructor(&path.path, "internal_error") {
            Some(Sink::Internal)
        } else if self.graphql_constructor(&path.path, "new") {
            Some(Sink::Message)
        } else {
            None
        }
    }

    // Restrict inferred database provenance to a conventional SeaORM
    // Entity query, not arbitrary calls named "get" or "load".
    fn database_query(&self, expr: &Expr) -> bool {
        if !self.entity {
            return false;
        }
        let Some(Expr::Await(wait)) = direct(expr) else {
            return false;
        };
        let Some(Expr::MethodCall(terminal)) = direct(&wait.base) else {
            return false;
        };
        if !(terminal.method == "all" || terminal.method == "one") || terminal.args.len() != 1 {
            return false;
        }
        let mut receiver = terminal.receiver.as_ref();
        for _ in 0..12 {
            match direct(receiver) {
                Some(Expr::MethodCall(call))
                    if matches!(
                        call.method.to_string().as_str(),
                        "filter"
                            | "limit"
                            | "offset"
                            | "order_by"
                            | "order_by_asc"
                            | "order_by_desc"
                            | "select_only"
                            | "column"
                            | "columns"
                    ) =>
                {
                    receiver = &call.receiver;
                }
                Some(Expr::Call(call)) => {
                    let Some(Expr::Path(path)) = direct(&call.func) else {
                        return false;
                    };
                    let mut segments = path.path.segments.iter().rev();
                    return path.qself.is_none()
                        && segments.next().is_some_and(|segment| {
                            segment.ident == "find" || segment.ident == "find_by_id"
                        })
                        && segments
                            .next()
                            .is_some_and(|segment| segment.ident == "Entity");
                }
                _ => return false,
            }
        }
        false
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sink {
    Internal,
    Message,
}

fn direct(mut expr: &Expr) -> Option<&Expr> {
    loop {
        if conditional_attributes(expression_attributes(expr)) {
            return None;
        }
        expr = match expr {
            Expr::Paren(paren) => &paren.expr,
            Expr::Block(block) if block.label.is_none() => match block.block.stmts.as_slice() {
                [Stmt::Expr(tail, None)] => tail,
                [Stmt::Expr(Expr::Return(ret), Some(_))] if ret.attrs.is_empty() => {
                    ret.expr.as_deref()?
                }
                _ => return None,
            },
            Expr::Return(ret) if ret.attrs.is_empty() => ret.expr.as_deref()?,
            _ => return Some(expr),
        };
    }
}

fn sink_call(expr: &Expr) -> Option<&syn::ExprCall> {
    let Expr::Call(call) = direct(expr)? else {
        return None;
    };
    if matches!(direct(&call.func), Some(Expr::Path(path)) if path.qself.is_none() && path.path.is_ident("Err"))
        && call.args.len() == 1
    {
        let Expr::Call(inner) = direct(call.args.first()?)? else {
            return None;
        };
        Some(inner)
    } else {
        Some(call)
    }
}

fn raw_argument(expr: &Expr, target: &syn::Ident) -> bool {
    let Some(expr) = direct(expr) else {
        return false;
    };
    let expr = if let Expr::Reference(reference) = expr {
        let Some(inner) = direct(&reference.expr) else {
            return false;
        };
        inner
    } else {
        expr
    };
    if ident(expr) == Some(target) {
        return true;
    }
    matches!(expr, Expr::MethodCall(call)
        if call.method == "to_string" && call.args.is_empty()
            && call.turbofish.is_none()
            && !conditional_attributes(&call.attrs)
            && direct(&call.receiver).and_then(ident) == Some(target))
}

fn error_arm(pat: &Pat) -> Option<(&syn::Ident, bool)> {
    let Pat::TupleStruct(pattern) = pat else {
        return None;
    };
    if !pattern.attrs.is_empty() || pattern.qself.is_some() || pattern.elems.len() != 1 {
        return None;
    }
    let inner = pattern.elems.first()?;
    if pattern.path.is_ident("Err") {
        return binding(inner)
            .map(|name| (name, false))
            .or_else(|| internal_variant(inner));
    }
    internal_variant(pat)
}

fn internal_variant(pat: &Pat) -> Option<(&syn::Ident, bool)> {
    let Pat::TupleStruct(pattern) = pat else {
        return None;
    };
    if !pattern.attrs.is_empty()
        || pattern.qself.is_some()
        || pattern.elems.len() != 1
        || pattern.path.segments.len() < 2
    {
        return None;
    }
    let variant = &pattern.path.segments.last()?.ident;
    matches!(
        variant.to_string().as_str(),
        "Database"
            | "Storage"
            | "Backend"
            | "Core"
            | "Rich"
            | "Configuration"
            | "Internal"
            | "Serialization"
            | "Io"
            | "Transport"
            | "Provider"
            | "Network"
    )
    .then_some(())?;
    Some((binding(pattern.elems.first()?)?, true))
}

struct Scope<'a> {
    symbols: &'a Symbols,
    lines: Vec<usize>,
    ambiguous: bool,
}

impl Scope<'_> {
    fn direct_sink(&mut self, expr: &Expr, error: &syn::Ident, backend: bool) {
        let Some(call) = sink_call(expr) else {
            return;
        };
        let Some(sink) = self.symbols.sink(call) else {
            return;
        };
        if (sink == Sink::Internal || backend)
            && call
                .args
                .first()
                .is_some_and(|arg| raw_argument(arg, error))
        {
            self.lines.push(call.span().start().line);
        }
    }
}

impl<'ast> Visit<'ast> for Scope<'_> {
    fn visit_expr(&mut self, expr: &'ast Expr) {
        if !conditional_attributes(expression_attributes(expr)) {
            visit::visit_expr(self, expr);
        }
    }
    fn visit_local(&mut self, local: &'ast syn::Local) {
        if !conditional_attributes(&local.attrs) {
            visit::visit_local(self, local);
        }
    }
    fn visit_arm(&mut self, arm: &'ast syn::Arm) {
        if !conditional_attributes(&arm.attrs) {
            visit::visit_arm(self, arm);
        }
    }
    fn visit_item(&mut self, _: &'ast Item) {
        self.ambiguous = true;
    }
    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        self.ambiguous |= matches!(
            pat.ident.to_string().as_str(),
            "FieldError" | "Error" | "GraphQLError" | "EntityTrait"
        );
        visit::visit_pat_ident(self, pat);
    }
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if call.method == "map_err"
            && call.turbofish.is_none()
            && call.args.len() == 1
            && let Some(Expr::Closure(closure)) = call.args.first().and_then(direct)
            && closure.asyncness.is_none()
            && closure.inputs.len() == 1
            && let Some(error) = closure.inputs.first().and_then(binding)
        {
            self.direct_sink(
                &closure.body,
                error,
                self.symbols.database_query(&call.receiver),
            );
        }
        visit::visit_expr_method_call(self, call);
    }
    fn visit_expr_match(&mut self, item: &'ast syn::ExprMatch) {
        for arm in &item.arms {
            if conditional_attributes(&arm.attrs) {
                continue;
            }
            if let Some((error, backend)) = error_arm(&arm.pat) {
                self.direct_sink(&arm.body, error, backend);
            }
        }
        visit::visit_expr_match(self, item);
    }
}

fn shadowing_generics(generics: &syn::Generics) -> bool {
    generics.params.iter().any(|param| {
        matches!(param, syn::GenericParam::Type(ty)
            if matches!(ty.ident.to_string().as_str(), "FieldError" | "Error" | "GraphQLError" | "EntityTrait"))
    })
}

pub(super) fn scan(file: &syn::File) -> Vec<AstFinding> {
    let symbols = Symbols::from_file(file);
    let mut findings = Vec::new();
    let mut scan = |sig: &syn::Signature, block: &syn::Block, attrs: &[syn::Attribute]| {
        if is_test_item(attrs) || conditional_attributes(attrs) || shadowing_generics(&sig.generics)
        {
            return;
        }
        let mut scope = Scope {
            symbols: &symbols,
            lines: Vec::new(),
            ambiguous: false,
        };
        scope.visit_signature(sig);
        scope.visit_block(block);
        if !scope.ambiguous {
            findings.extend(scope.lines.into_iter().map(|line| AstFinding {
                line,
                pattern_id: RUST_GRAPHQL_INTERNAL_ERROR_DISCLOSURE,
                rule_name: "Internal Diagnostic Forwarded to GraphQL Message",
                severity: Severity::High,
                message: "A recognized GraphQL error constructor forwards the unclassified internal failure or its string representation directly to the response message. An INTERNAL_ERROR code does not redact its message.".to_owned(),
                suggested_fix: "Choose an owner-approved bounded public error message and preserve safe internal diagnostic context separately. Keep typed validation and deliberate public errors distinct.".to_owned(),
            }));
        }
    };
    for item in &file.items {
        match item {
            Item::Fn(function) => scan(&function.sig, &function.block, &function.attrs),
            Item::Impl(implementation)
                if !conditional_attributes(&implementation.attrs)
                    && !shadowing_generics(&implementation.generics) =>
            {
                for item in &implementation.items {
                    if let syn::ImplItem::Fn(method) = item {
                        scan(&method.sig, &method.block, &method.attrs);
                    }
                }
            }
            _ => {}
        }
    }
    findings
}
