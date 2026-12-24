//! Review the canonical tenant cache's historical positive-payload boundary
//! shapes. Not a general cache or tenant-identity proof.
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Block, Expr, ExprCall, ExprMethodCall, ImplItem, Item, Pat, Stmt, Type, UseTree};

use super::{AstFinding, Severity};
use crate::catalog::rule::TENANT_CACHE_PAYLOAD_IDENTITY;
use crate::syntax::conditional_attributes;

fn path_is(expr: &Expr, expected: &[&str]) -> bool {
    let Expr::Path(path) = expr else {
        return false;
    };
    path.qself.is_none()
        && path.path.leading_colon.is_none()
        && path.path.segments.len() == expected.len()
        && path
            .path
            .segments
            .iter()
            .zip(expected)
            .all(|(segment, name)| segment.ident == *name && segment.arguments.is_empty())
}

fn call_is<'a>(expr: &'a Expr, expected: &[&str], arity: usize) -> Option<&'a ExprCall> {
    let Expr::Call(call) = expr else {
        return None;
    };
    (call.args.len() == arity && path_is(&call.func, expected)).then_some(call)
}

fn local(stmt: &Stmt) -> Option<(&syn::Ident, &Expr)> {
    let Stmt::Local(local) = stmt else {
        return None;
    };
    let Pat::Ident(pat) = &local.pat else {
        return None;
    };
    let init = local.init.as_ref()?;
    (!conditional_attributes(&local.attrs)
        && pat.mutability.is_none()
        && pat.by_ref.is_none()
        && pat.subpat.is_none()
        && init.diverge.is_none())
    .then_some((&pat.ident, init.expr.as_ref()))
}

fn bare_binding(expr: &Expr, binding: &syn::Ident) -> bool {
    path_is(expr, &[&binding.to_string()])
}

fn awaited(expr: &Expr) -> Option<&Expr> {
    let Expr::Try(expr) = expr else {
        return None;
    };
    let value = match expr.expr.as_ref() {
        Expr::MethodCall(map) if map.method == "map_err" && map.args.len() == 1 => {
            map.receiver.as_ref()
        }
        value => value,
    };
    let Expr::Await(value) = value else {
        return None;
    };
    Some(&value.base)
}

fn load_call(expr: &Expr) -> Option<&ExprMethodCall> {
    let Expr::MethodCall(call) = awaited(expr)? else {
        return None;
    };
    let Expr::Field(receiver) = call.receiver.as_ref() else {
        return None;
    };
    (call.method == "load_enveloped_or_fill"
        && call.args.len() == 5
        && matches!(&receiver.member, syn::Member::Named(name) if name == "cache_service")
        && path_is(&receiver.base, &["self"]))
    .then_some(call)
}

fn tail_expression(block: &Block) -> Option<&Expr> {
    match block.stmts.last()? {
        Stmt::Expr(Expr::Return(ret), _) => ret.expr.as_deref(),
        Stmt::Expr(expr, None) => Some(expr),
        _ => None,
    }
}

#[derive(Default)]
struct ValidationSeen(bool);

impl<'ast> Visit<'ast> for ValidationSeen {
    fn visit_expr_call(&mut self, call: &'ast ExprCall) {
        if path_is(&call.func, &["validate_loaded_tenant_context"])
            || path_is(&call.func, &["self", "validate_loaded_tenant_context"])
        {
            self.0 = true;
        } else if !self.0 {
            visit::visit_expr_call(self, call);
        }
    }
}

fn validation_visible(stmts: &[Stmt]) -> bool {
    let mut validation = ValidationSeen::default();
    for stmt in stmts {
        validation.visit_stmt(stmt);
        if validation.0 {
            return true;
        }
    }
    false
}

fn fill_conversion(load: &ExprMethodCall) -> Option<&ExprCall> {
    let Expr::Closure(closure) = load.args.last()? else {
        return None;
    };
    let Expr::Async(block) = closure.body.as_ref() else {
        return None;
    };
    if !closure.inputs.is_empty()
        || block
            .block
            .stmts
            .iter()
            .any(|stmt| matches!(stmt, Stmt::Item(_)))
        || validation_visible(&block.block.stmts)
    {
        return None;
    }
    // Historical shape: load the value, directly convert it and build its
    // envelope. An intervening validation or unknown shape is not inferred.
    let (context, input) = local(block.block.stmts.first()?)?;
    call_is(awaited(input)?, &["loader"], 0)?;
    let (cached, output) = local(block.block.stmts.get(1)?)?;
    let conversion = call_is(output, &["CachedTenantContext", "from"], 1)?;
    if !bare_binding(conversion.args.first()?, context) {
        return None;
    }

    // A later shadowing or complex local pattern could change which
    // payload the envelope receives; leave those shapes unclassified.
    for stmt in block.block.stmts.iter().skip(2) {
        if let Stmt::Local(_) = stmt {
            let (binding, _) = local(stmt)?;
            if binding == cached {
                return None;
            }
        }
    }
    let mut envelope = tail_expression(&block.block)?;
    for _ in 0..8 {
        let Expr::MethodCall(call) = envelope else {
            break;
        };
        if call.method != "and_then" && call.method != "map_err" {
            return None;
        }
        envelope = &call.receiver;
    }
    let envelope = call_is(envelope, &["CacheEnvelope", "new"], 3)?;
    (path_is(envelope.args.first()?, &["TENANT_CONTEXT_SCHEMA_VERSION"])
        && bare_binding(envelope.args.last()?, cached))
    .then_some(conversion)
}

