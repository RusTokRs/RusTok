//! Audit processor EOF is not reachable while its own channel sender is retained.
use super::http_public_error::direct;
use super::siem_diagnostics::{
    field_chain, field_type, method, tracing_macro, type_path, unshadowed_roots,
};
use super::siem_resources::{call, exporter_prefix, local, no_local_items};
use super::{AstFinding, Severity, binding, imports, path_matches};
use crate::catalog::rule::SIEM_AUDIT_RETAINED_SENDER;
use crate::syntax::{conditional_attributes, is_test_item};
use proc_macro2::TokenTree;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Expr, GenericArgument, Item, Member, Pat, PathArguments, Stmt, Type};

fn channel_field(file: &syn::File, owner: &str, field: &str, kind: &str) -> bool {
    let mut structs = file.items.iter().filter_map(|item| match item {
        Item::Struct(item) if item.ident == owner => Some(item),
        _ => None,
    });
    let Some(item) = structs.next() else {
        return false;
    };
    structs.next().is_none() && item.generics.params.is_empty() && !conditional_attributes(&item.attrs)
        && item.fields.iter().any(|candidate| candidate.ident.as_ref().is_some_and(|name| name == field)
            && !conditional_attributes(&candidate.attrs)
            && matches!(&candidate.ty, Type::Path(path) if path.qself.is_none()
                && path_matches(&path.path, &["mpsc", kind]) && path.path.segments.first().is_some_and(|part| part.arguments.is_empty())
                && path.path.segments.last().is_some_and(|part| matches!(&part.arguments,
                    PathArguments::AngleBracketed(args) if args.args.len() == 1
                        && matches!(args.args.first(), Some(GenericArgument::Type(ty)) if type_path(ty, &["AuditEvent"]))))))
}

fn pair_local<'a>(stmt: &'a Stmt, names: &[&str; 2], callee: &[&str]) -> Option<&'a Expr> {
    let local = local(stmt)?;
    let Pat::Tuple(pair) = &local.pat else {
        return None;
    };
    if !pair.attrs.is_empty()
        || pair.elems.len() != 2
        || !pair
            .elems
            .iter()
            .zip(names)
            .all(|(pat, expected)| binding(pat).is_some_and(|name| name == *expected))
    {
        return None;
    }
    call(&local.init.as_ref()?.expr, callee)
}

fn self_fields(expr: &Expr, fields: &[&str]) -> bool {
    let Some(Expr::Struct(value)) = direct(expr) else {
        return false;
    };
    value.path.is_ident("Self")
        && value.rest.is_none()
        && value.fields.len() == fields.len()
        && fields.iter().all(|name| {
            value.fields.iter().any(|field| {
                field.attrs.is_empty()
                    && matches!(&field.member, Member::Named(member) if member == *name)
                    && field_chain(&field.expr, &[name])
            })
        })
}

fn logger_new(method_fn: &syn::ImplItemFn) -> bool {
    let [pair, Stmt::Expr(result, None)] = method_fn.block.stmts.as_slice() else {
        return false;
    };
    if method_fn.sig.asyncness.is_some()
        || !pair_local(pair, &["sender", "receiver"], &["mpsc", "channel"]).is_some_and(|size|
            matches!(direct(size), Some(Expr::Lit(lit)) if matches!(&lit.lit, syn::Lit::Int(value) if value.base10_parse::<usize>().is_ok_and(|n| n > 0))))
    { return false; }
    matches!(direct(result), Some(Expr::Tuple(tuple)) if tuple.elems.len() == 2
        && tuple.elems.first().is_some_and(|expr| self_fields(expr, &["sender", "enabled"]))
        && tuple.elems.last().is_some_and(|expr| field_chain(expr, &["receiver"])))
}

fn audit_new(method_fn: &syn::ImplItemFn) -> bool {
    let [pair, Stmt::Expr(result, None)] = method_fn.block.stmts.as_slice() else {
        return false;
    };
    method_fn.sig.asyncness.is_none()
        && pair_local(pair, &["logger", "receiver"], &["AuditLogger", "new"])
            .is_some_and(|arg| field_chain(arg, &["enabled"]))
        && self_fields(result, &["logger", "receiver", "siem"])
}

