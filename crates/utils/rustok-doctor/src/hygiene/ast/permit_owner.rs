//! Review the explicitly documented Auth and OCI permit lifetimes.
//! These are owner-local historical forms, not a generic lock graph or
//! task-cancellation proof.
use std::path::Path;

use syn::spanned::Spanned;
use syn::{Expr, Item, Member, Pat, Stmt};

use super::{AstFinding, Severity};
use crate::catalog::rule::{AUTH_CREDENTIAL_WORK_ADMISSION, OCI_REQUEST_PERMIT_REENTRY};
use crate::syntax::conditional_attributes;

mod deadline_media;
mod exchange_deadline;
mod storage_probe;
use deadline_media::{media_raw_delivery, media_unowned_bytes, queue_deadline};

fn path_is(path: &syn::Path, names: &[&str]) -> bool {
    path.segments.len() == names.len()
        && path
            .segments
            .iter()
            .zip(names)
            .all(|(part, name)| part.ident == *name && part.arguments.is_empty())
}

fn path_expr(expr: &Expr, names: &[&str]) -> bool {
    matches!(expr, Expr::Path(path) if path.qself.is_none()
        && !conditional_attributes(&path.attrs) && path_is(&path.path, names))
}

fn ident_expr(expr: &Expr, name: &syn::Ident) -> bool {
    matches!(expr, Expr::Path(path) if path.qself.is_none()
        && !conditional_attributes(&path.attrs) && path.path.get_ident() == Some(name))
}

fn member<'a>(expr: &'a Expr, name: &str) -> Option<&'a Expr> {
    let Expr::Field(field) = expr else {
        return None;
    };
    (matches!(&field.member, Member::Named(member) if member == name)
        && !conditional_attributes(&field.attrs))
    .then_some(field.base.as_ref())
}

fn method<'a>(expr: &'a Expr, name: &str, arity: usize) -> Option<&'a syn::ExprMethodCall> {
    let Expr::MethodCall(call) = expr else {
        return None;
    };
    (call.method == name
        && call.args.len() == arity
        && call.turbofish.is_none()
        && !conditional_attributes(&call.attrs))
    .then_some(call)
}

fn call<'a>(expr: &'a Expr, names: &[&str], arity: usize) -> Option<&'a syn::ExprCall> {
    let Expr::Call(call) = expr else { return None };
    (path_expr(&call.func, names)
        && call.args.len() == arity
        && !conditional_attributes(&call.attrs))
    .then_some(call)
}

fn local(statement: &Stmt) -> Option<(&syn::Ident, &Expr)> {
    let Stmt::Local(local) = statement else {
        return None;
    };
    let Pat::Ident(binding) = &local.pat else {
        return None;
    };
    let init = local.init.as_ref()?;
    (binding.mutability.is_none()
        && binding.by_ref.is_none()
        && binding.subpat.is_none()
        && init.diverge.is_none()
        && !conditional_attributes(&local.attrs)
        && !conditional_attributes(&binding.attrs))
    .then_some((&binding.ident, init.expr.as_ref()))
}

fn tail(block: &syn::Block) -> Option<&Expr> {
    match block.stmts.last()? {
        Stmt::Expr(expr, None) => Some(expr),
        _ => None,
    }
}

// Peel the exact result adapter shape shared by the old wrappers and the
// current credential worker, preserving the awaited operation.
fn awaited(expr: &Expr) -> Option<&Expr> {
    let Expr::Try(propagate) = expr else {
        return None;
    };
    if conditional_attributes(&propagate.attrs) {
        return None;
    }
    let inner = method(&propagate.expr, "map_err", 1)
        .map_or(propagate.expr.as_ref(), |map| map.receiver.as_ref());
    let Expr::Await(wait) = inner else {
        return None;
    };
    (!conditional_attributes(&wait.attrs)).then_some(wait.base.as_ref())
}

fn spawn(expr: &Expr) -> Option<&syn::ExprCall> {
    let inner = awaited(expr)?;
    call(inner, &["tokio", "task", "spawn_blocking"], 1)
}

fn direct_closure(expr: &Expr) -> Option<&syn::ExprClosure> {
    let Expr::Closure(closure) = expr else {
        return None;
    };
    (closure.capture.is_some()
        && closure.inputs.is_empty()
        && !conditional_attributes(&closure.attrs))
    .then_some(closure)
}

fn host_bypass(function: &syn::ItemFn) -> Option<AstFinding> {
    if function.sig.asyncness.is_none() || conditional_attributes(&function.attrs) {
        return None;
    }
    let spawn = spawn(tail(&function.block)?)?;
    let historical = if function.sig.ident == "dummy_password_hash_async" {
        path_expr(&spawn.args[0], &["dummy_password_hash"])
    } else if function.sig.ident == "hash_password_async" {
        direct_closure(&spawn.args[0])
            .is_some_and(|closure| call(&closure.body, &["hash_password"], 1).is_some())
    } else if function.sig.ident == "verify_password_async" {
        direct_closure(&spawn.args[0])
            .is_some_and(|closure| call(&closure.body, &["verify_password"], 2).is_some())
    } else {
        false
    };
    historical.then(|| AstFinding {
        line: spawn.span().start().line,
        pattern_id: AUTH_CREDENTIAL_WORK_ADMISSION,
        rule_name: "Host Credential Work Bypasses Owner Admission",
        severity: Severity::High,
        message: "A recognized host credential wrapper dispatches blocking work directly instead of using the Auth owner's bounded asynchronous admission. A synchronous inner helper cannot bound the queue before dispatch.".to_owned(),
        suggested_fix: "Delegate to the Auth owner's asynchronous hash, verify or dummy helper; propagate typed saturation before submitting blocking work.".to_owned(),
    })
}

