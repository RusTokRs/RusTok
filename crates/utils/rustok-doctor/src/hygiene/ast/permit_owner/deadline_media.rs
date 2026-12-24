//! Exact owner deadline and response backing-allocation boundaries.
use syn::spanned::Spanned;
use syn::{Expr, Pat, Stmt};

use super::{
    AstFinding, Severity, call, drop_stmt, ident_expr, local, member, method, path_expr, path_is,
    tail,
};
use crate::catalog::rule::{AUTH_CREDENTIAL_QUEUE_DEADLINE, MEDIA_IMAGE_RESPONSE_ADMISSION};
use crate::syntax::{conditional_attributes, expression_attributes};

// The existing owner-specific deadline contract requires a successful
// semaphore acquisition to be observed strictly before the deadline.
// Tokio's timeout result alone cannot establish that.
fn acquire_running(expr: &Expr) -> bool {
    method(expr, "acquire_owned", 0).is_some_and(|acquire| {
        call(&acquire.receiver, &["Arc", "clone"], 1).is_some_and(|clone| {
            matches!(&clone.args[0], Expr::Reference(reference)
                if reference.mutability.is_none()
                    && member(&reference.expr, "running").is_some_and(|base| path_expr(base, &["self"])))
        })
    })
}

fn waiting_acquisition(stmt: &Stmt) -> bool {
    let Some((name, Expr::Try(propagate))) = local(stmt) else {
        return false;
    };
    if name != "_waiting" {
        return false;
    }
    method(&propagate.expr, "map_err", 1).is_some_and(|map| {
        method(&map.receiver, "try_acquire", 0).is_some_and(|acquire| {
            member(&acquire.receiver, "waiting").is_some_and(|base| path_expr(base, &["self"]))
        })
    })
}

// The two fallible result layers are mapped with the owner's error. Do
// not follow arbitrary transformations before or after the awaited timeout.
fn queue_timeout<'a>(
    mut expr: &'a Expr,
    deadline: Option<&syn::Ident>,
) -> Option<&'a syn::ExprCall> {
    for _ in 0..6 {
        if conditional_attributes(expression_attributes(expr)) {
            return None;
        }
        expr = match expr {
            Expr::Try(propagate) => &propagate.expr,
            Expr::MethodCall(map)
                if map.method == "map_err" && map.args.len() == 1 && map.turbofish.is_none() =>
            {
                &map.receiver
            }
            Expr::Await(wait) => {
                let timeout = if let Some(deadline) = deadline {
                    let call = call(&wait.base, &["tokio", "time", "timeout_at"], 2)?;
                    if !ident_expr(&call.args[0], deadline) {
                        return None;
                    }
                    call
                } else {
                    let call = call(&wait.base, &["tokio", "time", "timeout"], 2)?;
                    if !member(&call.args[0], "wait_timeout")
                        .is_some_and(|base| path_expr(base, &["self"]))
                    {
                        return None;
                    }
                    call
                };
                return acquire_running(&timeout.args[1]).then_some(timeout);
            }
            _ => return None,
        };
    }
    None
}

fn instant_now(expr: &Expr) -> bool {
    call(expr, &["tokio", "time", "Instant", "now"], 0).is_some()
}

fn deadline_binding(stmt: &Stmt) -> Option<&syn::Ident> {
    let (name, Expr::Binary(add)) = local(stmt)? else {
        return None;
    };
    (matches!(add.op, syn::BinOp::Add(_))
        && instant_now(&add.left)
        && member(&add.right, "wait_timeout").is_some_and(|base| path_expr(base, &["self"])))
    .then_some(name)
}

fn returns_permit(stmt: &Stmt, permit: &syn::Ident) -> bool {
    matches!(stmt, Stmt::Expr(expr, None) if call(expr, &["Ok"], 1)
        .is_some_and(|call| ident_expr(&call.args[0], permit)))
}

fn late_only_guard(stmt: &Stmt, deadline: &syn::Ident) -> bool {
    let Stmt::Expr(Expr::If(guard), _) = stmt else {
        return false;
    };
    let Expr::Binary(test) = guard.cond.as_ref() else {
        return false;
    };
    guard.else_branch.is_none()
        && !conditional_attributes(&guard.attrs)
        && ((matches!(test.op, syn::BinOp::Gt(_))
            && instant_now(&test.left)
            && ident_expr(&test.right, deadline))
            || (matches!(test.op, syn::BinOp::Lt(_))
                && ident_expr(&test.left, deadline)
                && instant_now(&test.right)))
        && matches!(&guard.then_branch.stmts[..], [Stmt::Expr(Expr::Return(ret), _)]
            if ret.expr.as_deref().and_then(|expr| call(expr, &["Err"], 1))
                .is_some_and(|err| path_expr(&err.args[0], &["AuthError", "CredentialWorkUnavailable"])))
}

