//! Source evidence for the RusToK GraphQL error-message boundary. The
//! internal-error code does not sanitize its public message.
use super::public_error_common::error_arm;
use super::{AstFinding, Severity, binding, ident, imports, path_matches};
use crate::catalog::rule::RUST_GRAPHQL_INTERNAL_ERROR_DISCLOSURE;
use crate::syntax::{conditional_attributes, expression_attributes, is_test_item};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Expr, Item, Stmt};

fn names_graphql_module(tree: &syn::UseTree) -> bool {
    match tree {
        syn::UseTree::Path(path) => {
            matches!(&*path.tree, syn::UseTree::Name(name) if name.ident == "self" && path.ident == "async_graphql")
                || names_graphql_module(&path.tree)
        }
        syn::UseTree::Name(name) => name.ident == "async_graphql",
        syn::UseTree::Rename(rename) => rename.rename == "async_graphql",
        syn::UseTree::Group(group) => group.items.iter().any(names_graphql_module),
        syn::UseTree::Glob(_) => false,
    }
}

struct Symbols {
    error: bool,
    field_error: bool,
    graphql_error: bool,
    entity: bool,
    error_extensions: bool,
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
            error_extensions: imported(&["async_graphql", "ErrorExtensions"])
                && !file.items.iter().any(|item| match item {
                    Item::Mod(module) => module.ident == "async_graphql",
                    Item::Use(item) => names_graphql_module(&item.tree),
                    Item::ExternCrate(item) => item
                        .rename
                        .as_ref()
                        .is_some_and(|(_, name)| name == "async_graphql"),
                    _ => false,
                }),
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

