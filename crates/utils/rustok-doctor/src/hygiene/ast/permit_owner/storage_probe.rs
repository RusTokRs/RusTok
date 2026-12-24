//! Storage's stable probe key must stay owned through write, read and cleanup.
//! The exact historical shapes below do not prove arbitrary cancellation or
//! remote object-store commit/consistency semantics.
use syn::parse::ParseStream;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Expr, Item, Pat, Stmt, Token, UnOp};

use super::{AstFinding, Severity, call, drop_stmt, ident_expr, local, member, method, path_expr};
use crate::catalog::rule::{STORAGE_PROBE_CLEANUP_VERIFICATION, STORAGE_PROBE_WAITER_CANCELLATION};
use crate::syntax::{conditional_attributes, expression_attributes};

fn probe_arg(expr: &Expr) -> bool {
    path_expr(expr, &["probe"])
        || matches!(expr, Expr::Reference(reference) if reference.mutability.is_none()
            && path_expr(&reference.expr, &["probe"]))
}

fn storage_call(expr: &Expr, name: &str, count: usize) -> bool {
    method(expr, name, count).is_some_and(|call| {
        member(&call.receiver, "objects").is_some_and(|base| path_expr(base, &["storage"]))
            && call.args.first().is_some_and(probe_arg)
    })
}

struct InlineIo {
    put: bool,
    delete: bool,
}

impl<'ast> Visit<'ast> for InlineIo {
    fn visit_expr(&mut self, expr: &'ast Expr) {
        if !conditional_attributes(expression_attributes(expr)) {
            visit::visit_expr(self, expr);
        }
    }

    fn visit_expr_await(&mut self, wait: &'ast syn::ExprAwait) {
        self.put |= storage_call(&wait.base, "put_opts", 3);
        self.delete |= storage_call(&wait.base, "delete", 1);
        visit::visit_expr_await(self, wait);
    }

    fn visit_local(&mut self, local: &'ast syn::Local) {
        if !conditional_attributes(&local.attrs) {
            visit::visit_local(self, local);
        }
    }