fn work_call(expr: &Expr) -> bool {
    call(expr, &["work"], 0).is_some()
}

fn drops(expr: &Expr, permit: &syn::Ident) -> bool {
    call(expr, &["drop"], 1)
        .or_else(|| call(expr, &["std", "mem", "drop"], 1))
        .is_some_and(|call| ident_expr(&call.args[0], permit))
}

fn drop_stmt(stmt: &Stmt, permit: &syn::Ident) -> bool {
    matches!(stmt, Stmt::Expr(expr, _) if drops(expr, permit))
}

fn worker_releases_early(closure: &syn::ExprClosure, permit: &syn::Ident) -> bool {
    if work_call(&closure.body) {
        return true;
    }
    let Expr::Block(block) = closure.body.as_ref() else {
        return false;
    };
    if conditional_attributes(&block.attrs) {
        return false;
    }
    match block.block.stmts.as_slice() {
        [Stmt::Expr(work, None)] => work_call(work),
        [first, Stmt::Expr(work, None)] if work_call(work) => {
            drop_stmt(first, permit)
                || matches!(first, Stmt::Local(local) if matches!(local.pat, Pat::Wild(_))
                    && !conditional_attributes(&local.attrs)
                    && local.init.as_ref().is_some_and(|init| init.diverge.is_none()
                        && ident_expr(&init.expr, permit)))
        }
        [first, second, Stmt::Expr(work, None)] if work_call(work) => local(first)
            .is_some_and(|(guard, init)| ident_expr(init, permit) && drop_stmt(second, guard)),
        _ => false,
    }
}

fn worker_permit(method_item: &syn::ImplItemFn) -> Option<AstFinding> {
    if method_item.sig.ident != "run"
        || method_item.sig.asyncness.is_none()
        || conditional_attributes(&method_item.attrs)
    {
        return None;
    }
    let [reserve, rest @ ..] = method_item.block.stmts.as_slice() else {
        return None;
    };
    let (permit, init) = local(reserve)?;
    let reserve = method(awaited(init)?, "reserve", 0)?;
    if !path_expr(&reserve.receiver, &["self"]) {
        return None;
    }
    let (before, closure) = match rest {
        [Stmt::Expr(expr, None)] => (false, direct_closure(&spawn(expr)?.args[0])?),
        [stmt, Stmt::Expr(expr, None)] if drop_stmt(stmt, permit) => {
            (true, direct_closure(&spawn(expr)?.args[0])?)
        }
        _ => return None,
    };
    if !(before || worker_releases_early(closure, permit)) {
        return None;
    }
    Some(AstFinding {
        line: closure.span().start().line,
        pattern_id: AUTH_CREDENTIAL_WORK_ADMISSION,
        rule_name: "Credential Slot Not Retained By Blocking Work",
        severity: Severity::High,
        message: "The recognized credential worker releases or does not retain the running permit in the blocking operation. Cancelling its awaiting request can free capacity while the blocking job is still running.".to_owned(),
        suggested_fix: "Move the acquired running permit into the blocking closure and retain it until work exits, including on unwind; do not release it in the awaiting request.".to_owned(),
    })
}

fn impl_is(implementation: &syn::ItemImpl, name: &str) -> bool {
    implementation.trait_.is_none()
        && !conditional_attributes(&implementation.attrs)
        && matches!(implementation.self_ty.as_ref(), syn::Type::Path(ty)
            if ty.qself.is_none() && ty.path.is_ident(name))
}

fn oci_permit_owner(file: &syn::File) -> bool {
    file.items.iter().any(|item| {
        matches!(item, Item::Struct(item) if item.ident == "OciResponse"
        && !conditional_attributes(&item.attrs)
        && item.fields.iter().any(|field| field.ident.as_ref().is_some_and(|name| name == "_permit")
            && !conditional_attributes(&field.attrs)
            && matches!(&field.ty, syn::Type::Path(ty) if ty.qself.is_none()
                && (path_is(&ty.path, &["OwnedSemaphorePermit"])
                    || path_is(&ty.path, &["tokio", "sync", "OwnedSemaphorePermit"])))))
    })
}

