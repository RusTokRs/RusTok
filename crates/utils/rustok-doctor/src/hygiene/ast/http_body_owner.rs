//! Direct, historical stored-response reads at the platform's documented HTTP
//! byte-budget owners. Reuse the existing whole-body diagnostic; this is not
//! general reqwest type resolution or interprocedural resource analysis.
use std::path::Path;

use proc_macro2::TokenTree;
use syn::visit::{self, Visit};
use syn::{Expr, Item, Pat, Stmt};

use super::{AstFinding, Severity};
use crate::catalog::rule::RUST_HTTP_FULL_BODY_BUFFER;
use crate::syntax::{conditional_attributes, expression_attributes};

#[derive(Clone, Copy)]
enum Owner {
    Stripe,
    Artifact,
    Workflow,
}

impl Owner {
    fn path(path: &Path) -> Option<Self> {
        if path.ends_with("crates/modules/rustok-payment/src/stripe_provider.rs") {
            Some(Self::Stripe)
        } else if path.ends_with("crates/modules/rustok-modules/src/capability_http.rs") {
            Some(Self::Artifact)
        } else if path.ends_with("crates/modules/rustok-automation/src/steps/http.rs") {
            Some(Self::Workflow)
        } else {
            None
        }
    }

    fn matches(self, implementation: &syn::ItemImpl, method: &syn::ImplItemFn) -> bool {
        let (owner, trait_name, function) = match self {
            Self::Stripe => ("StripePaymentProvider", None, "post_form"),
            Self::Artifact => (
                "ArtifactHttpCapabilityBroker",
                Some("CapabilityBroker"),
                "invoke",
            ),
            Self::Workflow => ("HttpStep", Some("WorkflowStep"), "execute"),
        };
        matches!(implementation.self_ty.as_ref(), syn::Type::Path(ty)
            if ty.qself.is_none() && ty.path.is_ident(owner))
            && match (&implementation.trait_, trait_name) {
                (None, None) => true,
                (Some((path, _)), Some(name)) => path.is_ident(name),
                _ => false,
            }
            && method.sig.ident == function
            && method.sig.asyncness.is_some()
    }

    fn request_name(self, name: &syn::Ident) -> bool {
        match self {
            Self::Stripe => name == "request",
            Self::Artifact => name == "request_builder",
            Self::Workflow => name == "req" || name == "request",
        }
    }
}

fn simple_ident(expr: &Expr) -> Option<&syn::Ident> {
    let Expr::Path(path) = expr else { return None };
    (path.qself.is_none() && !conditional_attributes(&path.attrs))
        .then(|| path.path.get_ident())
        .flatten()
}

fn binding(pat: &Pat) -> Option<&syn::Ident> {
    let pat = match pat {
        Pat::Type(typed) => typed.pat.as_ref(),
        other => other,
    };
    let Pat::Ident(binding) = pat else {
        return None;
    };
    (binding.by_ref.is_none()
        && binding.subpat.is_none()
        && !conditional_attributes(&binding.attrs))
    .then_some(&binding.ident)
}

fn local(statement: &Stmt) -> Option<(&syn::Ident, &Expr)> {
    let Stmt::Local(local) = statement else {
        return None;
    };
    if conditional_attributes(&local.attrs) {
        return None;
    }
    let init = local.init.as_ref()?;
    if init.diverge.is_some() {
        return None;
    }
    Some((binding(&local.pat)?, init.expr.as_ref()))
}

// Recognize only direct result adapters after one await. In particular, a
// generic helper or alias is not transparent.
fn awaited_call(mut expr: &Expr) -> Option<&syn::ExprMethodCall> {
    for _ in 0..8 {
        if conditional_attributes(expression_attributes(expr)) {
            return None;
        }
        expr = match expr {
            Expr::Try(inner) => &inner.expr,
            Expr::Paren(inner) => &inner.expr,
            Expr::MethodCall(call)
                if call.turbofish.is_none()
                    && ((call.method == "map_err"
                        || call.method == "unwrap_or"
                        || call.method == "unwrap_or_else")
                        && call.args.len() == 1
                        || call.method == "unwrap_or_default" && call.args.is_empty()) =>
            {
                &call.receiver
            }
            Expr::Await(wait) => {
                let Expr::MethodCall(call) = wait.base.as_ref() else {
                    return None;
                };
                return (!conditional_attributes(&call.attrs)).then_some(call);
            }
            _ => return None,
        };
    }
    None
}

