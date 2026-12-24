//! Selected Pages authoring and read services wrap database failures in PagesError.
//! The constructors establish only the documented local receiver type.
use super::{
    Symbols, admitted_graphql_context, binding, direct, ident, imports, path_matches, raw_argument,
    sink_call,
};
use crate::syntax::{conditional_attributes, expression_attributes, is_test_item};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Expr, Item, Stmt, Type};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Owner {
    Scenario,
    Template,
    Symbol,
    Page,
    Artifact,
}

impl Owner {
    fn needs_db(self) -> bool {
        matches!(self, Self::Scenario | Self::Page | Self::Artifact)
    }
    fn supports_local(self) -> bool {
        matches!(self, Self::Scenario | Self::Page)
    }
    fn service(self) -> &'static str {
        match self {
            Self::Scenario => "PageBuilderScenarioBaselineService",
            Self::Template => "PageTemplateService",
            Self::Symbol => "SiteSymbolService",
            Self::Page => "PageService",
            Self::Artifact => "PageBuilderArtifactService",
        }
    }
    fn root(self, name: &syn::Ident) -> bool {
        match self {
            Self::Scenario => {
                name == "PageBuilderScenarioBaselineQuery"
                    || name == "PageBuilderScenarioBaselineMutation"
            }
            Self::Template => name == "PageTemplateQuery",
            Self::Symbol => name == "SiteSymbolQuery",
            Self::Page => name == "PagesQuery",
            Self::Artifact => false,
        }
    }
    fn arity(self, method: &syn::Ident) -> Option<usize> {
        match (self, method.to_string().as_str()) {
            (Self::Scenario, "get" | "get_record") => Some(3),
            (Self::Scenario, "history" | "delete_if_current") => Some(4),
            (Self::Scenario, "evaluate_publish") => Some(2),
            (Self::Scenario, "save_if_current") => Some(1),
            (Self::Template | Self::Symbol, "list") | (Self::Template, "list_keys") => Some(3),
            (Self::Template | Self::Symbol, "get") => Some(4),
            (Self::Template, "preview_document") => Some(5),
            (Self::Page, "get_with_locale_fallback" | "get_by_slug_with_locale_fallback") => {
                Some(5)
            }
            (Self::Page, "get_public_by_slug_with_locale_fallback") => Some(6),
            (Self::Page, "list" | "page_publish_schedule") => Some(3),
            (
                Self::Page,
                "body_revision_history"
                | "site_symbol_usage"
                | "list_public_visible_with_locale_fallback",
            ) => Some(4),
            (Self::Artifact, "load_public_bound_artifact_with_fallback") => Some(5),
            _ => None,
        }
    }
}

fn expected_import(tree: &syn::UseTree, root: &str, owner: Owner) -> bool {
    match root {
        "Object" | "Context" | "Error" | "FieldError" => imports(tree, &["async_graphql", root]),
        "DatabaseConnection" => imports(tree, &["sea_orm", root]),
        "TransactionalEventBus" if owner == Owner::Page => {
            imports(tree, &["rustok_core", "events", root])
        }
        name if name == owner.service() => imports(tree, &["crate", name]),
        _ => false,
    }
}

// The main query owner imports its sibling DTOs; those exports do not
// introduce the selected service, GraphQL or database roots.
fn read_dto_glob(tree: &syn::UseTree, owner: Owner) -> bool {
    matches!(owner, Owner::Page | Owner::Artifact)
        && matches!(tree, syn::UseTree::Path(parent) if parent.ident == "super"
            && matches!(parent.tree.as_ref(), syn::UseTree::Path(types)
                if types.ident == "types" && matches!(types.tree.as_ref(), syn::UseTree::Glob(_))))
}

