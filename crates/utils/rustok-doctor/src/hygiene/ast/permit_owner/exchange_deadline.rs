//! Owner-local whole-exchange and multipart deadlines. A byte cap or a
//! timeout on child exit alone is not a deadline on the whole exchange.
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Expr, Item, Pat, Stmt, Token};

use super::{AstFinding, Severity, call, ident_expr, local, method, path_expr, path_is, tail};
use crate::catalog::rule::{CREDENTIAL_BROKER_EXCHANGE_DEADLINE, MEDIA_MULTIPART_READ_DEADLINE};
use crate::syntax::{conditional_attributes, expression_attributes};

fn awaited_operation(mut expr: &Expr) -> Option<&Expr> {
    for _ in 0..8 {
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
            Expr::Await(wait) => return Some(&wait.base),
            _ => return None,
        };
    }
    None
}

fn timeout_call(expr: &Expr) -> Option<&syn::ExprCall> {
    call(expr, &["timeout"], 2).or_else(|| call(expr, &["tokio", "time", "timeout"], 2))
}

fn legacy_broker_exchange(function: &syn::ImplItemFn) -> Option<AstFinding> {
    if function.sig.ident != "acquire"
        || function.sig.asyncness.is_none()
        || conditional_attributes(&function.attrs)
    {
        return None;
    }
    for window in function.block.stmts.windows(3) {
        let Some((output, reader)) = local(&window[0]) else {
            continue;
        };
        let Some(spawn) = call(reader, &["tokio", "spawn"], 1) else {
            continue;
        };
        if output != "output"
            || !call(&spawn.args[0], &["read_bounded"], 1)
                .is_some_and(|read| path_expr(&read.args[0], &["stdout"]))
        {
            continue;
        }
        let Some((status, init)) = local(&window[1]) else {
            continue;
        };
        let Some(timeout) = awaited_operation(init).and_then(timeout_call) else {
            continue;
        };
        if status != "status"
            || !path_expr(&timeout.args[0], &["minimum_ttl"])
            || !method(&timeout.args[1], "wait", 0)
                .is_some_and(|wait| path_expr(&wait.receiver, &["child"]))
        {
            continue;
        }
        let Some((replacement, join)) = local(&window[2]) else {
            continue;
        };
        if replacement == output
            && awaited_operation(join).is_some_and(|join| ident_expr(join, output))
        {
            return Some(broker_finding(timeout.span().start().line, true));
        }
    }
    None
}

fn direct_pipe(stmt: &Stmt, write: bool) -> bool {
    let Some((binding, Expr::Async(task))) = local(stmt) else {
        return false;
    };
    if task.capture.is_none() || conditional_attributes(&task.attrs) {
        return false;
    }
    let [Stmt::Expr(expr, None)] = task.block.stmts.as_slice() else {
        return false;
    };
    let Some(io) = awaited_operation(expr) else {
        return false;
    };
    if write {
        binding == "write"
            && method(io, "write_all", 1).is_some_and(|write| {
                path_expr(&write.receiver, &["stdin"]) && path_expr(&write.args[0], &["request"])
            })
    } else {
        binding == "read"
            && call(io, &["read_bounded"], 1)
                .is_some_and(|read| path_expr(&read.args[0], &["stdout"]))
    }
}

// A direct join of the two canonical unbounded pipe futures and wait has
// no enclosing exchange timeout. Do not reason about arbitrary join macros.
fn unbounded_join(stmt: &Stmt) -> Option<usize> {
    let Stmt::Local(local) = stmt else {
        return None;
    };
    if conditional_attributes(&local.attrs)
        || !matches!(&local.pat, Pat::Tuple(tuple)
        if tuple.elems.len() == 3 && matches!(&tuple.elems[1], Pat::Ident(binding) if binding.ident == "output"))
    {
        return None;
    }
    let Expr::Try(propagate) = local.init.as_ref()?.expr.as_ref() else {
        return None;
    };
    let Expr::Macro(mac) = propagate.expr.as_ref() else {
        return None;
    };
    if !path_is(&mac.mac.path, &["tokio", "try_join"]) || conditional_attributes(&mac.attrs) {
        return None;
    }
    let args = mac
        .mac
        .parse_body_with(Punctuated::<Expr, Token![,]>::parse_terminated)
        .ok()?;
    if args.len() == 3
        && path_expr(&args[0], &["write"])
        && path_expr(&args[1], &["read"])
        && path_expr(&args[2], &["wait"])
    {
        Some(mac.span().start().line)
    } else {
        None
    }
}

fn broker_helper(function: &syn::ItemFn) -> Option<AstFinding> {
    if function.sig.ident != "collect_broker_response"
        || function.sig.asyncness.is_none()
        || conditional_attributes(&function.attrs)
    {
        return None;
    }
    let [write, read, join, Stmt::Expr(result, None)] = function.block.stmts.as_slice() else {
        return None;
    };
    if !(direct_pipe(write, true)
        && direct_pipe(read, false)
        && call(result, &["Ok"], 1).is_some_and(|ok| path_expr(&ok.args[0], &["output"])))
    {
        return None;
    }
    Some(broker_finding(unbounded_join(join)?, false))
}