    // A two-statement owner adapter can explicitly classify the database
    // failure without ever selecting a different public message for it.
    fn classified_database_adapter(
        &self,
        sig: &syn::Signature,
        block: &syn::Block,
    ) -> Option<usize> {
        if !self.error_extensions || !sig.generics.params.is_empty() || sig.inputs.len() != 1 {
            return None;
        }
        let syn::ReturnType::Type(_, output) = &sig.output else {
            return None;
        };
        let syn::Type::Path(output) = output.as_ref() else {
            return None;
        };
        if output.qself.is_some() || !self.graphql_type(&output.path) {
            return None;
        }
        let syn::FnArg::Typed(arg) = sig.inputs.first()? else {
            return None;
        };
        let error = binding(&arg.pat)?;
        let syn::Type::Path(ty) = arg.ty.as_ref() else {
            return None;
        };
        if ty.qself.is_some()
            || !ty
                .path
                .segments
                .last()?
                .ident
                .to_string()
                .ends_with("Error")
        {
            return None;
        }
        let [Stmt::Local(local), Stmt::Expr(tail, semi)] = block.stmts.as_slice() else {
            return None;
        };
        if !local.attrs.is_empty() || (semi.is_some() && !matches!(tail, Expr::Return(_))) {
            return None;
        }
        let code = binding(&local.pat)?;
        let init = local.init.as_ref()?;
        if code == error || init.diverge.is_some() {
            return None;
        }
        let Expr::Match(classification) = direct(&init.expr)? else {
            return None;
        };
        let Expr::Reference(subject) = direct(&classification.expr)? else {
            return None;
        };
        if subject.mutability.is_some() || direct(&subject.expr).and_then(ident) != Some(error) {
            return None;
        }
        // Only the explicitly classified, conventional database variant of
        // this same error type is supported. Storage and other wrappers may
        // intentionally implement a static Display (e.g. Alloy).
        let classified = classification.arms.iter().any(|arm| {
            if !arm.attrs.is_empty() {
                return false;
            }
            let syn::Pat::TupleStruct(pattern) = &arm.pat else {
                return false;
            };
            pattern.qself.is_none()
                && pattern.attrs.is_empty()
                && pattern.elems.len() == 1
                && pattern.path.segments.len() == ty.path.segments.len() + 1
                && pattern.path.segments.last().is_some_and(|segment| segment.ident == "Database")
                && ty.path.segments.iter().zip(&pattern.path.segments).all(|(expected, actual)| {
                    expected.ident == actual.ident && expected.arguments.is_empty() && actual.arguments.is_empty()
                })
                && matches!(pattern.elems.first(), Some(syn::Pat::Wild(_)))
                && matches!(direct(&arm.body), Some(Expr::Lit(lit)) if matches!(&lit.lit, syn::Lit::Str(text)
                    if matches!(text.value().as_str(), "INTERNAL_ERROR" | "INTERNAL_SERVER_ERROR")))
        });
        if !classified {
            return None;
        }
        let Expr::MethodCall(extension) = direct(tail)? else {
            return None;
        };
        if extension.method != "extend_with"
            || extension.turbofish.is_some()
            || extension.args.len() != 1
        {
            return None;
        }
        let Expr::Call(constructor) = direct(&extension.receiver)? else {
            return None;
        };
        if self.sink(constructor) != Some(Sink::Message)
            || !constructor.args.first().is_some_and(|message| {
                matches!(direct(message), Some(Expr::MethodCall(_))) && raw_argument(message, error)
            })
        {
            return None;
        }
        let Expr::Closure(closure) = direct(extension.args.first()?)? else {
            return None;
        };
        if closure.asyncness.is_some()
            || closure.inputs.len() != 2
            || !matches!(closure.inputs.first(), Some(syn::Pat::Wild(_)))
        {
            return None;
        }
        let extensions = binding(closure.inputs.last()?)?;
        if extensions == code || extensions == error {
            return None;
        }
        // The extension closure must only publish the matched code; other
        // effects or transformations are not interpreted.
        let action = match closure.body.as_ref() {
            Expr::Block(body) if body.attrs.is_empty() && body.label.is_none() => {
                match body.block.stmts.as_slice() {
                    [Stmt::Expr(expr, _)] => direct(expr)?,
                    _ => return None,
                }
            }
            expr => direct(expr)?,
        };
        let Expr::MethodCall(set) = action else {
            return None;
        };
        if set.method != "set"
            || set.turbofish.is_some()
            || set.args.len() != 2
            || direct(&set.receiver).and_then(ident) != Some(extensions)
            || !matches!(set.args.first().and_then(direct), Some(Expr::Lit(lit)) if matches!(&lit.lit, syn::Lit::Str(text) if text.value() == "code"))
            || set.args.last().and_then(direct).and_then(ident) != Some(code)
        {
            return None;
        }
        Some(constructor.span().start().line)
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
    let mut scan = |sig: &syn::Signature,
                    block: &syn::Block,
                    attrs: &[syn::Attribute],
                    free_function: bool| {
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
            if free_function && let Some(line) = symbols.classified_database_adapter(sig, block) {
                findings.push(AstFinding {
                    line,
                    pattern_id: RUST_GRAPHQL_INTERNAL_ERROR_DISCLOSURE,
                    rule_name: "Internal Diagnostic Forwarded to GraphQL Message",
                    severity: Severity::High,
                    message: "The owner explicitly classifies a database error as an internal GraphQL code, but constructs the response message from the whole raw error. Adding the code extension does not redact the message.".to_owned(),
                    suggested_fix: "Preserve the typed code and map the database variant to an owner-approved bounded public message; keep appropriate internal diagnostics separate.".to_owned(),
                });
            }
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
            Item::Fn(function) => scan(&function.sig, &function.block, &function.attrs, true),
            Item::Impl(implementation)
                if !conditional_attributes(&implementation.attrs)
                    && !shadowing_generics(&implementation.generics) =>
            {
                for item in &implementation.items {
                    if let syn::ImplItem::Fn(method) = item {
                        scan(&method.sig, &method.block, &method.attrs, false);
                    }
                }
            }
            _ => {}
        }
    }
    findings
}