fn admitted_imports(file: &syn::File, owner: Owner) -> bool {
    let mut required = vec!["Object", "Context", "DatabaseConnection", owner.service()];
    if owner == Owner::Page {
        required.push("TransactionalEventBus");
    }
    if !required.iter().all(|name| {
        file.items.iter().any(|item| {
            matches!(item, Item::Use(import) if !conditional_attributes(&import.attrs)
            && expected_import(&import.tree, name, owner))
        })
    }) {
        return false;
    }
    let mut roots = vec![
        "async_graphql",
        "Object",
        "Context",
        "Error",
        "FieldError",
        "DatabaseConnection",
        owner.service(),
    ];
    if owner == Owner::Page {
        roots.push("TransactionalEventBus");
    }
    roots.iter().all(|name| {
        let mut budget = 1024;
        !file.items.iter().any(|item| match item {
            Item::Mod(item) => item.ident == *name,
            Item::Struct(item) => item.ident == *name,
            Item::Enum(item) => item.ident == *name,
            Item::Type(item) => item.ident == *name,
            Item::Trait(item) => item.ident == *name,
            Item::Union(item) => item.ident == *name,
            Item::ExternCrate(item) => item
                .rename
                .as_ref()
                .is_some_and(|(_, alias)| alias == *name),
            Item::Use(import) => {
                !((expected_import(&import.tree, name, owner)
                    || read_dto_glob(&import.tree, owner))
                    && !conditional_attributes(&import.attrs))
                    && super::super::super::rust_patterns::imports_possible_root_shadow(
                        &import.tree,
                        name,
                        &mut budget,
                    )
            }
            _ => false,
        })
    })
}

fn method<'a>(expr: &'a Expr, name: &str, arity: usize) -> Option<&'a syn::ExprMethodCall> {
    let Expr::MethodCall(call) = direct(expr)? else {
        return None;
    };
    (call.method == name && call.args.len() == arity && call.turbofish.is_none()).then_some(call)
}

fn context_data(expr: &Expr, expected: &str) -> bool {
    let Some(Expr::Try(propagate)) = direct(expr) else {
        return false;
    };
    let Some(Expr::MethodCall(data)) = direct(&propagate.expr) else {
        return false;
    };
    data.method == "data"
        && data.args.is_empty()
        && ident(&data.receiver).is_some_and(|name| name == "ctx")
        && data.turbofish.as_ref().is_some_and(|args| {
            args.args.len() == 1
                && matches!(args.args.first(), Some(syn::GenericArgument::Type(Type::Path(ty)))
                if ty.qself.is_none() && ty.path.is_ident(expected))
        })
}

fn db_context(expr: &Expr) -> bool {
    context_data(expr, "DatabaseConnection")
}

fn constructor(expr: &Expr, owner: Owner) -> bool {
    let expr = if owner == Owner::Artifact {
        // The actual artifact builder's with_cache returns Self.
        method(expr, "with_cache", 1).map_or(expr, |call| call.receiver.as_ref())
    } else {
        expr
    };
    let Some(Expr::Call(call)) = direct(expr) else {
        return false;
    };
    let Some(Expr::Path(path)) = direct(&call.func) else {
        return false;
    };
    if path.qself.is_some()
        || !path_matches(&path.path, &[owner.service(), "new"])
        || path
            .path
            .segments
            .iter()
            .any(|part| !part.arguments.is_empty())
        || call.args.len() != if owner == Owner::Page { 2 } else { 1 }
    {
        return false;
    }
    let Some(clone) = method(&call.args[0], "clone", 0) else {
        return false;
    };
    if owner.needs_db() {
        ident(&clone.receiver).is_some_and(|name| name == "db")
            && (owner != Owner::Page
                || method(&call.args[1], "clone", 0).is_some_and(|bus| {
                    ident(&bus.receiver).is_some_and(|name| name == "event_bus")
                }))
    } else {
        db_context(&clone.receiver)
    }
}

fn local<'a>(statement: &'a Stmt, name: &str) -> Option<&'a Expr> {
    let Stmt::Local(local) = statement else {
        return None;
    };
    let init = local.init.as_ref()?;
    (!conditional_attributes(&local.attrs)
        && binding(&local.pat).is_some_and(|binding| binding == name)
        && init.diverge.is_none())
    .then_some(&init.expr)
}

