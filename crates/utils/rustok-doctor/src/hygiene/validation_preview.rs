//! D04.2 dataflow consumer; activation is gated by hygiene policy.
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    path::Path,
};

use syn::{Expr, spanned::Spanned, visit::Visit};

use crate::{
    catalog::rule::{
        CHECK_THEN_UNWRAP, RUST_GUARD_TARGET_MISMATCH, RUST_IGNORED_VALIDATION_RESULT,
        RUST_INVERTED_RESULT_GUARD, RUST_MUTATION_BEFORE_VALIDATION, RUST_STALE_VALIDATION,
        RUST_VALIDATION_BEFORE_SUCCESS, RUST_VALIDATION_RESULT_REPLACED,
    },
    dataflow::{self, GuardCondition, GuardOutcome, GuardSink, SourceMap, TargetRelation},
};

#[derive(Debug, PartialEq, Eq)]
struct Candidate {
    rule_id: &'static str,
    guard: Range<usize>,
    anchor: usize,
    sink: Range<usize>,
    outcome: GuardOutcome,
    uncertain: bool,
    conditional: bool,
}

#[derive(Debug, PartialEq, Eq)]
struct LifecycleCandidate {
    rule_id: &'static str,
    source: Range<usize>,
    success: Option<Range<usize>>,
    anchor: usize,
    conditional: bool,
}

#[derive(Debug, PartialEq, Eq)]
struct TargetCandidate {
    rule_id: &'static str,
    guard: Range<usize>,
    operation: Range<usize>,
    conditional: bool,
}

#[derive(Default)]
struct Preview {
    candidates: Vec<Candidate>,
    lifecycle: Vec<LifecycleCandidate>,
    targets: Vec<TargetCandidate>,
    replacements: Vec<LifecycleCandidate>,
    incomplete: bool,
    incomplete_stages: BTreeSet<&'static str>,
}

// Name-based review only: neither receiver type nor Not is resolved.
// Polarity describes the conventional Option/Result contract.
fn predicate(mut expr: &Expr) -> Option<(&syn::ExprMethodCall, bool)> {
    let mut negated = false;
    for _ in 0..128 {
        match expr {
            Expr::Paren(value) if value.attrs.is_empty() => expr = &value.expr,
            Expr::Group(value) if value.attrs.is_empty() => expr = &value.expr,
            Expr::Unary(value)
                if value.attrs.is_empty() && matches!(&value.op, syn::UnOp::Not(_)) =>
            {
                negated = !negated;
                expr = &value.expr;
            }
            Expr::MethodCall(call)
                if call.attrs.is_empty() && call.turbofish.is_none() && call.args.is_empty() =>
            {
                let positive = if call.method == "is_some" || call.method == "is_ok" {
                    true
                } else if call.method == "is_none" || call.method == "is_err" {
                    false
                } else {
                    return None;
                };
                return Some((call, positive != negated));
            }
            _ => return None,
        }
    }
    None
}

fn guard_receiver(expr: &Expr) -> Option<GuardCondition<'_>> {
    predicate(expr).map(|(call, positive)| GuardCondition {
        receiver: call.receiver.as_ref(),
        // Only the opposite Result status on the direct true branch
        // is a candidate for the inverted-result rule.
        direct_exit_status: (call.method == "is_ok" || call.method == "is_err")
            .then_some(!positive),
    })
}

fn returned_status(expr: &Expr) -> Option<bool> {
    let Expr::Return(ret) = expr else {
        return None;
    };
    if !ret.attrs.is_empty() {
        return None;
    }
    result_status(ret.expr.as_deref()?)
}

fn result_status(mut expr: &Expr) -> Option<bool> {
    // Match the legacy constructor's transparent outer parentheses, but
    // keep the original return expression as the caller's evidence.
    for _ in 0..128 {
        match expr {
            Expr::Paren(value) if value.attrs.is_empty() => expr = &value.expr,
            Expr::Group(value) if value.attrs.is_empty() => expr = &value.expr,
            _ => break,
        }
    }
    let Expr::Call(call) = expr else {
        return None;
    };
    if !call.attrs.is_empty() || call.args.len() != 1 {
        return None;
    }
    let Expr::Path(path) = call.func.as_ref() else {
        return None;
    };
    if path.qself.is_some() || !path.attrs.is_empty() {
        return None;
    }
    let constructor = path.path.get_ident()?;
    if constructor == "Err" {
        return Some(false);
    }
    (constructor == "Ok"
        && matches!(call.args.first(),
        Some(Expr::Tuple(tuple)) if tuple.attrs.is_empty() && tuple.elems.is_empty()))
    .then_some(true)
}

fn sink_receiver(expr: &Expr) -> Option<GuardSink<'_>> {
    if let Some(status) = returned_status(expr) {
        return Some(GuardSink::Exit(status));
    }
    let Expr::MethodCall(call) = expr else {
        return None;
    };
    (call.attrs.is_empty()
        && call.turbofish.is_none()
        && ((call.method == "unwrap" && call.args.is_empty())
            || (call.method == "expect" && call.args.len() == 1)))
        .then_some(GuardSink::Receiver(call.receiver.as_ref()))
}

fn validation_result(mut expr: &Expr) -> bool {
    for _ in 0..128 {
        match expr {
            Expr::Paren(value) if value.attrs.is_empty() => expr = &value.expr,
            Expr::Group(value) if value.attrs.is_empty() => expr = &value.expr,
            Expr::Await(value) if value.attrs.is_empty() => expr = &value.base,
            Expr::MethodCall(call) if call.attrs.is_empty() => {
                return super::ast::predicate_method_name(&call.method.to_string());
            }
            Expr::Call(call) if call.attrs.is_empty() => {
                let Expr::Path(path) = call.func.as_ref() else {
                    return false;
                };
                return path.qself.is_none()
                    && path.attrs.is_empty()
                    && path.path.segments.last().is_some_and(|part| {
                        super::ast::predicate_method_name(&part.ident.to_string())
                    });
            }
            // In particular Try is not transparent: the result is handled.
            _ => return false,
        }
    }
    false
}

// D05.1: a separate fixture producer until the new rule has its own
// parity review. Do not expand the nine-rule D04 approval set implicitly.
#[cfg(test)]
fn fail_open_preview(path: &Path, original: &str) -> (Vec<super::parity_preview::Witness>, bool) {
    use crate::catalog::rule::RUST_VALIDATION_FAIL_OPEN;
    use dataflow::Classification::{Candidate, Unknown};
    use std::cell::Cell;

    fn select(expr: &Expr) -> Option<&Expr> {
        let Expr::MethodCall(call) = expr else {
            return None;
        };
        super::ast::validation_success_fallback(call).then_some(call.receiver.as_ref())
    }

    let Ok(file) = syn::parse_file(original) else {
        return (Vec::new(), true);
    };
    let Some(map) = SourceMap::new(original, &file) else {
        return (Vec::new(), true);
    };
    let observed = super::parity_preview::Observed::scan(path, original);
    let starts: Vec<_> = std::iter::once(0)
        .chain(original.match_indices('\n').map(|(offset, _)| offset + 1))
        .collect();
    let incomplete = Cell::new(observed.parse_failed);
    let classify = |expr: &Expr| {
        if !validation_result(expr) {
            return Unknown;
        }
        // A named validation-shaped call is not a resolved return-type
        // contract. Keep may-origins, including across opaque effects.
        match map.range(expr.span()) {
            Some(range) => Candidate((range.start, range.end)),
            None => {
                incomplete.set(true);
                Unknown
            }
        }
    };
    let mut witnesses = Vec::new();
    let flow_incomplete = dataflow::visit_completed_calls(
        &file,
        classify,
        None,
        select,
        |expr, origins, conditional| {
            let Expr::MethodCall(call) = expr else {
                incomplete.set(true);
                return;
            };
            let (Some(anchor), Some(sink)) =
                (map.range(expr.span()), map.range(call.method.span()))
            else {
                incomplete.set(true);
                return;
            };
            let line = starts.partition_point(|start| *start <= anchor.start);
            for (start, end) in origins {
                witnesses.push(super::parity_preview::Witness {
                    key: (RUST_VALIDATION_FAIL_OPEN.id(), line),
                    source: start..end,
                    sink: sink.clone(),
                    anchor: anchor.start,
                    excluded: !observed.ast.contains(&line),
                    conditional,
                    guard_uncertain: None,
                });
            }
        },
    );
    witnesses.sort_by_key(|w| (w.key, w.anchor, w.source.start, w.source.end, w.sink.start));
    witnesses.dedup();
    (witnesses, !flow_incomplete.is_empty() || incomplete.get())
}

// D05.1 filtered clone candidate. Keep the same narrow names and method
// shapes as the legacy detector; only the local identity/order query widens.
#[cfg(test)]
fn filtered_query_preview(
    path: &Path,
    original: &str,
) -> (Vec<super::parity_preview::Witness>, bool) {
    use crate::catalog::rule::RUST_FILTERED_QUERY_NOT_EXECUTED;
    use std::cell::Cell;

    fn peel(mut expr: &Expr) -> Option<&Expr> {
        for _ in 0..128 {
            match expr {
                Expr::Paren(value) if value.attrs.is_empty() => expr = &value.expr,
                Expr::Group(value) if value.attrs.is_empty() => expr = &value.expr,
                _ => return Some(expr),
            }
        }
        None
    }
    fn query_name(expr: &Expr) -> Option<&syn::Ident> {
        let Expr::Path(path) = peel(expr)? else {
            return None;
        };
        if path.qself.is_some() || !path.attrs.is_empty() {
            return None;
        }
        path.path.get_ident()
    }
    fn source(expr: &Expr) -> Option<&Expr> {
        let Expr::MethodCall(filter) = peel(expr)? else {
            return None;
        };
        if !filter.attrs.is_empty()
            || filter.turbofish.is_some()
            || filter.method != "filter"
            || filter.args.len() != 1
        {
            return None;
        }
        let Expr::MethodCall(clone) = peel(&filter.receiver)? else {
            return None;
        };
        if !clone.attrs.is_empty()
            || clone.turbofish.is_some()
            || clone.method != "clone"
            || !clone.args.is_empty()
        {
            return None;
        }
        let receiver = clone.receiver.as_ref();
        matches!(
            query_name(receiver)?.to_string().as_str(),
            "query" | "select" | "base_query"
        )
        .then_some(receiver)
    }
    fn sink(expr: &Expr) -> Option<&Expr> {
        let Expr::Try(tried) = peel(expr)? else {
            return None;
        };
        if !tried.attrs.is_empty() {
            return None;
        }
        let mut call = peel(&tried.expr)?;
        if let Expr::Await(awaited) = call {
            if !awaited.attrs.is_empty() {
                return None;
            }
            call = peel(&awaited.base)?;
        }
        let Expr::MethodCall(call) = call else {
            return None;
        };
        if !call.attrs.is_empty()
            || call.turbofish.is_some()
            || call.args.len() != 1
            || query_name(call.args.first()?).is_none()
            || !matches!(
                call.method.to_string().as_str(),
                "all" | "one" | "fetch_all" | "fetch_one" | "fetch_optional"
            )
        {
            return None;
        }
        query_name(&call.receiver)?;
        Some(call.receiver.as_ref())
    }
    let Ok(file) = syn::parse_file(original) else {
        return (Vec::new(), true);
    };
    let Some(map) = SourceMap::new(original, &file) else {
        return (Vec::new(), true);
    };
    let observed = super::parity_preview::Observed::scan(path, original);
    let starts: Vec<_> = std::iter::once(0)
        .chain(original.match_indices('\n').map(|(offset, _)| offset + 1))
        .collect();
    let incomplete = Cell::new(observed.parse_failed);
    let mut witnesses = Vec::new();
    let flow_incomplete =
        dataflow::visit_unused_derivation(&file, source, sink, |source, sink, conditional| {
            let (Some(source), Some(sink)) = (map.range(source.span()), map.range(sink.span()))
            else {
                incomplete.set(true);
                return;
            };
            let line = starts.partition_point(|start| *start <= sink.start);
            witnesses.push(super::parity_preview::Witness {
                key: (RUST_FILTERED_QUERY_NOT_EXECUTED.id(), line),
                source,
                anchor: sink.start,
                sink,
                excluded: !observed.ast.contains(&line),
                conditional,
                guard_uncertain: None,
            });
        });
    witnesses.sort_by_key(|w| (w.key, w.anchor, w.source.start, w.source.end, w.sink.end));
    witnesses.dedup();
    (witnesses, flow_incomplete || incomplete.get())
}

// D05.1 direct delegations with bounded, transparent local preparation.
// All modeled reads of a parameter suppress the omission candidate.
#[cfg(test)]
fn forwarding_preview(path: &Path, original: &str) -> (Vec<super::parity_preview::Witness>, bool) {
    use crate::catalog::rule::{
        RUST_FORWARDING_AUTHORITY_OMITTED, RUST_FORWARDING_QUERY_PARAMETER_OMITTED,
    };
    use std::cell::Cell;

    fn peel(mut expr: &Expr) -> Option<&Expr> {
        for _ in 0..128 {
            match expr {
                Expr::Paren(value) if value.attrs.is_empty() => expr = &value.expr,
                Expr::Group(value) if value.attrs.is_empty() => expr = &value.expr,
                _ => return Some(expr),
            }
        }
        None
    }
    fn name(expr: &Expr) -> Option<&syn::Ident> {
        let Expr::Path(path) = peel(expr)? else {
            return None;
        };
        if !path.attrs.is_empty() || path.qself.is_some() {
            return None;
        }
        path.path.get_ident()
    }
    fn simple_value(expr: &Expr) -> bool {
        let Some(expr) = peel(expr) else {
            return false;
        };
        match expr {
            Expr::Path(_) => name(expr).is_some(),
            Expr::Lit(value) => value.attrs.is_empty(),
            Expr::Reference(value) => {
                value.attrs.is_empty() && value.mutability.is_none() && name(&value.expr).is_some()
            }
            Expr::MethodCall(call) => {
                call.attrs.is_empty()
                    && call.turbofish.is_none()
                    && call.method == "clone"
                    && call.args.is_empty()
                    && name(&call.receiver).is_some()
            }
            _ => false,
        }
    }
    fn select<'a>(signature: &'a syn::Signature, block: &'a syn::Block) -> Option<&'a Expr> {
        if signature.abi.is_some()
            || signature.variadic.is_some()
            || !signature.generics.params.is_empty()
            || signature.generics.where_clause.is_some()
        {
            return None;
        }
        let mut input_count = 0usize;
        for argument in &signature.inputs {
            if let syn::FnArg::Typed(argument) = argument {
                let syn::Pat::Ident(binding) = argument.pat.as_ref() else {
                    return None;
                };
                if !argument.attrs.is_empty()
                    || !binding.attrs.is_empty()
                    || binding.by_ref.is_some()
                    || binding.subpat.is_some()
                    || binding.ident.to_string().starts_with('_')
                {
                    return None;
                }
                input_count += 1;
            }
        }
        let (last, prefix) = block.stmts.split_last()?;
        for statement in prefix {
            let syn::Stmt::Local(local) = statement else {
                return None;
            };
            let syn::Pat::Ident(binding) = &local.pat else {
                return None;
            };
            let init = local.init.as_ref()?;
            if !local.attrs.is_empty()
                || !binding.attrs.is_empty()
                || binding.by_ref.is_some()
                || binding.subpat.is_some()
                || init.diverge.is_some()
                || !simple_value(&init.expr)
            {
                return None;
            }
        }
        let syn::Stmt::Expr(expr, ending) = last else {
            return None;
        };
        let expr = match peel(expr)? {
            Expr::Return(ret) if ret.attrs.is_empty() => peel(ret.expr.as_deref()?)?,
            expr if ending.is_none() => expr,
            _ => return None,
        };
        let expr = match expr {
            Expr::Await(value) if value.attrs.is_empty() => peel(&value.base)?,
            expr => expr,
        };
        let args = match expr {
            Expr::MethodCall(call)
                if call.attrs.is_empty()
                    && call.turbofish.is_none()
                    && call.method == signature.ident =>
            {
                let receiver = peel(&call.receiver)?;
                let named_delegate = name(receiver).is_some_and(|receiver| {
                    matches!(
                        receiver.to_string().as_str(),
                        "inner"
                            | "backend"
                            | "service"
                            | "port"
                            | "repo"
                            | "client"
                            | "adapter"
                            | "delegate"
                    )
                });
                let self_field = matches!(receiver, Expr::Field(field) if field.attrs.is_empty()
                    && name(&field.base).is_some_and(|name| name == "self")
                    && matches!(&field.member, syn::Member::Named(_)));
                if !named_delegate && !self_field {
                    return None;
                }
                &call.args
            }
            Expr::Call(call) if call.attrs.is_empty() => {
                let Expr::Path(path) = peel(&call.func)? else {
                    return None;
                };
                if !path.attrs.is_empty()
                    || path.qself.is_some()
                    || path.path.segments.len() < 2
                    || !path
                        .path
                        .segments
                        .last()
                        .is_some_and(|part| part.ident == signature.ident)
                    || path
                        .path
                        .segments
                        .iter()
                        .any(|part| !matches!(&part.arguments, syn::PathArguments::None))
                {
                    return None;
                }
                &call.args
            }
            _ => return None,
        };
        (args.len() <= input_count && args.iter().all(simple_value)).then_some(expr)
    }
    let Ok(file) = syn::parse_file(original) else {
        return (Vec::new(), true);
    };
    let Some(map) = SourceMap::new(original, &file) else {
        return (Vec::new(), true);
    };
    let observed = super::parity_preview::Observed::scan(path, original);
    let starts: Vec<_> = std::iter::once(0)
        .chain(original.match_indices('\n').map(|(offset, _)| offset + 1))
        .collect();
    let incomplete = Cell::new(observed.parse_failed);
    let mut witnesses = Vec::new();
    let flow_incomplete = dataflow::visit_unread_delegation_inputs(
        &file,
        select,
        |signature, parameter, sink, conditional| {
            let rule = match parameter.to_string().as_str() {
                "tenant_id" | "actor_id" | "actor" | "principal" | "auth" | "auth_context"
                | "authorization" => RUST_FORWARDING_AUTHORITY_OMITTED,
                "filter" | "filters" | "sort" | "sort_by" | "order_by" | "pagination" | "page"
                | "page_size" | "cursor" | "limit" | "offset" => {
                    RUST_FORWARDING_QUERY_PARAMETER_OMITTED
                }
                _ => return,
            };
            let (Some(anchor), Some(source), Some(sink)) = (
                map.range(signature.ident.span()),
                map.range(parameter.span()),
                map.range(sink.span()),
            ) else {
                incomplete.set(true);
                return;
            };
            let line = starts.partition_point(|start| *start <= anchor.start);
            witnesses.push(super::parity_preview::Witness {
                key: (rule.id(), line),
                source,
                sink,
                anchor: anchor.start,
                excluded: !observed.ast.contains(&line),
                conditional,
                guard_uncertain: None,
            });
        },
    );
    witnesses.sort_by_key(|w| (w.key, w.anchor, w.source.start, w.source.end, w.sink.end));
    witnesses.dedup();
    (witnesses, flow_incomplete || incomplete.get())
}

// Select arm-local source/sink AST identities with the same bounds for both
// policy mapping rules. Actual reachability is decided by the shared CFG.
#[cfg(test)]
fn collect_mapping_arms<'ast>(
    file: &'ast syn::File,
    select: impl for<'a> FnMut(&'a syn::Arm) -> Option<(&'a Expr, &'a Expr)>,
) -> (Vec<(&'ast syn::Pat, &'ast Expr, &'ast Expr)>, bool) {
    use syn::visit::{self, Visit};
    struct Arms<'ast, F> {
        select: F,
        pairs: Vec<(&'ast syn::Pat, &'ast Expr, &'ast Expr)>,
        remaining: usize,
        depth: usize,
        incomplete: bool,
    }
    impl<'ast, F> Visit<'ast> for Arms<'ast, F>
    where
        F: for<'a> FnMut(&'a syn::Arm) -> Option<(&'a Expr, &'a Expr)>,
    {
        fn visit_expr(&mut self, expr: &'ast Expr) {
            if self.remaining == 0 || self.depth >= 128 {
                self.incomplete = true;
                return;
            }
            self.remaining -= 1;
            self.depth += 1;
            visit::visit_expr(self, expr);
            self.depth -= 1;
        }
        fn visit_arm(&mut self, arm: &'ast syn::Arm) {
            if self.remaining == 0 {
                self.incomplete = true;
                return;
            }
            self.remaining -= 1;
            // Syn 3 stores the match guard in the pattern itself.
            if arm.attrs.is_empty()
                && !matches!(&arm.pat, syn::Pat::Guard(_))
                && let Some((sink, argument)) = (self.select)(arm)
            {
                self.pairs.push((&arm.pat, sink, argument));
            }
            visit::visit_arm(self, arm);
        }
    }
    let mut arms = Arms {
        select,
        pairs: Vec::new(),
        remaining: 65_536,
        depth: 0,
        incomplete: false,
    };
    arms.visit_file(file);
    (arms.pairs, arms.incomplete)
}

