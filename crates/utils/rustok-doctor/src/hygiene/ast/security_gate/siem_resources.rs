//! Owner-specific configuration admission before SIEM batch allocation.
use super::http_public_error::direct;
use super::siem_diagnostics::{field_chain, field_type, method, type_path, webhook_variant};
use super::{AstFinding, Severity, binding, path_matches};
use crate::catalog::rule::UNBOUNDED_ALLOC_OOM;
use crate::syntax::{conditional_attributes, is_test_item};
use syn::spanned::Spanned;
use syn::visit::Visit;
use syn::{Expr, GenericArgument, Item, Pat, PathArguments, Stmt, Type};

fn one(expr: &Expr) -> bool {
    matches!(direct(expr), Some(Expr::Lit(lit)) if matches!(&lit.lit,
        syn::Lit::Int(value) if value.base10_parse::<usize>().ok() == Some(1)))
}

pub(super) fn local(stmt: &Stmt) -> Option<&syn::Local> {
    match stmt {
        Stmt::Local(local)
            if local.attrs.is_empty()
                && local
                    .init
                    .as_ref()
                    .is_some_and(|init| init.diverge.is_none()) =>
        {
            Some(local)
        }
        _ => None,
    }
}

fn matched_siem(expr: &Expr) -> Option<(&syn::Ident, &Expr, &Expr)> {
    let Expr::Match(matched) = direct(expr)? else {
        return None;
    };
    if !matched.attrs.is_empty()
        || matched.arms.len() != 2
        || !matches!(direct(&matched.expr), Some(Expr::Reference(reference))
            if reference.mutability.is_none() && field_chain(&reference.expr, &["self", "siem"]))
    {
        return None;
    }
    let (webhook, disabled) = (&matched.arms[0], &matched.arms[1]);
    let Pat::TupleStruct(pat) = &webhook.pat else {
        return None;
    };
    if !webhook.attrs.is_empty()
        || !disabled.attrs.is_empty()
        || !pat.attrs.is_empty()
        || pat.qself.is_some()
        || !path_matches(&pat.path, &["SiemConfig", "Webhook"])
        || pat.elems.len() != 1
        || !matches!(&disabled.pat, Pat::Path(path) if path.attrs.is_empty() && path.qself.is_none() && path_matches(&path.path, &["SiemConfig", "Disabled"]))
    {
        return None;
    }
    Some((binding(pat.elems.first()?)?, &webhook.body, &disabled.body))
}

pub(super) fn call<'a>(expr: &'a Expr, names: &[&str]) -> Option<&'a Expr> {
    let Expr::Call(call) = direct(expr)? else {
        return None;
    };
    if !call.attrs.is_empty()
        || call.args.len() != 1
        || !matches!(direct(&call.func), Some(Expr::Path(path)) if path.qself.is_none()
            && path_matches(&path.path, names) && path.path.segments.iter().all(|part| part.arguments.is_empty()))
    {
        return None;
    }
    call.args.first()
}

// Admit the observed preceding exporter construction, not arbitrary earlier
// statements that could have validated or replaced the configured batch size.
pub(super) fn exporter_prefix(stmt: &Stmt) -> bool {
    let Some(local) = local(stmt) else {
        return false;
    };
    if binding(&local.pat).is_none_or(|name| name != "exporter") {
        return false;
    }
    let Some((cfg, webhook, disabled)) = local
        .init
        .as_ref()
        .and_then(|init| matched_siem(&init.expr))
    else {
        return false;
    };
    if !matches!(direct(disabled), Some(Expr::Path(path)) if path.qself.is_none() && path.path.is_ident("None"))
    {
        return false;
    }
    let webhook = if let Expr::Block(block) = webhook {
        if !block.attrs.is_empty() || block.label.is_some() {
            return false;
        }
        match block.block.stmts.as_slice() {
            // Recognize only the owner's existing bounded startup log, with no
            // arbitrary expressions or statements that could transfer control.
            [Stmt::Macro(mac), Stmt::Expr(tail, None)]
                if mac.attrs.is_empty()
                    && path_matches(&mac.mac.path, &["tracing", "info"])
                    && startup_log(&mac.mac, cfg) =>
            {
                tail
            }
            [Stmt::Expr(tail, None)] => tail,
            _ => return false,
        }
    } else {
        webhook
    };
    call(webhook, &["Some"])
        .and_then(|expr| call(expr, &["SiemWebhookExporter", "new"]))
        .and_then(|expr| method(expr, "clone", 0))
        .is_some_and(|clone| field_chain(&clone.receiver, &[&cfg.to_string()]))
}