fn decoded_result<'a>(expr: &'a Expr, result: &syn::Ident) -> Option<&'a ExprCall> {
    let conversion = call_is(expr, &["TenantContext", "from"], 1)?;
    let Expr::Field(value) = conversion.args.first()? else {
        return None;
    };
    (matches!(&value.member, syn::Member::Named(name) if name == "value")
        && bare_binding(&value.base, result))
    .then_some(conversion)
}

fn return_conversion<'a>(suffix: &'a [Stmt], result: &syn::Ident) -> Option<&'a ExprCall> {
    if validation_visible(suffix) {
        return None;
    }
    let (last, preceding) = suffix.split_last()?;
    let ending = match last {
        Stmt::Expr(Expr::Return(ret), _) => ret.expr.as_deref()?,
        Stmt::Expr(expr, None) => expr,
        _ => return None,
    };
    let ok = call_is(ending, &["Ok"], 1)?;
    let value = ok.args.first()?;
    // Historical direct conversion, or the current decoded binding returned
    // immediately after its validation is removed. Other bindings may shadow
    // the receipt or carry unmodeled validation, so do not infer their flow.
    if preceding.iter().all(|stmt| !matches!(stmt, Stmt::Local(_))) {
        return decoded_result(value, result);
    }
    let (binding, prefix) = preceding.split_last()?;
    if prefix.iter().any(|stmt| matches!(stmt, Stmt::Local(_))) {
        return None;
    }
    let (context, initializer) = local(binding)?;
    if !bare_binding(value, context) {
        return None;
    }
    decoded_result(initializer, result)
}

fn canonical_context_import(file: &syn::File) -> bool {
    file.items.iter().any(|item| {
        let Item::Use(item) = item else {
            return false;
        };
        if conditional_attributes(&item.attrs) || item.leading_colon.is_some() {
            return false;
        }
        let UseTree::Path(root) = &item.tree else {
            return false;
        };
        let UseTree::Path(module) = root.tree.as_ref() else {
            return false;
        };
        if root.ident != "crate" || module.ident != "context" {
            return false;
        }
        match module.tree.as_ref() {
            UseTree::Name(name) => name.ident == "TenantContext",
            UseTree::Group(group) => group
                .items
                .iter()
                .any(|item| matches!(item, UseTree::Name(name) if name.ident == "TenantContext")),
            _ => false,
        }
    })
}

pub(in crate::hygiene) fn scan(file: &syn::File) -> Vec<AstFinding> {
    let mut findings = Vec::new();
    if !canonical_context_import(file)
        || !file.items.iter().any(|item| matches!(item, Item::Struct(item) if item.ident == "CachedTenantContext" && !conditional_attributes(&item.attrs)))
    {
        return findings;
    }
    for item in &file.items {
        let Item::Impl(owner) = item else {
            continue;
        };
        let Type::Path(owner_type) = owner.self_ty.as_ref() else {
            continue;
        };
        if owner.trait_.is_some()
            || !owner_type.path.is_ident("TenantCacheInfrastructure")
            || conditional_attributes(&owner.attrs)
        {
            continue;
        }
        for item in &owner.items {
            let ImplItem::Fn(method) = item else {
                continue;
            };
            if method.sig.ident != "get_or_load_with_coalescing"
                || method.sig.asyncness.is_none()
                || conditional_attributes(&method.attrs)
                || method
                    .block
                    .stmts
                    .iter()
                    .any(|stmt| matches!(stmt, Stmt::Item(_)))
            {
                continue;
            }
            for (index, stmt) in method.block.stmts.iter().enumerate() {
                let Some((result, expr)) = local(stmt) else {
                    continue;
                };
                let Some(load) = load_call(expr) else {
                    continue;
                };
                if let Some(conversion) = fill_conversion(load) {
                    findings.push(AstFinding {
                        line: conversion.span().start().line,
                        pattern_id: TENANT_CACHE_PAYLOAD_IDENTITY,
                        rule_name: "Tenant Context Converted For Cache Fill Without Visible Identity Gate",
                        severity: Severity::High,
                        message: "The canonical tenant cache loader directly converts a freshly loaded context into an envelope payload without a visible local identity/activity validation.".into(),
                        suggested_fix: "Before constructing the positive cache payload, validate the loaded context against the admitted identifier and active state, and propagate the failure. Schema and cache key validation cannot establish payload identity.".into(),
                    });
                }
                if let Some(conversion) =
                    return_conversion(&method.block.stmts[index + 1..], result)
                {
                    findings.push(AstFinding {
                        line: conversion.span().start().line,
                        pattern_id: TENANT_CACHE_PAYLOAD_IDENTITY,
                        rule_name: "Tenant Cache Context Returned Without Visible Identity Gate",
                        severity: Severity::High,
                        message: "The canonical tenant cache boundary returns a converted cache result directly or through an immediate binding without a visible local identity/activity validation. Hit, fill and coalesced data must obey the same tenant admission contract.".into(),
                        suggested_fix: "Bind the decoded TenantContext, validate it against the admitted identifier and active state, propagate failure, then return it. Keep generation freshness checks separate.".into(),
                    });
                }
            }
        }
    }
    findings
}
