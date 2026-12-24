//! Two reviewed storefront endpoint owners with visible direct DB result flow.
use super::local_service::{
    constructor, direct_constructor, method, path, raw_call, raw_mapped, statement_expr,
    storefront_scope, tail_errors, tenant_lookup,
};
use super::{binding, direct, endpoint, ssr_block, tail};
use std::collections::BTreeSet;
use syn::{Expr, Item, Pat, Stmt};

#[derive(Clone, Copy)]
pub(super) enum Surface {
    Pages,
    Navigation,
}

impl Surface {
    fn function(self) -> &'static str {
        match self {
            Self::Pages => "storefront_pages_native",
            Self::Navigation => "active_menu_native",
        }
    }

    fn owners(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Pages => &[
                ("rustok_pages", "PageService"),
                ("rustok_pages", "PageBuilderArtifactService"),
                ("rustok_tenant", "TenantService"),
            ],
            Self::Navigation => &[
                ("rustok_navigation", "MenuBindingService"),
                ("rustok_tenant", "TenantService"),
            ],
        }
    }

    fn local(self) -> Option<&'static str> {
        match self {
            Self::Pages => Some("service"),
            Self::Navigation => None,
        }
    }
}

fn raw_constructor(expr: &Expr) -> bool {
    path(expr, &["ServerFnError", "new"])
}

fn landing_lookup(expr: &Expr) -> Vec<usize> {
    let Some(Expr::Match(matched)) = direct(expr) else {
        return Vec::new();
    };
    if !path(&matched.expr, &["selected_page"]) {
        return Vec::new();
    }
    matched
        .arms
        .iter()
        .filter_map(|arm| {
            let Pat::TupleStruct(pattern) = &arm.pat else {
                return None;
            };
            if !arm.attrs.is_empty()
                || !pattern.attrs.is_empty()
                || pattern.qself.is_some()
                || !pattern.path.is_ident("Some")
                || pattern.elems.len() != 1
                || pattern
                    .elems
                    .first()
                    .and_then(binding)
                    .is_none_or(|name| name != "page")
            {
                return None;
            }
            let Expr::Block(block) = arm.body.as_ref() else {
                return None;
            };
            (block.attrs.is_empty() && block.label.is_none()).then_some(&block.block)
        })
        .flat_map(|block| block.stmts.iter().filter_map(statement_expr))
        .filter_map(|expr| {
            let map = method(expr, "map", 1)?;
            if !path(map.args.first()?, &["published_landing"]) {
                return None;
            }
            raw_mapped(
                &map.receiver,
                |call| {
                    call.method == "load_public_bound_artifact_with_fallback"
                        && call.args.len() == 5
                        && method(&call.receiver, "with_cache", 1).is_some_and(|builder| {
                            constructor(&builder.receiver, "PageBuilderArtifactService", 1)
                        })
                },
                raw_constructor,
            )
        })
        .collect()
}

pub(super) fn lines(file: &syn::File, surface: Surface) -> Vec<usize> {
    let mut selected = BTreeSet::new();
    for item in &file.items {
        let Item::Fn(function) = item else { continue };
        if function.sig.ident != surface.function() || !endpoint(function, false) {
            continue;
        }
        let Some(block) = ssr_block(function) else {
            continue;
        };
        if !storefront_scope(function, block, surface.owners(), surface.local()) {
            continue;
        }
        let mut page_bound = false;
        for stmt in &block.stmts {
            let Some(expr) = statement_expr(stmt) else {
                continue;
            };
            selected.extend(tenant_lookup(expr));
            if let Surface::Pages = surface {
                if matches!(stmt, Stmt::Local(local)
                    if binding(&local.pat).is_some_and(|name| name == "service")
                        && constructor(expr, "PageService", 2))
                {
                    page_bound = true;
                    continue;
                }
                if page_bound {
                    if let Some(line) = raw_call(
                        expr,
                        "service",
                        &[
                            ("get_public_by_slug_with_locale_fallback", 6),
                            ("list_public_visible_with_locale_fallback", 4),
                        ],
                        raw_constructor,
                    ) {
                        selected.insert(line);
                    }
                    selected.extend(landing_lookup(expr));
                }
            }
        }
        if let Surface::Navigation = surface
            && let Some(expr) = tail(block)
        {
            selected.extend(tail_errors(expr, |call| {
                direct_constructor(call, "MenuBindingService", 1, "get_active", 5)
            }));
        }
    }
    selected.into_iter().collect()
}