fn receive(stmt: &Stmt) -> Option<&syn::ExprWhile> {
    let Stmt::Expr(Expr::While(receive), _) = stmt else {
        return None;
    };
    if !receive.attrs.is_empty() || receive.label.is_some() {
        return None;
    }
    let Expr::Let(condition) = direct(&receive.cond)? else {
        return None;
    };
    let Pat::TupleStruct(pat) = condition.pat.as_ref() else {
        return None;
    };
    if !pat.attrs.is_empty()
        || pat.qself.is_some()
        || !pat.path.is_ident("Some")
        || pat.elems.len() != 1
        || pat.elems.first().and_then(binding).is_none()
    {
        return None;
    }
    matches!(direct(&condition.expr), Some(Expr::Await(wait))
        if method(&wait.base, "recv", 0).is_some_and(|recv| field_chain(&recv.receiver, &["self", "receiver"])))
        .then_some(receive)
}

fn flush(stmt: &Stmt) -> bool {
    let Stmt::Expr(Expr::If(branch), _) = stmt else {
        return false;
    };
    if !branch.attrs.is_empty() || branch.else_branch.is_some() {
        return false;
    }
    let Some(Expr::Binary(condition)) = direct(&branch.cond) else {
        return false;
    };
    if !matches!(condition.op, syn::BinOp::And(_)) {
        return false;
    }
    let Some(Expr::Let(bound)) = direct(&condition.left) else {
        return false;
    };
    let Pat::TupleStruct(pat) = bound.pat.as_ref() else {
        return false;
    };
    if !pat.attrs.is_empty()
        || pat.qself.is_some()
        || !pat.path.is_ident("Some")
        || pat.elems.len() != 1
        || !field_chain(&bound.expr, &["exporter"])
    {
        return false;
    }
    let Some(Pat::Ident(exp)) = pat.elems.first() else {
        return false;
    };
    if !exp.attrs.is_empty()
        || exp.by_ref.is_none()
        || exp.mutability.is_some()
        || exp.subpat.is_some()
        || !matches!(direct(&condition.right), Some(Expr::Unary(not)) if matches!(not.op, syn::UnOp::Not(_))
            && method(&not.expr, "is_empty", 0).is_some_and(|call| field_chain(&call.receiver, &["batch"])))
    {
        return false;
    }
    let [Stmt::Expr(Expr::Await(wait), _)] = branch.then_branch.stmts.as_slice() else {
        return false;
    };
    method(&wait.base, "send_batch", 1).is_some_and(|send|
        field_chain(&send.receiver, &[&exp.ident.to_string()]) && send.args.first().is_some_and(|arg|
            matches!(direct(arg), Some(Expr::Reference(reference)) if reference.mutability.is_none()
                && field_chain(&reference.expr, &["batch"]))))
}

// Inspect only the visible prefix and loop body. Any other use of self may
// release the sender, close the receiver or delegate ownership; abstain.
// Unknown macro bodies and nonlocal control flow are not resolved.
struct Retention<'a> {
    file: &'a syn::File,
    ambiguous: bool,
}
impl<'ast> Visit<'ast> for Retention<'_> {
    fn visit_expr_field(&mut self, field: &'ast syn::ExprField) {
        if matches!(&field.member, Member::Named(name) if name == "siem")
            && field_chain(&field.base, &["self"])
        {
            return;
        }
        visit::visit_expr_field(self, field);
    }
    fn visit_expr_path(&mut self, path: &'ast syn::ExprPath) {
        self.ambiguous |= path.path.is_ident("self");
        visit::visit_expr_path(self, path);
    }
    fn visit_expr_break(&mut self, _: &'ast syn::ExprBreak) {
        self.ambiguous = true;
    }
    fn visit_expr_return(&mut self, _: &'ast syn::ExprReturn) {
        self.ambiguous = true;
    }
    fn visit_expr_try(&mut self, _: &'ast syn::ExprTry) {
        self.ambiguous = true;
    }
    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if !tracing_macro(self.file, mac)
            || mac.path.segments.last().is_none_or(|name| {
                !["info", "warn", "debug"]
                    .iter()
                    .any(|known| name.ident == *known)
            })
        {
            self.ambiguous = true;
            return;
        }
        // Inspect the bounded token stream once. Groups may hide executable
        // expressions, so they are not part of the recognized tracing shape.
        for (index, token) in mac.tokens.clone().into_iter().take(129).enumerate() {
            if index == 128
                || match token {
                    TokenTree::Group(_) => true,
                    TokenTree::Ident(name) => {
                        ["self", "break", "return"].iter().any(|word| name == *word)
                    }
                    TokenTree::Punct(punct) => punct.as_char() == '?',
                    TokenTree::Literal(_) => false,
                }
            {
                self.ambiguous = true;
                break;
            }
        }
    }
}