// D05.1 explicit denial-variant mapping. Restrict the sink to the arm's
// own tail/return, and let the existing local flow resolve its argument.
#[cfg(test)]
fn auth_error_mapping_preview(
    path: &Path,
    original: &str,
) -> (Vec<super::parity_preview::Witness>, bool) {
    use crate::catalog::rule::RUST_AUTH_ERROR_AS_NOT_FOUND;
    use std::cell::Cell;
    fn peel(mut expr: &Expr) -> Option<&Expr> {
        for _ in 0..128 {
            match expr {
                Expr::Paren(value) if value.attrs.is_empty() => expr = &value.expr,
                Expr::Group(value) if value.attrs.is_empty() => expr = &value.expr,
                _ => return Some(expr),
            }
        }
        None
    }
    fn variant(path: &syn::Path) -> Option<&syn::Ident> {
        if path.segments.len() < 2
            || path
                .segments
                .iter()
                .any(|part| !matches!(&part.arguments, syn::PathArguments::None))
        {
            return None;
        }
        path.segments.last().map(|part| &part.ident)
    }
    fn denied(pattern: &syn::Pat) -> bool {
        let pattern = match pattern {
            syn::Pat::TupleStruct(value)
                if value.attrs.is_empty()
                    && value.qself.is_none()
                    && value.path.is_ident("Err")
                    && value.elems.len() == 1 =>
            {
                match value.elems.first() {
                    Some(value) => value,
                    None => return false,
                }
            }
            value => value,
        };
        let path = match pattern {
            syn::Pat::Path(value) if value.attrs.is_empty() && value.qself.is_none() => &value.path,
            syn::Pat::TupleStruct(value)
                if value.attrs.is_empty()
                    && value.qself.is_none()
                    && value
                        .elems
                        .iter()
                        .all(|p| matches!(p, syn::Pat::Wild(w) if w.attrs.is_empty())) =>
            {
                &value.path
            }
            _ => return false,
        };
        variant(path).is_some_and(|name| {
            matches!(
                name.to_string().as_str(),
                "Forbidden" | "PermissionDenied" | "Unauthorized" | "Unauthenticated"
            )
        })
    }
    fn not_found(expr: &Expr) -> bool {
        let path = match expr {
            Expr::Path(value) if value.attrs.is_empty() && value.qself.is_none() => &value.path,
            Expr::Call(call) if call.attrs.is_empty() => {
                let Some(Expr::Path(value)) = peel(&call.func) else {
                    return false;
                };
                if !value.attrs.is_empty() || value.qself.is_some() {
                    return false;
                }
                &value.path
            }
            _ => return false,
        };
        variant(path).is_some_and(|name| name == "NotFound")
    }
    fn tail(expr: &Expr) -> Option<(&Expr, &Expr)> {
        let mut expr = peel(expr)?;
        if let Expr::Block(block) = expr {
            if !block.attrs.is_empty() || block.label.is_some() {
                return None;
            }
            let (last, _) = block.block.stmts.split_last()?;
            let syn::Stmt::Expr(value, ending) = last else {
                return None;
            };
            expr = peel(value)?;
            if ending.is_some() && !matches!(expr, Expr::Return(_)) {
                return None;
            }
        }
        if let Expr::Return(value) = expr {
            if !value.attrs.is_empty() {
                return None;
            }
            expr = peel(value.expr.as_deref()?)?;
        }
        let Expr::Call(call) = expr else {
            return None;
        };
        let Expr::Path(path) = peel(&call.func)? else {
            return None;
        };
        if !call.attrs.is_empty()
            || !path.attrs.is_empty()
            || path.qself.is_some()
            || !path.path.is_ident("Err")
            || call.args.len() != 1
        {
            return None;
        }
        Some((expr, call.args.first()?))
    }
    let Ok(file) = syn::parse_file(original) else {
        return (Vec::new(), true);
    };
    let Some(map) = SourceMap::new(original, &file) else {
        return (Vec::new(), true);
    };
    let observed = super::parity_preview::Observed::scan(path, original);
    let (pairs, collection_incomplete) = collect_mapping_arms(&file, |arm| {
        if denied(&arm.pat) {
            tail(&arm.body)
        } else {
            None
        }
    });
    let starts: Vec<_> = std::iter::once(0)
        .chain(original.match_indices('\n').map(|(offset, _)| offset + 1))
        .collect();
    let incomplete = Cell::new(observed.parse_failed || collection_incomplete);
    let mut witnesses = Vec::new();
    let flow_incomplete = dataflow::visit_matched_value_origins(
        &file,
        &pairs,
        not_found,
        |pattern, call, origin, conditional| {
            let (Some(source), Some(sink), Some(_origin)) = (
                map.range(pattern.span()),
                map.range(call.span()),
                map.range(origin.span()),
            ) else {
                incomplete.set(true);
                return;
            };
            let line = starts.partition_point(|start| *start <= source.start);
            witnesses.push(super::parity_preview::Witness {
                key: (RUST_AUTH_ERROR_AS_NOT_FOUND.id(), line),
                anchor: source.start,
                source,
                sink,
                excluded: !observed.ast.contains(&line),
                conditional,
                guard_uncertain: None,
            });
        },
    );
    witnesses.sort_by_key(|w| (w.key, w.anchor, w.source.end, w.sink.start, w.sink.end));
    witnesses.dedup();
    (witnesses, flow_incomplete || incomplete.get())
}

// D05.1 PermissionScope::None with a literal success or an arm-local
// alias of success. No type or owner authorization policy is inferred.
#[cfg(test)]
fn fail_closed_preview(path: &Path, original: &str) -> (Vec<super::parity_preview::Witness>, bool) {
    use crate::catalog::rule::FAIL_CLOSED;
    use std::cell::Cell;

    fn peel(mut expr: &Expr) -> Option<&Expr> {
        for _ in 0..128 {
            match expr {
                Expr::Paren(value) if value.attrs.is_empty() => expr = &value.expr,
                Expr::Group(value) if value.attrs.is_empty() => expr = &value.expr,
                _ => return Some(expr),
            }
        }
        None
    }
    fn select(arm: &syn::Arm) -> Option<(&Expr, &Expr)> {
        let syn::Pat::Path(pattern) = &arm.pat else {
            return None;
        };
        if !pattern.attrs.is_empty()
            || pattern.qself.is_some()
            || pattern.path.segments.len() != 2
            || pattern.path.segments[0].ident != "PermissionScope"
            || pattern.path.segments[1].ident != "None"
            || pattern
                .path
                .segments
                .iter()
                .any(|part| !matches!(&part.arguments, syn::PathArguments::None))
        {
            return None;
        }
        let mut value = peel(&arm.body)?;
        if let Expr::Block(block) = value {
            if !block.attrs.is_empty() || block.label.is_some() {
                return None;
            }
            let (last, _) = block.block.stmts.split_last()?;
            let syn::Stmt::Expr(expr, ending) = last else {
                return None;
            };
            value = peel(expr)?;
            if ending.is_some() && !matches!(value, Expr::Return(_)) {
                return None;
            }
        }
        if let Expr::Return(ret) = value {
            if !ret.attrs.is_empty() {
                return None;
            }
            value = peel(ret.expr.as_deref()?)?;
        }
        match value {
            Expr::Call(call) if call.attrs.is_empty() && call.args.len() == 1 => {
                let Expr::Path(path) = peel(&call.func)? else {
                    return None;
                };
                if !path.attrs.is_empty() || path.qself.is_some() || !path.path.is_ident("Ok") {
                    return None;
                }
                Some((value, call.args.first()?))
            }
            Expr::Path(path)
                if path.attrs.is_empty()
                    && path.qself.is_none()
                    && path.path.get_ident().is_some() =>
            {
                Some((value, value))
            }
            Expr::Lit(lit) if lit.attrs.is_empty() && matches!(&lit.lit, syn::Lit::Bool(_)) => {
                Some((value, value))
            }
            _ => None,
        }
    }
    // Only bare true is a success by the legacy shape contract. Unit is
    // accepted only as an Ok operand, not as a bare arm result.
    fn success(expr: &Expr) -> bool {
        matches!(expr, Expr::Lit(lit) if lit.attrs.is_empty()
            && matches!(&lit.lit, syn::Lit::Bool(value) if value.value))
            || matches!(expr, Expr::Tuple(tuple) if tuple.attrs.is_empty() && tuple.elems.is_empty())
    }
    let Ok(file) = syn::parse_file(original) else {
        return (Vec::new(), true);
    };
    let Some(map) = SourceMap::new(original, &file) else {
        return (Vec::new(), true);
    };
    let observed = super::parity_preview::Observed::scan(path, original);
    let (pairs, collection_incomplete) = collect_mapping_arms(&file, select);
    let starts: Vec<_> = std::iter::once(0)
        .chain(original.match_indices('\n').map(|(offset, _)| offset + 1))
        .collect();
    let incomplete = Cell::new(observed.parse_failed || collection_incomplete);
    let mut witnesses = Vec::new();
    let flow_incomplete = dataflow::visit_matched_value_origins(
        &file,
        &pairs,
        success,
        |pattern, value, origin, conditional| {
            if matches!(origin, Expr::Tuple(_)) && !matches!(value, Expr::Call(_)) {
                return;
            }
            let (Some(source), Some(sink)) = (map.range(pattern.span()), map.range(value.span()))
            else {
                incomplete.set(true);
                return;
            };
            let line = starts.partition_point(|start| *start <= source.start);
            witnesses.push(super::parity_preview::Witness {
                key: (FAIL_CLOSED.id(), line),
                anchor: source.start,
                source,
                sink,
                excluded: !observed.ast.contains(&line) || !observed.lexical_guard.contains(&line),
                conditional,
                guard_uncertain: None,
            });
        },
    );
    witnesses.sort_by_key(|w| (w.key, w.anchor, w.source.end, w.sink.start, w.sink.end));
    witnesses.dedup();
    (witnesses, flow_incomplete || incomplete.get())
}

// D05.1 identity fallback candidates. This does not replace the separate
// post-hoc in-memory tenant isolation review under the same public ID.
#[cfg(test)]
fn identity_fallback_preview(
    path: &Path,
    original: &str,
) -> (Vec<super::parity_preview::Witness>, bool) {
    use crate::catalog::rule::{NIL_IDENTITY_FALLBACK, TENANT_FALLBACK_LEAK};
    use std::cell::Cell;

    fn peel(mut expr: &Expr) -> Option<&Expr> {
        for _ in 0..128 {
            match expr {
                Expr::Paren(value) if value.attrs.is_empty() => expr = &value.expr,
                Expr::Group(value) if value.attrs.is_empty() => expr = &value.expr,
                _ => return Some(expr),
            }
        }
        None
    }
    #[derive(Clone, Copy)]
    enum Role {
        Tenant,
        Identity,
    }
    fn role(expr: &Expr) -> Option<Role> {
        let ident = match expr {
            Expr::Path(path) if path.attrs.is_empty() && path.qself.is_none() => {
                path.path.get_ident()?
            }
            Expr::Field(field) if field.attrs.is_empty() => {
                let syn::Member::Named(name) = &field.member else {
                    return None;
                };
                name
            }
            _ => return None,
        };
        let name = ident.to_string();
        match name.strip_suffix("_id").unwrap_or(&name) {
            "tenant" => Some(Role::Tenant),
            "seller" | "actor" | "user" | "channel" | "account" | "order" | "organization"
            | "owner" => Some(Role::Identity),
            _ => None,
        }
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Fallback {
        Uuid,
        Default,
    }
    fn factory(expr: &Expr, allow_path: bool) -> Option<Fallback> {
        let path = match peel(expr)? {
            Expr::Call(call) if call.attrs.is_empty() && call.args.is_empty() => {
                let Expr::Path(path) = peel(&call.func)? else {
                    return None;
                };
                path
            }
            Expr::Path(path) if allow_path => path,
            _ => return None,
        };
        if !path.attrs.is_empty()
            || path.qself.is_some()
            || path
                .path
                .segments
                .iter()
                .any(|part| !matches!(&part.arguments, syn::PathArguments::None))
        {
            return None;
        }
        let parts: Vec<_> = path
            .path
            .segments
            .iter()
            .map(|p| p.ident.to_string())
            .collect();
        let names: Vec<_> = parts.iter().map(String::as_str).collect();
        match names.as_slice() {
            ["Uuid", "nil" | "default"] | ["uuid", "Uuid", "nil" | "default"] => {
                Some(Fallback::Uuid)
            }
            ["Default", "default"] | ["std" | "core", "default", "Default", "default"] => {
                Some(Fallback::Default)
            }
            _ => None,
        }
    }
    fn fallback(call: &syn::ExprMethodCall) -> Option<Fallback> {
        if !call.attrs.is_empty() || call.turbofish.is_some() {
            return None;
        }
        match (call.method.to_string().as_str(), call.args.len()) {
            ("unwrap_or_default", 0) => Some(Fallback::Default),
            ("unwrap_or", 1) => factory(call.args.first()?, false),
            ("unwrap_or_else", 1) => {
                let arg = peel(call.args.first()?)?;
                if let Expr::Closure(value) = arg {
                    if !value.attrs.is_empty()
                        || value.asyncness.is_some()
                        || !value.inputs.is_empty()
                    {
                        return None;
                    }
                    factory(&value.body, false)
                } else {
                    factory(arg, true)
                }
            }
            _ => None,
        }
    }
    fn select(expr: &Expr) -> Option<&Expr> {
        let Expr::MethodCall(call) = expr else {
            return None;
        };
        fallback(call)?;
        let mut receiver = peel(&call.receiver)?;
        for _ in 0..128 {
            match receiver {
                Expr::MethodCall(inner)
                    if inner.attrs.is_empty()
                        && inner.turbofish.is_none()
                        && inner.args.is_empty()
                        && matches!(
                            inner.method.to_string().as_str(),
                            "as_ref" | "as_deref" | "copied" | "cloned"
                        ) =>
                {
                    receiver = peel(&inner.receiver)?
                }
                _ => return Some(receiver),
            }
        }
        None
    }
    let Ok(file) = syn::parse_file(original) else {
        return (Vec::new(), true);
    };
    let Some(map) = SourceMap::new(original, &file) else {
        return (Vec::new(), true);
    };
    let observed = super::parity_preview::Observed::scan(path, original);
    let file_path = crate::source::report_path(path);
    let ui = file_path.contains("/admin/") || file_path.contains("/storefront/");
    let starts: Vec<_> = std::iter::once(0)
        .chain(original.match_indices('\n').map(|(offset, _)| offset + 1))
        .collect();
    let incomplete = Cell::new(observed.parse_failed);
    let mut witnesses = Vec::new();
    let flow_incomplete = dataflow::visit_named_call_origins(
        &file,
        select,
        role,
        |expr, origin, role, conditional| {
            let Expr::MethodCall(call) = expr else {
                incomplete.set(true);
                return;
            };
            let Some(kind) = fallback(call) else {
                incomplete.set(true);
                return;
            };
            let rule = match role {
                Role::Tenant => TENANT_FALLBACK_LEAK,
                Role::Identity
                    if kind == Fallback::Uuid || (call.method == "unwrap_or_default" && !ui) =>
                {
                    NIL_IDENTITY_FALLBACK
                }
                Role::Identity => return,
            };
            let (Some(source), Some(sink), Some(anchor)) = (
                map.range(origin.span()),
                map.range(call.method.span()),
                map.range(expr.span()),
            ) else {
                incomplete.set(true);
                return;
            };
            let line = starts.partition_point(|start| *start <= anchor.start);
            witnesses.push(super::parity_preview::Witness {
                key: (rule.id(), line),
                source,
                sink,
                anchor: anchor.start,
                excluded: !observed.ast.contains(&line) || !observed.lexical_guard.contains(&line),
                conditional,
                guard_uncertain: None,
            });
        },
    );
    witnesses.sort_by_key(|w| (w.key, w.anchor, w.source.start, w.source.end, w.sink.start));
    witnesses.dedup();
    (witnesses, flow_incomplete || incomplete.get())
}

// D05.1: supplement direct field-shape checks with exact local field
// snapshots. Direct-field diagnostics remain owned by the existing AST
// checker; this preview reports only additional alias-based candidates.
#[cfg(test)]
fn identity_field_preview(
    path: &Path,
    original: &str,
) -> (Vec<super::parity_preview::Witness>, bool) {
    use crate::catalog::rule::{
        RUST_IDENTITY_FIELD_SELF_CHECK, RUST_TENANT_FIELD_IDENTITY_MISMATCH,
    };
    use syn::visit::{self, Visit};

    fn peel(mut expr: &Expr) -> Option<&Expr> {
        for _ in 0..128 {
            match expr {
                Expr::Paren(value) if value.attrs.is_empty() => expr = &value.expr,
                Expr::Group(value) if value.attrs.is_empty() => expr = &value.expr,
                _ => return Some(expr),
            }
        }
        None
    }
    fn local(expr: &Expr) -> bool {
        matches!(peel(expr), Some(Expr::Path(path)) if path.attrs.is_empty()
            && path.qself.is_none() && path.path.get_ident().is_some())
    }
    fn field_role(expr: &Expr) -> Option<&syn::Ident> {
        let Expr::Field(field) = expr else {
            return None;
        };
        if !field.attrs.is_empty() || !local(&field.base) {
            return None;
        }
        let syn::Member::Named(name) = &field.member else {
            return None;
        };
        matches!(
            name.to_string().as_str(),
            "tenant_id"
                | "organization_id"
                | "owner_id"
                | "user_id"
                | "actor_id"
                | "account_id"
                | "channel_id"
                | "seller_id"
                | "order_id"
        )
        .then_some(name)
    }
    fn rejecting(guard: &syn::ExprIf) -> bool {
        if !guard.attrs.is_empty() || guard.else_branch.is_some() {
            return false;
        }
        let [syn::Stmt::Expr(Expr::Return(ret), _)] = guard.then_branch.stmts.as_slice() else {
            return false;
        };
        if !ret.attrs.is_empty() {
            return false;
        }
        let Some(Expr::Call(call)) = ret.expr.as_deref().and_then(peel) else {
            return false;
        };
        call.attrs.is_empty()
            && call.args.len() == 1
            && matches!(peel(&call.func), Some(Expr::Path(path)) if path.attrs.is_empty()
                && path.qself.is_none() && path.path.is_ident("Err"))
    }

    enum Site {
        Compare {
            left: usize,
            right: usize,
            anchor: proc_macro2::Span,
        },
        Tenant {
            operand: usize,
            anchor: proc_macro2::Span,
        },
    }
    struct Sites<'ast> {
        operands: Vec<&'ast Expr>,
        sites: Vec<Site>,
        remaining: usize,
        depth: usize,
        incomplete: bool,
    }
    impl<'ast> Visit<'ast> for Sites<'ast> {
        fn visit_expr(&mut self, expr: &'ast Expr) {
            if self.remaining == 0 || self.depth >= 128 {
                self.incomplete = true;
                return;
            }
            self.remaining -= 1;
            self.depth += 1;
            match expr {
                Expr::If(guard) if rejecting(guard) => {
                    if let Some(Expr::Binary(condition)) = peel(&guard.cond)
                        && condition.attrs.is_empty()
                        && matches!(condition.op, syn::BinOp::Eq(_) | syn::BinOp::Ne(_))
                        && local(&condition.left)
                        && local(&condition.right)
                    {
                        let left = self.operands.len();
                        self.operands.push(&condition.left);
                        let right = self.operands.len();
                        self.operands.push(&condition.right);
                        self.sites.push(Site::Compare {
                            left,
                            right,
                            anchor: guard.span(),
                        });
                    }
                }
                Expr::Struct(value)
                    if value.attrs.is_empty()
                        && value.fields.iter().all(|field| field.attrs.is_empty()) =>
                {
                    for field in &value.fields {
                        if matches!(&field.member, syn::Member::Named(name) if name == "tenant_id")
                            && local(&field.expr)
                        {
                            let operand = self.operands.len();
                            self.operands.push(&field.expr);
                            self.sites.push(Site::Tenant {
                                operand,
                                anchor: field.span(),
                            });
                        }
                    }
                }
                _ => {}
            }
            visit::visit_expr(self, expr);
            self.depth -= 1;
        }
    }

    let Ok(file) = syn::parse_file(original) else {
        return (Vec::new(), true);
    };
    let Some(map) = SourceMap::new(original, &file) else {
        return (Vec::new(), true);
    };
    let observed = super::parity_preview::Observed::scan(path, original);
    let mut sites = Sites {
        operands: Vec::new(),
        sites: Vec::new(),
        remaining: 65_536,
        depth: 0,
        incomplete: false,
    };
    sites.visit_file(&file);
    let mut origins = BTreeMap::new();
    let flow_incomplete = dataflow::visit_selected_field_origins(
        &file,
        &sites.operands,
        |index, origin, conditional| {
            origins.insert(index, (origin, conditional));
        },
    );
    let starts: Vec<_> = std::iter::once(0)
        .chain(original.match_indices('\n').map(|(offset, _)| offset + 1))
        .collect();
    let mut incomplete = observed.parse_failed || sites.incomplete || flow_incomplete;
    let mut witnesses = Vec::new();
    for site in sites.sites {
        let (rule, origin, anchor, conditional) = match site {
            Site::Compare {
                left,
                right,
                anchor,
            } => {
                let (Some(&(left, left_conditional)), Some(&(right, right_conditional))) =
                    (origins.get(&left), origins.get(&right))
                else {
                    continue;
                };
                if !std::ptr::eq(left, right) || field_role(left).is_none() {
                    continue;
                }
                (
                    RUST_IDENTITY_FIELD_SELF_CHECK,
                    left,
                    anchor,
                    left_conditional || right_conditional,
                )
            }
            Site::Tenant { operand, anchor } => {
                let Some(&(origin, conditional)) = origins.get(&operand) else {
                    continue;
                };
                if !field_role(origin).is_some_and(|role| role != "tenant_id") {
                    continue;
                }
                (
                    RUST_TENANT_FIELD_IDENTITY_MISMATCH,
                    origin,
                    anchor,
                    conditional,
                )
            }
        };
        let (Some(source), Some(sink)) = (map.range(origin.span()), map.range(anchor)) else {
            incomplete = true;
            continue;
        };
        let line = starts.partition_point(|start| *start <= sink.start);
        witnesses.push(super::parity_preview::Witness {
            key: (rule.id(), line),
            source,
            anchor: sink.start,
            sink,
            excluded: !observed.ast.contains(&line),
            conditional,
            guard_uncertain: None,
        });
    }
    witnesses.sort_by_key(|w| (w.key, w.anchor, w.source.start, w.source.end, w.sink.end));
    witnesses.dedup();
    (witnesses, incomplete)
}

// D05.2: discarded or unread mutation-shaped result before a reachable
// successful exit. Operation names are advisory; no type/effect proof.
#[cfg(test)]
fn mutation_before_success_preview(
    path: &Path,
    original: &str,
) -> (Vec<super::parity_preview::Witness>, bool) {
    use crate::catalog::rule::RUST_MUTATION_BEFORE_SUCCESS;
    use std::cell::Cell;

    fn peel(mut expr: &Expr) -> Option<&Expr> {
        for _ in 0..128 {
            match expr {
                Expr::Paren(value) if value.attrs.is_empty() => expr = &value.expr,
                Expr::Group(value) if value.attrs.is_empty() => expr = &value.expr,
                _ => return Some(expr),
            }
        }
        None
    }
    fn name(expr: &Expr) -> Option<&syn::Ident> {
        let Expr::Path(path) = peel(expr)? else {
            return None;
        };
        if !path.attrs.is_empty() || path.qself.is_some() {
            return None;
        }
        path.path.get_ident()
    }
    fn select(expr: &Expr) -> bool {
        let Some(mut expr) = peel(expr) else {
            return false;
        };
        if let Expr::Await(value) = expr {
            if !value.attrs.is_empty() {
                return false;
            }
            let Some(base) = peel(&value.base) else {
                return false;
            };
            expr = base;
        }
        let method = match expr {
            Expr::Call(call)
                if call.attrs.is_empty()
                    && call.args.len() == 1
                    && call.args.first().and_then(name).is_some() =>
            {
                name(&call.func)
            }
            Expr::MethodCall(call)
                if call.attrs.is_empty()
                    && call.turbofish.is_none()
                    && call.args.len() == 1
                    && name(&call.receiver).is_some()
                    && call.args.first().and_then(name).is_some() =>
            {
                Some(&call.method)
            }
            _ => None,
        };
        method.is_some_and(|method| {
            operation_name(
                method,
                &["save", "insert", "update", "delete", "remove", "persist"],
            )
        })
    }
    let Ok(file) = syn::parse_file(original) else {
        return (Vec::new(), true);
    };
    let Some(map) = SourceMap::new(original, &file) else {
        return (Vec::new(), true);
    };
    let observed = super::parity_preview::Observed::scan(path, original);
    let starts: Vec<_> = std::iter::once(0)
        .chain(original.match_indices('\n').map(|(offset, _)| offset + 1))
        .collect();
    let incomplete = Cell::new(observed.parse_failed);
    let mut witnesses = Vec::new();
    let flow_incomplete = dataflow::visit_results_before_success(
        &file,
        select,
        |expr| returned_status(expr).or_else(|| result_status(expr)) == Some(true),
        |source, exit, conditional, anchor| {
            let (Some(source), Some(sink)) = (map.range(source.span()), map.range(exit.span()))
            else {
                incomplete.set(true);
                return;
            };
            let anchor = match anchor {
                Some(span) => match map.range(span) {
                    Some(range) => range.start,
                    None => {
                        incomplete.set(true);
                        return;
                    }
                },
                None => sink.start,
            };
            let line = starts.partition_point(|start| *start <= anchor);
            witnesses.push(super::parity_preview::Witness {
                key: (RUST_MUTATION_BEFORE_SUCCESS.id(), line),
                source,
                sink,
                anchor,
                excluded: !observed.ast.contains(&line),
                conditional,
                guard_uncertain: None,
            });
        },
    );
    witnesses.sort_by_key(|w| (w.key, w.anchor, w.source.start, w.source.end, w.sink.end));
    witnesses.dedup();
    (witnesses, flow_incomplete || incomplete.get())
}

