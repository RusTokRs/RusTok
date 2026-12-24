//! Explicit public Pages route-decision SSR boundary, not arbitrary loop dataflow.
use super::super::imports;
use super::local_service::{awaited_method, path, raw_closure, raw_mapped, statement_expr};
use super::{
    binding, conditional_attributes, direct, endpoint, imported_names, raw_message, ssr_block,
    unshadowed,
};
use std::collections::BTreeSet;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Expr, Item, Pat, Stmt};

const OWNERS: &[(&str, &str)] = &[
    ("rustok_pages", "PageRouteService"),
    ("rustok_pages", "PageService"),
    ("rustok_pages", "PageBuilderArtifactService"),
    ("rustok_tenant", "TenantService"),
];

#[derive(Default)]
struct Bindings {
    imports: BTreeSet<String>,
    route_service: usize,
    competing: bool,
}

impl<'ast> Visit<'ast> for Bindings {
    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        if pat.ident == "route_service" {
            self.route_service += 1;
        }
        self.competing |= pat.ident == "Err"
            || OWNERS
                .iter()
                .any(|(root, name)| pat.ident == *root || pat.ident == *name);
        visit::visit_pat_ident(self, pat);
    }

    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        let mut names = BTreeSet::new();
        if conditional_attributes(&item.attrs)
            || !imported_names(&item.tree, &mut names)
            || names.contains("route_service")
            || names.contains("Err")
            || OWNERS.iter().any(|(root, _)| names.contains(*root))
        {
            self.competing = true;
        }
        for (root, owner) in OWNERS {
            if names.contains(*owner) {
                self.competing |= !imports(&item.tree, &[root, owner])
                    || !self.imports.insert((*owner).to_owned());
            }
        }
    }
}

fn constructor(expr: &Expr, name: &str, arity: usize) -> bool {
    matches!(direct(expr), Some(Expr::Call(call))
        if path(&call.func, &[name, "new"]) && call.args.len() == arity)
}

fn direct_constructor(
    call: &syn::ExprMethodCall,
    owner: &str,
    ctor_arity: usize,
    name: &str,
    arity: usize,
) -> bool {
    call.method == name
        && call.args.len() == arity
        && constructor(&call.receiver, owner, ctor_arity)
}

fn returned_errors(expr: &Expr, admits: impl Fn(&syn::ExprMethodCall) -> bool) -> Vec<usize> {
    let Some(Expr::Match(matched)) = direct(expr) else {
        return Vec::new();
    };
    if !awaited_method(&matched.expr).is_some_and(admits) {
        return Vec::new();
    }
    matched
        .arms
        .iter()
        .filter_map(|arm| {
            if !arm.attrs.is_empty() {
                return None;
            }
            let Pat::TupleStruct(pattern) = &arm.pat else {
                return None;
            };
            if !pattern.attrs.is_empty()
                || pattern.qself.is_some()
                || !pattern.path.is_ident("Err")
                || pattern.elems.len() != 1
            {
                return None;
            }
            let error = binding(pattern.elems.first()?)?;
            // An explicit endpoint return, rather than a local Result from the
            // loop or a closure with a different return boundary.
            let Expr::Return(ret) = arm.body.as_ref() else {
                return None;
            };
            if !ret.attrs.is_empty() {
                return None;
            }
            let Expr::Call(result) = direct(ret.expr.as_deref()?)? else {
                return None;
            };
            if !path(&result.func, &["Err"]) || result.args.len() != 1 {
                return None;
            }
            let Expr::Call(call) = direct(result.args.first()?)? else {
                return None;
            };
            (path(&call.func, &["ServerFnError", "new"])
                && call.args.len() == 1
                && call.args.first().is_some_and(|arg| raw_message(arg, error)))
            .then_some(call.span().start().line)
        })
        .collect()
}

fn tenant_lookup(expr: &Expr) -> Vec<usize> {
    let Some(Expr::If(branch)) = direct(expr) else {
        return Vec::new();
    };
    let Some((_, otherwise)) = &branch.else_branch else {
        return Vec::new();
    };
    let Expr::Block(block) = otherwise.as_ref() else {
        return Vec::new();
    };
    if !block.attrs.is_empty() || block.label.is_some() {
        return Vec::new();
    }
    block
        .block
        .stmts
        .iter()
        .filter_map(statement_expr)
        .filter_map(|expr| {
            raw_mapped(
                expr,
                |call| direct_constructor(call, "TenantService", 1, "get_tenant_by_slug", 1),
                |arg| path(arg, &["ServerFnError", "new"]),
            )
        })
        .collect()
}

pub(super) fn lines(file: &syn::File) -> Vec<usize> {
    let mut selected = BTreeSet::new();
    for item in &file.items {
        let Item::Fn(function) = item else { continue };
        if function.sig.ident != "storefront_page_route_native"
            || !endpoint(function, false)
            || !unshadowed(function, &function.sig.ident, true)
        {
            continue;
        }
        let Some(block) = ssr_block(function) else {
            continue;
        };
        if !OWNERS.iter().all(|(root, owner)| {
            block.stmts.iter().any(|stmt|
            matches!(stmt, Stmt::Item(Item::Use(item)) if imports(&item.tree, &[root, owner])))
        }) {
            continue;
        }
        let mut scope = Bindings::default();
        scope.visit_signature(&function.sig);
        scope.visit_block(block);
        if scope.competing || scope.imports.len() != OWNERS.len() || scope.route_service != 1 {
            continue;
        }
        let mut route_bound = false;
        for stmt in &block.stmts {
            if let Stmt::Local(local) = stmt
                && binding(&local.pat).is_some_and(|name| name == "route_service")
                && statement_expr(stmt).is_some_and(|expr| constructor(expr, "PageRouteService", 1))
            {
                route_bound = true;
            }
            let Some(expr) = statement_expr(stmt) else {
                continue;
            };
            selected.extend(tenant_lookup(expr));
            let Some(Expr::ForLoop(loop_expr)) = direct(expr) else {
                continue;
            };
            if !route_bound
                || !loop_expr.attrs.is_empty()
                || loop_expr.label.is_some()
                || binding(&loop_expr.pat).is_none_or(|name| name != "candidate_locale")
                || !path(&loop_expr.expr, &["locale_candidates"])
            {
                continue;
            }
            for expr in loop_expr.body.stmts.iter().filter_map(statement_expr) {
                selected.extend(returned_errors(expr, |call| {
                    (path(&call.receiver, &["route_service"])
                        && call.method == "resolve"
                        && call.args.len() == 3)
                        || direct_constructor(call, "PageService", 2, "get_with_locale_fallback", 5)
                }));
                if let Some(line) = raw_mapped(
                    expr,
                    |call| {
                        direct_constructor(
                            call,
                            "PageBuilderArtifactService",
                            1,
                            "has_public_bound_artifact_with_fallback",
                            5,
                        )
                    },
                    raw_closure,
                ) {
                    selected.insert(line);
                }
            }
        }
    }
    selected.into_iter().collect()
}
