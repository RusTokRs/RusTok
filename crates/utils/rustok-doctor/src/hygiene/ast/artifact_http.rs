//! Review the platform.http broker's documented direct-request boundary.
//! This is not generic URL taint or DNS-resolution analysis.
use syn::spanned::Spanned;
use syn::{Expr, Item, Pat, Stmt, UseTree};

use super::{AstFinding, Severity};
use crate::catalog::rule::ARTIFACT_HTTP_DIRECT_CLIENT;
use crate::syntax::{conditional_attributes, expression_attributes};

fn path_is(path: &syn::Path, names: &[&str]) -> bool {
    path.segments.len() == names.len()
        && path
            .segments
            .iter()
            .zip(names)
            .all(|(part, name)| part.ident == *name && part.arguments.is_empty())
}

fn path_expr(expr: &Expr, names: &[&str]) -> bool {
    matches!(expr, Expr::Path(path) if path.qself.is_none() && path_is(&path.path, names))
}

fn imports_client(file: &syn::File) -> bool {
    fn client(tree: &UseTree) -> bool {
        match tree {
            UseTree::Name(name) => name.ident == "Client",
            UseTree::Group(group) => group.items.iter().any(client),
            _ => false,
        }
    }
    file.items.iter().any(|item| matches!(item, Item::Use(item)
        if !conditional_attributes(&item.attrs)
            && matches!(&item.tree, UseTree::Path(path) if path.ident == "reqwest" && client(&path.tree))))
}

pub(super) fn redirect_policy(expr: &Expr) -> Option<bool> {
    let Expr::Call(call) = expr else { return None };
    if conditional_attributes(&call.attrs) {
        return None;
    }
    if path_expr(&call.func, &["reqwest", "redirect", "Policy", "none"]) && call.args.is_empty() {
        Some(true)
    } else if (path_expr(&call.func, &["reqwest", "redirect", "Policy", "limited"])
        && matches!(call.args.first(), Some(Expr::Lit(lit)) if matches!(&lit.lit, syn::Lit::Int(value) if value.base10_parse::<usize>().is_ok_and(|v| v > 0)))
        && call.args.len() == 1)
        || (path_expr(&call.func, &["reqwest", "redirect", "Policy", "default"])
            && call.args.is_empty())
    {
        Some(false)
    } else {
        None
    }
}

fn finding(line: usize, proxy_disabled: bool, redirect_disabled: bool) -> Option<AstFinding> {
    let (rule_name, message) = match (proxy_disabled, redirect_disabled) {
        (false, false) => (
            "Artifact HTTP Client Allows Proxies And Redirects",
            "The recognized artifact HTTP client does not disable proxies or redirects; a request may leave the validated destination boundary.",
        ),
        (false, true) => (
            "Artifact HTTP Client Allows Proxies",
            "The recognized artifact HTTP client does not disable proxies; a proxy can independently resolve the validated hostname.",
        ),
        (true, false) => (
            "Artifact HTTP Client Allows Redirects",
            "The recognized artifact HTTP client does not disable redirects; a follow-up request may target an unvalidated destination.",
        ),
        (true, true) => return None,
    };
    Some(AstFinding {
        line,
        pattern_id: ARTIFACT_HTTP_DIRECT_CLIENT,
        rule_name,
        severity: Severity::High,
        message: message.to_owned(),
        suggested_fix: "Use the canonical restricted_http_client_builder for shared and DNS-pinned clients, with explicit no_proxy and redirect Policy::none; do not override these settings at the call site.".to_owned(),
    })
}

