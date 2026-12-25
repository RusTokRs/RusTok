//! Destination authority for the optional core SIEM JSON webhook exporter.
use super::credential_form::follows_redirects;
use super::http_public_error::direct;
use super::siem_diagnostics::{field_chain, field_type, method, type_path, unshadowed_roots};
use super::siem_resources::{call, local, no_local_items};
use super::{AstFinding, Severity, binding, path_matches};
use crate::catalog::rule::RUST_CREDENTIAL_FORM_REDIRECT;
use crate::syntax::{conditional_attributes, is_test_item};
use syn::spanned::Spanned;
use syn::{Expr, FnArg, Item, Member, Pat, Stmt, Type};

fn constructor(owner: &syn::ImplItemFn) -> Option<usize> {
    if owner.sig.asyncness.is_some()
        || !matches!(&owner.sig.output, syn::ReturnType::Type(_, ty) if type_path(ty, &["Self"]))
        || !matches!(owner.sig.inputs.first(), Some(FnArg::Typed(arg)) if owner.sig.inputs.len() == 1
            && binding(&arg.pat).is_some_and(|name| name == "config")
            && type_path(&arg.ty, &["SiemWebhookConfig"]))
    {
        return None;
    }
    let [client, Stmt::Expr(result, None)] = owner.block.stmts.as_slice() else {
        return None;
    };
    let client = local(client)?;
    if binding(&client.pat).is_none_or(|name| name != "client") {
        return None;
    }
    let init = &client.init.as_ref()?.expr;
    if !follows_redirects(init)? {
        return None;
    }
    let Expr::Struct(result) = direct(result)? else {
        return None;
    };
    if !result.path.is_ident("Self") || result.rest.is_some() || result.fields.len() != 2 {
        return None;
    }
    ["client", "config"]
        .iter()
        .all(|name| {
            result.fields.iter().any(|field| {
                field.attrs.is_empty()
                    && matches!(&field.member, Member::Named(member) if member == *name)
                    && field_chain(&field.expr, &[name])
            })
        })
        .then(|| init.span().start().line)
}

fn reference(expr: &Expr, fields: &[&str]) -> bool {
    matches!(direct(expr), Some(Expr::Reference(reference))
        if reference.mutability.is_none() && field_chain(&reference.expr, fields))
}

fn tuple_binding<'a>(pat: &'a Pat, variant: &str) -> Option<&'a syn::Ident> {
    let Pat::TupleStruct(pat) = pat else {
        return None;
    };
    if !pat.attrs.is_empty()
        || pat.qself.is_some()
        || !pat.path.is_ident(variant)
        || pat.elems.len() != 1
    {
        return None;
    }
    binding(pat.elems.first()?)
}

fn empty_return(stmt: &Stmt) -> bool {
    matches!(stmt, Stmt::Expr(Expr::Return(ret), _) if ret.attrs.is_empty() && ret.expr.is_none())
}

fn empty_guard(stmt: &Stmt) -> bool {
    matches!(stmt, Stmt::Expr(Expr::If(guard), _) if guard.attrs.is_empty() && guard.else_branch.is_none()
        && method(&guard.cond, "is_empty", 0).is_some_and(|call| field_chain(&call.receiver, &["events"]))
        && matches!(guard.then_branch.stmts.as_slice(), [stmt] if empty_return(stmt)))
}

fn serialized_events(stmt: &Stmt) -> bool {
    let Some(local) = local(stmt) else {
        return false;
    };
    if binding(&local.pat).is_none_or(|name| name != "payload") {
        return false;
    }
    let Some(Expr::Match(value)) = local.init.as_ref().and_then(|init| direct(&init.expr)) else {
        return false;
    };
    if !value.attrs.is_empty()
        || !call(&value.expr, &["serde_json", "to_value"])
            .is_some_and(|arg| field_chain(arg, &["events"]))
    {
        return false;
    }
    let [ok, error] = value.arms.as_slice() else {
        return false;
    };
    ok.attrs.is_empty()
        && error.attrs.is_empty()
        && tuple_binding(&ok.pat, "Ok")
            .is_some_and(|name| field_chain(&ok.body, &[&name.to_string()]))
        && tuple_binding(&error.pat, "Err").is_some()
        && matches!(error.body.as_ref(), Expr::Block(block) if block.attrs.is_empty()
            && block.label.is_none() && block.block.stmts.last().is_some_and(empty_return))
}