fn startup_log(mac: &syn::Macro, cfg: &syn::Ident) -> bool {
    use proc_macro2::TokenTree;
    let tokens: Vec<_> = mac.tokens.clone().into_iter().take(65).collect();
    if tokens.len() > 64 {
        return false;
    }
    let mut parts =
        tokens.split(|token| matches!(token, TokenTree::Punct(p) if p.as_char() == ','));
    // Literal messages and shallow fields only, including after URL redaction.
    // Reject method calls, arbitrary groups and other executable expressions.
    parts.all(|part| {
        if matches!(part, [TokenTree::Literal(_)] | []) {
            return true;
        }
        let [TokenTree::Ident(_), TokenTree::Punct(eq), value @ ..] = part else {
            return false;
        };
        if eq.as_char() != '=' {
            return false;
        }
        let value = match value {
            [TokenTree::Punct(prefix), rest @ ..] if matches!(prefix.as_char(), '%' | '?') => rest,
            rest => rest,
        };
        matches!(value, [TokenTree::Literal(_)])
            || matches!(value, [TokenTree::Ident(name)] if name == "true" || name == "false")
            || matches!(value, [TokenTree::Ident(name), TokenTree::Punct(dot), TokenTree::Ident(_)]
                if name == cfg && dot.as_char() == '.')
    })
}

fn vector_type(ty: &Type) -> bool {
    let Type::Path(path) = ty else { return false };
    if path.qself.is_some() || !path_matches(&path.path, &["Vec"]) {
        return false;
    }
    let Some(segment) = path.path.segments.last() else {
        return false;
    };
    matches!(&segment.arguments, PathArguments::AngleBracketed(args)
        if args.args.len() == 1 && matches!(args.args.first(),
            Some(GenericArgument::Type(ty)) if type_path(ty, &["AuditEvent"])))
}

#[derive(Default)]
struct LocalItems(bool);
impl<'ast> Visit<'ast> for LocalItems {
    fn visit_item(&mut self, _: &'ast Item) {
        self.0 = true;
    }
}

pub(super) fn no_local_items(method_fn: &syn::ImplItemFn) -> bool {
    let mut items = LocalItems::default();
    items.visit_block(&method_fn.block);
    !items.0
}

fn allocation(method_fn: &syn::ImplItemFn) -> Option<usize> {
    if !no_local_items(method_fn) {
        return None;
    }
    let stmts = &method_fn.block.stmts;
    let first = usize::from(stmts.first().is_some_and(exporter_prefix));
    let size = local(stmts.get(first)?)?;
    let name = binding(&size.pat)?;
    let (cfg, webhook, disabled) = matched_siem(&size.init.as_ref()?.expr)?;
    let max = method(webhook, "max", 1)?;
    if !field_chain(&max.receiver, &[&cfg.to_string(), "batch_size"])
        || !max.args.first().is_some_and(one)
        || !one(disabled)
    {
        return None;
    }
    let batch = local(stmts.get(first + 1)?)?;
    let Pat::Type(typed) = &batch.pat else {
        return None;
    };
    if !vector_type(&typed.ty) {
        return None;
    }
    let init = &batch.init.as_ref()?.expr;
    let capacity = call(init, &["Vec", "with_capacity"])?;
    field_chain(capacity, &[&name.to_string()]).then(|| init.span().start().line)
}

pub(super) fn scan(path: &std::path::Path, file: &syn::File) -> Vec<AstFinding> {
    if !path.ends_with("crates/libs/rustok-core/src/security/audit.rs")
        || !webhook_variant(file)
        || !field_type(file, "SecurityAudit", "siem", &["SiemConfig"])
        || !field_type(file, "SiemWebhookConfig", "batch_size", &["usize"])
        || !super::siem_diagnostics::unshadowed_roots(
            file,
            &[
                "Vec",
                "usize",
                "AuditEvent",
                "Some",
                "None",
                "SiemConfig",
                "SiemWebhookConfig",
                "SecurityAudit",
                "SiemWebhookExporter",
                "tracing",
            ],
        )
    {
        return Vec::new();
    }
    let mut found = Vec::new();
    for item in &file.items {
        let Item::Impl(imp) = item else { continue };
        if imp.trait_.is_some()
            || conditional_attributes(&imp.attrs)
            || !imp.generics.params.is_empty()
            || !type_path(&imp.self_ty, &["SecurityAudit"])
        {
            continue;
        }
        for item in &imp.items {
            let syn::ImplItem::Fn(method_fn) = item else {
                continue;
            };
            if conditional_attributes(&method_fn.attrs)
                || is_test_item(&method_fn.attrs)
                || method_fn.sig.ident != "run"
                || method_fn.sig.asyncness.is_none()
                || !method_fn.sig.generics.params.is_empty()
                || method_fn.sig.inputs.len() != 1
                || method_fn
                    .sig
                    .receiver()
                    .is_none_or(|receiver| !matches!(receiver.kind, syn::ReceiverKind::Value))
            {
                continue;
            }
            if let Some(line) = allocation(method_fn) {
                found.push(AstFinding {
                    line,
                    pattern_id: UNBOUNDED_ALLOC_OOM,
                    rule_name: "Unbounded SIEM Batch Allocation",
                    severity: Severity::High,
                    message: "The configured SIEM batch size is only lower-bounded before allocating an AuditEvent vector. A large configured value can panic on capacity overflow or exhaust memory before the first event.".to_owned(),
                    suggested_fix: "Validate or clamp an explicit owner maximum before allocating and accumulating SIEM events; preserve the minimum of one and reject invalid configuration predictably.".to_owned(),
                });
            }
        }
    }
    found
}