// D05.2: the same pair query serves repeated mutation and partial
// mutation-sequence candidates. Names do not resolve resource identity.
#[cfg(test)]
fn ordered_mutations_preview(
    path: &Path,
    original: &str,
) -> (Vec<super::parity_preview::Witness>, bool) {
    use crate::catalog::rule::{RUST_PARTIAL_MUTATION_SEQUENCE, RUST_REPEATED_MUTATION};
    use std::cell::Cell;

    fn peel(mut expr: &Expr) -> Option<&Expr> {
        for _ in 0..128 {
            match expr {
                Expr::Paren(value) if value.attrs.is_empty() => expr = &value.expr,
                Expr::Group(value) if value.attrs.is_empty() => expr = &value.expr,
                _ => return Some(expr),
            }
        }
        None
    }
    fn name(expr: &Expr) -> Option<&syn::Ident> {
        let Expr::Path(path) = peel(expr)? else {
            return None;
        };
        if !path.attrs.is_empty() || path.qself.is_some() {
            return None;
        }
        path.path.get_ident()
    }
    struct Mutation<'a> {
        method: &'a syn::Ident,
        target: &'a Expr,
        receiver: Option<&'a Expr>,
        awaited: bool,
    }
    fn mutation(expr: &Expr) -> Option<Mutation<'_>> {
        let Expr::Try(value) = peel(expr)? else {
            return None;
        };
        if !value.attrs.is_empty() {
            return None;
        }
        let mut expr = peel(&value.expr)?;
        let awaited = if let Expr::Await(value) = expr {
            if !value.attrs.is_empty() {
                return None;
            }
            expr = peel(&value.base)?;
            true
        } else {
            false
        };
        let (method, target, receiver) = match expr {
            Expr::Call(call) if call.attrs.is_empty() && call.args.len() == 1 => {
                (name(&call.func)?, call.args.first()?, None)
            }
            Expr::MethodCall(call)
                if call.attrs.is_empty()
                    && call.turbofish.is_none()
                    && call.args.len() == 1
                    && name(&call.receiver).is_some() =>
            {
                (
                    &call.method,
                    call.args.first()?,
                    Some(call.receiver.as_ref()),
                )
            }
            _ => return None,
        };
        name(target)?;
        operation_name(
            method,
            &["save", "insert", "update", "delete", "remove", "persist"],
        )
        .then_some(Mutation {
            method,
            target,
            receiver,
            awaited,
        })
    }
    fn select(expr: &Expr) -> Option<(&Expr, Option<&Expr>)> {
        let mutation = mutation(expr)?;
        Some((mutation.target, mutation.receiver))
    }
    fn transaction(receiver: &Expr) -> bool {
        name(receiver)
            .is_some_and(|name| matches!(name.to_string().as_str(), "tx" | "txn" | "transaction"))
    }

    let Ok(file) = syn::parse_file(original) else {
        return (Vec::new(), true);
    };
    let Some(map) = SourceMap::new(original, &file) else {
        return (Vec::new(), true);
    };
    let observed = super::parity_preview::Observed::scan(path, original);
    let starts: Vec<_> = std::iter::once(0)
        .chain(original.match_indices('\n').map(|(offset, _)| offset + 1))
        .collect();
    let incomplete = Cell::new(observed.parse_failed);
    let mut witnesses = Vec::new();
    let flow_incomplete = dataflow::visit_ordered_operations(
        &file,
        select,
        |first, second, same_receiver, conditional| {
            let (Some(left), Some(right)) = (mutation(first), mutation(second)) else {
                incomplete.set(true);
                return;
            };
            let rule =
                if same_receiver && left.method == right.method && left.awaited == right.awaited {
                    RUST_REPEATED_MUTATION
                } else if !same_receiver
                    && left
                        .receiver
                        .zip(right.receiver)
                        .is_some_and(|(left, right)| {
                            name(left) != name(right) && !transaction(left) && !transaction(right)
                        })
                {
                    RUST_PARTIAL_MUTATION_SEQUENCE
                } else {
                    return;
                };
            let (Some(source), Some(sink)) = (map.range(first.span()), map.range(second.span()))
            else {
                incomplete.set(true);
                return;
            };
            let line = starts.partition_point(|start| *start <= sink.start);
            witnesses.push(super::parity_preview::Witness {
                key: (rule.id(), line),
                source,
                anchor: sink.start,
                sink,
                excluded: !observed.ast.contains(&line),
                conditional,
                guard_uncertain: None,
            });
        },
    );
    witnesses.sort_by_key(|w| (w.key, w.anchor, w.source.start, w.source.end, w.sink.end));
    witnesses.dedup();
    (witnesses, flow_incomplete || incomplete.get())
}

#[cfg(test)]
type StateEffectSink<'a> = dyn FnMut(crate::catalog::Rule, &Expr, &Expr, bool) + 'a;

// Share source projection between the two D05.2 observations. The
// caller supplies the existing legacy eligibility map, not a second scan.
#[cfg(test)]
fn observe_state_effects(
    original: &str,
    observed: &super::parity_preview::Observed,
    project: impl FnOnce(&syn::File, &mut StateEffectSink<'_>) -> bool,
) -> (Vec<super::parity_preview::Witness>, bool) {
    use super::parity_preview::Witness;

    let Ok(file) = syn::parse_file(original) else {
        return (Vec::new(), true);
    };
    let Some(map) = SourceMap::new(original, &file) else {
        return (Vec::new(), true);
    };
    let starts: Vec<_> = std::iter::once(0)
        .chain(original.match_indices('\n').map(|(offset, _)| offset + 1))
        .collect();
    let mut incomplete = observed.parse_failed;
    let mut witnesses = Vec::new();
    let flow_incomplete = project(&file, &mut |rule, first, last, conditional| {
        let (Some(source), Some(sink)) = (map.range(first.span()), map.range(last.span())) else {
            incomplete = true;
            return;
        };
        let anchor = sink.start;
        let line = starts.partition_point(|start| *start <= anchor);
        witnesses.push(Witness {
            key: (rule.id(), line),
            source,
            sink,
            anchor,
            excluded: !observed.ast.contains(&line),
            conditional,
            guard_uncertain: None,
        });
    });
    witnesses.sort_by_key(|w| (w.key, w.anchor, w.source.start, w.source.end, w.sink.end));
    witnesses.dedup();
    (witnesses, flow_incomplete || incomplete)
}

// D05.2: review propagated event/cache effects with the same ordered
// operation query as mutations. This preview does not publish findings.
#[cfg(test)]
pub(super) fn observe_ordered_state_effects(
    original: &str,
    observed: &super::parity_preview::Observed,
) -> (Vec<super::parity_preview::Witness>, bool) {
    use super::ast;

    observe_state_effects(original, observed, |file, emit| {
        dataflow::visit_ordered_operations(
            file,
            ast::select_ordered_state_effect,
            |first, second, same_receiver, conditional| {
                if let Some(rule) = ast::ordered_state_effect_rule(first, second, same_receiver) {
                    emit(rule, first, second, conditional);
                }
            },
        )
    })
}

// D05.2: a lookup/mutation pair followed by returning the lookup's exact
// local declaration. This is predecessor provenance, not a freshness proof.
#[cfg(test)]
pub(super) fn observe_cached_predecessor(
    original: &str,
    observed: &super::parity_preview::Observed,
) -> (Vec<super::parity_preview::Witness>, bool) {
    use crate::catalog::rule::RUST_CACHED_PRE_MUTATION_RETURNED;

    observe_state_effects(original, observed, |file, emit| {
        dataflow::visit_ordered_operations_returning_local(
            file,
            super::ast::select_cached_predecessor_effect,
            super::ast::cached_predecessor_pair,
            super::ast::cached_predecessor_return,
            |lookup, _mutation, exit, conditional| {
                emit(RUST_CACHED_PRE_MUTATION_RETURNED, lookup, exit, conditional);
            },
        )
    })
}

#[cfg(test)]
fn ordered_state_effects_preview(
    path: &Path,
    original: &str,
) -> (Vec<super::parity_preview::Witness>, bool) {
    observe_ordered_state_effects(
        original,
        &super::parity_preview::Observed::scan(path, original),
    )
}

#[cfg(test)]
fn cached_predecessor_preview(
    path: &Path,
    original: &str,
) -> (Vec<super::parity_preview::Witness>, bool) {
    observe_cached_predecessor(
        original,
        &super::parity_preview::Observed::scan(path, original),
    )
}

// D05.2: a success-shaped named field write before a distinct fallible
// mutation. The CFG query requires stable local identities, no observed
// receiver alias and no intervening effects; names remain advisory only.
#[cfg(test)]
fn success_before_mutation_preview(
    path: &Path,
    original: &str,
) -> (Vec<super::parity_preview::Witness>, bool) {
    use crate::catalog::rule::RUST_SUCCESS_BEFORE_MUTATION;

    fn peel(mut expr: &Expr) -> Option<&Expr> {
        for _ in 0..128 {
            match expr {
                Expr::Paren(value) if value.attrs.is_empty() => expr = &value.expr,
                Expr::Group(value) if value.attrs.is_empty() => expr = &value.expr,
                _ => return Some(expr),
            }
        }
        None
    }
    fn name(expr: &Expr) -> Option<&syn::Ident> {
        let Expr::Path(path) = peel(expr)? else {
            return None;
        };
        if !path.attrs.is_empty() || path.qself.is_some() {
            return None;
        }
        path.path.get_ident()
    }
    fn mutation_name(method: &syn::Ident) -> bool {
        let method = method.to_string();
        ["save", "insert", "update", "delete", "remove", "persist"]
            .iter()
            .any(|prefix| {
                method == *prefix
                    || method
                        .strip_prefix(*prefix)
                        .is_some_and(|suffix| suffix.starts_with('_'))
            })
    }
    fn success(assign: &syn::ExprAssign) -> Option<&Expr> {
        if !assign.attrs.is_empty()
            || !matches!(peel(&assign.right), Some(Expr::Lit(value))
                if value.attrs.is_empty() && matches!(&value.lit, syn::Lit::Bool(value) if value.value))
        {
            return None;
        }
        let Expr::Field(field) = peel(&assign.left)? else {
            return None;
        };
        let syn::Member::Named(member) = &field.member else {
            return None;
        };
        if !field.attrs.is_empty()
            || !matches!(
                member.to_string().as_str(),
                "completed" | "committed" | "saved" | "success" | "is_complete" | "is_saved"
            )
            || name(&field.base).is_none()
        {
            return None;
        }
        Some(&field.base)
    }
    fn mutation(expr: &Expr) -> Option<(&Expr, Option<&Expr>, Option<&Expr>)> {
        let Expr::Try(tried) = peel(expr)? else {
            return None;
        };
        if !tried.attrs.is_empty() {
            return None;
        }
        let mut inner = peel(&tried.expr)?;
        let awaited = if let Expr::Await(value) = inner {
            if !value.attrs.is_empty() {
                return None;
            }
            let outer = inner;
            inner = peel(&value.base)?;
            Some(outer)
        } else {
            None
        };
        let (method, target, receiver) = match inner {
            Expr::Call(call) if call.attrs.is_empty() && call.args.len() == 1 => {
                (name(&call.func)?, call.args.first()?, None)
            }
            Expr::MethodCall(call)
                if call.attrs.is_empty() && call.turbofish.is_none() && call.args.len() == 1 =>
            {
                (
                    &call.method,
                    call.args.first()?,
                    Some(call.receiver.as_ref()),
                )
            }
            _ => return None,
        };
        if name(target).is_none()
            || receiver.is_some_and(|receiver| name(receiver).is_none())
            || !mutation_name(method)
        {
            return None;
        }
        Some((inner, awaited, receiver))
    }

    let Ok(file) = syn::parse_file(original) else {
        return (Vec::new(), true);
    };
    let Some(map) = SourceMap::new(original, &file) else {
        return (Vec::new(), true);
    };
    let observed = super::parity_preview::Observed::scan(path, original);
    let starts: Vec<_> = std::iter::once(0)
        .chain(original.match_indices('\n').map(|(offset, _)| offset + 1))
        .collect();
    let mut witnesses = Vec::new();
    let flow_incomplete = dataflow::visit_success_before_mutations(
        &file,
        success,
        mutation,
        |source, sink, conditional| {
            let (Some(source), Some(sink)) = (map.range(source.span()), map.range(sink.span()))
            else {
                return;
            };
            let line = starts.partition_point(|start| *start <= sink.start);
            witnesses.push(super::parity_preview::Witness {
                key: (RUST_SUCCESS_BEFORE_MUTATION.id(), line),
                source,
                anchor: sink.start,
                sink,
                excluded: !observed.ast.contains(&line),
                conditional,
                guard_uncertain: None,
            });
        },
    );
    witnesses.sort_by_key(|w| (w.key, w.anchor, w.source.start, w.source.end, w.sink.end));
    witnesses.dedup();
    (witnesses, flow_incomplete || observed.parse_failed)
}

// D05.2: transaction finalization followed by another operation on the
// same root-local transaction binding. This is a lifecycle review candidate,
// not a resolved transaction type or proof of an invalid API reuse.
#[cfg(test)]
fn transaction_after_finalization_preview(
    path: &Path,
    original: &str,
) -> (Vec<super::parity_preview::Witness>, bool) {
    use crate::catalog::rule::RUST_TRANSACTION_AFTER_FINALIZATION;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Kind {
        Finalize,
        Mutate,
    }
    fn peel(mut expr: &Expr) -> Option<&Expr> {
        for _ in 0..128 {
            match expr {
                Expr::Paren(value) if value.attrs.is_empty() => expr = &value.expr,
                Expr::Group(value) if value.attrs.is_empty() => expr = &value.expr,
                _ => return Some(expr),
            }
        }
        None
    }
    fn name(expr: &Expr) -> Option<&syn::Ident> {
        let Expr::Path(path) = peel(expr)? else {
            return None;
        };
        if !path.attrs.is_empty() || path.qself.is_some() {
            return None;
        }
        path.path.get_ident()
    }
    fn transaction(expr: &Expr) -> bool {
        name(expr)
            .is_some_and(|name| matches!(name.to_string().as_str(), "tx" | "txn" | "transaction"))
    }
    fn operation(expr: &Expr) -> Option<(&syn::Ident, &Expr, Kind)> {
        let Expr::Try(tried) = peel(expr)? else {
            return None;
        };
        if !tried.attrs.is_empty() {
            return None;
        }
        let mut call = peel(&tried.expr)?;
        if let Expr::Await(awaited) = call {
            if !awaited.attrs.is_empty() {
                return None;
            }
            call = peel(&awaited.base)?;
        }
        let Expr::MethodCall(call) = call else {
            return None;
        };
        if !call.attrs.is_empty() || call.turbofish.is_some() {
            return None;
        }
        let kind = if call.args.is_empty()
            && matches!(call.method.to_string().as_str(), "commit" | "rollback")
        {
            Kind::Finalize
        } else if call.args.len() == 1
            && matches!(
                call.method.to_string().as_str(),
                "save" | "insert" | "update" | "delete" | "remove" | "persist"
            )
            && name(call.args.first()?).is_some()
        {
            Kind::Mutate
        } else {
            return None;
        };
        Some((&call.method, &call.receiver, kind))
    }
    fn select(expr: &Expr) -> Option<(&Expr, Option<&Expr>)> {
        let (_, receiver, _) = operation(expr)?;
        transaction(receiver).then_some((receiver, None))
    }
    let Ok(file) = syn::parse_file(original) else {
        return (Vec::new(), true);
    };
    let Some(map) = SourceMap::new(original, &file) else {
        return (Vec::new(), true);
    };
    let observed = super::parity_preview::Observed::scan(path, original);
    let starts: Vec<_> = std::iter::once(0)
        .chain(original.match_indices('\n').map(|(offset, _)| offset + 1))
        .collect();
    let mut witnesses = Vec::new();
    let flow_incomplete = dataflow::visit_ordered_operations(
        &file,
        select,
        |first, second, same_receiver, conditional| {
            let (Some((_, left, left_kind)), Some((_, right, right_kind))) =
                (operation(first), operation(second))
            else {
                return;
            };
            if !same_receiver
                || !transaction(left)
                || !transaction(right)
                || name(left) != name(right)
                || left_kind != Kind::Finalize
                || !matches!(right_kind, Kind::Finalize | Kind::Mutate)
            {
                return;
            }
            let (Some(source), Some(sink)) = (map.range(first.span()), map.range(second.span()))
            else {
                return;
            };
            let line = starts.partition_point(|start| *start <= sink.start);
            witnesses.push(super::parity_preview::Witness {
                key: (RUST_TRANSACTION_AFTER_FINALIZATION.id(), line),
                source,
                anchor: sink.start,
                sink,
                excluded: !observed.ast.contains(&line),
                conditional,
                guard_uncertain: None,
            });
        },
    );
    witnesses.sort_by_key(|w| (w.key, w.anchor, w.source.start, w.source.end, w.sink.end));
    witnesses.dedup();
    (witnesses, flow_incomplete)
}

// D05.2: retry on every error without visible classification. The first
// result and retry operands must retain exact local identities.
#[cfg(test)]
fn retry_unclassified_mutation_preview(
    path: &Path,
    original: &str,
) -> (Vec<super::parity_preview::Witness>, bool) {
    use crate::catalog::rule::RUST_RETRY_UNCLASSIFIED_MUTATION;

    struct Mutation<'a> {
        method: &'a syn::Ident,
        target: &'a Expr,
        receiver: Option<&'a Expr>,
        awaited: bool,
    }
    fn peel(mut expr: &Expr) -> Option<&Expr> {
        for _ in 0..128 {
            match expr {
                Expr::Paren(value) if value.attrs.is_empty() => expr = &value.expr,
                Expr::Group(value) if value.attrs.is_empty() => expr = &value.expr,
                _ => return Some(expr),
            }
        }
        None
    }
    fn name(expr: &Expr) -> Option<&syn::Ident> {
        let Expr::Path(path) = peel(expr)? else {
            return None;
        };
        if !path.attrs.is_empty() || path.qself.is_some() {
            return None;
        }
        path.path.get_ident()
    }
    fn mutation(expr: &Expr, retry: bool) -> Option<Mutation<'_>> {
        let mut value = peel(expr)?;
        if retry {
            let Expr::Try(tried) = value else {
                return None;
            };
            if !tried.attrs.is_empty() {
                return None;
            }
            value = peel(&tried.expr)?;
        }
        let awaited = if let Expr::Await(awaited) = value {
            if !awaited.attrs.is_empty() {
                return None;
            }
            value = peel(&awaited.base)?;
            true
        } else {
            false
        };
        let (method, target, receiver) = match value {
            Expr::Call(call) if call.attrs.is_empty() && call.args.len() == 1 => {
                (name(&call.func)?, call.args.first()?, None)
            }
            Expr::MethodCall(call)
                if call.attrs.is_empty()
                    && call.turbofish.is_none()
                    && call.args.len() == 1
                    && name(&call.receiver).is_some() =>
            {
                (
                    &call.method,
                    call.args.first()?,
                    Some(call.receiver.as_ref()),
                )
            }
            _ => return None,
        };
        name(target)?;
        operation_name(
            method,
            &["save", "insert", "update", "delete", "remove", "persist"],
        )
        .then_some(Mutation {
            method,
            target,
            receiver,
            awaited,
        })
    }
    fn select_initial(expr: &Expr) -> Option<(&Expr, Option<&Expr>)> {
        let call = mutation(expr, false)?;
        Some((call.target, call.receiver))
    }
    fn select_retry(expr: &Expr) -> Option<(&Expr, Option<&Expr>)> {
        let call = mutation(expr, true)?;
        Some((call.target, call.receiver))
    }
    fn select_guard(guard: &syn::ExprIf) -> Option<&Expr> {
        if !guard.attrs.is_empty() || guard.else_branch.is_some() {
            return None;
        }
        let Expr::MethodCall(check) = peel(&guard.cond)? else {
            return None;
        };
        if !check.attrs.is_empty()
            || check.turbofish.is_some()
            || !check.args.is_empty()
            || check.method != "is_err"
        {
            return None;
        }
        Some(&check.receiver)
    }

    let Ok(file) = syn::parse_file(original) else {
        return (Vec::new(), true);
    };
    let Some(map) = SourceMap::new(original, &file) else {
        return (Vec::new(), true);
    };
    let observed = super::parity_preview::Observed::scan(path, original);
    let starts: Vec<_> = std::iter::once(0)
        .chain(original.match_indices('\n').map(|(offset, _)| offset + 1))
        .collect();
    let mut witnesses = Vec::new();
    let flow_incomplete = dataflow::visit_unclassified_retries(
        &file,
        select_initial,
        select_guard,
        select_retry,
        |source, retry, target_same, receiver_same, conditional| {
            let (Some(first), Some(second)) = (mutation(source, false), mutation(retry, true))
            else {
                return;
            };
            if first.method != second.method
                || first.awaited != second.awaited
                || !target_same
                || !receiver_same
            {
                return;
            }
            let (Some(source), Some(sink)) = (map.range(source.span()), map.range(retry.span()))
            else {
                return;
            };
            let line = starts.partition_point(|start| *start <= sink.start);
            witnesses.push(super::parity_preview::Witness {
                key: (RUST_RETRY_UNCLASSIFIED_MUTATION.id(), line),
                source,
                anchor: sink.start,
                sink,
                excluded: !observed.ast.contains(&line),
                conditional,
                guard_uncertain: None,
            });
        },
    );
    witnesses.sort_by_key(|w| (w.key, w.anchor, w.source.start, w.source.end, w.sink.end));
    witnesses.dedup();
    (witnesses, flow_incomplete)
}