    fn visit_item(&mut self, _: &'ast Item) {}
    fn visit_expr_async(&mut self, _: &'ast syn::ExprAsync) {}
    fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
}

fn old_inline(function: &syn::ItemFn) -> Option<AstFinding> {
    if function.sig.ident != "probe_storage_backend" {
        return None;
    }
    let [state, guard, key, rest @ ..] = function.block.stmts.as_slice() else {
        return None;
    };
    let (state, state_expr) = local(state)?;
    let (_, Expr::Await(lock)) = local(guard)? else {
        return None;
    };
    let (key, Expr::Try(key_expr)) = local(key)? else {
        return None;
    };
    if state != "state"
        || key != "probe"
        || call(state_expr, &["storage_health_probe_state"], 1).is_none()
        || call(&key_expr.expr, &["storage_health_probe_key"], 1).is_none()
        || !method(&lock.base, "lock", 0).is_some_and(|lock| {
            member(&lock.receiver, "operation_lock").is_some_and(|base| ident_expr(base, state))
        })
    {
        return None;
    }
    let mut io = InlineIo {
        put: false,
        delete: false,
    };
    for stmt in rest {
        io.visit_stmt(stmt);
    }
    (io.put && io.delete).then(|| waiter_finding(lock.span().start().line, true))
}

fn awaited_operation(mut expr: &Expr) -> Option<&Expr> {
    for _ in 0..8 {
        if conditional_attributes(expression_attributes(expr)) {
            return None;
        }
        expr = match expr {
            Expr::Try(propagate) => &propagate.expr,
            Expr::MethodCall(map)
                if (map.method == "map_err" || map.method == "ok_or_else")
                    && map.args.len() == 1
                    && map.turbofish.is_none() =>
            {
                &map.receiver
            }
            Expr::Await(wait) => return Some(&wait.base),
            _ => return None,
        };
    }
    None
}

fn probe_admission(expr: &Expr) -> bool {
    let Some(timeout) =
        awaited_operation(expr).and_then(|expr| call(expr, &["tokio", "time", "timeout"], 2))
    else {
        return false;
    };
    if !path_expr(&timeout.args[0], &["STORAGE_PROBE_IO_TIMEOUT"]) {
        return false;
    }
    call(&timeout.args[1], &["await_worker_startup_or_stop"], 2).is_some_and(|admit| {
        path_expr(&admit.args[0], &["stop"])
            && method(&admit.args[1], "lock_owned", 0).is_some_and(|lock| {
                call(&lock.receiver, &["Arc", "clone"], 1).is_some_and(|clone| {
                    matches!(&clone.args[0], Expr::Reference(reference)
                        if reference.mutability.is_none() && member(&reference.expr, "operation_lock")
                            .is_some_and(|base| path_expr(base, &["state"])))
                })
            })
    })
}

fn operation_result(expr: &Expr) -> bool {
    matches!(expr, Expr::Await(wait) if !conditional_attributes(&wait.attrs)
        && path_expr(&wait.base, &["operation"]))
}

fn operation_suffix(stmts: &[Stmt]) -> Option<&[Stmt]> {
    // The historical task awaited the operation directly. The current task
    // records the completed result before releasing the guard.
    match stmts {
        [prefix @ .., Stmt::Expr(expr, None)] if operation_result(expr) => Some(prefix),
        [
            prefix @ ..,
            first,
            Stmt::Expr(record, _),
            Stmt::Expr(result, None),
        ] => {
            let (name, value) = local(first)?;
            if !operation_result(value) || !ident_expr(result, name) {
                return None;
            }
            call(record, &["record_backend_health"], 1)
                .is_some_and(|record| {
                    method(&record.args[0], "is_ok", 0)
                        .is_some_and(|is_ok| ident_expr(&is_ok.receiver, name))
                })
                .then_some(prefix)
        }
        _ => None,
    }
}

fn prefix_releases_guard(prefix: &[Stmt], guard: &syn::Ident) -> bool {
    match prefix {
        [] => true,
        [first] => {
            drop_stmt(first, guard)
                || matches!(first, Stmt::Local(local)
                if !conditional_attributes(&local.attrs) && matches!(local.pat, Pat::Wild(_))
                    && local.init.as_ref().is_some_and(|init| init.diverge.is_none()
                        && ident_expr(&init.expr, guard)))
        }
        [first, second] => local(first)
            .is_some_and(|(binding, init)| ident_expr(init, guard) && drop_stmt(second, binding)),
        _ => false,
    }
}

fn worker_task(rest: &[Stmt]) -> Option<(&syn::ExprCall, &syn::ExprAsync)> {
    let [Stmt::Expr(join, None)] = rest else {
        return None;
    };
    let spawn = call(awaited_operation(join)?, &["tokio", "spawn"], 1)?;
    let Expr::Async(task) = &spawn.args[0] else {
        return None;
    };
    (task.capture.is_some() && !conditional_attributes(&task.attrs)).then_some((spawn, task))
}

fn worker_probe(function: &syn::ItemFn) -> Option<AstFinding> {
    if function.sig.ident != "run_owned_storage_probe" {
        return None;
    }
    let [admission, rest @ ..] = function.block.stmts.as_slice() else {
        return None;
    };
    let (guard, init) = local(admission)?;
    if !probe_admission(init) {
        return None;
    }
    if operation_suffix(rest).is_some_and(|prefix| prefix.is_empty()) {
        return Some(waiter_finding(init.span().start().line, true));
    }
    let (_, task) = worker_task(rest)?;
    prefix_releases_guard(operation_suffix(&task.block.stmts)?, guard)
        .then(|| waiter_finding(task.span().start().line, false))
}

fn propagated_admission(expr: &Expr) -> bool {
    let Expr::Try(available) = expr else {
        return false;
    };
    let Some(option) = method(&available.expr, "ok_or_else", 1) else {
        return false;
    };
    let Expr::Try(bounded) = option.receiver.as_ref() else {
        return false;
    };
    let Some(mapped) = method(&bounded.expr, "map_err", 1) else {
        return false;
    };
    !conditional_attributes(&available.attrs)
        && !conditional_attributes(&bounded.attrs)
        && matches!(mapped.receiver.as_ref(), Expr::Await(wait) if !conditional_attributes(&wait.attrs))
        && probe_admission(expr)
}

// Positive owner evidence is deliberately separate from the absence of a
// cancellation finding. Only the exact retained-guard/current observation
// sequence authorizes the ordinary spawn-cost selector to abstain.
fn retained_worker_spawn(function: &syn::ItemFn) -> Option<(usize, usize)> {
    if function.sig.asyncness.is_none()
        || conditional_attributes(&function.attrs)
        || !function.sig.generics.params.is_empty()
    {
        return None;
    }
    let [admission, rest @ ..] = function.block.stmts.as_slice() else {
        return None;
    };
    let (guard, init) = local(admission)?;
    if !propagated_admission(init) {
        return None;
    }
    // The task awaits the admitted incoming future and records its result.
    // Require the actual owner parameters, not unrelated names in the body.
    let params: Vec<_> = function
        .sig
        .inputs
        .iter()
        .filter_map(|arg| {
            let syn::FnArg::Typed(arg) = arg else {
                return None;
            };
            let Pat::Ident(binding) = arg.pat.as_ref() else {
                return None;
            };
            (binding.mutability.is_none()
                && binding.by_ref.is_none()
                && binding.subpat.is_none()
                && !conditional_attributes(&binding.attrs)
                && !conditional_attributes(&arg.attrs))
            .then_some(&binding.ident)
        })
        .collect();
    if params.len() != 4
        || !["state", "stop", "operation", "record_backend_health"]
            .iter()
            .all(|name| params.iter().any(|param| *param == *name))
    {
        return None;
    }
    let (spawn, task) = worker_task(rest)?;
    let [keep, result, _, _] = task.block.stmts.as_slice() else {
        return None;
    };
    let [_] = operation_suffix(&task.block.stmts)? else {
        return None;
    };
    // A named local is retained until scope exit; wildcard/early drop/helper
    // transfer are not positive evidence. The suffix has no other guard uses.
    let (binding, retained) = local(keep)?;
    let (result_name, _) = local(result)?;
    if !ident_expr(retained, guard) || binding == result_name || params.contains(&binding) {
        return None;
    }
    let start = spawn.span().start();
    Some((start.line, start.column))
}

pub(super) fn retained_spawn(file: &syn::File) -> Option<(usize, usize)> {
    let mut workers = file.items.iter().filter_map(|item| match item {
        Item::Fn(function) if function.sig.ident == "run_owned_storage_probe" => Some(function),
        _ => None,
    });
    let worker = workers.next()?;
    if workers.next().is_some() {
        return None;
    }
    retained_worker_spawn(worker)
}

fn waiter_finding(line: usize, inline: bool) -> AstFinding {
    AstFinding {
        line,
        pattern_id: STORAGE_PROBE_WAITER_CANCELLATION,
        rule_name: if inline { "Storage Probe Cleanup Owned By Cancellable Waiter" }
            else { "Storage Probe Worker Does Not Retain Its Staging Key Guard" },
        severity: Severity::High,
        message: "The recognized Storage probe does not retain its operation lock in the independently owned task through cleanup. Cancellation can admit a second probe while the previous staging-key operation is still uncertain.".to_owned(),
        suggested_fix: "Move the per-runtime operation guard into the bounded probe task and hold it through write/read/cleanup and result observation; drain that same guard at shutdown.".to_owned(),
    }
}

fn ok_inner(pat: &Pat) -> Option<&Pat> {
    let Pat::TupleStruct(ok) = pat else {
        return None;
    };
    (ok.path.is_ident("Ok") && ok.elems.len() == 1).then(|| &ok.elems[0])
}

fn cleanup_success_guard(stmt: &Stmt, binding: &syn::Ident, expected_true: bool) -> bool {
    let Stmt::Expr(Expr::If(guard), _) = stmt else {
        return false;
    };
    let Expr::Unary(not) = guard.cond.as_ref() else {
        return false;
    };
    let Expr::Macro(mac) = not.expr.as_ref() else {
        return false;
    };
    if !matches!(not.op, UnOp::Not(_))
        || !mac.mac.path.is_ident("matches")
        || conditional_attributes(&guard.attrs)
        || conditional_attributes(&mac.attrs)
    {
        return false;
    }
    let Ok((value, pattern)) = mac.mac.parse_body_with(|input: ParseStream<'_>| {
        let value = input.parse::<Expr>()?;
        input.parse::<Token![,]>()?;
        let pattern = Pat::parse_multi_with_leading_vert(input)?;
        Ok((value, pattern))
    }) else {
        return false;
    };
    ident_expr(&value, binding)
        && match ok_inner(&pattern).and_then(ok_inner) {
            Some(Pat::Lit(lit)) if expected_true => {
                matches!(&lit.lit, syn::Lit::Bool(value) if value.value)
            }
            Some(Pat::Tuple(unit)) if !expected_true => unit.elems.is_empty(),
            _ => false,
        }
}

fn falsely_accepts_head(expr: &Expr) -> Option<usize> {
    let Expr::Async(task) = expr else { return None };
    let [
        Stmt::Expr(Expr::Match(delete), _),
        Stmt::Expr(Expr::Match(head), None),
    ] = task.block.stmts.as_slice()
    else {
        return None;
    };
    if !matches!(delete.expr.as_ref(), Expr::Await(wait) if storage_call(&wait.base, "delete", 1))
        || !matches!(head.expr.as_ref(), Expr::Await(wait) if storage_call(&wait.base, "head", 1))
    {
        return None;
    }
    head.arms.iter().find_map(|arm| {
        if conditional_attributes(&arm.attrs)
            || !matches!(ok_inner(&arm.pat), Some(Pat::Wild(_))) { return None; }
        call(&arm.body, &["Ok"], 1).and_then(|ok| {
            matches!(&ok.args[0], Expr::Lit(lit) if matches!(&lit.lit, syn::Lit::Bool(value) if value.value))
                .then_some(arm.pat.span().start().line)
        })
    })
}

fn cleanup_verification(function: &syn::ItemFn) -> Option<AstFinding> {
    if function.sig.ident != "probe_storage_io" {
        return None;
    }
    let [.., cleanup, guard, Stmt::Expr(result, None)] = function.block.stmts.as_slice() else {
        return None;
    };
    let (binding, Expr::Await(wait)) = local(cleanup)? else {
        return None;
    };
    if binding != "cleanup"
        || !method(result, "map_err", 1)
            .is_some_and(|map| path_expr(&map.receiver, &["round_trip"]))
    {
        return None;
    }
    let timeout = call(&wait.base, &["tokio", "time", "timeout"], 2)?;
    if !path_expr(&timeout.args[0], &["STORAGE_PROBE_IO_TIMEOUT"]) {
        return None;
    }
    let line = if storage_call(&timeout.args[1], "delete", 1)
        && cleanup_success_guard(guard, binding, false)
    {
        timeout.span().start().line
    } else if cleanup_success_guard(guard, binding, true) {
        falsely_accepts_head(&timeout.args[1])?
    } else {
        return None;
    };
    Some(AstFinding {
        line,
        pattern_id: STORAGE_PROBE_CLEANUP_VERIFICATION,
        rule_name: "Storage Probe Cleanup Accepted Without Verified Absence",
        severity: Severity::High,
        message: "The recognized Storage probe can accept cleanup without observing that the staging object is absent. A successful delete response is not absence evidence.".to_owned(),
        suggested_fix: "Keep delete and head verification within the cleanup deadline; accept NotFound as absence and reject an existing object or an unverified result, preserving the original I/O failure.".to_owned(),
    })
}

pub(super) fn scan(file: &syn::File) -> Vec<AstFinding> {
    let mut findings = Vec::new();
    for item in &file.items {
        if let Item::Fn(function) = item
            && function.sig.asyncness.is_some()
            && !conditional_attributes(&function.attrs)
        {
            findings.extend(old_inline(function));
            findings.extend(worker_probe(function));
            findings.extend(cleanup_verification(function));
        }
    }
    findings
}
