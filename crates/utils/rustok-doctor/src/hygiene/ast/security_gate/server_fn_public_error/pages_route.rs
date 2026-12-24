//! Explicit public Pages route-decision SSR boundary, not arbitrary loop dataflow.
use super::local_service::{
    constructor, direct_constructor, path, raw_closure, raw_mapped, returned_errors,
    statement_expr, storefront_scope, tenant_lookup,
};
use super::{binding, direct, endpoint, ssr_block, unshadowed};
use std::collections::BTreeSet;
use syn::{Expr, Item, Stmt};

const OWNERS: &[(&str, &str)] = &[
    ("rustok_pages", "PageRouteService"),
    ("rustok_pages", "PageService"),
    ("rustok_pages", "PageBuilderArtifactService"),
    ("rustok_tenant", "TenantService"),
];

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
        if !storefront_scope(function, block, OWNERS, Some("route_service")) {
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