fn broker_finding(line: usize, legacy: bool) -> AstFinding {
    AstFinding {
        line,
        pattern_id: CREDENTIAL_BROKER_EXCHANGE_DEADLINE,
        rule_name: if legacy { "Credential Broker Wait Timeout Excludes Pipe Reader" }
            else { "Credential Broker Pipe Join Without Exchange Deadline" },
        severity: Severity::High,
        message: if legacy {
            "The recognized credential broker times out child exit but awaits its separately spawned response reader afterwards. The reader can remain blocked or detached on timeout/cancellation.".to_owned()
        } else {
            "The recognized credential broker joins both pipe operations and child completion without an enclosing exchange timeout. Even bounded output can stall under pipe backpressure.".to_owned()
        },
        suggested_fix: "Keep both pipe I/O futures and child completion under one exchange timeout with the owner try_join scope; close pipes and drop the child on failure, timeout or cancellation.".to_owned(),
    }
}

pub(super) fn broker_scan(file: &syn::File) -> Vec<AstFinding> {
    let mut findings = Vec::new();
    for item in &file.items {
        match item {
            Item::Impl(implementation)
                if !conditional_attributes(&implementation.attrs)
                    && matches!(implementation.self_ty.as_ref(), syn::Type::Path(ty)
                    if ty.qself.is_none() && ty.path.is_ident("CommandRegistryCredentialBroker"))
                    && implementation
                        .trait_
                        .as_ref()
                        .is_some_and(|(path, _)| path.is_ident("RegistryCredentialBroker")) =>
            {
                for item in &implementation.items {
                    if let syn::ImplItem::Fn(method) = item {
                        findings.extend(legacy_broker_exchange(method));
                    }
                }
            }
            Item::Fn(function) => findings.extend(broker_helper(function)),
            _ => {}
        }
    }
    findings
}

fn raw_multipart_read(expr: &Expr) -> bool {
    method(expr, "next_field", 0).is_some_and(|read| path_expr(&read.receiver, &["multipart"]))
        || method(expr, "bytes", 0).is_some_and(|read| path_expr(&read.receiver, &["field"]))
}

fn freshly_reset_deadline(expr: &Expr) -> bool {
    let Expr::Binary(add) = expr else {
        return false;
    };
    matches!(add.op, syn::BinOp::Add(_))
        && (call(&add.left, &["Instant", "now"], 0).is_some()
            || call(&add.left, &["tokio", "time", "Instant", "now"], 0).is_some())
        && path_expr(&add.right, &["MULTIPART_READ_TIMEOUT"])
}

fn media_finding(line: usize, reset: bool) -> AstFinding {
    AstFinding {
        line,
        pattern_id: MEDIA_MULTIPART_READ_DEADLINE,
        rule_name: if reset { "Media Multipart Read Restarts Its Deadline" }
            else { "Media Multipart Read Without Overall Deadline" },
        severity: Severity::High,
        message: if reset {
            "The recognized Media multipart reader restarts the read timeout instead of using the original upload deadline. Repeated partial progress can extend slot retention.".to_owned()
        } else {
            "The recognized Media multipart field or body read awaits directly without the owner's overall read deadline; stalled input can retain an admitted upload slot.".to_owned()
        },
        suggested_fix: "Calculate one deadline before multipart collection and use read_multipart_before for field, body and end-of-envelope reads. Keep persistence outside the read deadline.".to_owned(),
    }
}

struct MultipartReview {
    findings: Vec<AstFinding>,
}

impl<'ast> Visit<'ast> for MultipartReview {
    fn visit_expr(&mut self, expr: &'ast Expr) {
        if !conditional_attributes(expression_attributes(expr)) {
            visit::visit_expr(self, expr);
        }
    }

    fn visit_expr_await(&mut self, wait: &'ast syn::ExprAwait) {
        if raw_multipart_read(&wait.base) {
            self.findings
                .push(media_finding(wait.base.span().start().line, false));
        } else if call(&wait.base, &["read_multipart_before"], 2).is_some_and(|call| {
            freshly_reset_deadline(&call.args[0]) && raw_multipart_read(&call.args[1])
        }) {
            self.findings
                .push(media_finding(wait.base.span().start().line, true));
        }
        visit::visit_expr_await(self, wait);
    }

    fn visit_local(&mut self, local: &'ast syn::Local) {
        if !conditional_attributes(&local.attrs) {
            visit::visit_local(self, local);
        }
    }

    fn visit_arm(&mut self, arm: &'ast syn::Arm) {
        if !conditional_attributes(&arm.attrs) {
            visit::visit_arm(self, arm);
        }
    }

    fn visit_item(&mut self, _: &'ast Item) {}
    fn visit_expr_async(&mut self, _: &'ast syn::ExprAsync) {}
    fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
}

pub(super) fn media_scan(file: &syn::File) -> Vec<AstFinding> {
    let mut findings = Vec::new();
    for item in &file.items {
        let Item::Fn(function) = item else { continue };
        if function.sig.asyncness.is_none() || conditional_attributes(&function.attrs) {
            continue;
        }
        if function.sig.ident == "read_multipart_before" {
            if let Some(timeout) = tail(&function.block)
                .and_then(awaited_operation)
                .and_then(timeout_call)
                && path_expr(&timeout.args[0], &["MULTIPART_READ_TIMEOUT"])
                && path_expr(&timeout.args[1], &["read"])
            {
                findings.push(media_finding(timeout.span().start().line, true));
            }
        } else if ["upload", "upload_profile_image", "read_single_file"]
            .iter()
            .any(|name| function.sig.ident == *name)
        {
            let mut review = MultipartReview {
                findings: Vec::new(),
            };
            review.visit_block(&function.block);
            findings.extend(review.findings);
        }
    }
    findings
}