// Narrow one-argument call shapes, like the legacy adjacent-statement
// rules. Select the original AST operand, never a reconstructed name.
fn target_call(mut expr: &Expr) -> Option<(&syn::Ident, &Expr)> {
    for _ in 0..128 {
        match expr {
            Expr::Paren(value) if value.attrs.is_empty() => expr = &value.expr,
            Expr::Group(value) if value.attrs.is_empty() => expr = &value.expr,
            Expr::Await(value) if value.attrs.is_empty() => expr = &value.base,
            Expr::Call(call) if call.attrs.is_empty() && call.args.len() == 1 => {
                let Expr::Path(path) = call.func.as_ref() else {
                    return None;
                };
                if path.qself.is_some() || !path.attrs.is_empty() {
                    return None;
                }
                return Some((path.path.get_ident()?, call.args.first()?));
            }
            Expr::MethodCall(call)
                if call.attrs.is_empty() && call.turbofish.is_none() && call.args.len() == 1 =>
            {
                return Some((&call.method, call.args.first()?));
            }
            _ => return None,
        }
    }
    None
}

fn operation_name(name: &syn::Ident, prefixes: &[&str]) -> bool {
    let name = name.to_string();
    prefixes.iter().any(|prefix| {
        name == *prefix
            || name
                .strip_prefix(*prefix)
                .is_some_and(|suffix| suffix.starts_with('_'))
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CheckKind {
    Admission,
    Validation,
    OptionResult,
}

fn rejecting_condition(guard: &syn::ExprIf) -> Option<&Expr> {
    if !guard.attrs.is_empty() || guard.else_branch.is_some() {
        return None;
    }
    let [syn::Stmt::Expr(Expr::Return(ret), _)] = guard.then_branch.stmts.as_slice() else {
        return None;
    };
    if !ret.attrs.is_empty() {
        return None;
    }
    let rejected = ret.expr.as_deref().and_then(result_status) == Some(false)
        || matches!(ret.expr.as_deref(), Some(Expr::Path(path))
            if path.attrs.is_empty() && path.qself.is_none() && path.path.is_ident("None"));
    rejected.then_some(guard.cond.as_ref())
}

fn rejecting_decision(guard: &syn::ExprIf) -> Option<&Expr> {
    let Expr::Unary(negated) = rejecting_condition(guard)? else {
        return None;
    };
    if !negated.attrs.is_empty() || !matches!(&negated.op, syn::UnOp::Not(_)) {
        return None;
    }
    let Expr::Path(path) = negated.expr.as_ref() else {
        return None;
    };
    (path.attrs.is_empty() && path.qself.is_none() && path.path.get_ident().is_some())
        .then_some(negated.expr.as_ref())
}

fn validation_target(expr: &Expr) -> Option<&Expr> {
    let (name, target) = target_call(expr)?;
    super::ast::predicate_method_name(&name.to_string()).then_some(target)
}

fn rejecting_target(guard: &syn::ExprIf) -> Option<(CheckKind, &Expr)> {
    rejecting_condition(guard)?;
    if let Some((call, positive)) = predicate(&guard.cond)
        && !positive
    {
        return Some((CheckKind::OptionResult, call.receiver.as_ref()));
    }
    let Expr::Unary(negated) = guard.cond.as_ref() else {
        return None;
    };
    if !negated.attrs.is_empty() || !matches!(&negated.op, syn::UnOp::Not(_)) {
        return None;
    }
    let (name, argument) = target_call(&negated.expr)?;
    if !super::ast::predicate_method_name(&name.to_string()) {
        return None;
    }
    let kind = if operation_name(
        name,
        &["authorize", "is_authorized", "can_access", "has_permission"],
    ) {
        CheckKind::Admission
    } else {
        CheckKind::Validation
    };
    Some((kind, argument))
}

// Only narrow syntactic compatibility is admitted. Distinct admission
// functions can enforce unrelated permissions even with identical targets;
// method receiver identity is not available at this selector boundary.
fn compatible_rejection(first: &syn::ExprIf, second: &syn::ExprIf) -> bool {
    fn predicate_function(guard: &syn::ExprIf) -> Option<&syn::Ident> {
        let Expr::Unary(negated) = rejecting_condition(guard)? else {
            return None;
        };
        let Expr::Call(call) = negated.expr.as_ref() else {
            return None;
        };
        let Expr::Path(path) = call.func.as_ref() else {
            return None;
        };
        path.path.get_ident()
    }
    match (rejecting_target(first), rejecting_target(second)) {
        (Some((CheckKind::Admission, _)), Some((CheckKind::Admission, _)))
        | (Some((CheckKind::Validation, _)), Some((CheckKind::Validation, _))) => {
            predicate_function(first)
                .zip(predicate_function(second))
                .is_some_and(|(left, right)| left == right)
        }
        (Some((CheckKind::OptionResult, _)), Some((CheckKind::OptionResult, _))) => {
            predicate(&first.cond)
                .zip(predicate(&second.cond))
                .is_some_and(|((left, lp), (right, rp))| left.method == right.method && lp == rp)
        }
        _ => false,
    }
}

fn operation_target(expr: &Expr) -> Option<&Expr> {
    if let Expr::Try(value) = expr {
        if !value.attrs.is_empty() {
            return None;
        }
        let (name, target) = target_call(&value.expr)?;
        return operation_name(
            name,
            &["save", "insert", "update", "delete", "remove", "persist"],
        )
        .then_some(target);
    }
    let GuardSink::Receiver(receiver) = sink_receiver(expr)? else {
        return None;
    };
    Some(receiver)
}

#[derive(Default)]
struct LegacyPairKeys {
    replacements: BTreeSet<(usize, usize, usize, usize)>,
    stale: Vec<(Range<usize>, Range<usize>)>,
}

fn range_contains(outer: &Range<usize>, inner: &Range<usize>) -> bool {
    outer.start <= inner.start && inner.end <= outer.end && inner.start < inner.end
}

// The CFG preview must preserve the exact legacy statement-shape contract
// until each rule is independently approved for producer cutover.
fn legacy_pair_keys(file: &syn::File, map: &SourceMap<'_>) -> LegacyPairKeys {
    struct Collector<'map, 'source> {
        map: &'map SourceMap<'source>,
        pairs: LegacyPairKeys,
    }

    impl<'ast, 'map, 'source> Visit<'ast> for Collector<'map, 'source> {
        fn visit_block(&mut self, block: &'ast syn::Block) {
            for pair in block.stmts.windows(2) {
                if let Some((source, replacement)) =
                    super::ast::validation_result_replacement(&pair[0], &pair[1])
                    && let (Some(source), Some(replacement)) = (
                        self.map.range(source.span()),
                        self.map.range(replacement.span()),
                    )
                {
                    self.pairs.replacements.insert((
                        source.start,
                        source.end,
                        replacement.start,
                        replacement.end,
                    ));
                }
            }

            for index in 0..block.stmts.len().saturating_sub(1) {
                if let Some((guard, target)) = super::ast::stale_validation_pair(
                    &block.stmts[index],
                    &block.stmts[index + 1],
                    &block.stmts[index + 2..],
                ) && let (Some(guard), Some(target)) =
                    (self.map.range(guard.span()), self.map.range(target.span()))
                {
                    self.pairs.stale.push((guard, target));
                }
            }
            syn::visit::visit_block(self, block);
        }
    }

    let mut collector = Collector {
        map,
        pairs: LegacyPairKeys::default(),
    };
    collector.visit_file(file);
    collector.pairs
}

fn preview(original: &str) -> Result<Preview, syn::Error> {
    let file = syn::parse_file(original)?;
    let Some(map) = SourceMap::new(original, &file) else {
        return Ok(Preview {
            incomplete: true,
            incomplete_stages: BTreeSet::from(["source-map"]),
            ..Preview::default()
        });
    };
    let mut result = Preview::default();
    let legacy_pairs = legacy_pair_keys(&file, &map);
    let guarded_incomplete = dataflow::visit_guarded_receivers(
        &file,
        guard_receiver,
        sink_receiver,
        |guard, sink, outcome, uncertain, conditional, if_anchor| {
            let (rule_id, sink_span) = match sink {
                Expr::MethodCall(call) => (CHECK_THEN_UNWRAP.id(), call.method.span()),
                Expr::Return(_) => {
                    let Some((check, positive)) = predicate(guard) else {
                        return;
                    };
                    if check.method != "is_ok" && check.method != "is_err" {
                        return;
                    }
                    let expected = match outcome {
                        GuardOutcome::True => positive,
                        GuardOutcome::False => !positive,
                        GuardOutcome::Merged => return,
                    };
                    if returned_status(sink) != Some(!expected) {
                        return;
                    }
                    (RUST_INVERTED_RESULT_GUARD.id(), sink.span())
                }
                _ => return,
            };
            let (Some(guard), Some(sink)) = (map.range(guard.span()), map.range(sink_span)) else {
                result.incomplete_stages.insert("guarded-receivers-span");
                return;
            };
            let anchor = if rule_id == RUST_INVERTED_RESULT_GUARD.id() {
                match if_anchor {
                    Some(span) => match map.range(span) {
                        Some(range) => range.start,
                        None => {
                            result.incomplete_stages.insert("guarded-receivers-span");
                            return;
                        }
                    },
                    None => guard.start,
                }
            } else {
                guard.start
            };
            result.candidates.push(Candidate {
                rule_id,
                guard,
                anchor,
                sink,
                outcome,
                uncertain,
                conditional,
            });
        },
    );
    result.incomplete_stages.extend(guarded_incomplete);
    let lifecycle_incomplete = dataflow::visit_result_lifecycle(
        &file,
        validation_result,
        |expr| returned_status(expr).or_else(|| result_status(expr)) == Some(true),
        |source, exit, conditional, statement_anchor| {
            let Some(source) = map.range(source.span()) else {
                result.incomplete_stages.insert("result-lifecycle-span");
                return;
            };
            let success = match exit {
                Some(exit) => match map.range(exit.span()) {
                    Some(range) => Some(range),
                    None => {
                        result.incomplete_stages.insert("result-lifecycle-span");
                        return;
                    }
                },
                None => None,
            };
            let rule_id = if success.is_some() {
                RUST_VALIDATION_BEFORE_SUCCESS.id()
            } else {
                RUST_IGNORED_VALIDATION_RESULT.id()
            };
            let anchor = match statement_anchor {
                Some(span) => match map.range(span) {
                    Some(range) => range.start,
                    None => {
                        result.incomplete_stages.insert("result-lifecycle-span");
                        return;
                    }
                },
                None => success.as_ref().map_or(source.start, |range| range.start),
            };
            result.lifecycle.push(LifecycleCandidate {
                rule_id,
                source,
                success,
                anchor,
                conditional,
            });
        },
    );
    if lifecycle_incomplete {
        result.incomplete_stages.insert("result-lifecycle");
    }
    let targets_incomplete = dataflow::visit_ordered_targets(
        &file,
        |guard| rejecting_target(guard).map(|(_, target)| target),
        rejecting_decision,
        validation_target,
        operation_target,
        compatible_rejection,
        |guard, operation, relation, conditional| {
            let kind = if let Some((kind, _)) = rejecting_target(guard) {
                kind
            } else if rejecting_decision(guard).is_some() {
                CheckKind::Validation
            } else {
                return;
            };
            let mutation = matches!(operation, Expr::Try(_));
            let rule_id = match relation {
                TargetRelation::GuardBeforeDifferentBinding
                    if (mutation && kind == CheckKind::Admission)
                        || (!mutation && kind == CheckKind::OptionResult) =>
                {
                    RUST_GUARD_TARGET_MISMATCH.id()
                }
                TargetRelation::OperationBeforeSameDefinition
                    if mutation && kind != CheckKind::OptionResult =>
                {
                    RUST_MUTATION_BEFORE_VALIDATION.id()
                }
                TargetRelation::GuardBeforeReplacement
                    if mutation && kind != CheckKind::OptionResult =>
                {
                    RUST_STALE_VALIDATION.id()
                }
                _ => return,
            };
            let (Some(guard), Some(operation)) =
                (map.range(guard.span()), map.range(operation.span()))
            else {
                result.incomplete_stages.insert("ordered-targets-span");
                return;
            };
            if rule_id == RUST_STALE_VALIDATION.id()
                && !legacy_pairs
                    .stale
                    .iter()
                    .any(|(legacy_guard, legacy_operation)| {
                        range_contains(legacy_guard, &guard)
                            && range_contains(legacy_operation, &operation)
                    })
            {
                return;
            }
            result.targets.push(TargetCandidate {
                rule_id,
                guard,
                operation,
                conditional,
            });
        },
    );
    if targets_incomplete {
        result.incomplete_stages.insert("ordered-targets");
    }
    let replacements_incomplete = dataflow::visit_replaced_results(
        &file,
        validation_result,
        |mut expr| {
            for _ in 0..128 {
                match expr {
                    Expr::Paren(value) if value.attrs.is_empty() => expr = &value.expr,
                    Expr::Group(value) if value.attrs.is_empty() => expr = &value.expr,
                    Expr::Lit(value) if value.attrs.is_empty() => {
                        return matches!(&value.lit, syn::Lit::Bool(_));
                    }
                    _ => return false,
                }
            }
            false
        },
        |source, replacement, anchor, conditional| {
            let (Some(source), Some(replacement), Some(anchor)) = (
                map.range(source.span()),
                map.range(replacement.span()),
                map.range(anchor),
            ) else {
                result.incomplete_stages.insert("replaced-results-span");
                return;
            };
            if !legacy_pairs.replacements.contains(&(
                source.start,
                source.end,
                replacement.start,
                replacement.end,
            )) {
                return;
            }
            result.replacements.push(LifecycleCandidate {
                rule_id: RUST_VALIDATION_RESULT_REPLACED.id(),
                source,
                success: Some(replacement),
                anchor: anchor.start,
                conditional,
            });
        },
    );
    if replacements_incomplete {
        result.incomplete_stages.insert("replaced-results");
    }
    result.incomplete = !result.incomplete_stages.is_empty();
    result.replacements.sort_by_key(|candidate| {
        (
            candidate.source.start,
            candidate.success.as_ref().map(|range| range.start),
        )
    });
    result.replacements.dedup();
    result
        .targets
        .sort_by_key(|candidate| (candidate.operation.start, candidate.guard.start));
    result.targets.dedup();
    result.lifecycle.sort_by_key(|candidate| {
        (
            candidate.source.start,
            candidate.success.as_ref().map(|range| range.start),
        )
    });
    result.lifecycle.dedup();
    result
        .candidates
        .sort_by_key(|candidate| (candidate.sink.start, candidate.guard.start));
    result.candidates.dedup();
    Ok(result)
}

pub(super) const RULES: [&str; 8] = [
    "P-CHECK-THEN-UNWRAP",
    "P-RUST-INVERTED-RESULT-GUARD",
    "P-RUST-IGNORED-VALIDATION-RESULT",
    "P-RUST-VALIDATION-BEFORE-SUCCESS",
    "P-RUST-GUARD-TARGET-MISMATCH",
    "P-RUST-MUTATION-BEFORE-VALIDATION",
    "P-RUST-VALIDATION-RESULT-REPLACED",
    "P-RUST-STALE-VALIDATION",
];

use super::{
    Confidence, Evidence, Finding, Severity, flow_diagnostics,
    parity_preview::{Key, Observed, Witness},
};

// Build the existing public contract from the selected source/sink pair,
// not from a legacy Finding. Rule variants with different messages must
// remain distinguishable even when their public rule IDs are identical.
fn metadata(
    rule: &str,
    source: &str,
    sink: &str,
) -> Option<(&'static str, Severity, String, String, Evidence)> {
    if rule == CHECK_THEN_UNWRAP.id() {
        let guard: Expr = syn::parse_str(source).ok()?;
        let (call, _) = predicate(&guard)?;
        if !matches!(call.method.to_string().as_str(), "is_some" | "is_ok")
            || !matches!(sink, "unwrap" | "expect")
        {
            return None;
        }
        let Expr::Path(receiver) = call.receiver.as_ref() else {
            return None;
        };
        if receiver.qself.is_some() {
            return None;
        }
        let var = receiver.path.get_ident()?.to_string();
        if !var
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
            || !var.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return None;
        }
        let (name, severity, message, fix) = flow_diagnostics::check_then_unwrap(&var);
        return Some((name, severity, message, fix, Evidence::Lexical));
    }
    let contract = match rule {
        id if id == RUST_INVERTED_RESULT_GUARD.id() => flow_diagnostics::INVERTED_RESULT_GUARD,
        id if id == RUST_IGNORED_VALIDATION_RESULT.id() => {
            flow_diagnostics::IGNORED_VALIDATION_RESULT
        }
        id if id == RUST_VALIDATION_BEFORE_SUCCESS.id() => {
            flow_diagnostics::VALIDATION_BEFORE_SUCCESS
        }
        id if id == RUST_GUARD_TARGET_MISMATCH.id() => {
            let operation: Expr = syn::parse_str(sink).ok()?;
            match operation {
                Expr::Try(_) => flow_diagnostics::ADMISSION_TARGET_MISMATCH,
                Expr::MethodCall(call) if call.method == "unwrap" || call.method == "expect" => {
                    flow_diagnostics::UNWRAP_TARGET_MISMATCH
                }
                _ => return None,
            }
        }
        id if id == RUST_MUTATION_BEFORE_VALIDATION.id() => {
            flow_diagnostics::MUTATION_BEFORE_VALIDATION
        }
        id if id == RUST_VALIDATION_RESULT_REPLACED.id() => {
            flow_diagnostics::VALIDATION_RESULT_REPLACED
        }
        id if id == RUST_STALE_VALIDATION.id() => flow_diagnostics::STALE_VALIDATION,
        _ => return None,
    };
    Some((
        contract.name,
        contract.severity,
        contract.message.to_owned(),
        contract.fix.to_owned(),
        Evidence::Ast,
    ))
}

// Keep projection per rule so an invalid witness in another rule cannot
// disable independently reviewed diagnostics.
pub(super) fn project_findings(
    path: &Path,
    original: &str,
    rule: &str,
    witnesses: &[Witness],
) -> Option<Vec<Finding>> {
    if !RULES.contains(&rule) {
        return None;
    }
    let views = crate::source::lex(original);
    let lines = views.lines();
    let file = crate::source::report_path(path);
    let mut findings = BTreeMap::new();
    for witness in witnesses.iter().filter(|w| w.key.0 == rule && !w.excluded) {
        let line = lines.get(witness.key.1.checked_sub(1)?)?;
        if witness.anchor < line.start
            || witness.anchor >= line.start + line.original.len()
            || !original.is_char_boundary(witness.anchor)
        {
            return None;
        }
        let source = original
            .get(witness.source.clone())
            .filter(|s| !s.is_empty())?;
        let sink = original
            .get(witness.sink.clone())
            .filter(|s| !s.is_empty())?;
        let (rule_name, severity, message, fix, evidence) = metadata(rule, source, sink)?;
        let finding = Finding {
            pattern_id: witness.key.0,
            rule_name,
            severity,
            confidence: Confidence::Heuristic,
            file: file.clone(),
            line: witness.key.1,
            content: line.code.trim().to_owned(),
            message,
            suggested_fix: Some(fix),
            evidence,
        };
        if findings.insert(finding.line, finding).is_some() {
            return None;
        }
    }
    Some(findings.into_values().collect())
}

#[derive(Debug, Default)]
pub(super) struct Parity {
    pub(super) shared: Vec<Key>,
    pub(super) legacy_only: Vec<Key>,
    pub(super) preview_only: Vec<Key>,
    pub(super) excluded: Vec<Key>,
    pub(super) multiple_evidence: Vec<(Key, usize)>,
    pub(super) witnesses: Vec<Witness>,
    pub(super) conditional: BTreeSet<Key>,
    pub(super) incomplete: bool,
    pub(super) incomplete_stages: BTreeSet<&'static str>,
}

// Compare rule ID and the legacy-oriented source anchor, not just line.
// Preserve the raw byte ranges in Preview and count multiple witnesses
// separately. Anchor differences are visible deltas, never coerced matches.
#[cfg(test)]
fn compare_fixture_at(path: &Path, original: &str) -> Parity {
    let observed = Observed::scan(path, original);
    compare_observed(original, &observed)
}

pub(super) fn compare_observed(original: &str, observed: &Observed) -> Parity {
    let lexical = &observed.lexical_guard;
    let ast = &observed.ast;
    let legacy: BTreeSet<Key> = observed
        .legacy
        .iter()
        .copied()
        .filter(|(rule, _)| RULES.contains(rule))
        .collect();
    let Ok(preview) = preview(original) else {
        return Parity {
            legacy_only: legacy.into_iter().collect(),
            incomplete: true,
            incomplete_stages: BTreeSet::from(["syntax-parse"]),
            ..Parity::default()
        };
    };
    let starts: Vec<_> = std::iter::once(0)
        .chain(original.match_indices('\n').map(|(offset, _)| offset + 1))
        .collect();
    let line_at = |offset| starts.partition_point(|start| *start <= offset);
    let mut counts = BTreeMap::new();
    let mut excluded = BTreeSet::new();
    let mut witnesses = Vec::new();
    let mut conditional_keys = BTreeSet::new();
    let mut record =
        |rule, offset, source: Range<usize>, sink: Range<usize>, conditional, guard_uncertain| {
            let line = line_at(offset);
            let key = (rule, line);
            let eligible = if rule == CHECK_THEN_UNWRAP.id() {
                lexical
            } else {
                ast
            };
            let is_excluded = !eligible.contains(&line);
            witnesses.push(Witness {
                key,
                source,
                sink,
                excluded: is_excluded,
                anchor: offset,
                conditional,
                guard_uncertain,
            });
            if !is_excluded {
                if conditional {
                    conditional_keys.insert(key);
                }
                *counts.entry(key).or_insert(0usize) += 1;
            } else {
                excluded.insert(key);
            }
        };
    for candidate in preview.candidates {
        record(
            candidate.rule_id,
            candidate.anchor,
            candidate.guard,
            candidate.sink,
            candidate.conditional,
            Some(candidate.uncertain),
        );
    }
    for candidate in preview.lifecycle.into_iter().chain(preview.replacements) {
        let sink = candidate
            .success
            .unwrap_or_else(|| candidate.source.clone());
        record(
            candidate.rule_id,
            candidate.anchor,
            candidate.source,
            sink,
            candidate.conditional,
            None,
        );
    }
    for candidate in preview.targets {
        let anchor = if candidate.rule_id == RUST_MUTATION_BEFORE_VALIDATION.id() {
            candidate.guard.start
        } else {
            candidate.operation.start
        };
        record(
            candidate.rule_id,
            anchor,
            candidate.guard,
            candidate.operation,
            candidate.conditional,
            None,
        );
    }
    let projected: BTreeSet<_> = counts.keys().copied().collect();
    let mut incomplete_stages = preview.incomplete_stages;
    if observed.parse_failed {
        incomplete_stages.insert("legacy-scan-parse");
    }
    Parity {
        shared: legacy.intersection(&projected).copied().collect(),
        legacy_only: legacy.difference(&projected).copied().collect(),
        preview_only: projected.difference(&legacy).copied().collect(),
        excluded: excluded.into_iter().collect(),
        multiple_evidence: counts.into_iter().filter(|(_, count)| *count > 1).collect(),
        witnesses,
        conditional: conditional_keys,
        incomplete: preview.incomplete || observed.parse_failed,
        incomplete_stages,
    }
}

#[cfg(test)]
fn assert_rule_parity(parity: &Parity, rule: &str) {
    assert!(!parity.incomplete, "{parity:?}");
    assert!(
        parity.legacy_only.iter().all(|(id, _)| *id != rule),
        "{parity:?}"
    );
    assert!(
        parity.preview_only.iter().all(|(id, _)| *id != rule),
        "{parity:?}"
    );
    assert!(
        parity
            .multiple_evidence
            .iter()
            .all(|((id, _), _)| *id != rule),
        "{parity:?}"
    );
}

#[test]
fn direct_check_then_unwrap_preserves_rule_and_source_ranges() {
    let text = r#"fn f(value: Option<u8>) {
    if value.is_some() { value.unwrap(); }
}"#;
    let result = preview(text).unwrap();
    assert!(!result.incomplete);
    assert!(result.incomplete_stages.is_empty());
    assert_eq!(result.candidates.len(), 1);
    let candidate = &result.candidates[0];
    assert_eq!(candidate.rule_id, "P-CHECK-THEN-UNWRAP");
    assert_eq!(&text[candidate.guard.clone()], "value.is_some()");
    assert_eq!(&text[candidate.sink.clone()], "unwrap");
    assert_eq!(candidate.outcome, GuardOutcome::True);
    assert!(candidate.uncertain);
    let legacy = crate::scan_source(std::path::Path::new("src/service.rs"), text);
    assert_eq!(
        legacy
            .iter()
            .filter(|finding| finding.pattern_id == CHECK_THEN_UNWRAP.id())
            .count(),
        1
    );
}

#[test]
fn false_branch_and_merged_outcome_are_not_positive_guard_proofs() {
    let text = r#"fn f(value: Result<u8, E>) {
    if value.is_ok() {} else { value.expect("error"); }
    value.unwrap();
}"#;
    let result = preview(text).unwrap();
    assert!(!result.incomplete);
    assert_eq!(result.candidates.len(), 2);
    assert_eq!(result.candidates[0].outcome, GuardOutcome::False);
    assert_eq!(result.candidates[1].outcome, GuardOutcome::Merged);
}

