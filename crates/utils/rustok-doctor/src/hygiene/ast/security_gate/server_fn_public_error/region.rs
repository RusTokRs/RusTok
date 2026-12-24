//! Exact Region admin service binding and default server error propagation.
use super::super::imports;
use super::{
    binding, conditional_attributes, direct, endpoint, endpoint_result, ident, imported_names,
    path_matches, ssr_block, ssr_only, tail, unshadowed,
};
use std::collections::BTreeSet;
use syn::visit::{self, Visit};
use syn::{Expr, Item, Stmt, Type};

fn path(expr: &Expr, names: &[&str]) -> bool {
    matches!(direct(expr), Some(Expr::Path(path)) if path.qself.is_none()
        && path_matches(&path.path, names)
        && path.path.segments.iter().all(|part| part.arguments.is_empty()))
}

fn method<'a>(expr: &'a Expr, name: &str, count: usize) -> Option<&'a syn::ExprMethodCall> {
    let Expr::MethodCall(call) = direct(expr)? else {
        return None;
    };
    (call.method == name && call.args.len() == count && call.turbofish.is_none()).then_some(call)
}

fn statement_expr(stmt: &Stmt) -> Option<&Expr> {
    match stmt {
        Stmt::Local(local) if !conditional_attributes(&local.attrs) => {
            let init = local.init.as_ref()?;
            init.diverge.is_none().then_some(init.expr.as_ref())
        }
        Stmt::Expr(expr, _) => Some(expr),
        _ => None,
    }
}

#[derive(Default)]
struct Bindings {
    service: usize,
    owner_imports: usize,
    competing: bool,
}

impl<'ast> Visit<'ast> for Bindings {
    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        if pat.ident == "service" {
            self.service += 1;
        }
        self.competing |= pat.ident == "RegionService" || pat.ident == "rustok_region";
        visit::visit_pat_ident(self, pat);
    }

    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        let mut names = BTreeSet::new();
        if conditional_attributes(&item.attrs)
            || !imported_names(&item.tree, &mut names)
            || names.contains("rustok_region")
            || names.contains("service")
        {
            self.competing = true;
        }
        if names.contains("RegionService") {
            self.owner_imports += 1;
            self.competing |= !imports(&item.tree, &["rustok_region", "RegionService"]);
        }
    }
}

fn service_local(block: &syn::Block, function: &syn::ItemFn) -> Option<usize> {
    if !unshadowed(function, &function.sig.ident, true)
        || !block.stmts.iter().any(|stmt| {
            matches!(stmt, Stmt::Item(Item::Use(item))
                if imports(&item.tree, &["rustok_region", "RegionService"]))
        })
    {
        return None;
    }
    let mut bindings = Bindings::default();
    bindings.visit_signature(&function.sig);
    bindings.visit_block(block);
    if bindings.competing || bindings.owner_imports != 1 || bindings.service != 1 {
        return None;
    }
    block.stmts.iter().position(|stmt| {
        matches!(stmt, Stmt::Local(local)
            if binding(&local.pat).is_some_and(|name| name == "service")
            && statement_expr(stmt).and_then(direct).is_some_and(|expr|
                matches!(expr, Expr::Call(call) if path(&call.func, &["RegionService", "new"])
                    && call.args.len() == 1)))
    })
}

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

fn raw_call(expr: &Expr, service: &str, expected: &[(&str, usize)]) -> Option<usize> {
    let Expr::Try(propagate) = direct(expr)? else {
        return None;
    };
    let mapped = method(&propagate.expr, "map_err", 1)?;
    if !path(mapped.args.first()?, &["ServerFnError", "new"]) {
        return None;
    }
    let Expr::Await(wait) = direct(&mapped.receiver)? else {
        return None;
    };
    let Expr::MethodCall(call) = direct(&wait.base)? else {
        return None;
    };
    (call.turbofish.is_none()
        && ident(direct(&call.receiver)?).is_some_and(|name| name == service)
        && expected
            .iter()
            .any(|(name, arity)| call.method == *name && call.args.len() == *arity))
    .then_some(mapped.method.span().start().line)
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
            .filter_map(|expr| raw_call(expr, "region_service", &[("get_region", 4)]))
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
        let Some(index) = service_local(block, function) else {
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
            ) {
                selected.insert(line);
            }
            if let Some(line) = list_projection(expr)
                .and_then(|expr| raw_call(expr, "service", &[("list_regions", 3)]))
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