pub(super) fn queue_deadline(method_item: &syn::ImplItemFn) -> Option<AstFinding> {
    if method_item.sig.ident != "reserve"
        || method_item.sig.asyncness.is_none()
        || conditional_attributes(&method_item.attrs)
    {
        return None;
    }
    let [Stmt::Expr(Expr::If(_), _), waiting, rest @ ..] = method_item.block.stmts.as_slice()
    else {
        return None;
    };
    if !waiting_acquisition(waiting) {
        return None;
    }
    let (line, late_only) = if let [Stmt::Expr(expr, None)] = rest {
        (queue_timeout(expr, None)?.span().start().line, false)
    } else {
        let [deadline, acquired, remaining @ ..] = rest else {
            return None;
        };
        let deadline = deadline_binding(deadline)?;
        let (permit, init) = local(acquired)?;
        let timeout = queue_timeout(init, Some(deadline))?;
        match remaining {
            [ret] if returns_permit(ret, permit) => (timeout.span().start().line, false),
            [guard, ret] if late_only_guard(guard, deadline) && returns_permit(ret, permit) => {
                (timeout.span().start().line, true)
            }
            _ => return None,
        }
    };
    Some(AstFinding {
        line,
        pattern_id: AUTH_CREDENTIAL_QUEUE_DEADLINE,
        rule_name: if late_only { "Credential Queue Admits At Exclusive Deadline" }
            else { "Credential Queue Timeout Without Exclusive Deadline Recheck" },
        severity: Severity::High,
        message: "A ready semaphore acquisition can win the timeout poll at or after the original queue deadline; the recognized owner return does not reject that boundary.".to_owned(),
        suggested_fix: "Record the original monotonic deadline, acquire with timeout_at, then reject observations at or after that deadline before dispatching credential work.".to_owned(),
    })
}

fn raw_image_bytes(expr: &Expr) -> bool {
    let field = method(expr, "clone", 0).map_or(expr, |clone| &clone.receiver);
    member(field, "bytes").is_some_and(|base| path_expr(base, &["image"]))
}

fn media_success_response(mut expr: &Expr) -> bool {
    let mut ok = false;
    for _ in 0..16 {
        if let Some(header) = method(expr, "header", 2) {
            expr = &header.receiver;
        } else if let Some(status) = method(expr, "status", 1) {
            if !path_expr(&status.args[0], &["StatusCode", "OK"]) {
                return false;
            }
            ok = true;
            expr = &status.receiver;
        } else {
            return ok && call(expr, &["Response", "builder"], 0).is_some();
        }
    }
    false
}

pub(super) fn media_raw_delivery(function: &syn::ItemFn) -> Option<AstFinding> {
    if function.sig.ident != "public_image"
        || function.sig.asyncness.is_none()
        || conditional_attributes(&function.attrs)
    {
        return None;
    }
    let mapped = method(tail(&function.block)?, "map_err", 1)?;
    let body = method(&mapped.receiver, "body", 1)?;
    if !media_success_response(&body.receiver) {
        return None;
    }
    let from = call(&body.args[0], &["Body", "from"], 1)?;
    if !raw_image_bytes(&from.args[0]) {
        return None;
    }
    Some(media_finding(from.span().start().line))
}

pub(super) fn media_unowned_bytes(function: &syn::ItemFn) -> Option<AstFinding> {
    if function.sig.ident != "admitted_image_bytes" || conditional_attributes(&function.attrs) {
        return None;
    }
    if function.sig.inputs.len() != 2 {
        return None;
    }
    let (syn::FnArg::Typed(bytes), syn::FnArg::Typed(permit)) =
        (&function.sig.inputs[0], &function.sig.inputs[1])
    else {
        return None;
    };
    let (Pat::Ident(bytes_name), Pat::Ident(permit_name)) = (&*bytes.pat, &*permit.pat) else {
        return None;
    };
    if bytes_name.ident != "bytes"
        || permit_name.ident != "permit"
        || !matches!(&*bytes.ty, syn::Type::Path(path) if path_is(&path.path, &["bytes", "Bytes"]))
        || !matches!(&*permit.ty, syn::Type::Path(path) if path.path.segments.last().is_some_and(|part| part.ident == "SemaphorePermit"))
    {
        return None;
    }
    let expr = tail(&function.block)?;
    let raw = ident_expr(expr, &bytes_name.ident)
        || method(expr, "clone", 0)
            .is_some_and(|clone| ident_expr(&clone.receiver, &bytes_name.ident));
    if !raw {
        return None;
    }
    let known = match &function.block.stmts[..] {
        [Stmt::Expr(_, None)] => true,
        [first, Stmt::Expr(_, None)] => {
            drop_stmt(first, &permit_name.ident)
                || local(first).is_some_and(|(_, init)| ident_expr(init, &permit_name.ident))
                || matches!(first, Stmt::Local(local) if matches!(local.pat, Pat::Wild(_))
                && local.init.as_ref().is_some_and(|init| ident_expr(&init.expr, &permit_name.ident)))
        }
        _ => false,
    };
    known.then(|| media_finding(expr.span().start().line))
}

fn media_finding(line: usize) -> AstFinding {
    AstFinding {
        line,
        pattern_id: MEDIA_IMAGE_RESPONSE_ADMISSION,
        rule_name: "Media Image Response Does Not Own Its Admission Slot",
        severity: Severity::High,
        message: "The recognized successful Media image response returns raw bytes without attaching the response slot to their backing allocation. Transport clones can retain the allocation after the handler or wrapper returns.".to_owned(),
        suggested_fix: "Reserve the process-wide image slot before reading and move it into the Bytes backing owner through admitted_image_bytes; release only when the final transport clone is dropped. A bodyless validated 304 need not retain a slot.".to_owned(),
    }
}