fn match_value(expr: &Expr) -> &Expr {
    match expr {
        Expr::Match(selection) if !conditional_attributes(&selection.attrs) => &selection.expr,
        other => other,
    }
}

fn client_receiver(expr: &Expr) -> bool {
    simple_ident(expr).is_some_and(|name| name == "client")
        || matches!(expr, Expr::Field(field) if matches!(&field.member, syn::Member::Named(name) if name == "client")
            && simple_ident(&field.base).is_some_and(|name| name == "self")
            && !conditional_attributes(&field.attrs))
}

fn request_chain(mut expr: &Expr) -> bool {
    for _ in 0..8 {
        let Expr::MethodCall(call) = expr else {
            return false;
        };
        if call.turbofish.is_some() || conditional_attributes(&call.attrs) {
            return false;
        }
        if client_receiver(&call.receiver) {
            return (call.method == "request" && call.args.len() == 2)
                || (["post", "get", "put", "patch", "delete"]
                    .iter()
                    .any(|verb| call.method == *verb)
                    && call.args.len() == 1);
        }
        if (call.method == "timeout" || call.method == "bearer_auth" || call.method == "form")
            && call.args.len() == 1
        {
            expr = &call.receiver;
        } else {
            return false;
        }
    }
    false
}

fn request_origin(owner: Owner, statements: &[Stmt], request: &syn::Ident) -> bool {
    let Some((_, init)) = statements
        .iter()
        .rev()
        .filter_map(local)
        .find(|(name, _)| *name == request)
    else {
        return false;
    };
    if request_chain(init) {
        return true;
    }
    // The old workflow selected a request builder using the exact HTTP
    // methods and returned an error for unsupported methods.
    if matches!(owner, Owner::Workflow)
        && let Expr::Match(selection) = init
    {
        return !conditional_attributes(&selection.attrs)
            && selection.arms.iter().any(|arm| request_chain(&arm.body))
            && selection.arms.iter().all(|arm| {
                request_chain(&arm.body)
                    || matches!(arm.body.as_ref(), Expr::Block(block) if
                    matches!(block.block.stmts.last(), Some(Stmt::Expr(Expr::Return(_), _))))
            });
    }
    false
}

fn built_request(owner: Owner, statements: &[Stmt], name: &syn::Ident) -> bool {
    if name != "request" {
        return false;
    }
    let Some((_, Expr::Try(propagate))) = statements
        .iter()
        .rev()
        .filter_map(local)
        .find(|(binding, _)| *binding == name)
    else {
        return false;
    };
    let Expr::MethodCall(map) = propagate.expr.as_ref() else {
        return false;
    };
    if map.method != "map_err"
        || map.args.len() != 1
        || map.turbofish.is_some()
        || conditional_attributes(&map.attrs)
    {
        return false;
    }
    let Expr::MethodCall(build) = map.receiver.as_ref() else {
        return false;
    };
    build.method == "build"
        && build.args.is_empty()
        && build.turbofish.is_none()
        && !conditional_attributes(&build.attrs)
        && simple_ident(&build.receiver).is_some_and(|request| {
            owner.request_name(request) && request_origin(owner, statements, request)
        })
}

fn returns_ok_binding(expr: &Expr, name: &syn::Ident) -> bool {
    matches!(expr, Expr::Match(selection) if !conditional_attributes(&selection.attrs)
        && matches!(selection.arms.first(), Some(arm) if
            !conditional_attributes(&arm.attrs)
            && matches!(&arm.pat, Pat::TupleStruct(pat) if pat.path.is_ident("Ok")
                && pat.elems.len() == 1 && binding(&pat.elems[0]) == Some(name))
            && simple_ident(&arm.body) == Some(name)))
}

// Owner method and canonical local names are deliberately part of the proof
// boundary; no generic interpretation of a method named send is made.
fn sent_response<'a>(
    owner: Owner,
    statement: &'a Stmt,
    preceding: &[Stmt],
) -> Option<&'a syn::Ident> {
    let (name, init) = local(statement)?;
    if name != "response" && !(matches!(owner, Owner::Workflow) && name == "resp") {
        return None;
    }
    let call = awaited_call(match_value(init))?;
    let direct_send = call.method == "send"
        && call.args.is_empty()
        && simple_ident(&call.receiver).is_some_and(|request| {
            owner.request_name(request) && request_origin(owner, preceding, request)
        })
        && !matches!(init, Expr::Match(_));
    let artifact_execute = matches!(owner, Owner::Artifact)
        && call.method == "execute"
        && call.args.len() == 1
        && simple_ident(&call.receiver).is_some_and(|name| name == "client")
        && simple_ident(&call.args[0])
            .is_some_and(|request| built_request(owner, preceding, request))
        && returns_ok_binding(init, name);
    (call.turbofish.is_none() && (direct_send || artifact_execute)).then_some(name)
}