#[test]
fn same_spelling_shadow_and_reassignment_do_not_pair_old_check() {
    let text = r#"fn f(mut value: Option<u8>, other: Option<u8>) {
    if value.is_some() {
        { let value = other; value.unwrap(); }
        value = other;
        value.unwrap();
    }
}"#;
    let result = preview(text).unwrap();
    assert!(result.candidates.is_empty());
}

#[test]
fn non_dominating_check_and_detached_unwrap_do_not_pair() {
    let text = r#"fn f(value: Option<u8>, flag: bool) {
    if flag { if value.is_some() {} }
    value.unwrap();
    return;
    if value.is_some() { value.unwrap(); }
}"#;
    let result = preview(text).unwrap();
    assert!(result.candidates.is_empty());
}

#[test]
fn unsupported_field_guard_and_sink_report_incomplete_stages() {
    let text = r#"struct Holder { value: Option<u8> }
fn f(holder: &Holder) {
    if holder.value.is_some() { holder.value.unwrap(); }
}"#;
    let result = preview(text).unwrap();
    assert!(
        result
            .incomplete_stages
            .contains("guarded-condition-receiver-unresolved"),
        "{:?}",
        result.incomplete_stages
    );
    assert!(
        result
            .incomplete_stages
            .contains("guarded-sink-receiver-unresolved"),
        "{:?}",
        result.incomplete_stages
    );
}

#[test]
fn unresolved_guard_without_a_structurally_eligible_sink_is_not_incomplete() {
    for text in [
        "fn f(holder: Holder) { if holder.value.is_some() {} }",
        "fn f(holder: Holder, value: Option<u8>, flag: bool) { if flag { if holder.value.is_some() {} } value.unwrap(); }",
        "fn f(holder: Holder) -> Result<(), E> { if holder.value.is_err() {} return Ok(()); }",
        "fn f(holder: Holder) -> Result<(), E> { if holder.value.is_some() { return Err(error()); } Ok(()) }",
        "fn f(holder: Holder) -> Result<(), E> { if holder.value.is_none() { return Err(error()); } Ok(()) }",
        // The guard receiver is unresolved, but the direct return has
        // the conventional matching Result status, so no inversion pair.
        "fn f(input: Input) -> Result<(), E> { if parse(input).is_err() { return Err(error()); } Ok(()) }",
        "fn f(holder: Holder) -> Result<(), E> { if holder.value.is_ok() { return Ok(()); } Err(error()) }",
        "fn f(holder: Holder) -> Result<(), E> { if !holder.value.is_ok() { return Err(error()); } Ok(()) }",
        "fn f(holder: Holder) -> Result<(), E> { if !holder.value.is_err() { return Ok(()); } Err(error()) }",
    ] {
        let result = preview(text).unwrap();
        assert!(
            !result
                .incomplete_stages
                .contains("guarded-condition-receiver-unresolved"),
            "{text}: {:?}",
            result.incomplete_stages
        );
        assert!(result.candidates.is_empty(), "{text}");
    }
}

#[test]
fn large_roots_charge_order_and_lifecycle_queries_for_selected_work() {
    let mut source = String::from("fn f() {\n");
    for _ in 0..4_000 {
        source.push_str("1;\n");
    }
    source.push_str("}\n");
    let result = preview(&source).unwrap();
    assert!(
        !result
            .incomplete_stages
            .contains("root-solver-retained-limit"),
        "{:?}",
        result.incomplete_stages,
    );
    assert!(
        !result.incomplete_stages.contains("ordered-targets"),
        "{:?}",
        result.incomplete_stages,
    );
    assert!(
        !result.incomplete_stages.contains("result-lifecycle"),
        "{:?}",
        result.incomplete_stages,
    );
}

#[test]
fn unresolved_guard_with_opposite_direct_return_stays_incomplete() {
    for text in [
        "fn f(holder: Holder) -> Result<(), E> { if holder.value.is_err() { return Ok(()); } Err(error()) }",
        "fn f(input: Input) -> Result<(), E> { if parse(input).is_err() { return Ok(()); } Err(error()) }",
        "fn f(holder: Holder) -> Result<(), E> { if holder.value.is_ok() { return Err(error()); } Ok(()) }",
        "fn f(holder: Holder) -> Result<(), E> { if !holder.value.is_ok() { return Ok(()); } Err(error()) }",
        "fn f(holder: Holder) -> Result<(), E> { if !holder.value.is_err() { return Err(error()); } Ok(()) }",
    ] {
        let result = preview(text).unwrap();
        assert!(
            result
                .incomplete_stages
                .contains("guarded-condition-receiver-unresolved"),
            "{text}: {:?}",
            result.incomplete_stages
        );
        assert!(result.candidates.is_empty(), "{text}");
    }
}

#[test]
fn branch_alternative_definitions_are_incomplete_not_a_safety_proof() {
    let text = r#"fn f(mut value: Option<u8>, other: Option<u8>, flag: bool) {
    if value.is_some() {
        if flag { value = other; }
        value.unwrap();
    }
}"#;
    let result = preview(text).unwrap();
    assert!(result.incomplete);
    assert!(
        result
            .incomplete_stages
            .contains("guarded-sink-receiver-unresolved")
    );
    assert!(result.candidates.is_empty());
}

#[test]
fn negated_and_negative_predicates_retain_syntactic_outcomes() {
    let text = r#"fn f(value: Option<u8>) {
    if !value.is_some() { value.unwrap(); }
    if value.is_none() { value.expect("none"); }
}"#;
    let result = preview(text).unwrap();
    assert!(!result.incomplete);
    assert_eq!(
        result
            .candidates
            .iter()
            .filter(|candidate| candidate.outcome == GuardOutcome::True)
            .count(),
        2
    );
    assert!(
        result
            .candidates
            .iter()
            .any(|candidate| &text[candidate.guard.clone()] == "!value.is_some()")
    );
}

#[test]
fn short_circuit_shared_successor_is_not_a_proven_guard_outcome() {
    let text = r#"fn f(value: Option<u8>, flag: bool) {
    if value.is_some() || flag { value.unwrap(); }
    if value.is_some() && flag { value.unwrap(); }
}"#;
    let result = preview(text).unwrap();
    let first = result
        .candidates
        .iter()
        .find(|candidate| candidate.sink.start == text.find("unwrap").unwrap())
        .unwrap();
    assert_eq!(first.outcome, GuardOutcome::Merged);
    let last = result
        .candidates
        .iter()
        .find(|candidate| {
            candidate.sink.start == text.rfind("unwrap").unwrap()
                && candidate.guard.start == text.rfind("value.is_some()").unwrap()
        })
        .unwrap();
    assert_eq!(last.outcome, GuardOutcome::True);
}

#[test]
fn rejecting_early_return_leaves_false_branch_at_later_unwrap() {
    let text = r#"fn f(value: Option<u8>) {
    if value.is_none() { return; }
    value.unwrap();
}"#;
    let result = preview(text).unwrap();
    assert!(!result.incomplete);
    assert!(result.incomplete_stages.is_empty());
    assert_eq!(result.candidates.len(), 1);
    assert_eq!(result.candidates[0].outcome, GuardOutcome::False);
}

#[test]
fn opposite_result_returns_reuse_rule_identity_and_predicate_polarity() {
    let text = r#"fn f(value: Result<(), E>) -> Result<(), E> {
    if value.is_err() { return Ok(()); }
    if !value.is_ok() { return Ok(()); }
    if value.is_ok() { return Err(error); }
    return Ok(());
}"#;
    let result = preview(text).unwrap();
    assert!(!result.incomplete);
    // Only the three direct then-return pairs are relevant. Earlier
    // guards must not produce additional witnesses for later returns.
    assert_eq!(result.candidates.len(), 3, "{:?}", result.candidates);
    for (guard, sink) in [
        ("value.is_err()", "return Ok(())"),
        ("!value.is_ok()", "return Ok(())"),
        ("value.is_ok()", "return Err(error)"),
    ] {
        assert!(result.candidates.iter().any(|candidate| candidate.rule_id
            == RUST_INVERTED_RESULT_GUARD.id()
            && candidate.outcome == GuardOutcome::True
            && &text[candidate.guard.clone()] == guard
            && &text[candidate.sink.clone()] == sink));
    }
}

#[test]
fn unrelated_later_returns_are_not_owned_by_a_dominating_guard() {
    let text = r#"fn f(value: Result<(), E>, flag: bool) -> Result<(), E> {
    if value.is_err() { return Err(error); }
    if flag { return Err(other_error); }
    return Err(last_error);
}
fn g(value: Result<(), E>, flag: bool) -> Result<(), E> {
    if value.is_ok() {
        if flag { return Err(error); }
    }
    Ok(())
}
fn h(value: Result<(), E>) -> Result<(), E> {
    if value.is_err() { return Ok(()); }
    return Err(error);
}"#;
    let result = preview(text).unwrap();
    let candidates: Vec<_> = result
        .candidates
        .iter()
        .filter(|candidate| candidate.rule_id == RUST_INVERTED_RESULT_GUARD.id())
        .collect();
    assert_eq!(candidates.len(), 1, "{candidates:?}");
    assert_eq!(&text[candidates[0].sink.clone()], "return Ok(())");
    assert_eq!(
        candidates[0].guard.start,
        text.rfind("value.is_err()").unwrap()
    );
}

#[test]
fn conventional_returns_and_merged_result_guard_do_not_report_inversion() {
    let text = r#"fn f(value: Result<(), E>, flag: bool) -> Result<(), E> {
    if value.is_err() { return Err(error); }
    if flag || value.is_ok() { return Ok(()); }
    return Ok(());
}"#;
    let result = preview(text).unwrap();
    assert!(result.candidates.is_empty());
}

#[test]
fn compound_return_guards_do_not_remove_receiver_review() {
    let text = r#"fn f(value: Result<(), E>, flag: bool) -> Result<(), E> {
    if value.is_err() && flag { return Ok(()); }
    if !value.is_ok() { value.unwrap(); }
    if value.is_ok() || flag { value.unwrap(); }
    Ok(())
}"#;
    let result = preview(text).unwrap();
    assert!(
        result
            .candidates
            .iter()
            .all(|candidate| candidate.rule_id != RUST_INVERTED_RESULT_GUARD.id())
    );
    assert!(
        result
            .candidates
            .iter()
            .any(|candidate| candidate.rule_id == CHECK_THEN_UNWRAP.id()
                && &text[candidate.guard.clone()] == "!value.is_ok()")
    );
    assert!(
        result
            .candidates
            .iter()
            .any(|candidate| candidate.rule_id == CHECK_THEN_UNWRAP.id()
                && candidate.sink.start == text.rfind("unwrap").unwrap()
                && candidate.guard.start == text.rfind("value.is_ok()").unwrap()
                && candidate.outcome == GuardOutcome::Merged)
    );
}

#[test]
fn result_replacement_invalidates_old_guard_for_return() {
    let text = r#"fn f(mut value: Result<(), E>, other: Result<(), E>) -> Result<(), E> {
    if value.is_err() {
        value = other;
        return Ok(());
    }
    Ok(())
}"#;
    let result = preview(text).unwrap();
    assert!(result.candidates.is_empty());
}

#[test]
fn discarded_validation_statements_wildcards_and_await_preserve_rule() {
    let text = r#"async fn f(input: Input) {
    validate(&input);
    let _ = authorize(&input);
    validate_remote(&input).await;
    let _ = authorize_remote(&input).await;
}"#;
    let result = preview(text).unwrap();
    assert_eq!(result.lifecycle.len(), 4);
    assert!(result.lifecycle.iter().all(|candidate| candidate.rule_id
        == RUST_IGNORED_VALIDATION_RESULT.id()
        && candidate.success.is_none()));
    assert_eq!(
        &text[result.lifecycle[2].source.clone()],
        "validate_remote(&input).await"
    );
}

#[test]
fn propagated_returned_and_nested_validation_calls_are_not_discarded() {
    let text = r#"async fn f(input: Input) -> Result<(), E> {
    validate(&input)?;
    validate_remote(&input).await?;
    consume(authorize(&input));
    let decision = validate(&input);
    return decision;
}"#;
    assert!(preview(text).unwrap().lifecycle.is_empty());
    let text = "fn f(input: Input) -> Result<(), E> { validate(&input) }";
    assert!(preview(text).unwrap().lifecycle.is_empty());
}

#[test]
fn named_validation_before_explicit_and_tail_success_has_original_ranges() {
    let text = r#"fn f(input: Input) -> Result<(), E> {
    let decision = validate(&input);
    let unrelated = 1;
    return Ok(());
}
async fn g(input: Input) -> Result<(), E> {
    let decision = validate_remote(&input).await;
    Ok(())
}"#;
    let result = preview(text).unwrap();
    assert_eq!(result.lifecycle.len(), 2);
    assert!(
        result
            .lifecycle
            .iter()
            .all(|candidate| candidate.rule_id == RUST_VALIDATION_BEFORE_SUCCESS.id())
    );
    assert_eq!(
        &text[result.lifecycle[0].source.clone()],
        "validate(&input)"
    );
    assert_eq!(
        &text[result.lifecycle[0].success.clone().unwrap()],
        "return Ok(())"
    );
    assert_eq!(
        &text[result.lifecycle[1].success.clone().unwrap()],
        "Ok(())"
    );
}

#[test]
fn named_result_read_or_replacement_suppresses_before_success() {
    let text = r#"fn f(input: Input, flag: bool) -> Result<(), E> {
    let decision = validate(&input);
    if flag { consume(decision); }
    Ok(())
}
fn g(input: Input) -> Result<(), E> {
    let mut decision = validate(&input);
    decision = true;
    Ok(())
}"#;
    assert!(preview(text).unwrap().lifecycle.is_empty());
}

#[test]
fn shadow_and_unreachable_calls_are_not_confused_with_original_decision() {
    let text = r#"fn f(input: Input) -> Result<(), E> {
    let decision = validate(&input);
    { let decision = true; consume(decision); }
    return Ok(());
    validate(&input);
}"#;
    let result = preview(text).unwrap();
    assert_eq!(result.lifecycle.len(), 1);
    assert_eq!(
        result.lifecycle[0].rule_id,
        RUST_VALIDATION_BEFORE_SUCCESS.id()
    );
}

#[test]
fn nested_tail_is_not_a_root_success_and_deferred_calls_are_separate() {
    let text = r#"fn f(input: Input) -> Result<(), E> {
    let decision = validate(&input);
    let result = { Ok(()) };
    consume(decision);
    result
}"#;
    assert!(preview(text).unwrap().lifecycle.is_empty());
    let text = r#"fn g() {
    let deferred = || { validate(); };
}"#;
    let result = preview(text).unwrap();
    assert_eq!(result.lifecycle.len(), 1);
    assert_eq!(
        result.lifecycle[0].rule_id,
        RUST_IGNORED_VALIDATION_RESULT.id()
    );
}

#[test]
fn rejecting_admission_and_option_guards_find_different_local_targets() {
    let text = r#"fn f(actor: Input, target: Input) -> Result<(), E> {
    if !authorize(actor) { return Err(error); }
    let gap = 1;
    save(target)?;
    Ok(())
}
fn g(checked: Option<u8>, actual: Option<u8>) -> Result<(), E> {
    if checked.is_none() { return Err(error); }
    actual.unwrap();
    Ok(())
}"#;
    let result = preview(text).unwrap();
    assert_eq!(result.targets.len(), 2);
    assert!(
        result
            .targets
            .iter()
            .all(|candidate| candidate.rule_id == RUST_GUARD_TARGET_MISMATCH.id())
    );
    assert_eq!(&text[result.targets[0].operation.clone()], "save(target)?");
}

#[test]
fn same_binding_and_non_rejecting_guard_do_not_report_target_mismatch() {
    let text = r#"fn f(actor: Input, target: Input, flag: bool) -> Result<(), E> {
    if !authorize(actor) { return Err(error); }
    save(actor)?;
    if flag { if !authorize(actor) { return Err(error); } }
    if !authorize(target) { observe(); }
    Ok(())
}"#;
    assert!(preview(text).unwrap().targets.is_empty());
}

#[test]
fn mutation_order_uses_definition_identity_and_cfg_dominance() {
    let text = r#"fn f(input: Input) -> Result<(), E> {
    save(input)?;
    let gap = 1;
    if !validate(input) { return Err(error); }
    Ok(())
}
fn g(mut input: Input, other: Input, flag: bool) -> Result<(), E> {
    if flag { save(input)?; }
    if !validate(input) { return Err(error); }
    save(input)?;
    input = other;
    if !validate(input) { return Err(error); }
    Ok(())
}"#;
    let result = preview(text).unwrap();
    assert_eq!(result.targets.len(), 1);
    assert_eq!(
        result.targets[0].rule_id,
        RUST_MUTATION_BEFORE_VALIDATION.id()
    );
    assert_eq!(&text[result.targets[0].operation.clone()], "save(input)?");
}

#[test]
fn earlier_compatible_validation_prevents_redundant_order_candidate() {
    let text = r#"fn f(input: Input) -> Result<(), E> {
    if !validate(input) { return Err(error); }
    save(input)?;
    if !validate(input) { return Err(error); }
    Ok(())
}
fn g(input: Input) -> Result<(), E> {
    if !validate_shape(input) { return Err(error); }
    save(input)?;
    if !validate_permissions(input) { return Err(error); }
    Ok(())
}"#;
    let result = preview(text).unwrap();
    let candidates: Vec<_> = result
        .targets
        .iter()
        .filter(|candidate| candidate.rule_id == RUST_MUTATION_BEFORE_VALIDATION.id())
        .collect();
    assert_eq!(candidates.len(), 1, "{candidates:?}");
    assert!(text[candidates[0].guard.clone()].contains("validate_permissions"));
}

#[test]
fn known_reference_overlap_is_not_a_distinct_target_proof() {
    let text = r#"fn f(input: Input) -> Result<(), E> {
    let alias = &input;
    if !authorize(input) { return Err(error); }
    save(alias)?;
    Ok(())
}"#;
    assert!(preview(text).unwrap().targets.is_empty());
}

#[test]
fn replaced_checked_value_and_unreachable_operations_do_not_pair() {
    let text = r#"fn f(mut actor: Input, target: Input, other: Input) -> Result<(), E> {
    if !authorize(actor) { return Err(error); }
    actor = other;
    save(target)?;
    return Ok(());
    save(target)?;
}"#;
    assert!(preview(text).unwrap().targets.is_empty());
}

#[test]
fn separate_execution_roots_do_not_share_target_identities() {
    let text = r#"fn f(input: Input) -> Result<(), E> {
    save(input)?;
    let deferred = |input: Input| {
        if !validate(input) { return Err(error); }
        Ok(())
    };
    Ok(())
}"#;
    assert!(preview(text).unwrap().targets.is_empty());
}

#[test]
fn validation_result_replacement_tracks_assignment_and_same_scope_shadow() {
    let text = r#"fn f(input: Input) {
    let mut decision = validate(input);
    decision = true;
}
fn g(input: Input) {
    let decision = authorize(input);
    let decision = false;
}"#;
    let result = preview(text).unwrap();
    assert_eq!(result.replacements.len(), 2);
    assert!(
        result
            .replacements
            .iter()
            .all(|candidate| candidate.rule_id == RUST_VALIDATION_RESULT_REPLACED.id())
    );
    assert_eq!(
        &text[result.replacements[0].success.clone().unwrap()],
        "true"
    );
    assert_eq!(
        &text[result.replacements[1].success.clone().unwrap()],
        "false"
    );
    let parity = compare_fixture_at(Path::new("src/service.rs"), text);
    assert_rule_parity(&parity, RUST_VALIDATION_RESULT_REPLACED.id());
    assert!(
        parity
            .shared
            .contains(&(RUST_VALIDATION_RESULT_REPLACED.id(), 3)),
        "{parity:?}"
    );
    assert!(
        parity
            .shared
            .contains(&(RUST_VALIDATION_RESULT_REPLACED.id(), 7)),
        "{parity:?}"
    );
}