fn request(stmt: &Stmt) -> bool {
    let Some(local) = local(stmt) else {
        return false;
    };
    if !matches!(&local.pat, Pat::Ident(pat) if pat.ident == "req" && pat.attrs.is_empty()
        && pat.by_ref.is_none() && pat.subpat.is_none())
    {
        return false;
    }
    let Some(json) = local
        .init
        .as_ref()
        .and_then(|init| method(&init.expr, "json", 1))
    else {
        return false;
    };
    json.args
        .first()
        .is_some_and(|arg| reference(arg, &["payload"]))
        && method(&json.receiver, "post", 1).is_some_and(|post| {
            field_chain(&post.receiver, &["self", "client"])
                && post
                    .args
                    .first()
                    .is_some_and(|arg| reference(arg, &["self", "config", "url"]))
        })
}

fn header_assignment(block: &syn::Block) -> Option<&syn::ExprMethodCall> {
    let [Stmt::Expr(Expr::Assign(assign), Some(_))] = block.stmts.as_slice() else {
        return None;
    };
    if !assign.attrs.is_empty() || !field_chain(&assign.left, &["req"]) {
        return None;
    }
    let header = method(&assign.right, "header", 2)?;
    field_chain(&header.receiver, &["req"]).then_some(header)
}

fn auth_header(stmt: &Stmt) -> bool {
    let Stmt::Expr(Expr::If(branch), _) = stmt else {
        return false;
    };
    if !branch.attrs.is_empty() || branch.else_branch.is_some() {
        return false;
    }
    let Some(Expr::Let(condition)) = direct(&branch.cond) else {
        return false;
    };
    let Some(auth) = tuple_binding(&condition.pat, "Some") else {
        return false;
    };
    if auth == "req" || !reference(&condition.expr, &["self", "config", "auth_header"]) {
        return false;
    }
    let Some(header) = header_assignment(&branch.then_branch) else {
        return false;
    };
    header.args.first().is_some_and(|arg| matches!(direct(arg), Some(Expr::Path(path))
        if path.qself.is_none() && path_matches(&path.path, &["reqwest", "header", "AUTHORIZATION"])))
        && header.args.last().is_some_and(|arg| field_chain(arg, &[&auth.to_string()]))
}

fn extra_headers(stmt: &Stmt) -> bool {
    let Stmt::Expr(Expr::ForLoop(loop_), _) = stmt else {
        return false;
    };
    if !loop_.attrs.is_empty()
        || loop_.label.is_some()
        || !reference(&loop_.expr, &["self", "config", "extra_headers"])
    {
        return false;
    }
    let Pat::Tuple(pair) = loop_.pat.as_ref() else {
        return false;
    };
    if !pair.attrs.is_empty() || pair.elems.len() != 2 {
        return false;
    }
    let (Some(key), Some(value)) = (
        pair.elems.first().and_then(binding),
        pair.elems.last().and_then(binding),
    ) else {
        return false;
    };
    if key == "req" || value == "req" || key == value {
        return false;
    }
    let Some(header) = header_assignment(&loop_.body) else {
        return false;
    };
    header.args.iter().zip([key, value]).all(|(arg, name)| {
        method(arg, "as_str", 0)
            .is_some_and(|call| field_chain(&call.receiver, &[&name.to_string()]))
    })
}

