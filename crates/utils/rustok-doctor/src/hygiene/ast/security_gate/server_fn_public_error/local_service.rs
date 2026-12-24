//! Shared bounded local service proof for explicitly reviewed SSR owners.
use super::super::imports;
use super::{
    binding, conditional_attributes, direct, ident, imported_names, path_matches, raw_message,
    unshadowed,
};
use std::collections::BTreeSet;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Expr, Item, Pat, Stmt};

pub(super) fn path(expr: &Expr, names: &[&str]) -> bool {
    matches!(direct(expr), Some(Expr::Path(path)) if path.qself.is_none()
        && path_matches(&path.path, names)
        && path.path.segments.iter().all(|part| part.arguments.is_empty()))
}

pub(super) fn method<'a>(
    expr: &'a Expr,
    name: &str,
    count: usize,
) -> Option<&'a syn::ExprMethodCall> {
    let Expr::MethodCall(call) = direct(expr)? else {
        return None;
    };
    (call.method == name && call.args.len() == count && call.turbofish.is_none()).then_some(call)
}

pub(super) fn statement_expr(stmt: &Stmt) -> Option<&Expr> {
    match stmt {
        Stmt::Local(local) if !conditional_attributes(&local.attrs) => {
            let init = local.init.as_ref()?;
            init.diverge.is_none().then_some(init.expr.as_ref())
        }
        Stmt::Expr(expr, _) => Some(expr),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Owner {
    Region,
    Brand,
}

impl Owner {
    fn root(self) -> &'static str {
        match self {
            Self::Region => "rustok_region",
            Self::Brand => "rustok_brand",
        }
    }
    fn service(self) -> &'static str {
        match self {
            Self::Region => "RegionService",
            Self::Brand => "BrandService",
        }
    }
    fn constructor(self, expr: &Expr) -> bool {
        let base = if self == Self::Brand {
            if let Some(bus) = method(expr, "with_event_bus", 2) {
                let Some(logo) = method(&bus.receiver, "with_logo_provider", 1) else {
                    return false;
                };
                &logo.receiver
            } else {
                expr
            }
        } else {
            expr
        };
        matches!(direct(base), Some(Expr::Call(call))
            if path(&call.func, &[self.service(), "new"]) && call.args.len() == 1)
    }
}

struct Bindings {
    owner: Owner,
    trait_imports: usize,
    service: usize,
    owner_imports: usize,
    competing: bool,
}

impl<'ast> Visit<'ast> for Bindings {
    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        if pat.ident == "service" {
            self.service += 1;
        }
        self.competing |= pat.ident == self.owner.service()
            || pat.ident == self.owner.root()
            || (self.owner == Owner::Brand && pat.ident == "BrandPort");
        visit::visit_pat_ident(self, pat);
    }

    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        let mut names = BTreeSet::new();
        if conditional_attributes(&item.attrs)
            || !imported_names(&item.tree, &mut names)
            || names.contains(self.owner.root())
            || names.contains("service")
        {
            self.competing = true;
        }
        if names.contains(self.owner.service()) {
            self.owner_imports += 1;
            self.competing |= !imports(&item.tree, &[self.owner.root(), self.owner.service()]);
        }
        if self.owner == Owner::Brand {
            // BrandPort is the private owner API returning BrandResult, not
            // the similarly named public port returning a sanitized PortError.
            if names.contains("BrandPort") {
                self.trait_imports += 1;
            }
            self.competing |= names.iter().any(|name| {
                let root = match name.as_str() {
                    "BrandPort" | "BrandService" | "BrandFilter" | "CreateBrandInput"
                    | "UpdateBrandInput" => "rustok_brand",
                    "AuthContext" | "HostRuntimeContext" | "TenantContext" => "rustok_api",
                    "expect_context" => return !imports(&item.tree, &["leptos", "prelude", name]),
                    _ => return true,
                };
                !imports(&item.tree, &[root, name])
            });
        }
    }
}

pub(super) fn service_local(
    block: &syn::Block,
    function: &syn::ItemFn,
    owner: Owner,
) -> Option<usize> {
    if !unshadowed(function, &function.sig.ident, true)
        || !block.stmts.iter().any(|stmt| {
            matches!(stmt, Stmt::Item(Item::Use(item))
                if imports(&item.tree, &[owner.root(), owner.service()]))
        })
    {
        return None;
    }
    if owner == Owner::Brand && !block.stmts.iter().any(|stmt| {
        matches!(stmt, Stmt::Item(Item::Use(item)) if imports(&item.tree, &["rustok_brand", "BrandPort"]))
    }) {
        return None;
    }
    let mut bindings = Bindings {
        owner,
        service: 0,
        owner_imports: 0,
        trait_imports: 0,
        competing: false,
    };
    bindings.visit_signature(&function.sig);
    bindings.visit_block(block);
    if bindings.competing
        || bindings.owner_imports != 1
        || bindings.service != 1
        || (owner == Owner::Brand && bindings.trait_imports != 1)
    {
        return None;
    }
    block.stmts.iter().position(|stmt| {
        matches!(stmt, Stmt::Local(local)
            if binding(&local.pat).is_some_and(|name| name == "service")
            && statement_expr(stmt).and_then(direct).is_some_and(|expr|
                owner.constructor(expr)))
    })
}

pub(super) fn raw_closure(expr: &Expr) -> bool {
    let Some(Expr::Closure(closure)) = direct(expr) else {
        return false;
    };
    if !closure.attrs.is_empty()
        || closure.asyncness.is_some()
        || closure.constness.is_some()
        || closure.lifetimes.is_some()
        || closure.inputs.len() != 1
        || !matches!(closure.output, syn::ReturnType::Default)
    {
        return false;
    }
    let Some(parameter) = closure.inputs.first().and_then(binding) else {
        return false;
    };
    let Some(Expr::Call(call)) = direct(&closure.body) else {
        return false;
    };
    path(&call.func, &["ServerFnError", "new"])
        && call.args.len() == 1
        && call
            .args
            .first()
            .is_some_and(|arg| raw_message(arg, parameter))
}

pub(super) fn awaited_method(expr: &Expr) -> Option<&syn::ExprMethodCall> {
    let Expr::Await(wait) = direct(expr)? else {
        return None;
    };
    let Expr::MethodCall(call) = direct(&wait.base)? else {
        return None;
    };
    call.turbofish.is_none().then_some(call)
}

pub(super) fn raw_mapped(
    expr: &Expr,
    admits: impl Fn(&syn::ExprMethodCall) -> bool,
    raw: impl Fn(&Expr) -> bool,
) -> Option<usize> {
    let Expr::Try(propagate) = direct(expr)? else {
        return None;
    };
    let mapped = method(&propagate.expr, "map_err", 1)?;
    if !raw(mapped.args.first()?) {
        return None;
    }
    admits(awaited_method(&mapped.receiver)?).then_some(mapped.method.span().start().line)
}

pub(super) fn raw_call(
    expr: &Expr,
    service: &str,
    expected: &[(&str, usize)],
    raw: impl Fn(&Expr) -> bool,
) -> Option<usize> {
    raw_mapped(
        expr,
        |call| {
            direct(&call.receiver)
                .and_then(ident)
                .is_some_and(|name| name == service)
                && expected
                    .iter()
                    .any(|(name, arity)| call.method == *name && call.args.len() == *arity)
        },
        raw,
    )
}

pub(super) fn returned_errors(
    expr: &Expr,
    admits: impl Fn(&syn::ExprMethodCall) -> bool,
) -> Vec<usize> {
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