#[test]
fn validation_result_replacement_respects_legacy_statement_boundaries() {
    let text = r#"fn f(input: Input) {
    let mut decision = validate(input);
    let gap = 1;
    decision = true;
}
fn g(input: Input) {
    let decision = validate(input);
    { let decision = false; }
}
fn h(input: Input) {
    let decision = validate(input);
    return;
    let decision = false;
}"#;
    let result = preview(text).unwrap();
    assert!(result.replacements.is_empty());
    let parity = compare_fixture_at(Path::new("src/service.rs"), text);
    assert_rule_parity(&parity, RUST_VALIDATION_RESULT_REPLACED.id());
    assert!(
        parity
            .shared
            .iter()
            .all(|(id, _)| *id != RUST_VALIDATION_RESULT_REPLACED.id())
    );
}

#[test]
fn consumed_decision_inner_shadow_and_detached_replacement_do_not_pair() {
    let text = r#"fn f(input: Input) {
    let mut decision = validate(input);
    consume(decision);
    decision = true;
}
fn g(input: Input) {
    let decision = validate(input);
    { let decision = false; }
    return;
    let decision = true;
}"#;
    assert!(preview(text).unwrap().replacements.is_empty());
    let parity = compare_fixture_at(Path::new("src/service.rs"), text);
    assert_rule_parity(&parity, RUST_VALIDATION_RESULT_REPLACED.id());
}

#[test]
fn stale_validation_tracks_whole_value_assignment_and_shadow() {
    let text = r#"fn f(mut input: Input, other: Input) -> Result<(), E> {
    if !validate(input) { return Err(error); }
    input = other;
    save(input)?;
    Ok(())
}
fn g(input: u8) -> Result<(), E> {
    if !authorize(input) { return Err(error); }
    let input = 7;
    save(input)?;
    Ok(())
}"#;
    let result = preview(text).unwrap();
    assert_eq!(result.targets.len(), 2);
    assert!(
        result
            .targets
            .iter()
            .all(|candidate| candidate.rule_id == RUST_STALE_VALIDATION.id())
    );
    let parity = compare_fixture_at(Path::new("src/service.rs"), text);
    assert_rule_parity(&parity, RUST_STALE_VALIDATION.id());
    assert!(
        parity.shared.contains(&(RUST_STALE_VALIDATION.id(), 4)),
        "{parity:?}"
    );
    assert!(
        parity.shared.contains(&(RUST_STALE_VALIDATION.id(), 10)),
        "{parity:?}"
    );
}

#[test]
fn fresh_check_and_non_dominating_replacement_suppress_stale_candidate() {
    let text = r#"fn f(mut input: Input, other: Input) -> Result<(), E> {
    if !validate(input) { return Err(error); }
    input = other;
    if !validate(input) { return Err(error); }
    save(input)?;
    Ok(())
}
fn g(mut input: Input, other: Input, flag: bool) -> Result<(), E> {
    if !validate(input) { return Err(error); }
    if flag { input = other; }
    save(input)?;
    Ok(())
}"#;
    assert!(
        preview(text)
            .unwrap()
            .targets
            .iter()
            .all(|candidate| candidate.rule_id != RUST_STALE_VALIDATION.id())
    );
    let parity = compare_fixture_at(Path::new("src/service.rs"), text);
    assert_rule_parity(&parity, RUST_STALE_VALIDATION.id());
}

#[test]
fn same_value_self_assignment_is_not_selected_as_stale() {
    let text = r#"fn f(mut input: Input) -> Result<(), E> {
    if !validate(input) { return Err(error); }
    input = input;
    save(input)?;
    Ok(())
}"#;
    assert!(
        preview(text)
            .unwrap()
            .targets
            .iter()
            .all(|candidate| candidate.rule_id != RUST_STALE_VALIDATION.id())
    );
    let parity = compare_fixture_at(Path::new("src/service.rs"), text);
    assert_rule_parity(&parity, RUST_STALE_VALIDATION.id());
}

#[test]
fn stale_validation_respects_legacy_statement_boundaries_and_receiver_identity() {
    let text = r#"fn f(mut input: Input, other: Input) -> Result<(), E> {
    if !validate(input) { return Err(error); }
    input = other;
    let gap = 1;
    save(input)?;
    Ok(())
}
fn g(mut input: Input, other: Input) -> Result<(), E> {
    if !input.validate(input) { return Err(error); }
    input = other;
    save(input)?;
    Ok(())
}
fn h(mut input: Input, other: Input) -> Result<(), E> {
    let decision = validate(input);
    let gap = 1;
    input = other;
    if !decision { return Err(error); }
    save(input)?;
    Ok(())
}"#;
    let result = preview(text).unwrap();
    assert!(
        result
            .targets
            .iter()
            .all(|candidate| candidate.rule_id != RUST_STALE_VALIDATION.id())
    );
    let parity = compare_fixture_at(Path::new("src/service.rs"), text);
    assert_rule_parity(&parity, RUST_STALE_VALIDATION.id());
    assert!(
        parity
            .shared
            .iter()
            .all(|(id, _)| *id != RUST_STALE_VALIDATION.id())
    );
}

#[test]
fn named_validation_decision_retains_original_target_version() {
    let text = r#"fn f(mut input: Input, other: Input) -> Result<(), E> {
    let decision = validate(input);
    input = other;
    if !decision { return Err(error); }
    save(input)?;
    Ok(())
}"#;
    let result = preview(text).unwrap();
    assert!(
        result
            .targets
            .iter()
            .any(|candidate| candidate.rule_id == RUST_STALE_VALIDATION.id())
    );
    let parity = compare_fixture_at(Path::new("src/service.rs"), text);
    assert_rule_parity(&parity, RUST_STALE_VALIDATION.id());
    assert!(
        parity.shared.contains(&(RUST_STALE_VALIDATION.id(), 5)),
        "{parity:?}"
    );
}

#[test]
fn named_decision_recomputed_for_final_target_is_not_stale() {
    let text = r#"fn f(mut input: Input, other: Input) -> Result<(), E> {
    let mut decision = validate(input);
    input = other;
    decision = validate(input);
    if !decision { return Err(error); }
    save(input)?;
    Ok(())
}"#;
    assert!(
        preview(text)
            .unwrap()
            .targets
            .iter()
            .all(|candidate| candidate.rule_id != RUST_STALE_VALIDATION.id())
    );
    let parity = compare_fixture_at(Path::new("src/service.rs"), text);
    assert_rule_parity(&parity, RUST_STALE_VALIDATION.id());
}

#[test]
fn stale_validation_rejects_singleton_origin_with_unknown_intervening_effect() {
    let text = r#"fn f(mut input: Input, other: Input) -> Result<(), E> {
    if !validate(input) { return Err(error); }
    input = other;
    let _ = opaque!();
    save(input)?;
    Ok(())
}"#;
    assert!(
        preview(text)
            .unwrap()
            .targets
            .iter()
            .all(|candidate| candidate.rule_id != RUST_STALE_VALIDATION.id())
    );
    let parity = compare_fixture_at(Path::new("src/service.rs"), text);
    assert_rule_parity(&parity, RUST_STALE_VALIDATION.id());
}

#[test]
fn validation_result_replacement_does_not_cross_unknown_effect() {
    let text = r#"fn f(input: Input) -> Result<(), E> {
    let mut decision = validate(input);
    let _ = opaque!();
    decision = false;
    if !decision { return Err(error); }
    Ok(())
}"#;
    assert!(
        preview(text)
            .unwrap()
            .replacements
            .iter()
            .all(|candidate| candidate.rule_id != RUST_VALIDATION_RESULT_REPLACED.id())
    );
    let parity = compare_fixture_at(Path::new("src/service.rs"), text);
    assert_rule_parity(&parity, RUST_VALIDATION_RESULT_REPLACED.id());
}

#[test]
fn parity_separates_lexical_and_ast_scope_eligibility() {
    let text = r#"fn f(value: Option<u8>) {
    if value.is_some() { value.unwrap(); }
    validate();
}"#;
    let normal = compare_fixture_at(Path::new("src/service.rs"), text);
    assert!(normal.shared.contains(&(CHECK_THEN_UNWRAP.id(), 2)));
    assert!(
        normal
            .shared
            .contains(&(RUST_IGNORED_VALIDATION_RESULT.id(), 3))
    );
    let vendored = compare_fixture_at(Path::new("src/vendored/service.rs"), text);
    assert!(vendored.shared.contains(&(CHECK_THEN_UNWRAP.id(), 2)));
    assert!(
        vendored
            .excluded
            .contains(&(RUST_IGNORED_VALIDATION_RESULT.id(), 3))
    );
    for path in ["build.rs", "tests/service.rs"] {
        let parity = compare_fixture_at(Path::new(path), text);
        assert!(parity.shared.is_empty() && parity.preview_only.is_empty());
        assert_eq!(parity.excluded.len(), 2);
    }
}

#[test]
fn parity_retains_same_line_witness_count_and_parse_failure() {
    let text = "fn f() { validate(); authorize(); }";
    let parity = compare_fixture_at(Path::new("src/service.rs"), text);
    assert_eq!(parity.shared, [(RUST_IGNORED_VALIDATION_RESULT.id(), 1)]);
    assert_eq!(
        parity.multiple_evidence,
        [((RUST_IGNORED_VALIDATION_RESULT.id(), 1), 2)]
    );
    assert!(compare_fixture_at(Path::new("src/service.rs"), "fn f( {").incomplete);
}

#[test]
fn parity_does_not_erase_legacy_only_or_preview_only_candidates() {
    let text = r#"fn f(value: Option<u8>, other: Option<u8>) {
    if value.is_some() { let value = other; value.unwrap(); }
    if other.is_none() { other.unwrap(); }
}"#;
    let parity = compare_fixture_at(Path::new("src/service.rs"), text);
    assert!(parity.legacy_only.contains(&(CHECK_THEN_UNWRAP.id(), 2)));
    assert!(parity.preview_only.contains(&(CHECK_THEN_UNWRAP.id(), 3)));
}

#[test]
fn macro_and_capture_on_success_route_are_incomplete_not_unconsumed_proof() {
    let text = r#"fn f(input: Input) -> Result<(), E> {
    let decision = validate(input);
    observe!(decision);
    Ok(())
}
fn g(input: Input) -> Result<(), E> {
    let decision = validate(input);
    let deferred = || consume(decision);
    Ok(())
}"#;
    let result = preview(text).unwrap();
    assert!(result.incomplete);
    assert!(result.incomplete_stages.contains("result-lifecycle"));
    assert!(result.lifecycle.is_empty());
}

#[test]
fn hidden_consumers_before_boolean_replacement_are_not_proof_of_discard() {
    let text = r#"fn f(input: Input) {
    let mut decision = validate(input);
    observe!(decision);
    decision = true;
}
fn g(input: Input) {
    let mut decision = validate(input);
    let deferred = || consume(decision);
    decision = false;
}"#;
    let result = preview(text).unwrap();
    assert!(result.incomplete);
    assert!(result.incomplete_stages.contains("replaced-results"));
    assert!(result.replacements.is_empty());
}

#[test]
fn opaque_effect_on_detached_exit_does_not_hide_other_success_route() {
    let text = r#"fn f(input: Input, flag: bool) -> Result<(), E> {
    let decision = validate(input);
    if flag { observe!(decision); return Err(error); }
    Ok(())
}"#;
    let result = preview(text).unwrap();
    assert_eq!(result.lifecycle.len(), 1);
    assert_eq!(
        result.lifecycle[0].rule_id,
        RUST_VALIDATION_BEFORE_SUCCESS.id()
    );
}

#[test]
fn loop_rechecking_before_each_unwrap_retains_advisory_candidate() {
    let text = r#"fn f(input: Input, flag: bool) {
    while flag {
        let value = obtain(input);
        if value.is_some() { value.unwrap(); }
    }
}"#;
    let result = preview(text).unwrap();
    assert!(
        result
            .candidates
            .iter()
            .any(|candidate| candidate.rule_id == CHECK_THEN_UNWRAP.id()
                && candidate.outcome == GuardOutcome::True
                && candidate.uncertain)
    );
}

#[test]
fn conditional_validation_roots_and_sites_are_distinguished_from_plain_roots() {
    let text = r#"#[cfg(feature = "optional")]
fn optional(input: Input) {
    validate(input);
}
fn normal(input: Input) {
    #[cfg(feature = "optional")]
    { validate(input); }
    validate(input);
}"#;
    let result = preview(text).unwrap();
    assert_eq!(result.lifecycle.len(), 3);
    assert!(result.lifecycle[0].conditional);
    assert!(result.lifecycle[1].conditional);
    assert!(!result.lifecycle[2].conditional);
    let parity = compare_fixture_at(Path::new("src/service.rs"), text);
    assert!(
        parity
            .conditional
            .contains(&(RUST_IGNORED_VALIDATION_RESULT.id(), 3))
    );
    assert!(
        parity
            .conditional
            .contains(&(RUST_IGNORED_VALIDATION_RESULT.id(), 7))
    );
    assert!(
        !parity
            .conditional
            .contains(&(RUST_IGNORED_VALIDATION_RESULT.id(), 8))
    );
}

#[test]
fn test_only_root_is_not_a_conditional_production_candidate() {
    let text = r#"#[cfg(all(test, feature = "extra"))]
fn test_only(input: Input) {
    validate(input);
}
#[cfg(any(test, feature = "extra"))]
fn possible_production(input: Input) {
    validate(input);
}"#;
    let result = preview(text).unwrap();
    assert_eq!(result.lifecycle.len(), 1);
    assert!(result.lifecycle[0].conditional);
    let parity = compare_fixture_at(Path::new("src/service.rs"), text);
    assert!(
        parity
            .conditional
            .contains(&(RUST_IGNORED_VALIDATION_RESULT.id(), 7))
    );
    assert!(
        !parity
            .conditional
            .contains(&(RUST_IGNORED_VALIDATION_RESULT.id(), 3))
    );
}

#[test]
fn multiline_replacement_preserves_statement_anchor_and_rhs_evidence() {
    let text = r#"fn f(input: Input) {
    let mut decision = validate(input);
    decision =
        true;
}
fn g(input: Input) {
    let decision = validate(input);
    let decision =
        false;
}"#;
    let parity = compare_fixture_at(Path::new("src/service.rs"), text);
    for line in [3, 8] {
        assert!(
            parity
                .shared
                .contains(&(RUST_VALIDATION_RESULT_REPLACED.id(), line)),
            "{parity:?}"
        );
    }
    assert!(parity.witnesses.iter().any(|witness| witness.key
        == (RUST_VALIDATION_RESULT_REPLACED.id(), 3)
        && &text[witness.sink.clone()] == "true"));
}

#[test]
fn unrelated_guard_scope_does_not_abort_later_return_candidates() {
    let text = r#"fn f(flag: bool) -> Result<(), E> {
    if flag {
        let value = obtain();
        if value.is_ok() { observe(); }
    }
    return Ok(());
}
fn g(value: Result<(), E>) -> Result<(), E> {
    if value.is_err() { return Ok(()); }
    Err(error)
}"#;
    let result = preview(text).unwrap();
    assert!(result.candidates.iter().any(|candidate| candidate.rule_id
        == RUST_INVERTED_RESULT_GUARD.id()
        && &text[candidate.guard.clone()] == "value.is_err()"));
}

#[test]
fn multiline_inverted_guard_retains_if_anchor_and_condition_evidence() {
    let text = r#"fn f(value: Result<(), E>) -> Result<(), E> {
    if
        value.is_err()
    { return Ok(()); }
    Err(error)
}"#;
    let parity = compare_fixture_at(Path::new("src/service.rs"), text);
    let key = (RUST_INVERTED_RESULT_GUARD.id(), 2);
    assert!(parity.shared.contains(&key), "{parity:?}");
    assert!(
        parity
            .witnesses
            .iter()
            .any(|witness| witness.key == key && &text[witness.source.clone()] == "value.is_err()")
    );
}

#[test]
fn parenthesized_discard_retains_outer_anchor_and_inner_call_evidence() {
    let text = r#"fn f(input: Input) {
    (
        validate(input)
    );
}"#;
    let parity = compare_fixture_at(Path::new("src/service.rs"), text);
    let key = (RUST_IGNORED_VALIDATION_RESULT.id(), 2);
    assert!(parity.shared.contains(&key), "{parity:?}");
    assert!(parity.witnesses.iter().any(|witness| witness.key == key
        && &text[witness.source.clone()] == "validate(input)"));
}

#[test]
fn independently_checked_target_is_not_paired_with_unrelated_admission_guard() {
    let text = r#"fn f(actor: Input, target: Input) -> Result<(), E> {
    if !authorize(actor) { return Err(error); }
    if !authorize(target) { return Err(error); }
    save(target)?;
    Ok(())
}
fn g(checked: Option<u8>, actual: Option<u8>) -> Result<(), E> {
    if checked.is_none() { return Err(error); }
    if actual.is_none() { return Err(error); }
    actual.unwrap();
    Ok(())
}"#;
    let result = preview(text).unwrap();
    assert!(
        result
            .targets
            .iter()
            .all(|candidate| candidate.rule_id != RUST_GUARD_TARGET_MISMATCH.id())
    );
}

#[test]
fn unrelated_or_branch_local_check_cannot_discharge_target_mismatch() {
    let text = r#"fn f(actor: Input, target: Input) -> Result<(), E> {
    if !authorize(actor) { return Err(error); }
    if !validate(target) { return Err(error); }
    save(target)?;
    Ok(())
}
fn g(actor: Input, target: Input, flag: bool) -> Result<(), E> {
    if !authorize(actor) { return Err(error); }
    if flag { if !authorize(target) { return Err(error); } }
    save(target)?;
    Ok(())
}"#;
    let result = preview(text).unwrap();
    assert_eq!(
        result
            .targets
            .iter()
            .filter(|candidate| candidate.rule_id == RUST_GUARD_TARGET_MISMATCH.id())
            .count(),
        2
    );
}

#[test]
fn different_admission_functions_do_not_discharge_target_mismatch() {
    let text = r#"fn f(actor: Input, target: Input) -> Result<(), E> {
    if !authorize_delete(actor) { return Err(error); }
    if !authorize_read(target) { return Err(error); }
    delete(target)?;
    Ok(())
}"#;
    let result = preview(text).unwrap();
    assert!(result.targets.iter().any(|candidate| candidate.rule_id
        == RUST_GUARD_TARGET_MISMATCH.id()
        && text[candidate.guard.clone()].contains("authorize_delete")));
}

#[test]
fn parenthesized_success_tail_retains_statement_anchor_and_inner_evidence() {
    let text = r#"fn f(input: Input) -> Result<(), E> {
    let decision = validate(input);
    (
        Ok(())
    )
}"#;
    let parity = compare_fixture_at(Path::new("src/service.rs"), text);
    let key = (RUST_VALIDATION_BEFORE_SUCCESS.id(), 3);
    assert!(parity.shared.contains(&key), "{parity:?}");
    assert!(parity.witnesses.iter().any(|witness| witness.key == key
        && &text[witness.anchor..witness.anchor + 1] == "("
        && &text[witness.source.clone()] == "validate(input)"
        && &text[witness.sink.clone()] == "Ok(())"));
}

#[test]
fn explicit_parenthesized_success_retains_return_evidence() {
    let text = r#"fn f(input: Input) -> Result<(), E> {
    let decision = validate(input);
    return (
        Ok(())
    );
}"#;
    let parity = compare_fixture_at(Path::new("src/service.rs"), text);
    let key = (RUST_VALIDATION_BEFORE_SUCCESS.id(), 3);
    assert!(parity.shared.contains(&key), "{parity:?}");
    assert!(parity.witnesses.iter().any(|witness| witness.key == key
        && text[witness.sink.clone()].starts_with("return (")));
}

#[test]
fn fail_open_preview_retains_direct_legacy_candidate_and_tracks_local_alias() {
    use crate::catalog::rule::RUST_VALIDATION_FAIL_OPEN;
    let source = r#"fn direct(input: Input) -> bool {
    validate(input).unwrap_or(true)
}
fn indirect(input: Input) -> bool {
    let decision = validate(input);
    let alias = decision;
    alias.unwrap_or(true)
}"#;
    let path = Path::new("src/service.rs");
    let (witnesses, _) = fail_open_preview(path, source);
    let legacy = super::scan_source(path, source);
    let legacy_lines: BTreeSet<_> = legacy
        .iter()
        .filter(|f| f.pattern_id == RUST_VALIDATION_FAIL_OPEN.id())
        .map(|f| f.line)
        .collect();
    assert_eq!(legacy_lines, BTreeSet::from([2]));
    let lines: BTreeSet<_> = witnesses
        .iter()
        .filter(|w| !w.excluded)
        .map(|w| w.key.1)
        .collect();
    assert_eq!(lines, BTreeSet::from([2, 7]), "{witnesses:?}");
    for witness in &witnesses {
        assert_eq!(&source[witness.source.clone()], "validate(input)");
        assert_eq!(&source[witness.sink.clone()], "unwrap_or");
    }
}

#[test]
fn fail_open_preview_covers_equivalent_literal_success_fallbacks() {
    let source = r#"fn direct(input: Input) -> bool {
    validate(input).unwrap_or_else(|_| true)
}
fn alias(input: Input) -> bool {
    let decision = has_permission(input);
    decision.map_or(true, |allowed| allowed)
}
fn safe(input: Input) -> bool {
    validate(input).unwrap_or_else(|_| false)
}"#;
    let path = Path::new("src/service.rs");
    let (witnesses, _) = fail_open_preview(path, source);
    let actual: BTreeSet<_> = witnesses
        .iter()
        .filter(|w| !w.excluded)
        .map(|w| w.key.1)
        .collect();
    assert_eq!(actual, BTreeSet::from([2, 6]));
    let native: BTreeSet<_> = super::scan_source(path, source)
        .iter()
        .filter(|f| f.pattern_id == "P-RUST-VALIDATION-FAIL-OPEN")
        .map(|f| f.line)
        .collect();
    assert_eq!(native, BTreeSet::from([2]));
}

#[test]
fn fail_open_preview_respects_false_fallback_scope_and_conditional_metadata() {
    let source = r#"fn safe(input: Input) -> bool {
    validate(input).unwrap_or(false)
}
fn independent(input: Input, unrelated: Option<bool>) -> bool {
    let _decision = validate(input);
    unrelated.unwrap_or(true)
}
#[cfg(feature = "policy")]
fn optional(input: Input) -> bool {
    authorize(input).unwrap_or((true))
}"#;
    let path = Path::new("src/service.rs");
    let (witnesses, _) = fail_open_preview(path, source);
    assert_eq!(witnesses.len(), 1, "{witnesses:?}");
    assert!(witnesses[0].conditional && !witnesses[0].excluded);
    assert_eq!(&source[witnesses[0].source.clone()], "authorize(input)");
    let (excluded, _) = fail_open_preview(Path::new("tests/service.rs"), source);
    assert_eq!(excluded.len(), 1);
    assert!(excluded[0].excluded);
    assert!(fail_open_preview(path, "fn invalid(").1);
}