// Follow only a direct, recognized reqwest builder chain. Last explicit policy
// wins (walk outside-in); unknown methods/aliases and custom policies remain
// review territory, not a claim that they are safe or unsafe.
fn review_chain(mut expr: &Expr, imported: bool, require_build: bool) -> Option<AstFinding> {
    let mut built = false;
    let mut proxy = None;
    let mut redirect = None;
    for _ in 0..16 {
        if conditional_attributes(expression_attributes(expr)) {
            return None;
        }
        match expr {
            Expr::Try(inner) if !built => expr = &inner.expr,
            Expr::MethodCall(call) if call.turbofish.is_none() => {
                match (&call.method, call.args.len()) {
                    (name, 1) if name == "map_err" && !built => {}
                    (name, 0) if name == "build" && !built && require_build => built = true,
                    (name, arity)
                        if ((name == "timeout" && arity == 1)
                            || (name == "resolve" && arity == 2))
                            && (built || !require_build) => {}
                    (name, 0) if name == "no_proxy" && (built || !require_build) => {
                        proxy.get_or_insert(true);
                    }
                    (name, 1) if name == "proxy" && (built || !require_build) => {
                        proxy.get_or_insert(false);
                    }
                    (name, 1) if name == "redirect" && (built || !require_build) => {
                        let policy = redirect_policy(&call.args[0])?;
                        redirect.get_or_insert(policy);
                    }
                    _ => return None,
                }
                expr = &call.receiver;
            }
            Expr::Call(call) if built == require_build => {
                let direct = call.args.is_empty()
                    && (path_expr(&call.func, &["reqwest", "Client", "builder"])
                        || (imported && path_expr(&call.func, &["Client", "builder"])));
                let owner_helper = require_build
                    && call.args.len() == 1
                    && path_expr(&call.func, &["restricted_http_client_builder"]);
                if direct || owner_helper {
                    // A helper is reviewed at its definition. Only explicit
                    // policy overrides are reported again at its consumers.
                    return finding(
                        call.span().start().line,
                        proxy.unwrap_or(owner_helper),
                        redirect.unwrap_or(owner_helper),
                    );
                }
                return None;
            }
            _ => return None,
        }
    }
    None
}

fn local_client(stmt: &Stmt) -> Option<&Expr> {
    let Stmt::Local(local) = stmt else {
        return None;
    };
    let Pat::Ident(binding) = &local.pat else {
        return None;
    };
    let init = local.init.as_ref()?;
    (binding.ident == "client"
        && binding.by_ref.is_none()
        && binding.subpat.is_none()
        && binding.mutability.is_none()
        && init.diverge.is_none()
        && !conditional_attributes(&local.attrs)
        && !conditional_attributes(&binding.attrs))
    .then_some(init.expr.as_ref())
}

fn review_method(block: &syn::Block, pinned: bool, imported: bool) -> Option<AstFinding> {
    // Local items can shadow the imported Client or helper; do not resolve them.
    if block.stmts.iter().any(|stmt| matches!(stmt, Stmt::Item(_))) {
        return None;
    }
    let expr = block.stmts.iter().find_map(local_client)?;
    if !pinned {
        return review_chain(expr, imported, true);
    }
    let Expr::Match(selection) = expr else {
        return None;
    };
    if conditional_attributes(&selection.attrs) {
        return None;
    }
    selection.arms.iter().find_map(|arm| {
        if conditional_attributes(&arm.attrs)
            || !matches!(&arm.pat, Pat::TupleStruct(pat) if path_is(&pat.path, &["Some"]))
        {
            return None;
        }
        review_chain(&arm.body, imported, true)
    })
}

pub(in crate::hygiene) fn scan(file: &syn::File) -> Vec<AstFinding> {
    let imported = imports_client(file);
    let mut findings = Vec::new();
    for item in &file.items {
        match item {
            Item::Fn(function)
                if function.sig.ident == "restricted_http_client_builder"
                    && !conditional_attributes(&function.attrs) =>
            {
                if let [Stmt::Expr(tail, None)] = &function.block.stmts[..]
                    && let Some(finding) = review_chain(tail, imported, false)
                {
                    findings.push(finding);
                }
            }
            Item::Impl(implementation)
                if !conditional_attributes(&implementation.attrs)
                    && matches!(implementation.self_ty.as_ref(), syn::Type::Path(path)
                    if path.qself.is_none() && path_is(&path.path, &["ArtifactHttpCapabilityBroker"])) =>
            {
                for item in &implementation.items {
                    let syn::ImplItem::Fn(method) = item else {
                        continue;
                    };
                    if conditional_attributes(&method.attrs) {
                        continue;
                    }
                    let shared = implementation.trait_.is_none()
                        && method.sig.ident == "with_timeout_and_limit";
                    let pinned = implementation
                        .trait_
                        .as_ref()
                        .is_some_and(|(path, _)| path_is(path, &["CapabilityBroker"]))
                        && method.sig.ident == "invoke";
                    if (shared || pinned)
                        && let Some(finding) = review_method(&method.block, pinned, imported)
                    {
                        findings.push(finding);
                    }
                }
            }
            _ => {}
        }
    }
    findings
}
