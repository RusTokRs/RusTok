//! Narrow host RBAC permission-ceiling contract. This is not type resolution
//! or a general authorization proof.
use std::collections::BTreeSet;

use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Expr, FnArg, ImplItem, Item, Pat, Stmt, Type, UseTree};

use super::{AstFinding, Severity};
use crate::catalog::rule::RBAC_SCOPE_INVALIDITY_FALLBACK;
use crate::syntax::conditional_attributes;

#[derive(Default)]
struct Imports {
    lossy: BTreeSet<String>,
    fallback: BTreeSet<String>,
}

fn owner_path(parts: &[String], module: &str, item: &str) -> bool {
    parts.iter().map(String::as_str).eq(["super", module, item])
        || parts
            .iter()
            .map(String::as_str)
            .eq(["crate", "services", module, item])
}

fn record_import(tree: &UseTree, prefix: &mut Vec<String>, imports: &mut Imports) {
    match tree {
        UseTree::Path(path) => {
            prefix.push(path.ident.to_string());
            record_import(&path.tree, prefix, imports);
            prefix.pop();
        }
        UseTree::Group(group) => {
            for item in &group.items {
                record_import(item, prefix, imports);
            }
        }
        UseTree::Name(name) => {
            let name = name.ident.to_string();
            record_leaf(prefix, &name, &name, imports);
        }
        UseTree::Rename(rename) => {
            record_leaf(
                prefix,
                &rename.ident.to_string(),
                &rename.rename.to_string(),
                imports,
            );
        }
        UseTree::Glob(_) => {}
    }
}

fn record_leaf(prefix: &mut Vec<String>, item: &str, alias: &str, imports: &mut Imports) {
    prefix.push(item.to_owned());
    if owner_path(prefix, "rbac_request_scope", "permissions_for") {
        imports.lossy.insert(alias.to_owned());
    } else if owner_path(prefix, "rbac_runtime", "authorize_request") {
        imports.fallback.insert(alias.to_owned());
    }
    prefix.pop();
}

#[derive(Default)]
struct Bindings(BTreeSet<String>);

impl<'ast> Visit<'ast> for Bindings {
    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        self.0.insert(pat.ident.to_string());
        visit::visit_pat_ident(self, pat);
    }
}

fn path_parts(path: &syn::Path) -> Option<Vec<String>> {
    if path.leading_colon.is_some() || path.segments.iter().any(|s| !s.arguments.is_empty()) {
        return None;
    }
    Some(path.segments.iter().map(|s| s.ident.to_string()).collect())
}

fn awaited_fallible_call(expr: &Expr) -> Option<&syn::ExprCall> {
    let Expr::Try(propagated) = expr else {
        return None;
    };
    let Expr::Await(awaited) = propagated.expr.as_ref() else {
        return None;
    };
    let Expr::Call(call) = awaited.base.as_ref() else {
        return None;
    };
    Some(call)
}

fn bare_name(expr: &Expr) -> Option<String> {
    let Expr::Path(expr) = expr else {
        return None;
    };
    if expr.qself.is_some() {
        return None;
    }
    let parts = path_parts(&expr.path)?;
    (parts.len() == 1).then(|| parts[0].clone())
}

fn canonical_call(
    call: &syn::ExprCall,
    aliases: &BTreeSet<String>,
    bindings: &Bindings,
    module: &str,
    item: &str,
) -> bool {
    let Expr::Path(expr) = call.func.as_ref() else {
        return false;
    };
    if expr.qself.is_some() {
        return false;
    }
    let Some(parts) = path_parts(&expr.path) else {
        return false;
    };
    if let [name] = parts.as_slice() {
        aliases.contains(name) && !bindings.0.contains(name)
    } else {
        owner_path(&parts, module, item)
    }
}