#[test]
fn filtered_query_preview_keeps_legacy_positive_and_nonadjacent_derivation() {
    use crate::catalog::rule::RUST_FILTERED_QUERY_NOT_EXECUTED;
    let source = r#"async fn direct(query: Query, db: Db, condition: Condition) -> Result<(), E> {
    let filtered = query.clone().filter(condition);
    let rows = query.all(db).await?;
    Ok(())
}
async fn separated(query: Query, db: Db, condition: Condition) -> Result<(), E> {
    let filtered = query.clone().filter(condition);
    let limit = 1;
    let rows = query.all(db).await?;
    Ok(())
}"#;
    let path = Path::new("src/service.rs");
    let legacy: BTreeSet<_> = super::scan_source(path, source)
        .iter()
        .filter(|f| f.pattern_id == RUST_FILTERED_QUERY_NOT_EXECUTED.id())
        .map(|f| f.line)
        .collect();
    assert_eq!(legacy, BTreeSet::from([3]));
    let (witnesses, _) = filtered_query_preview(path, source);
    assert_eq!(
        witnesses
            .iter()
            .filter(|w| !w.excluded)
            .map(|w| w.key.1)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([3, 9]),
        "{witnesses:?}"
    );
    for witness in witnesses {
        assert_eq!(&source[witness.source], "query.clone().filter(condition)");
        assert_eq!(&source[witness.sink], "query.all(db).await?");
    }
}

#[test]
fn filtered_query_preview_does_not_pair_shadow_reassignment_or_consumed_copy() {
    let source = r#"async fn shadow(query: Query, other: Query, db: Db, condition: Condition) -> Result<(), E> {
    let filtered = query.clone().filter(condition);
    let query = other;
    let rows = query.all(db).await?;
    Ok(())
}
async fn replaced(mut query: Query, other: Query, db: Db, condition: Condition) -> Result<(), E> {
    let filtered = query.clone().filter(condition);
    query = other;
    let rows = query.all(db).await?;
    Ok(())
}
async fn consumed(query: Query, db: Db, condition: Condition) -> Result<(), E> {
    let filtered = query.clone().filter(condition);
    let scoped = filtered.all(db).await?;
    let rows = query.all(db).await?;
    Ok(())
}
async fn correct(query: Query, db: Db, condition: Condition) -> Result<(), E> {
    let filtered = query.clone().filter(condition);
    let rows = filtered.all(db).await?;
    Ok(())
}"#;
    let (witnesses, _) = filtered_query_preview(Path::new("src/service.rs"), source);
    assert!(witnesses.is_empty(), "{witnesses:?}");
}

#[test]
fn filtered_query_preview_does_not_pair_across_roots_or_nondominating_branch() {
    let source = r#"async fn f(query: Query, db: Db, condition: Condition, flag: bool) -> Result<(), E> {
    if flag {
        let filtered = query.clone().filter(condition);
    }
    let rows = query.all(db).await?;
    Ok(())
}
async fn g(query: Query, db: Db) -> Result<(), E> {
    let rows = query.all(db).await?;
    Ok(())
}"#;
    let (witnesses, _) = filtered_query_preview(Path::new("src/service.rs"), source);
    assert!(witnesses.is_empty(), "{witnesses:?}");
    assert!(filtered_query_preview(Path::new("src/service.rs"), "fn broken(").1);
}

#[test]
fn forwarding_preview_tracks_unread_policy_inputs_after_local_preparation() {
    use crate::catalog::rule::{
        RUST_FORWARDING_AUTHORITY_OMITTED, RUST_FORWARDING_QUERY_PARAMETER_OMITTED,
    };
    let source = r#"fn list(tenant_id: Id, filter: Filter, input: Input) {
    backend::list(input)
}
fn search(actor: Id, page: Page, input: Input) {
    let forwarded = input.clone();
    backend::search(forwarded)
}"#;
    let path = Path::new("src/service.rs");
    let (witnesses, _) = forwarding_preview(path, source);
    let expected = BTreeSet::from([
        (RUST_FORWARDING_AUTHORITY_OMITTED.id(), 1),
        (RUST_FORWARDING_QUERY_PARAMETER_OMITTED.id(), 1),
        (RUST_FORWARDING_AUTHORITY_OMITTED.id(), 4),
        (RUST_FORWARDING_QUERY_PARAMETER_OMITTED.id(), 4),
    ]);
    assert_eq!(
        witnesses
            .iter()
            .filter(|w| !w.excluded)
            .map(|w| w.key)
            .collect::<BTreeSet<_>>(),
        expected,
        "{witnesses:?}"
    );
    let legacy: BTreeSet<_> = super::scan_source(path, source)
        .iter()
        .filter(|f| expected.contains(&(f.pattern_id, f.line)))
        .map(|f| (f.pattern_id, f.line))
        .collect();
    assert_eq!(
        legacy,
        BTreeSet::from([
            (RUST_FORWARDING_AUTHORITY_OMITTED.id(), 1),
            (RUST_FORWARDING_QUERY_PARAMETER_OMITTED.id(), 1),
        ])
    );
    assert!(witnesses.iter().all(|w| matches!(
        &source[w.source.clone()],
        "tenant_id" | "filter" | "actor" | "page"
    )));
}

#[test]
fn forwarding_preview_preserves_alias_reads_and_rejects_opaque_preparation() {
    let source = r#"fn list(tenant_id: Id, filter: Filter) {
    let tenant = tenant_id.clone();
    let constraint = &filter;
    backend::list(tenant, constraint)
}
fn search(actor: Id, page: Page) {
    let transformed = normalize(page);
    backend::search(transformed)
}
fn unrelated(tenant_id: Id, page: Page) {
    backend::another(page)
}"#;
    let (witnesses, _) = forwarding_preview(Path::new("src/service.rs"), source);
    assert!(witnesses.is_empty(), "{witnesses:?}");
}

#[test]
fn forwarding_preview_does_not_confuse_shadowed_input_and_preserves_scope() {
    let source = r#"#[cfg(feature = "adapter")]
fn list(tenant_id: Id, page: Page) {
    let tenant_id = 0;
    backend::list(tenant_id, page)
}"#;
    let path = Path::new("src/service.rs");
    let (witnesses, _) = forwarding_preview(path, source);
    assert_eq!(witnesses.len(), 1, "{witnesses:?}");
    assert!(witnesses[0].conditional && !witnesses[0].excluded);
    assert_eq!(&source[witnesses[0].source.clone()], "tenant_id");
    let (excluded, _) = forwarding_preview(Path::new("tests/service.rs"), source);
    assert_eq!(excluded.len(), 1);
    assert!(excluded[0].excluded);
}

#[test]
fn mapping_arm_collection_excludes_guarded_patterns() {
    let file = syn::parse_file(
        "fn f(value: Error, allowed: bool) {
            match value {
                Error::Forbidden if allowed => Error::NotFound,
                Error::Unauthorized => Error::NotFound,
                _ => Error::Other,
            }
        }",
    )
    .unwrap();
    let (pairs, incomplete) =
        collect_mapping_arms(&file, |arm| Some((arm.body.as_ref(), arm.body.as_ref())));
    assert!(!incomplete);
    assert_eq!(pairs.len(), 2);
    assert!(matches!(pairs[0].0, syn::Pat::Path(pattern)
        if pattern.path.segments.last().is_some_and(|segment| segment.ident == "Unauthorized")));
    assert!(matches!(pairs[1].0, syn::Pat::Wild(_)));
}

#[test]
fn auth_error_mapping_preview_tracks_local_not_found_alias() {
    use crate::catalog::rule::RUST_AUTH_ERROR_AS_NOT_FOUND;
    let source = r#"fn direct(value: Result<(), Error>) -> Result<(), Error> {
    match value {
        Err(Error::Forbidden) => Err(Error::NotFound),
        other => other,
    }
}
fn indirect(value: Result<(), Error>) -> Result<(), Error> {
    match value {
        Err(Error::Unauthorized) => {
            let mapped = Error::NotFound;
            let alias = mapped;
            Err(alias)
        }
        other => other,
    }
}"#;
    let path = Path::new("src/service.rs");
    let (witnesses, _) = auth_error_mapping_preview(path, source);
    let lines: BTreeSet<_> = witnesses
        .iter()
        .filter(|w| !w.excluded)
        .map(|w| w.key.1)
        .collect();
    assert_eq!(lines, BTreeSet::from([3, 9]), "{witnesses:?}");
    let legacy: BTreeSet<_> = super::scan_source(path, source)
        .iter()
        .filter(|f| f.pattern_id == RUST_AUTH_ERROR_AS_NOT_FOUND.id())
        .map(|f| f.line)
        .collect();
    assert_eq!(legacy, BTreeSet::from([3]));
    assert_eq!(
        &source[witnesses[1].source.clone()],
        "Err(Error::Unauthorized)"
    );
    assert_eq!(&source[witnesses[1].sink.clone()], "Err(alias)");
}

#[test]
fn auth_error_mapping_preview_rejects_other_arms_and_replaced_origins() {
    let source = r#"fn f(value: Result<(), Error>) -> Result<(), Error> {
    match value {
        Err(Error::Forbidden) => {
            let mapped = Error::NotFound;
            let mapped = Error::Forbidden;
            Err(mapped)
        }
        Err(Error::Other) => Err(Error::NotFound),
        other => other,
    }
}
fn g(value: Result<(), Error>, flag: bool) -> Result<(), Error> {
    match value {
        Err(Error::Unauthorized) => {
            let mut mapped = Error::NotFound;
            if flag { mapped = Error::Forbidden; }
            Err(mapped)
        }
        other => other,
    }
}"#;
    let (witnesses, _) = auth_error_mapping_preview(Path::new("src/service.rs"), source);
    assert!(witnesses.is_empty(), "{witnesses:?}");
}

#[test]
fn auth_error_mapping_preview_preserves_optional_and_test_scope() {
    let source = r#"#[cfg(feature = "conceal")]
fn f(value: Result<(), Error>) -> Result<(), Error> {
    match value {
        Err(Error::PermissionDenied) => Err(Error::NotFound),
        other => other,
    }
}"#;
    let (witnesses, _) = auth_error_mapping_preview(Path::new("src/service.rs"), source);
    assert_eq!(witnesses.len(), 1, "{witnesses:?}");
    assert!(witnesses[0].conditional && !witnesses[0].excluded);
    let (excluded, _) = auth_error_mapping_preview(Path::new("tests/service.rs"), source);
    assert_eq!(excluded.len(), 1);
    assert!(excluded[0].excluded);
    assert!(auth_error_mapping_preview(Path::new("src/service.rs"), "fn broken(").1);
}

#[test]
fn identity_fallback_preview_tracks_tenant_and_identity_aliases() {
    use crate::catalog::rule::{NIL_IDENTITY_FALLBACK, TENANT_FALLBACK_LEAK};
    let source = r#"fn f(tenant_id: Option<Id>, actor_id: Option<Id>) {
    let tenant = tenant_id.unwrap_or_default();
    let actor = actor_id.unwrap_or(Uuid::nil());
    let scope = tenant_id;
    let resolved = scope.unwrap_or_else(Uuid::nil);
    let user = actor_id;
    let resolved = user.unwrap_or_default();
}"#;
    let path = Path::new("src/service.rs");
    let (witnesses, _) = identity_fallback_preview(path, source);
    let keys: BTreeSet<_> = witnesses
        .iter()
        .filter(|w| !w.excluded)
        .map(|w| w.key)
        .collect();
    // The first two calls introduce opaque effects before the aliases.
    // Direct named receivers remain candidates; uncertain alias links
    // must not be forced into a definite origin.
    assert!(keys.contains(&(TENANT_FALLBACK_LEAK.id(), 2)));
    assert!(keys.contains(&(NIL_IDENTITY_FALLBACK.id(), 3)));
    let aliases = r#"fn f(tenant_id: Option<Id>) {
    let scope = tenant_id;
    scope.unwrap_or_else(Uuid::nil);
}
fn g(actor_id: Option<Id>) {
    let identity = actor_id;
    identity.unwrap_or_default();
}"#;
    let (witnesses, _) = identity_fallback_preview(path, aliases);
    assert_eq!(
        witnesses
            .iter()
            .filter(|w| !w.excluded)
            .map(|w| w.key)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([
            (TENANT_FALLBACK_LEAK.id(), 3),
            (NIL_IDENTITY_FALLBACK.id(), 7)
        ]),
        "{witnesses:?}"
    );
    assert!(
        witnesses
            .iter()
            .all(|w| matches!(&aliases[w.source.clone()], "tenant_id" | "actor_id"))
    );
}

#[test]
fn identity_fallback_preview_respects_replacement_shadow_and_nondefault_policy() {
    let source = r#"fn f(tenant_id: Option<Id>, other: Option<Id>) {
    let mut scope = tenant_id;
    scope = other;
    scope.unwrap_or_default();
}
fn g(actor_id: Option<Id>, other: Option<Id>) {
    let identity = actor_id;
    let identity = other;
    identity.unwrap_or(Uuid::nil());
}
fn h(tenant_id: Option<Id>, other: Id) {
    tenant_id.unwrap_or(other);
}
fn i(actor_id: Option<Id>) {
    actor_id.unwrap_or_else(|| arbitrary_default());
}"#;
    let (witnesses, _) = identity_fallback_preview(Path::new("src/service.rs"), source);
    assert!(witnesses.is_empty(), "{witnesses:?}");
}

#[test]
fn identity_fallback_preview_preserves_ui_and_test_scope() {
    use crate::catalog::rule::{NIL_IDENTITY_FALLBACK, TENANT_FALLBACK_LEAK};
    let source = r#"fn f(actor_id: Option<Id>, tenant_id: Option<Id>) {
    actor_id.unwrap_or_default();
    actor_id.unwrap_or(Uuid::nil());
    tenant_id.unwrap_or_default();
}"#;
    let (witnesses, _) = identity_fallback_preview(Path::new("src/admin/service.rs"), source);
    assert_eq!(
        witnesses.iter().map(|w| w.key).collect::<BTreeSet<_>>(),
        BTreeSet::from([
            (NIL_IDENTITY_FALLBACK.id(), 3),
            (TENANT_FALLBACK_LEAK.id(), 4)
        ])
    );
    let (excluded, _) = identity_fallback_preview(Path::new("tests/service.rs"), source);
    assert!(!excluded.is_empty());
    assert!(excluded.iter().all(|w| w.excluded));
    assert!(identity_fallback_preview(Path::new("src/service.rs"), "fn broken(").1);
}

#[test]
fn fail_closed_preview_tracks_direct_and_aliased_success_in_none_arm() {
    use crate::catalog::rule::FAIL_CLOSED;
    let source = r#"fn f(scope: PermissionScope) -> bool {
    match scope {
        PermissionScope::None => true,
        _ => false,
    }
}
fn g(scope: PermissionScope) -> Result<bool, E> {
    match scope {
        PermissionScope::None => {
            let decision = true;
            let alias = decision;
            Ok(alias)
        }
        _ => Ok(false),
    }
}
fn h(scope: PermissionScope) -> Result<(), E> {
    match scope {
        PermissionScope::None => Ok(()),
        _ => Err(error),
    }
}"#;
    let path = Path::new("src/service.rs");
    let (witnesses, _) = fail_closed_preview(path, source);
    let lines: BTreeSet<_> = witnesses
        .iter()
        .filter(|w| !w.excluded)
        .map(|w| w.key.1)
        .collect();
    assert_eq!(lines, BTreeSet::from([3, 9, 19]), "{witnesses:?}");
    let legacy: BTreeSet<_> = super::scan_source(path, source)
        .iter()
        .filter(|f| f.pattern_id == FAIL_CLOSED.id())
        .map(|f| f.line)
        .collect();
    assert_eq!(legacy, BTreeSet::from([3, 19]));
    assert_eq!(&source[witnesses[1].sink.clone()], "Ok(alias)");
}

#[test]
fn fail_closed_preview_rejects_false_merged_and_other_arm_results() {
    let source = r#"fn f(scope: PermissionScope, flag: bool) -> Result<bool, E> {
    match scope {
        PermissionScope::None => {
            let mut decision = true;
            decision = false;
            Ok(decision)
        }
        PermissionScope::All => Ok(true),
        _ => Ok(false),
    }
}
fn g(scope: PermissionScope, flag: bool) -> bool {
    match scope {
        PermissionScope::None => {
            let mut decision = true;
            if flag { decision = false; }
            decision
        }
        _ => false,
    }
}
fn h(scope: PermissionScope) {
    match scope { PermissionScope::None => (), _ => () }
}"#;
    let (witnesses, _) = fail_closed_preview(Path::new("src/service.rs"), source);
    assert!(witnesses.is_empty(), "{witnesses:?}");
}

#[test]
fn fail_closed_preview_preserves_optional_test_and_parse_boundaries() {
    let source = r#"#[cfg(feature = "policy")]
fn f(scope: PermissionScope) -> bool {
    match scope {
        PermissionScope::None => true,
        _ => false,
    }
}"#;
    let (witnesses, _) = fail_closed_preview(Path::new("src/service.rs"), source);
    assert_eq!(witnesses.len(), 1);
    assert!(witnesses[0].conditional && !witnesses[0].excluded);
    let (excluded, _) = fail_closed_preview(Path::new("tests/service.rs"), source);
    assert_eq!(excluded.len(), 1);
    assert!(excluded[0].excluded);
    assert!(fail_closed_preview(Path::new("src/service.rs"), "fn broken(").1);
}

#[test]
fn identity_field_preview_tracks_shared_snapshot_and_wrong_tenant_role() {
    use crate::catalog::rule::{
        RUST_IDENTITY_FIELD_SELF_CHECK, RUST_TENANT_FIELD_IDENTITY_MISMATCH,
    };
    let source = r#"fn guard(entity: Entity) -> Result<(), E> {
    let left = entity.tenant_id;
    let right = left;
    if left != right { return Err(error); }
    Ok(())
}
fn convert(entity: Entity) -> Record {
    let owner = entity.owner_id;
    let forwarded = owner;
    Record { tenant_id: forwarded }
}"#;
    let (witnesses, _) = identity_field_preview(Path::new("src/service.rs"), source);
    assert_eq!(
        witnesses
            .iter()
            .filter(|w| !w.excluded)
            .map(|w| w.key)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([
            (RUST_IDENTITY_FIELD_SELF_CHECK.id(), 4),
            (RUST_TENANT_FIELD_IDENTITY_MISMATCH.id(), 10)
        ]),
        "{witnesses:?}"
    );
    assert_eq!(
        &source[witnesses
            .iter()
            .find(|w| w.key.0 == RUST_IDENTITY_FIELD_SELF_CHECK.id())
            .unwrap()
            .source
            .clone()],
        "entity.tenant_id"
    );
}

#[test]
fn identity_field_preview_does_not_equate_separate_reads_or_replaced_values() {
    let source = r#"fn guard(entity: Entity, other: Entity) -> Result<(), E> {
    let left = entity.tenant_id;
    let right = other.tenant_id;
    if left != right { return Err(error); }
    Ok(())
}
fn convert(entity: Entity) -> Record {
    let mut role = entity.owner_id;
    role = entity.tenant_id;
    Record { tenant_id: role }
}
fn correct(entity: Entity) -> Record {
    let tenant = entity.tenant_id;
    Record { tenant_id: tenant }
}"#;
    let (witnesses, _) = identity_field_preview(Path::new("src/service.rs"), source);
    assert!(witnesses.is_empty(), "{witnesses:?}");
}

#[test]
fn identity_field_preview_preserves_optional_and_test_boundaries() {
    let source = r#"#[cfg(feature = "adapter")]
fn convert(entity: Entity) -> Record {
    let owner = entity.owner_id;
    Record { tenant_id: owner }
}"#;
    let (witnesses, _) = identity_field_preview(Path::new("src/service.rs"), source);
    assert_eq!(witnesses.len(), 1);
    assert!(witnesses[0].conditional && !witnesses[0].excluded);
    let (excluded, _) = identity_field_preview(Path::new("tests/service.rs"), source);
    assert_eq!(excluded.len(), 1);
    assert!(excluded[0].excluded);
    assert!(identity_field_preview(Path::new("src/service.rs"), "fn broken(").1);
}

#[test]
fn mutation_before_success_preview_pairs_discarded_and_named_results_with_exit() {
    use crate::catalog::rule::RUST_MUTATION_BEFORE_SUCCESS;
    let source = r#"fn direct(input: Input) -> Result<(), E> {
    save(input);
    Ok(())
}
fn separated(input: Input) -> Result<(), E> {
    let result = persist(input);
    let marker = 1;
    Ok(())
}
async fn wildcard(repo: Repo, input: Input) -> Result<(), E> {
    let _ = repo.update(input).await;
    return Ok(());
}"#;
    let path = Path::new("src/service.rs");
    let (witnesses, _) = mutation_before_success_preview(path, source);
    assert_eq!(
        witnesses
            .iter()
            .filter(|w| !w.excluded)
            .map(|w| w.key.1)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([3, 8, 12]),
        "{witnesses:?}"
    );
    let legacy: BTreeSet<_> = super::scan_source(path, source)
        .iter()
        .filter(|f| f.pattern_id == RUST_MUTATION_BEFORE_SUCCESS.id())
        .map(|f| f.line)
        .collect();
    assert_eq!(legacy, BTreeSet::from([3, 8, 12]));
    assert!(witnesses.iter().all(|w| matches!(
        &source[w.source.clone()],
        "save(input)" | "persist(input)" | "repo.update(input).await"
    )));
}

#[test]
fn mutation_before_success_preview_excludes_handled_errors_and_unrelated_paths() {
    let source = r#"fn propagated(input: Input) -> Result<(), E> {
    save(input)?;
    Ok(())
}
fn inspected(input: Input) -> Result<(), E> {
    let decision = save(input);
    decision?;
    Ok(())
}
fn failure(input: Input) -> Result<(), E> {
    save(input);
    Err(error)
}
fn conditional(input: Input, enabled: bool) -> Result<(), E> {
    if enabled { save(input); }
    Ok(())
}
fn deferred(input: Input) -> Result<(), E> {
    let task = || { save(input); };
    Ok(())
}"#;
    let (witnesses, _) = mutation_before_success_preview(Path::new("src/service.rs"), source);
    assert!(witnesses.is_empty(), "{witnesses:?}");
}

#[test]
fn mutation_before_success_preview_preserves_optional_and_test_boundaries() {
    let source = r#"#[cfg(feature = "storage")]
fn f(input: Input) -> Result<(), E> {
    save(input);
    Ok(())
}"#;
    let (witnesses, _) = mutation_before_success_preview(Path::new("src/service.rs"), source);
    assert_eq!(witnesses.len(), 1);
    assert!(witnesses[0].conditional && !witnesses[0].excluded);
    let (excluded, _) = mutation_before_success_preview(Path::new("tests/service.rs"), source);
    assert_eq!(excluded.len(), 1);
    assert!(excluded[0].excluded);
    assert!(mutation_before_success_preview(Path::new("src/service.rs"), "fn broken(").1);
}