fn whole_body_read(statement: &Stmt, response: &syn::Ident) -> Option<usize> {
    let expr = match statement {
        Stmt::Expr(expr, _) => expr,
        _ => local(statement)?.1,
    };
    let call = awaited_call(match_value(expr))?;
    ((call.method == "bytes" || call.method == "text" || call.method == "json")
        && (call.method == "json" || call.turbofish.is_none())
        && call.args.is_empty()
        && simple_ident(&call.receiver) == Some(response))
    .then_some(call.method.span().start().line)
}

// Only direct status/header/length observations preserve the admitted
// response identity. An alias, assignment, shadow, ownership transfer or
// unrecognized macro/use terminates this selected-root review.
struct OtherUse<'a> {
    response: &'a syn::Ident,
    found: bool,
}

impl<'ast> Visit<'ast> for OtherUse<'_> {
    fn visit_expr_path(&mut self, path: &'ast syn::ExprPath) {
        if path.qself.is_none() && path.path.get_ident() == Some(self.response) {
            self.found = true;
        }
        visit::visit_expr_path(self, path);
    }

    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        if &pat.ident == self.response {
            self.found = true;
        }
        visit::visit_pat_ident(self, pat);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if simple_ident(&call.receiver) == Some(self.response)
            && call.args.is_empty()
            && call.turbofish.is_none()
            && (call.method == "status"
                || call.method == "headers"
                || call.method == "content_length")
        {
            return;
        }
        visit::visit_expr_method_call(self, call);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        let mut pending = vec![mac.tokens.clone().into_iter()];
        while let Some(iter) = pending.last_mut() {
            match iter.next() {
                Some(TokenTree::Ident(ident)) if ident == *self.response => {
                    self.found = true;
                    return;
                }
                Some(TokenTree::Group(group)) => pending.push(group.stream().into_iter()),
                Some(_) => {}
                None => {
                    pending.pop();
                }
            }
        }
    }

    fn visit_item(&mut self, _: &'ast Item) {
        self.found = true;
    }
}

fn scan_method(owner: Owner, block: &syn::Block) -> Option<AstFinding> {
    let (index, response) = block.stmts.iter().enumerate().find_map(|(index, stmt)| {
        sent_response(owner, stmt, &block.stmts[..index]).map(|name| (index, name))
    })?;
    for statement in &block.stmts[index + 1..] {
        if let Some(line) = whole_body_read(statement, response) {
            return Some(AstFinding {
                line,
                pattern_id: RUST_HTTP_FULL_BODY_BUFFER,
                rule_name: "HTTP Owner Response Materialized Before Enforcing Byte Budget",
                severity: Severity::Medium,
                message: "The recognized HTTP owner consumes its stored response through a whole-body read. Header length and post-read checks do not enforce the byte budget during materialization.".to_owned(),
                suggested_fix: "Use the owner's streaming chunk loop and enforce the configured byte budget before appending each chunk, preserving status and remote outcome/error semantics.".to_owned(),
            });
        }
        let mut other = OtherUse {
            response,
            found: false,
        };
        other.visit_stmt(statement);
        if other.found {
            break;
        }
    }
    None
}

pub(in crate::hygiene) fn scan(path: &Path, file: &syn::File) -> Vec<AstFinding> {
    let Some(owner) = Owner::path(path) else {
        return Vec::new();
    };
    let mut findings = Vec::new();
    for item in &file.items {
        let Item::Impl(implementation) = item else {
            continue;
        };
        if conditional_attributes(&implementation.attrs) {
            continue;
        }
        for item in &implementation.items {
            if let syn::ImplItem::Fn(method) = item
                && !conditional_attributes(&method.attrs)
                && owner.matches(implementation, method)
            {
                findings.extend(scan_method(owner, &method.block));
            }
        }
    }
    findings
}