fn option_success_branch(branch: &syn::ExprIf) -> Option<&syn::ExprCall> {
    if branch.else_branch.is_some() || conditional_attributes(&branch.attrs) {
        return None;
    }
    let Expr::Let(condition) = branch.cond.as_ref() else {
        return None;
    };
    let Pat::TupleStruct(pattern) = condition.pat.as_ref() else {
        return None;
    };
    if !pattern.path.is_ident("Some") || pattern.elems.len() != 1 {
        return None;
    }
    let Some(Stmt::Expr(Expr::Return(ret), _)) = branch.then_branch.stmts.last() else {
        return None;
    };
    let Some(Expr::Call(ok)) = ret.expr.as_deref() else {
        return None;
    };
    if bare_name(&ok.func).as_deref() != Some("Ok") || ok.args.len() != 1 {
        return None;
    }
    // The lossy lookup must be direct. A checked lookup with '?' is never
    // treated as equivalent to the Option-returning API.
    let Expr::Call(call) = condition.expr.as_ref() else {
        return None;
    };
    Some(call)
}

fn same_selector(scope: &syn::ExprCall, fallback: &syn::ExprCall) -> bool {
    scope.args.len() == 2
        && fallback.args.len() == 4
        && scope
            .args
            .iter()
            .zip(fallback.args.iter().skip(1))
            .all(|(a, b)| bare_name(a).is_some_and(|name| bare_name(b).as_ref() == Some(&name)))
}

pub(in crate::hygiene) fn scan(file: &syn::File) -> Vec<AstFinding> {
    let mut imports = Imports::default();
    for item in &file.items {
        if let Item::Use(item) = item
            && !conditional_attributes(&item.attrs)
            && item.leading_colon.is_none()
        {
            record_import(&item.tree, &mut Vec::new(), &mut imports);
        }
    }

    let mut findings = Vec::new();
    for item in &file.items {
        let Item::Impl(owner) = item else {
            continue;
        };
        let Type::Path(ty) = owner.self_ty.as_ref() else {
            continue;
        };
        if owner.trait_.is_some()
            || !ty.path.is_ident("RbacService")
            || ty.qself.is_some()
            || conditional_attributes(&owner.attrs)
        {
            continue;
        }
        for item in &owner.items {
            let ImplItem::Fn(method) = item else {
                continue;
            };
            if !matches!(
                method.sig.ident.to_string().as_str(),
                "has_permission" | "has_any_permission" | "has_all_permissions"
            ) || method.sig.asyncness.is_none()
                || conditional_attributes(&method.attrs)
                || method
                    .block
                    .stmts
                    .iter()
                    .any(|stmt| matches!(stmt, Stmt::Item(_)))
            {
                continue;
            }
            let mut bindings = Bindings::default();
            for input in &method.sig.inputs {
                if let FnArg::Typed(arg) = input {
                    bindings.visit_pat(&arg.pat);
                }
            }
            // Only adjacent top-level statements, in the canonical permission
            // gate. A guard or unrelated statement between them is not proof
            // of an unscoped fallback; leave that shape to owner review.
            for pair in method.block.stmts.windows(2) {
                if let Stmt::Local(local) = &pair[0] {
                    bindings.visit_pat(&local.pat);
                }
                let [Stmt::Expr(Expr::If(branch), _), Stmt::Local(local)] = pair else {
                    continue;
                };
                if conditional_attributes(&local.attrs) {
                    continue;
                }
                let Some(scope) = option_success_branch(branch) else {
                    continue;
                };
                let Some(fallback) = local
                    .init
                    .as_ref()
                    .and_then(|init| awaited_fallible_call(&init.expr))
                else {
                    continue;
                };
                if canonical_call(
                    scope,
                    &imports.lossy,
                    &bindings,
                    "rbac_request_scope",
                    "permissions_for",
                ) && canonical_call(
                    fallback,
                    &imports.fallback,
                    &bindings,
                    "rbac_runtime",
                    "authorize_request",
                ) && same_selector(scope, fallback)
                {
                    findings.push(AstFinding {
                        line: scope.span().start().line,
                        pattern_id: RBAC_SCOPE_INVALIDITY_FALLBACK,
                        rule_name: "Lossy RBAC Snapshot Before Persisted Grant Fallback",
                        severity: Severity::High,
                        message: "The host permission gate reads the Option-returning request scope and immediately falls back to persisted authorization for the same identities. A matching invalidated snapshot must not be treated as missing.".into(),
                        suggested_fix: "Use the fallible checked_permissions_for lookup and propagate its error. Only an explicit Ok(None) may proceed under the documented unscoped caller contract. Review request authority and concurrent invalidation.".into(),
                    });
                }
            }
        }
    }
    findings
}