fn retained_run(method_fn: &syn::ImplItemFn, file: &syn::File) -> Option<usize> {
    if method_fn.sig.asyncness.is_none()
        || method_fn.sig.inputs.len() != 1
        || method_fn
            .sig
            .receiver()
            .is_none_or(|receiver| !matches!(receiver.kind, syn::ReceiverKind::Value))
    {
        return None;
    }
    let [prefix @ .., loop_stmt, final_stmt] = method_fn.block.stmts.as_slice() else {
        return None;
    };
    if !prefix.first().is_some_and(exporter_prefix) || !flush(final_stmt) {
        return None;
    }
    let receive = receive(loop_stmt)?;
    let mut state = Retention {
        file,
        ambiguous: false,
    };
    for stmt in prefix {
        state.visit_stmt(stmt);
    }
    state.visit_block(&receive.body);
    (!state.ambiguous).then(|| receive.span().start().line)
}

pub(super) fn scan(path: &std::path::Path, file: &syn::File) -> Vec<AstFinding> {
    if !path.ends_with("crates/libs/rustok-core/src/security/audit.rs")
        || !field_type(file, "SecurityAudit", "logger", &["AuditLogger"])
        || !field_type(file, "SecurityAudit", "siem", &["SiemConfig"])
        || !channel_field(file, "AuditLogger", "sender", "Sender")
        || !channel_field(file, "SecurityAudit", "receiver", "Receiver")
        || !file.items.iter().any(|item| matches!(item, Item::Use(item)
            if !conditional_attributes(&item.attrs) && imports(&item.tree, &["tokio", "sync", "mpsc"])))
        || !unshadowed_roots(file, &["AuditLogger", "SecurityAudit", "AuditEvent", "mpsc", "Some", "None", "SiemConfig", "SiemWebhookExporter", "tracing", "info", "warn", "debug"])
    { return Vec::new(); }
    let mut logger = Vec::new();
    let mut audit = Vec::new();
    let mut run = Vec::new();
    for item in &file.items {
        let Item::Impl(imp) = item else { continue };
        if imp.trait_.is_some() {
            continue;
        }
        for item in &imp.items {
            let syn::ImplItem::Fn(method_fn) = item else {
                continue;
            };
            let admitted = !conditional_attributes(&imp.attrs)
                && imp.generics.params.is_empty()
                && !conditional_attributes(&method_fn.attrs)
                && !is_test_item(&method_fn.attrs)
                && method_fn.sig.generics.params.is_empty()
                && no_local_items(method_fn);
            if type_path(&imp.self_ty, &["AuditLogger"]) && method_fn.sig.ident == "new" {
                logger.push(admitted && logger_new(method_fn));
            } else if type_path(&imp.self_ty, &["SecurityAudit"]) {
                if method_fn.sig.ident == "with_siem" {
                    audit.push(admitted && audit_new(method_fn));
                } else if method_fn.sig.ident == "run" {
                    run.push(admitted.then(|| retained_run(method_fn, file)).flatten());
                }
            }
        }
    }
    let ([true], [true], [Some(line)]) = (logger.as_slice(), audit.as_slice(), run.as_slice())
    else {
        return Vec::new();
    };
    vec![AstFinding {
        line: *line,
        pattern_id: SIEM_AUDIT_RETAINED_SENDER,
        rule_name: "Audit Drain Retains Its Own Sender",
        severity: Severity::High,
        message: "The audit processor retains the logger's paired Tokio sender while waiting for receiver EOF. Dropping external producers cannot terminate this loop or reach the remaining-batch flush.".to_owned(),
        suggested_fix: "Release the processor-owned sender before draining, or explicitly close the receiver on an owned shutdown signal and drain admitted events before final SIEM flush.".to_owned(),
    }]
}