fn oci_request<'a>(statement: &'a Stmt, verb: &str) -> Option<&'a syn::Ident> {
    let (binding, init) = local(statement)?;
    let request = method(awaited(init)?, "request", 1)?;
    if !path_expr(&request.receiver, &["self"]) {
        return None;
    }
    let Expr::Struct(input) = &request.args[0] else {
        return None;
    };
    if !path_is(&input.path, &["OciRequest"])
        || input.rest.is_some()
        || conditional_attributes(&input.attrs)
    {
        return None;
    }
    input
        .fields
        .iter()
        .any(|field| {
            matches!(&field.member, Member::Named(name) if name == "method")
                && !conditional_attributes(&field.attrs)
                && path_expr(&field.expr, &["Method", verb])
        })
        .then_some(binding)
}

fn missing_release(stmt: &Stmt, response: &syn::Ident) -> Option<usize> {
    let Stmt::Expr(Expr::Match(selection), _) = stmt else {
        return None;
    };
    if conditional_attributes(&selection.attrs) {
        return None;
    }
    let status = method(&selection.expr, "status", 0)?;
    if !member(&status.receiver, "response").is_some_and(|expr| ident_expr(expr, response)) {
        return None;
    }
    let [ok, missing, error] = selection.arms.as_slice() else {
        return None;
    };
    if [ok, missing, error]
        .iter()
        .any(|arm| conditional_attributes(&arm.attrs))
        || !matches!(&ok.pat, Pat::Path(path) if path_is(&path.path, &["StatusCode", "OK"]))
        || !matches!(ok.body.as_ref(), Expr::Return(_))
        || !matches!(&error.pat, Pat::Wild(_))
        || !matches!(error.body.as_ref(), Expr::Return(_))
        || !matches!(&missing.pat, Pat::Path(path) if path_is(&path.path, &["StatusCode", "NOT_FOUND"]))
    {
        return None;
    }
    match missing.body.as_ref() {
        Expr::Block(block)
            if block.block.stmts.is_empty() && !conditional_attributes(&block.attrs) =>
        {
            Some(missing.pat.span().start().line)
        }
        Expr::Tuple(tuple) if tuple.elems.is_empty() && !conditional_attributes(&tuple.attrs) => {
            Some(missing.pat.span().start().line)
        }
        _ => None,
    }
}

fn oci_reentry(method_item: &syn::ImplItemFn) -> Option<AstFinding> {
    if method_item.sig.ident != "push_blob" || conditional_attributes(&method_item.attrs) {
        return None;
    }
    for window in method_item.block.stmts.windows(3) {
        let Some(response) = oci_request(&window[0], "HEAD") else {
            continue;
        };
        if oci_request(&window[2], "POST") != Some(response) {
            continue;
        }
        if let Some(line) = missing_release(&window[1], response) {
            return Some(AstFinding {
                line,
                pattern_id: OCI_REQUEST_PERMIT_REENTRY,
                rule_name: "OCI HEAD Response Retains Permit Across Upload Request",
                severity: Severity::High,
                message: "The recognized not-found branch leaves the HEAD response holding the OCI transport request permit while starting the next upload request on the same transport. Shadowing the response does not drop the old binding before its replacement initializer.".to_owned(),
                suggested_fix: "Drop the not-found response before requesting the upload session, retaining the permit for the complete response lifetime on other paths.".to_owned(),
            });
        }
    }
    None
}

pub(super) fn retained_storage_spawn(path: &Path, file: &syn::File) -> Option<(usize, usize)> {
    if !path.ends_with("apps/server/src/services/storage_health_probe.rs") {
        return None;
    }
    storage_probe::retained_spawn(file)
}

pub(in crate::hygiene) fn scan(path: &Path, file: &syn::File) -> Vec<AstFinding> {
    let mut findings = Vec::new();
    if path.ends_with("apps/server/src/auth.rs") {
        for item in &file.items {
            if let Item::Fn(function) = item {
                findings.extend(host_bypass(function));
            }
        }
    } else if path.ends_with("crates/modules/rustok-auth/src/credentials.rs") {
        for item in &file.items {
            if let Item::Impl(implementation) = item
                && impl_is(implementation, "CredentialWorkBudget")
            {
                for item in &implementation.items {
                    if let syn::ImplItem::Fn(method) = item {
                        findings.extend(worker_permit(method));
                        findings.extend(queue_deadline(method));
                    }
                }
            }
        }
    } else if path.ends_with("apps/server/src/services/storage_health_probe.rs") {
        findings.extend(storage_probe::scan(file));
    } else if path.ends_with("crates/utils/rustok-build-publication/src/credentials.rs") {
        findings.extend(exchange_deadline::broker_scan(file));
    } else if path.ends_with("crates/modules/rustok-media/src/controllers/mod.rs") {
        findings.extend(exchange_deadline::media_scan(file));
        for item in &file.items {
            if let Item::Fn(function) = item {
                findings.extend(media_raw_delivery(function));
                findings.extend(media_unowned_bytes(function));
            }
        }
    } else if path.ends_with("crates/modules/rustok-modules/src/oci_transport.rs")
        && oci_permit_owner(file)
    {
        for item in &file.items {
            if let Item::Impl(implementation) = item
                && impl_is(implementation, "OciRegistryTransport")
            {
                for item in &implementation.items {
                    if let syn::ImplItem::Fn(method) = item {
                        findings.extend(oci_reentry(method));
                    }
                }
            }
        }
    }
    findings
}
