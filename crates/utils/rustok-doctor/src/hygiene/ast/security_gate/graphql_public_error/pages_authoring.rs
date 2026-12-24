//! Selected Pages authoring services wrap database failures in PagesError.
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
}

impl Owner {
    fn service(self) -> &'static str {
        match self {
            Self::Scenario => "PageBuilderScenarioBaselineService",
            Self::Template => "PageTemplateService",
            Self::Symbol => "SiteSymbolService",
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
            _ => None,
        }
    }
}

fn expected_import(tree: &syn::UseTree, root: &str, owner: Owner) -> bool {
    match root {
        "Object" | "Context" | "Error" | "FieldError" => imports(tree, &["async_graphql", root]),
        "DatabaseConnection" => imports(tree, &["sea_orm", root]),
        name if name == owner.service() => imports(tree, &["crate", name]),
        _ => false,
    }
}

fn admitted_imports(file: &syn::File, owner: Owner) -> bool {
    let required = ["Object", "Context", "DatabaseConnection", owner.service()];
    if !required.iter().all(|name| {
        file.items.iter().any(|item| {
            matches!(item, Item::Use(import) if !conditional_attributes(&import.attrs)
            && expected_import(&import.tree, name, owner))
        })
    }) {
        return false;
    }
    [
        "async_graphql",
        "Object",
        "Context",
        "Error",
        "FieldError",
        "DatabaseConnection",
        owner.service(),
    ]
    .iter()
    .all(|name| {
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
                !(expected_import(&import.tree, name, owner)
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

fn db_context(expr: &Expr) -> bool {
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
                if ty.qself.is_none() && ty.path.is_ident("DatabaseConnection"))
        })
}

fn constructor(expr: &Expr, owner: Owner) -> bool {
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
        || call.args.len() != 1
    {
        return false;
    }
    let Some(clone) = method(&call.args[0], "clone", 0) else {
        return false;
    };
    if owner == Owner::Scenario {
        ident(&clone.receiver).is_some_and(|name| name == "db")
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
        [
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
    fn result(&self, expr: &Expr) -> bool {
        // A single success-value Result::map does not transform the PagesError.
        let expr = method(expr, "map", 1).map_or(expr, |call| call.receiver.as_ref());
        let Some(Expr::Await(wait)) = direct(expr) else {
            return false;
        };
        let Some(Expr::MethodCall(call)) = direct(&wait.base) else {
            return false;
        };
        let Some(arity) = self.owner.arity(&call.method) else {
            return false;
        };
        call.args.len() == arity
            && call.turbofish.is_none()
            && if self.owner == Owner::Scenario {
                self.local_service && ident(&call.receiver).is_some_and(|name| name == "service")
                    || constructor(&call.receiver, self.owner)
            } else {
                constructor(&call.receiver, self.owner)
            }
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

fn resolver(method: &syn::ImplItemFn, owner: Owner, symbols: &Symbols) -> Vec<usize> {
    if is_test_item(&method.attrs)
        || conditional_attributes(&method.attrs)
        || method.sig.asyncness.is_none()
        || !method.sig.generics.params.is_empty()
        || !admitted_graphql_context(&method.sig, true)
    {
        return Vec::new();
    }
    let stmts = &method.block.stmts;
    let db_index = if owner == Owner::Scenario {
        let mut candidates = stmts
            .iter()
            .enumerate()
            .filter(|(_, stmt)| local(stmt, "db").is_some_and(db_context));
        let Some((index, _)) = candidates.next() else {
            return Vec::new();
        };
        if candidates.next().is_some() {
            return Vec::new();
        }
        Some(index)
    } else {
        None
    };
    let mut service_candidates = stmts.iter().enumerate().filter(|(index, stmt)| {
        db_index.is_some_and(|db| *index > db)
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
        if Some(index) != db_index && Some(index) != service_index {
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
        if db_index.is_none_or(|db| index > db) {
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
    } else {
        return Vec::new();
    };
    if !admitted_imports(file, owner) {
        return Vec::new();
    }
    let mut lines = Vec::new();
    for item in &file.items {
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
                lines.extend(resolver(method, owner, symbols));
            }
        }
    }
    lines
}