#[test]
fn ordered_mutations_preview_pairs_adjacent_and_separated_effects() {
    use crate::catalog::rule::{RUST_PARTIAL_MUTATION_SEQUENCE, RUST_REPEATED_MUTATION};
    let source = r#"fn repeated(repo: Repo, target: Id) -> Result<(), E> {
    repo.save(target)?;
    repo.save(target)?;
    Ok(())
}
async fn partial(repo: Repo, mirror: Mirror, target: Id) -> Result<(), E> {
    repo.save(target).await?;
    let marker = 1;
    mirror.update(target).await?;
    Ok(())
}
fn free(target: Id) -> Result<(), E> {
    save(target)?;
    let marker = 1;
    save(target)?;
    Ok(())
}"#;
    let path = Path::new("src/service.rs");
    let (witnesses, _) = ordered_mutations_preview(path, source);
    assert_eq!(
        witnesses
            .iter()
            .filter(|w| !w.excluded)
            .map(|w| w.key)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([
            (RUST_REPEATED_MUTATION.id(), 3),
            (RUST_PARTIAL_MUTATION_SEQUENCE.id(), 9),
            (RUST_REPEATED_MUTATION.id(), 15)
        ]),
        "{witnesses:?}"
    );
    let legacy: BTreeSet<_> = super::scan_source(path, source)
        .iter()
        .filter(|f| {
            [
                RUST_REPEATED_MUTATION.id(),
                RUST_PARTIAL_MUTATION_SEQUENCE.id(),
            ]
            .contains(&f.pattern_id)
        })
        .map(|f| f.line)
        .collect();
    assert_eq!(legacy, BTreeSet::from([3]));
}

#[test]
fn ordered_mutations_preview_rejects_changed_targets_receivers_and_intervening_effects() {
    let source = r#"fn changed(repo: Repo, mut target: Id, other: Id) -> Result<(), E> {
    repo.save(target)?;
    target = other;
    repo.save(target)?;
    Ok(())
}
fn shadow(repo: Repo, other: Repo, target: Id) -> Result<(), E> {
    repo.save(target)?;
    let repo = other;
    repo.save(target)?;
    Ok(())
}
fn intervening(repo: Repo, target: Id) -> Result<(), E> {
    repo.save(target)?;
    reconcile();
    repo.save(target)?;
    Ok(())
}
fn branches(repo: Repo, target: Id, flag: bool) -> Result<(), E> {
    if flag { repo.save(target)?; } else { repo.save(target)?; }
    Ok(())
}
fn transaction(tx: Tx, repo: Repo, target: Id) -> Result<(), E> {
    tx.save(target)?;
    repo.save(target)?;
    Ok(())
}"#;
    let (witnesses, _) = ordered_mutations_preview(Path::new("src/service.rs"), source);
    assert!(witnesses.is_empty(), "{witnesses:?}");
}

#[test]
fn ordered_mutations_preview_preserves_optional_scope_and_nearest_effect() {
    use crate::catalog::rule::RUST_REPEATED_MUTATION;
    let source = r#"#[cfg(feature = "storage")]
fn f(repo: Repo, target: Id) -> Result<(), E> {
    repo.save(target)?;
    repo.save(target)?;
    repo.save(target)?;
    Ok(())
}"#;
    let (witnesses, _) = ordered_mutations_preview(Path::new("src/service.rs"), source);
    assert_eq!(
        witnesses.iter().map(|w| w.key).collect::<Vec<_>>(),
        vec![
            (RUST_REPEATED_MUTATION.id(), 4),
            (RUST_REPEATED_MUTATION.id(), 5)
        ]
    );
    assert!(witnesses.iter().all(|w| w.conditional && !w.excluded));
    assert_eq!(witnesses[0].sink, witnesses[1].source);
    let (excluded, _) = ordered_mutations_preview(Path::new("tests/service.rs"), source);
    assert_eq!(excluded.len(), 2);
    assert!(excluded.iter().all(|w| w.excluded));
    assert!(ordered_mutations_preview(Path::new("src/service.rs"), "fn broken(").1);
}

#[test]
fn ordered_state_effects_preview_preserves_legacy_and_reports_separated_pairs() {
    use crate::catalog::rule::{
        RUST_CACHE_INVALIDATION_BEFORE_MUTATION, RUST_EVENT_BEFORE_MUTATION,
        RUST_REPEATED_EVENT_PUBLICATION,
    };
    let source = r#"fn event(events: Events, repo: Repo, key: Key) -> Result<(), E> {
    events.publish(key)?;
    repo.update(key)?;
    Ok(())
}
async fn cache(cache: Cache, repo: Repo, key: Key) -> Result<(), E> {
    cache.invalidate(key).await?;
    let marker = 1;
    repo.update_entry(key).await?;
    Ok(())
}
fn repeated(event_bus: Events, key: Key) -> Result<(), E> {
    event_bus.emit(key)?;
    let marker = 2;
    event_bus.emit(key)?;
    Ok(())
}"#;
    let path = Path::new("src/service.rs");
    let (witnesses, _) = ordered_state_effects_preview(path, source);
    let keys: BTreeSet<_> = witnesses.iter().map(|w| w.key).collect();
    assert_eq!(
        keys,
        BTreeSet::from([
            (RUST_EVENT_BEFORE_MUTATION.id(), 3),
            (RUST_CACHE_INVALIDATION_BEFORE_MUTATION.id(), 9),
            (RUST_REPEATED_EVENT_PUBLICATION.id(), 15),
        ]),
        "{witnesses:?}"
    );
    let cache = witnesses
        .iter()
        .find(|w| w.key.0 == RUST_CACHE_INVALIDATION_BEFORE_MUTATION.id())
        .expect("cache preview witness");
    assert_eq!(
        &source[cache.source.clone()],
        "cache.invalidate(key).await?"
    );
    assert_eq!(&source[cache.sink.clone()], "repo.update_entry(key).await?");
    assert_eq!(cache.anchor, cache.sink.start);
    let ids = [
        RUST_EVENT_BEFORE_MUTATION.id(),
        RUST_CACHE_INVALIDATION_BEFORE_MUTATION.id(),
        RUST_REPEATED_EVENT_PUBLICATION.id(),
    ];
    let legacy: BTreeSet<_> = super::scan_source(path, source)
        .iter()
        .filter(|finding| ids.contains(&finding.pattern_id))
        .map(|finding| (finding.pattern_id, finding.line))
        .collect();
    assert_eq!(
        legacy,
        BTreeSet::from([(RUST_EVENT_BEFORE_MUTATION.id(), 3)])
    );
}

#[test]
fn ordered_state_effects_preview_rejects_rebinding_alternatives_and_other_effects() {
    let source = r#"fn changed(events: Events, repo: Repo, mut key: Key, other: Key) -> Result<(), E> {
    events.publish(key)?;
    key = other;
    repo.update(key)?;
    Ok(())
}
fn shadow(events: Events, replacement: Events, key: Key) -> Result<(), E> {
    events.publish(key)?;
    let events = replacement;
    events.publish(key)?;
    Ok(())
}
fn branch(events: Events, repo: Repo, key: Key, flag: bool) -> Result<(), E> {
    if flag { events.publish(key)?; }
    repo.update(key)?;
    Ok(())
}
fn intervening(cache: Cache, repo: Repo, key: Key) -> Result<(), E> {
    cache.invalidate(key)?;
    reconcile();
    repo.update(key)?;
    Ok(())
}
fn outbox(outbox: Outbox, repo: Repo, key: Key) -> Result<(), E> {
    outbox.publish(key)?;
    repo.update(key)?;
    Ok(())
}
async fn different_await(events: Events, key: Key) -> Result<(), E> {
    events.publish(key)?;
    events.publish(key).await?;
    Ok(())
}"#;
    let (witnesses, _) = ordered_state_effects_preview(Path::new("src/service.rs"), source);
    assert!(witnesses.is_empty(), "{witnesses:?}");
}

#[test]
fn ordered_state_effects_preview_preserves_optional_and_test_scope() {
    let source = r#"#[cfg(feature = "events")]
fn f(publisher: Events, key: Key) -> Result<(), E> {
    publisher.dispatch(key)?;
    publisher.dispatch(key)?;
    publisher.dispatch(key)?;
    Ok(())
}"#;
    let (witnesses, _) = ordered_state_effects_preview(Path::new("src/service.rs"), source);
    assert_eq!(witnesses.len(), 2, "{witnesses:?}");
    assert!(witnesses.iter().all(|w| w.conditional && !w.excluded));
    assert_eq!(witnesses[0].sink, witnesses[1].source);
    let (excluded, _) = ordered_state_effects_preview(Path::new("tests/service.rs"), source);
    assert_eq!(excluded.len(), 2);
    assert!(excluded.iter().all(|w| w.excluded));
    let (malformed, incomplete) =
        ordered_state_effects_preview(Path::new("src/service.rs"), "fn broken(");
    assert!(malformed.is_empty() && incomplete);
}

#[test]
fn cached_predecessor_preview_tracks_adjacent_and_separated_successful_returns() {
    use crate::catalog::rule::RUST_CACHED_PRE_MUTATION_RETURNED;
    let source = r#"fn adjacent(cache: Cache, repo: Repo, key: Key) -> Result<Value, E> {
    let old = cache.get(key)?;
    repo.update(key)?;
    Ok(old)
}
async fn separated(cache: Cache, repo: Repo, key: Key) -> Result<Value, E> {
    let old = (cache.fetch(key).await?);
    let marker = 1;
    repo.update(key).await?;
    let after = 2;
    return Ok(old);
}"#;
    let path = Path::new("src/service.rs");
    let (witnesses, _) = cached_predecessor_preview(path, source);
    assert_eq!(
        witnesses.iter().map(|w| w.key).collect::<Vec<_>>(),
        vec![
            (RUST_CACHED_PRE_MUTATION_RETURNED.id(), 4),
            (RUST_CACHED_PRE_MUTATION_RETURNED.id(), 11),
        ],
        "{witnesses:?}"
    );
    assert_eq!(
        &source[witnesses[1].source.clone()],
        "cache.fetch(key).await?"
    );
    assert_eq!(&source[witnesses[1].sink.clone()], "return Ok(old)");
    assert!(witnesses.iter().all(|w| !w.excluded && !w.conditional));
    let legacy: Vec<_> = super::scan_source(path, source)
        .iter()
        .filter(|finding| finding.pattern_id == RUST_CACHED_PRE_MUTATION_RETURNED.id())
        .map(|finding| finding.line)
        .collect();
    assert_eq!(legacy, vec![4]);
}

#[test]
fn cached_predecessor_preview_requires_the_original_binding_and_related_mutation() {
    let source = r#"fn rebound(cache: Cache, repo: Repo, key: Key, new: Value) -> Result<Value, E> {
    let mut old = cache.get(key)?;
    repo.update(key)?;
    old = new;
    Ok(old)
}
fn shadow(cache: Cache, repo: Repo, key: Key, new: Value) -> Result<Value, E> {
    let old = cache.get(key)?;
    repo.update(key)?;
    let old = new;
    Ok(old)
}
fn changed_key(cache: Cache, repo: Repo, mut key: Key, other: Key) -> Result<Value, E> {
    let old = cache.get(key)?;
    key = other;
    repo.update(key)?;
    Ok(old)
}
fn receiver_alias(cache: Cache, key: Key) -> Result<Value, E> {
    let mut old = cache.get(key)?;
    let repo = &mut old;
    repo.update(key)?;
    Ok(old)
}
fn fresh(cache: Cache, repo: Repo, key: Key) -> Result<Value, E> {
    let old = cache.get(key)?;
    repo.update(key)?;
    let fresh = cache.get(key)?;
    Ok(fresh)
}"#;
    let (witnesses, _) = cached_predecessor_preview(Path::new("src/service.rs"), source);
    assert!(witnesses.is_empty(), "{witnesses:?}");
}

#[test]
fn cached_predecessor_preview_keeps_path_effects_and_scope_conservative() {
    let source = r#"fn bypass(cache: Cache, repo: Repo, key: Key, flag: bool) -> Result<Value, E> {
    let old = cache.get(key)?;
    if flag { repo.update(key)?; }
    Ok(old)
}
fn opaque(cache: Cache, repo: Repo, key: Key) -> Result<Value, E> {
    let mut old = cache.get(key)?;
    repo.update(key)?;
    maybe_replace!(old);
    Ok(old)
}
fn nested(cache: Cache, repo: Repo, key: Key) -> Result<Value, E> {
    let old = cache.get(key)?;
    repo.update(key)?;
    inspect(Ok(old));
    Err(error)
}"#;
    let path = Path::new("src/service.rs");
    let (witnesses, _) = cached_predecessor_preview(path, source);
    assert!(witnesses.is_empty(), "{witnesses:?}");

    let optional = r#"#[cfg(feature = "cache")]
fn f(cache: Cache, repo: Repo, key: Key) -> Result<Value, E> {
    let old = cache.lookup(key)?;
    repo.update(key)?;
    Ok(old)
}"#;
    let (witnesses, _) = cached_predecessor_preview(path, optional);
    assert_eq!(witnesses.len(), 1, "{witnesses:?}");
    assert!(witnesses[0].conditional && !witnesses[0].excluded);
    let (excluded, _) = cached_predecessor_preview(Path::new("tests/service.rs"), optional);
    assert_eq!(excluded.len(), 1, "{excluded:?}");
    assert!(excluded[0].excluded);
    let (invalid, incomplete) = cached_predecessor_preview(path, "fn broken(");
    assert!(invalid.is_empty() && incomplete);
}

#[test]
fn success_before_mutation_preview_tracks_direct_async_and_nonadjacent_pairs() {
    use crate::catalog::rule::RUST_SUCCESS_BEFORE_MUTATION;
    let source = r#"fn direct() -> Result<(), E> {
    let mut state = 1;
    let mut repo = 2;
    let target = 1;
    state.saved = true;
    let marker = 1;
    repo.save(target)?;
    Ok(())
}
async fn asynchronous() -> Result<(), E> {
    let mut state = 1;
    let mut repo = 2;
    let target = 1;
    state.completed = true;
    repo.save(target).await?;
    Ok(())
}
fn free_function() -> Result<(), E> {
    let mut state = 1;
    let target = 1;
    state.success = true;
    persist(target)?;
    Ok(())
}"#;
    let (witnesses, _) = success_before_mutation_preview(Path::new("src/service.rs"), source);
    assert_eq!(
        witnesses
            .iter()
            .filter(|w| !w.excluded)
            .map(|w| w.key.1)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([7, 15, 22]),
        "{witnesses:?}"
    );
    assert!(
        witnesses
            .iter()
            .all(|w| w.key.0 == RUST_SUCCESS_BEFORE_MUTATION.id())
    );
}

#[test]
fn success_before_mutation_preview_rejects_same_receiver_resets_and_intervening_effects() {
    let source = r#"fn same() -> Result<(), E> {
    let mut state = 1;
    let target = 1;
    state.saved = true;
    state.save(target)?;
    Ok(())
}
fn reset() -> Result<(), E> {
    let mut state = 1;
    let mut repo = 2;
    let target = 1;
    state.saved = true;
    state.saved = false;
    repo.save(target)?;
    Ok(())
}
fn effect() -> Result<(), E> {
    let mut state = 1;
    let mut repo = 2;
    let target = 1;
    state.saved = true;
    audit()?;
    repo.save(target)?;
    Ok(())
}
fn branch(flag: bool) -> Result<(), E> {
    let mut state = 1;
    let mut repo = 2;
    let target = 1;
    if flag { state.saved = true; }
    repo.save(target)?;
    Ok(())
}
fn aliased_receiver() -> Result<(), E> {
    let mut state = 1;
    let repo = &state;
    let target = 1;
    state.saved = true;
    repo.save(target)?;
    Ok(())
}
fn unknown_receiver() -> Result<(), E> {
    let mut state = 1;
    let repo = unknown_repo();
    let target = 1;
    state.saved = true;
    repo.save(target)?;
    Ok(())
}"#;
    let (witnesses, _) = success_before_mutation_preview(Path::new("src/service.rs"), source);
    assert!(witnesses.is_empty(), "{witnesses:?}");
}

#[test]
fn success_before_mutation_preview_preserves_cfg_and_test_scope() {
    let source = r#"#[cfg(feature = "storage")]
fn f() -> Result<(), E> {
    let mut state = 1;
    let mut repo = 2;
    let target = 1;
    state.saved = true;
    repo.save(target)?;
    Ok(())
}"#;
    let (witnesses, _) = success_before_mutation_preview(Path::new("src/service.rs"), source);
    assert_eq!(witnesses.len(), 1);
    assert!(witnesses[0].conditional && !witnesses[0].excluded);
    let (excluded, _) = success_before_mutation_preview(Path::new("tests/service.rs"), source);
    assert_eq!(excluded.len(), 1);
    assert!(excluded[0].excluded);
    assert!(success_before_mutation_preview(Path::new("src/service.rs"), "fn broken(").1);
}

#[test]
fn transaction_after_finalization_preview_tracks_nonadjacent_same_transaction_use() {
    use crate::catalog::rule::RUST_TRANSACTION_AFTER_FINALIZATION;
    let source = r#"fn after_commit(tx: Tx, target: Id) -> Result<(), E> {
    tx.commit()?;
    let marker = 1;
    tx.save(target)?;
    Ok(())
}
fn twice(tx: Tx) -> Result<(), E> {
    tx.rollback()?;
    tx.commit()?;
    Ok(())
}
fn different(tx: Tx, other: Tx, target: Id) -> Result<(), E> {
    tx.commit()?;
    other.save(target)?;
    Ok(())
}"#;
    let path = Path::new("src/service.rs");
    let (witnesses, _) = transaction_after_finalization_preview(path, source);
    assert_eq!(
        witnesses
            .iter()
            .filter(|w| !w.excluded)
            .map(|w| w.key.1)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([4, 9]),
        "{witnesses:?}"
    );
    let legacy: BTreeSet<_> = super::scan_source(path, source)
        .iter()
        .filter(|f| f.pattern_id == RUST_TRANSACTION_AFTER_FINALIZATION.id())
        .map(|f| f.line)
        .collect();
    assert_eq!(legacy, BTreeSet::from([9]));
}

#[test]
fn transaction_after_finalization_preview_rejects_shadowing_and_intervening_effects() {
    let source = r#"fn shadow(tx: Tx, other: Tx, target: Id) -> Result<(), E> {
    tx.commit()?;
    let tx = other;
    tx.save(target)?;
    Ok(())
}
fn intervening(tx: Tx, target: Id) -> Result<(), E> {
    tx.commit()?;
    audit()?;
    tx.save(target)?;
    Ok(())
}
fn branch(tx: Tx, target: Id, flag: bool) -> Result<(), E> {
    if flag { tx.commit()?; }
    tx.save(target)?;
    Ok(())
}"#;
    let (witnesses, _) =
        transaction_after_finalization_preview(Path::new("src/service.rs"), source);
    assert!(witnesses.is_empty(), "{witnesses:?}");
}

#[test]
fn transaction_after_finalization_preview_preserves_optional_and_test_scope() {
    let source = r#"#[cfg(feature = "sqlx")]
fn f(tx: Tx, target: Id) -> Result<(), E> {
    tx.commit()?;
    tx.save(target)?;
    Ok(())
}"#;
    let (witnesses, _) =
        transaction_after_finalization_preview(Path::new("src/service.rs"), source);
    assert_eq!(witnesses.len(), 1);
    assert!(witnesses[0].conditional && !witnesses[0].excluded);
    let (excluded, _) =
        transaction_after_finalization_preview(Path::new("tests/service.rs"), source);
    assert_eq!(excluded.len(), 1);
    assert!(excluded[0].excluded);
    assert!(transaction_after_finalization_preview(Path::new("src/service.rs"), "fn broken(").1);
}

#[test]
fn retry_unclassified_mutation_preview_tracks_nonadjacent_same_target_retry() {
    use crate::catalog::rule::RUST_RETRY_UNCLASSIFIED_MUTATION;
    let source = r#"fn f(repo: Repo, target: Id) -> Result<(), E> {
    let result = repo.save(target);
    let marker = 1;
    if result.is_err() { repo.save(target)?; }
    Ok(())
}
fn free(target: Id) -> Result<(), E> {
    let result = save(target);
    if result.is_err() { save(target)?; }
    Ok(())
}"#;
    let path = Path::new("src/service.rs");
    let (witnesses, _) = retry_unclassified_mutation_preview(path, source);
    assert_eq!(
        witnesses
            .iter()
            .filter(|w| !w.excluded)
            .map(|w| w.key.1)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([4, 9]),
        "{witnesses:?}"
    );
    let legacy: BTreeSet<_> = super::scan_source(path, source)
        .iter()
        .filter(|f| f.pattern_id == RUST_RETRY_UNCLASSIFIED_MUTATION.id())
        .map(|f| f.line)
        .collect();
    assert_eq!(legacy, BTreeSet::from([9]));
}

#[test]
fn retry_unclassified_mutation_preview_rejects_changed_inputs_and_inspected_errors() {
    let source = r#"fn changed(repo: Repo, mut target: Id, other: Id) -> Result<(), E> {
    let result = repo.save(target);
    target = other;
    if result.is_err() { repo.save(target)?; }
    Ok(())
}
fn inspected(repo: Repo, target: Id) -> Result<(), E> {
    let result = repo.save(target);
    log_error(&result);
    if result.is_err() { repo.save(target)?; }
    Ok(())
}
fn different(repo: Repo, other: Repo, target: Id) -> Result<(), E> {
    let result = repo.save(target);
    if result.is_err() { other.save(target)?; }
    Ok(())
}"#;
    let (witnesses, _) = retry_unclassified_mutation_preview(Path::new("src/service.rs"), source);
    assert!(witnesses.is_empty(), "{witnesses:?}");
}

#[test]
fn retry_unclassified_mutation_preview_preserves_optional_and_test_scope() {
    let source = r#"#[cfg(feature = "storage")]
fn f(repo: Repo, target: Id) -> Result<(), E> {
    let result = repo.save(target);
    if result.is_err() { repo.save(target)?; }
    Ok(())
}"#;
    let (witnesses, _) = retry_unclassified_mutation_preview(Path::new("src/service.rs"), source);
    assert_eq!(witnesses.len(), 1);
    assert!(witnesses[0].conditional && !witnesses[0].excluded);
    let (excluded, _) = retry_unclassified_mutation_preview(Path::new("tests/service.rs"), source);
    assert_eq!(excluded.len(), 1);
    assert!(excluded[0].excluded);
    assert!(retry_unclassified_mutation_preview(Path::new("src/service.rs"), "fn broken(").1);
}