struct Shadows {
    owner: Owner,
    found: bool,
}
impl Shadows {
    fn relevant(&self, name: &syn::Ident) -> bool {
        (self.owner == Owner::Page && (name == "event_bus" || name == "TransactionalEventBus"))
            || [
                "service",
                "db",
                "ctx",
                "async_graphql",
                "Object",
                "Context",
                "Error",
                "FieldError",
                "DatabaseConnection",
                self.owner.service(),
            ]
            .iter()
            .any(|expected| name == *expected)
    }
}
impl<'ast> Visit<'ast> for Shadows {
    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        self.found |= self.relevant(&pat.ident);
        visit::visit_pat_ident(self, pat);
    }
    fn visit_item(&mut self, _: &'ast Item) {
        self.found = true;
    }
    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        let mut pending = vec![mac.tokens.clone().into_iter()];
        while let Some(iter) = pending.last_mut() {
            match iter.next() {
                Some(proc_macro2::TokenTree::Ident(name)) if self.relevant(&name) => {
                    self.found = true;
                    return;
                }
                Some(proc_macro2::TokenTree::Group(group)) => {
                    pending.push(group.stream().into_iter())
                }
                Some(_) => {}
                None => {
                    pending.pop();
                }
            }
        }
    }
}

struct Candidate<'a> {
    owner: Owner,
    local_service: bool,
    symbols: &'a Symbols,
    lines: Vec<usize>,
}
impl Candidate<'_> {
    fn awaited_result<'a>(&self, expr: &'a Expr) -> Option<&'a syn::ExprMethodCall> {
        let Expr::Await(wait) = direct(expr)? else {
            return None;
        };
        let Expr::MethodCall(call) = direct(&wait.base)? else {
            return None;
        };
        let arity = self.owner.arity(&call.method)?;
        (call.args.len() == arity
            && call.turbofish.is_none()
            && (constructor(&call.receiver, self.owner)
                || (self.owner.supports_local()
                    && self.local_service
                    && ident(&call.receiver).is_some_and(|name| name == "service"))))
        .then_some(call)
    }

    fn slug_join(&self, expr: &Expr) -> bool {
        if self.owner != Owner::Page {
            return false;
        }
        let Some(Expr::If(branch)) = direct(expr) else {
            return false;
        };
        let Some(Expr::Call(condition)) = direct(&branch.cond) else {
            return false;
        };
        if !(direct(&condition.func)
            .and_then(ident)
            .is_some_and(|name| name == "can_read_non_public_pages")
            && condition.args.len() == 1)
        {
            return false;
        }
        let [Stmt::Expr(then_call, None)] = branch.then_branch.stmts.as_slice() else {
            return false;
        };
        let Some((_, other)) = &branch.else_branch else {
            return false;
        };
        let Expr::Block(other) = other.as_ref() else {
            return false;
        };
        if other.label.is_some() || conditional_attributes(&other.attrs) {
            return false;
        }
        let [channel, Stmt::Expr(else_call, None)] = other.block.stmts.as_slice() else {
            return false;
        };
        let Some(Expr::Call(channel)) = local(channel, "channel_slug").and_then(direct) else {
            return false;
        };
        if !(direct(&channel.func)
            .and_then(ident)
            .is_some_and(|name| name == "public_channel_slug")
            && channel.args.len() == 1
            && channel
                .args
                .first()
                .and_then(ident)
                .is_some_and(|name| name == "ctx"))
        {
            return false;
        }
        self.awaited_result(then_call)
            .is_some_and(|call| call.method == "get_by_slug_with_locale_fallback")
            && self
                .awaited_result(else_call)
                .is_some_and(|call| call.method == "get_public_by_slug_with_locale_fallback")
    }

    fn result(&self, expr: &Expr) -> bool {
        // A single success-value Result::map does not transform the PagesError.
        let expr = method(expr, "map", 1).map_or(expr, |call| call.receiver.as_ref());
        self.awaited_result(expr).is_some() || self.slug_join(expr)
    }
}
impl<'ast> Visit<'ast> for Candidate<'_> {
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
    fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
    fn visit_expr_async(&mut self, _: &'ast syn::ExprAsync) {}
    fn visit_expr_match(&mut self, matched: &'ast syn::ExprMatch) {
        // The public page lookup explicitly conceals not-found/forbidden
        // variants. Only its unqualified raw catch-all arm is a candidate.
        if self.owner == Owner::Page
            && self
                .awaited_result(&matched.expr)
                .is_some_and(|call| call.method == "get_with_locale_fallback")
        {
            for arm in &matched.arms {
                let syn::Pat::TupleStruct(pattern) = &arm.pat else {
                    continue;
                };
                if conditional_attributes(&arm.attrs)
                    || conditional_attributes(&pattern.attrs)
                    || pattern.qself.is_some()
                    || !pattern.path.is_ident("Err")
                    || pattern.elems.len() != 1
                {
                    continue;
                }
                if let Some(error) = pattern.elems.first().and_then(binding)
                    && let Some(sink) = sink_call(&arm.body)
                    && self.symbols.sink(sink).is_some()
                    && sink
                        .args
                        .first()
                        .is_some_and(|arg| raw_argument(arg, error))
                {
                    self.lines.push(sink.span().start().line);
                }
            }
        }
        visit::visit_expr_match(self, matched);
    }
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if call.method == "map_err"
            && call.args.len() == 1
            && call.turbofish.is_none()
            && self.result(&call.receiver)
            && let Some(Expr::Closure(closure)) = call.args.first().and_then(direct)
            && closure.asyncness.is_none()
            && closure.inputs.len() == 1
            && let Some(error) = closure.inputs.first().and_then(binding)
            && let Some(sink) = sink_call(&closure.body)
            && self.symbols.sink(sink).is_some()
            && sink
                .args
                .first()
                .is_some_and(|arg| raw_argument(arg, error))
        {
            self.lines.push(sink.span().start().line);
        }
        visit::visit_expr_method_call(self, call);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Inputs {
    Context,
    Parameters,
}

fn typed_parameter(sig: &syn::Signature, name: &str, kind: &str) -> bool {
    sig.inputs.iter().any(|arg| matches!(arg, syn::FnArg::Typed(arg)
        if !conditional_attributes(&arg.attrs) && binding(&arg.pat).is_some_and(|binding| binding == name)
            && matches!(&*arg.ty, Type::Reference(reference) if reference.mutability.is_none()
                && matches!(&*reference.elem, Type::Path(ty) if ty.qself.is_none() && ty.path.is_ident(kind)))))
}

fn unique_local(stmts: &[Stmt], name: &str, check: impl Fn(&Expr) -> bool) -> Option<usize> {
    let mut candidates = stmts
        .iter()
        .enumerate()
        .filter(|(_, stmt)| local(stmt, name).is_some_and(&check));
    let (index, _) = candidates.next()?;
    candidates.next().is_none().then_some(index)
}

fn resolver_parts(
    sig: &syn::Signature,
    block: &syn::Block,
    attrs: &[syn::Attribute],
    owner: Owner,
    symbols: &Symbols,
    inputs: Inputs,
) -> Vec<usize> {
    if is_test_item(attrs)
        || conditional_attributes(attrs)
        || sig.asyncness.is_none()
        || !sig.generics.params.is_empty()
        || !(if inputs == Inputs::Context {
            admitted_graphql_context(sig, true)
        } else {
            typed_parameter(sig, "db", "DatabaseConnection")
                && typed_parameter(sig, "event_bus", "TransactionalEventBus")
        })
    {
        return Vec::new();
    }
    let stmts = &block.stmts;
    let db_index = if inputs == Inputs::Context && owner.needs_db() {
        let Some(index) = unique_local(stmts, "db", db_context) else {
            return Vec::new();
        };
        Some(index)
    } else {
        None
    };
    let bus_index = if inputs == Inputs::Context && owner == Owner::Page {
        let Some(index) = unique_local(stmts, "event_bus", |expr| {
            context_data(expr, "TransactionalEventBus")
        }) else {
            return Vec::new();
        };
        Some(index)
    } else {
        None
    };
    let ready_index = db_index.max(bus_index);
    let mut service_candidates = stmts.iter().enumerate().filter(|(index, stmt)| {
        owner.supports_local()
            && ready_index.is_none_or(|ready| *index > ready)
            && local(stmt, "service").is_some_and(|expr| constructor(expr, owner))
    });
    let service_index = service_candidates.next().map(|(index, _)| index);
    if service_candidates.next().is_some() {
        return Vec::new();
    }
    let mut shadow = Shadows {
        owner,
        found: false,
    };
    for (index, stmt) in stmts.iter().enumerate() {
        if Some(index) != db_index && Some(index) != bus_index && Some(index) != service_index {
            shadow.visit_stmt(stmt);
            if shadow.found {
                return Vec::new();
            }
        }
    }
    let mut candidate = Candidate {
        owner,
        local_service: false,
        symbols,
        lines: Vec::new(),
    };
    for (index, statement) in stmts.iter().enumerate() {
        if ready_index.is_none_or(|ready| index > ready) {
            candidate.local_service = service_index.is_some_and(|service| index > service);
            candidate.visit_stmt(statement);
        }
    }
    candidate.lines
}

pub(super) fn scan(path: &std::path::Path, file: &syn::File, symbols: &Symbols) -> Vec<usize> {
    let owner = if path.ends_with("crates/modules/rustok-pages/src/graphql/scenario_baseline.rs") {
        Owner::Scenario
    } else if path.ends_with("crates/modules/rustok-pages/src/graphql/templates.rs") {
        Owner::Template
    } else if path.ends_with("crates/modules/rustok-pages/src/graphql/symbols.rs") {
        Owner::Symbol
    } else if path.ends_with("crates/modules/rustok-pages/src/graphql/query.rs") {
        Owner::Page
    } else {
        return Vec::new();
    };
    if !admitted_imports(file, owner) {
        return Vec::new();
    }
    let mut lines = Vec::new();
    for item in &file.items {
        if let Item::Fn(function) = item
            && owner == Owner::Page
        {
            if function.sig.ident == "list_public_visible_pages" {
                lines.extend(resolver_parts(
                    &function.sig,
                    &function.block,
                    &function.attrs,
                    owner,
                    symbols,
                    Inputs::Parameters,
                ));
            } else if function.sig.ident == "published_landing"
                && admitted_imports(file, Owner::Artifact)
            {
                lines.extend(resolver_parts(
                    &function.sig,
                    &function.block,
                    &function.attrs,
                    Owner::Artifact,
                    symbols,
                    Inputs::Context,
                ));
            }
            continue;
        }
        let Item::Impl(implementation) = item else {
            continue;
        };
        if conditional_attributes(&implementation.attrs)
            || implementation.trait_.is_some()
            || !implementation.generics.params.is_empty()
            || !implementation
                .attrs
                .iter()
                .any(|attr| attr.path().is_ident("Object"))
            || !matches!(implementation.self_ty.as_ref(), Type::Path(ty) if ty.qself.is_none()
                && ty.path.get_ident().is_some_and(|name| owner.root(name)))
        {
            continue;
        }
        for item in &implementation.items {
            if let syn::ImplItem::Fn(method) = item {
                lines.extend(resolver_parts(
                    &method.sig,
                    &method.block,
                    &method.attrs,
                    owner,
                    symbols,
                    Inputs::Context,
                ));
            }
        }
    }
    lines
}