fn sends_events(owner: &syn::ImplItemFn) -> bool {
    if owner.sig.asyncness.is_none()
        || owner.sig.inputs.len() != 2
        || owner
            .sig
            .receiver()
            .is_none_or(|receiver| !matches!(receiver.kind, syn::ReceiverKind::Reference(..)))
        || !matches!(owner.sig.inputs.last(), Some(FnArg::Typed(arg))
            if binding(&arg.pat).is_some_and(|name| name == "events")
                && matches!(arg.ty.as_ref(), Type::Reference(ty) if ty.mutability.is_none()
                    && matches!(ty.elem.as_ref(), Type::Slice(slice) if type_path(&slice.elem, &["AuditEvent"]))))
    {
        return false;
    }
    let mut stmts = owner.block.stmts.iter().peekable();
    if stmts.peek().is_some_and(|stmt| empty_guard(stmt)) {
        stmts.next();
    }
    if !stmts.next().is_some_and(serialized_events) || !stmts.next().is_some_and(request) {
        return false;
    }
    if stmts.peek().is_some_and(|stmt| auth_header(stmt)) {
        stmts.next();
    }
    if stmts.peek().is_some_and(|stmt| extra_headers(stmt)) {
        stmts.next();
    }
    matches!(stmts.next(), Some(Stmt::Expr(Expr::Match(result), _))
        if result.attrs.is_empty() && matches!(direct(&result.expr), Some(Expr::Await(wait))
            if method(&wait.base, "send", 0).is_some_and(|send| field_chain(&send.receiver, &["req"]))))
}

pub(super) fn scan(path: &std::path::Path, file: &syn::File) -> Vec<AstFinding> {
    if !path.ends_with("crates/libs/rustok-core/src/security/audit.rs")
        || !field_type(file, "SiemWebhookConfig", "url", &["String"])
        || !field_type(
            file,
            "SiemWebhookExporter",
            "config",
            &["SiemWebhookConfig"],
        )
        || !field_type(
            file,
            "SiemWebhookExporter",
            "client",
            &["reqwest", "Client"],
        )
        || !unshadowed_roots(
            file,
            &[
                "SiemWebhookConfig",
                "SiemWebhookExporter",
                "AuditEvent",
                "String",
                "reqwest",
                "serde_json",
                "Ok",
                "Err",
                "Some",
            ],
        )
    {
        return Vec::new();
    }
    let mut constructors = Vec::new();
    let mut sends = Vec::new();
    for item in &file.items {
        let Item::Impl(imp) = item else { continue };
        if imp.trait_.is_some() || !type_path(&imp.self_ty, &["SiemWebhookExporter"]) {
            continue;
        }
        for item in &imp.items {
            let syn::ImplItem::Fn(owner) = item else {
                continue;
            };
            let admitted = !conditional_attributes(&imp.attrs)
                && imp.generics.params.is_empty()
                && !conditional_attributes(&owner.attrs)
                && !is_test_item(&owner.attrs)
                && owner.sig.generics.params.is_empty()
                && no_local_items(owner);
            if owner.sig.ident == "new" {
                constructors.push(admitted.then(|| constructor(owner)).flatten());
            } else if owner.sig.ident == "send_batch" {
                sends.push(admitted && sends_events(owner));
            }
        }
    }
    let ([Some(line)], [true]) = (constructors.as_slice(), sends.as_slice()) else {
        return Vec::new();
    };
    vec![AstFinding {
        line: *line,
        pattern_id: RUST_CREDENTIAL_FORM_REDIRECT,
        rule_name: "SIEM Webhook Client Allows Redirect Replay",
        severity: Severity::High,
        message: "The SIEM webhook exporter sends JSON audit events to a configured destination using a client that permits redirects. HTTP 307/308 can replay the event body, and custom credential headers are not necessarily removed on authority changes.".to_owned(),
        suggested_fix: "Reject redirects for the SIEM webhook, including fallback clients, or establish an explicit destination-bound policy for both the body and configured headers.".to_owned(),
    }]
}
