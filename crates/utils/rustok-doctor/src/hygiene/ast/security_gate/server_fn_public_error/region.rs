//! Exact Region admin service binding and default server error propagation.
use super::local_service::{Owner, method, path, raw_call, service_local, statement_expr};
use super::{
    binding, direct, endpoint, endpoint_result, ident, path_matches, ssr_block, ssr_only, tail,
    unshadowed,
};
use std::collections::BTreeSet;
use syn::visit::{self, Visit};
use syn::{Expr, Item, Type};

// The list endpoint projects successful values through exactly the reviewed
// iterator chain. These are not arbitrary wrappers around a discarded Result.
fn list_projection(expr: &Expr) -> Option<&Expr> {
    let collect = method(expr, "collect", 0)?;
    let map = method(&collect.receiver, "map", 1)?;
    if !path(map.args.first()?, &["map_region_list_item"]) {
        return None;
    }
    Some(&method(&map.receiver, "into_iter", 0)?.receiver)
}

fn raw_constructor(expr: &Expr) -> bool {
    path(expr, &["ServerFnError", "new"])
}

fn helper_lines(function: &syn::ItemFn) -> Option<Vec<usize>> {
    if function.sig.ident != "load_region_detail"
        || function.sig.asyncness.is_none()
        || !endpoint_result(&function.sig.output)
        || !function
            .attrs
            .iter()
            .all(|attr| attr.path().is_ident("doc") || ssr_only(attr))
        || !unshadowed(function, &function.sig.ident, false)
        || function.sig.inputs.len() != 4
    {
        return None;
    }
    let syn::FnArg::Typed(arg) = function.sig.inputs.first()? else {
        return None;
    };
    let name = binding(&arg.pat)?;
    if name != "region_service" {
        return None;
    }
    let Type::Reference(reference) = &*arg.ty else {
        return None;
    };
    if reference.mutability.is_some()
        || !matches!(&*reference.elem, Type::Path(ty) if ty.qself.is_none()
            && path_matches(&ty.path, &["rustok_region", "RegionService"])
            && ty.path.segments.iter().all(|part| part.arguments.is_empty()))
    {
        return None;
    }
    // A second binding anywhere in the helper invalidates the parameter proof.
    let mut shadow = HelperBinding { count: 0 };
    shadow.visit_signature(&function.sig);
    shadow.visit_block(&function.block);
    if shadow.count != 1 {
        return None;
    }
    Some(
        function
            .block
            .stmts
            .iter()
            .filter_map(statement_expr)
            .filter_map(|expr| {
                raw_call(
                    expr,
                    "region_service",
                    &[("get_region", 4)],
                    raw_constructor,
                )
            })
            .collect(),
    )
}

struct HelperBinding {
    count: usize,
}
impl<'ast> Visit<'ast> for HelperBinding {
    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        if pat.ident == "region_service" {
            self.count += 1;
        }
        visit::visit_pat_ident(self, pat);
    }
}

fn returns_helper(block: &syn::Block, helper: &syn::ItemFn, function: &syn::ItemFn) -> bool {
    if !unshadowed(function, &helper.sig.ident, true) {
        return false;
    }
    let Some(Expr::Await(wait)) = tail(block).and_then(direct) else {
        return false;
    };
    let Some(Expr::Call(call)) = direct(&wait.base) else {
        return false;
    };
    call.args.len() == 4
        && path(&call.func, &["load_region_detail"])
        && matches!(call.args.first().and_then(direct), Some(Expr::Reference(reference))
            if reference.mutability.is_none() && ident(&reference.expr).is_some_and(|name| name == "service"))
}

// Called only after the parent's canonical file-level import/declaration checks.
pub(super) fn lines(file: &syn::File, allow_helper: bool) -> Vec<usize> {
    let mut helper = file.items.iter().filter_map(|item| match item {
        Item::Fn(function) if function.sig.ident == "load_region_detail" => Some(function),
        _ => None,
    });
    let helper = helper
        .next()
        .filter(|_| helper.next().is_none() && allow_helper);
    let mut selected = BTreeSet::new();
    for item in &file.items {
        let Item::Fn(function) = item else { continue };
        if !endpoint(function, false) {
            continue;
        }
        let Some(block) = ssr_block(function) else {
            continue;
        };
        let Some(index) = service_local(block, function, Owner::Region) else {
            continue;
        };
        for expr in block.stmts[index + 1..].iter().filter_map(statement_expr) {
            if let Some(line) = raw_call(
                expr,
                "service",
                &[
                    ("create_region", 2),
                    ("update_region", 3),
                    ("list_regions", 3),
                ],
                raw_constructor,
            ) {
                selected.insert(line);
            }
            if let Some(line) = list_projection(expr)
                .and_then(|expr| raw_call(expr, "service", &[("list_regions", 3)], raw_constructor))
            {
                selected.insert(line);
            }
        }
        if let Some(helper) = helper
            && returns_helper(block, helper, function)
            && let Some(lines) = helper_lines(helper)
        {
            selected.extend(lines);
        }
    }
    selected.into_iter().collect()
}
