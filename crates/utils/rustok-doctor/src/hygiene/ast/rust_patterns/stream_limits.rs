//! Narrow manual buffering evidence: a metadata or HTTP length preflight is
//! not a limit on bytes accumulated later. Other reader/loop shapes stay open.
use super::{
    blocking_helpers, conditional_attributes, conditional_statement, is_test_item, path_matches,
    plain_binding, strip_parens,
};
use std::collections::BTreeSet;
use syn::spanned::Spanned;
use syn::{BinOp, Block, Expr, ExprCall, ExprMethodCall, Ident, Pat, RangeLimits, Stmt, UnOp};

fn local(statement: &Stmt) -> Option<(&Ident, &Expr)> {
    let Stmt::Local(local) = statement else {
        return None;
    };
    let Pat::Ident(binding) = &local.pat else {
        return None;
    };
    if binding.by_ref.is_some() || binding.subpat.is_some() || !binding.attrs.is_empty() {
        return None;
    }
    let init = local.init.as_ref()?;
    if init.diverge.is_some() {
        return None;
    }
    Some((&binding.ident, strip_parens(&init.expr)))
}

fn ident(expression: &Expr) -> Option<&Ident> {
    let Expr::Path(path) = strip_parens(expression) else {
        return None;
    };
    if path.qself.is_some() {
        return None;
    }
    path.path.get_ident()
}

fn method(expression: &Expr) -> Option<&ExprMethodCall> {
    let Expr::MethodCall(call) = strip_parens(expression) else {
        return None;
    };
    Some(call)
}

fn awaited_method(expression: &Expr) -> Option<&ExprMethodCall> {
    let Expr::Try(propagating) = strip_parens(expression) else {
        return None;
    };
    let mut value = strip_parens(&propagating.expr);
    if let Some(map) = method(value)
        && map.method == "map_err"
        && map.args.len() == 1
    {
        value = strip_parens(&map.receiver);
    }
    let Expr::Await(awaited) = value else {
        return None;
    };
    method(&awaited.base)
}

fn len_of(expression: &Expr, binding: &Ident) -> bool {
    method(expression).is_some_and(|call| {
        call.method == "len" && call.args.is_empty() && ident(&call.receiver) == Some(binding)
    })
}

fn expr(statement: &Stmt) -> Option<&Expr> {
    let Stmt::Expr(expression, _) = statement else {
        return None;
    };
    Some(strip_parens(expression))
}

// A Content-Length hint does not enforce the budget for chunked or otherwise
// unknown-length response bodies. Require the preflight and full-body read at
// the beginning of one root, on the same explicitly typed response parameter.
// This excludes intervening changes of identity and independent execution roots.
pub(super) fn http_length_preflight(signature: &syn::Signature, block: &Block) -> Option<usize> {
    signature.asyncness?;
    let [guard, read, ..] = block.stmts.as_slice() else {
        return None;
    };
    if [guard, read].into_iter().any(conditional_statement) {
        return None;
    }
    let Some(Expr::If(guard)) = expr(guard) else {
        return None;
    };
    if guard.else_branch.is_some()
        || !matches!(
            guard.then_branch.stmts.as_slice(),
            [Stmt::Expr(Expr::Return(_), _)]
        )
    {
        return None;
    }
    let response = http_length_predicate(&guard.cond)?;
    if !signature.inputs.iter().any(|argument| {
        matches!(argument, syn::FnArg::Typed(argument)
            if plain_binding(&argument.pat) == Some(response)
                && matches!(&*argument.ty, syn::Type::Path(path)
                    if path.qself.is_none() && path_matches(&path.path, &["reqwest::Response"])))
    }) {
        return None;
    }
    let (_, value) = local(read)?;
    let call = awaited_method(value)?;
    ((call.method == "bytes" || call.method == "text" || call.method == "json")
        && (call.method == "json" || call.turbofish.is_none())
        && call.args.is_empty()
        && ident(&call.receiver) == Some(response))
    .then_some(call.method.span().start().line)
}

fn http_length_predicate(expression: &Expr) -> Option<&Ident> {
    let predicate = method(expression)?;
    if predicate.method != "is_some_and"
        || predicate.args.len() != 1
        || predicate.turbofish.is_some()
    {
        return None;
    }
    let length_call = method(&predicate.receiver)?;
    if length_call.method != "content_length"
        || !length_call.args.is_empty()
        || length_call.turbofish.is_some()
    {
        return None;
    }
    let Expr::Closure(closure) = strip_parens(predicate.args.first()?) else {
        return None;
    };
    if closure.inputs.len() != 1 {
        return None;
    }
    let length = plain_binding(closure.inputs.first()?)?;
    let Expr::Binary(comparison) = strip_parens(&closure.body) else {
        return None;
    };
    if !matches!(comparison.op, BinOp::Gt(_))
        || ident(&comparison.left) != Some(length)
        || !plain_length_limit(length, &comparison.right)
    {
        return None;
    }
    ident(&length_call.receiver)
}

fn plain_length_limit(length: &Ident, limit: &Expr) -> bool {
    let limit = match strip_parens(limit) {
        Expr::Cast(cast)
            if matches!(&*cast.ty, syn::Type::Path(path)
            if path.qself.is_none() && path.path.is_ident("u64")) =>
        {
            strip_parens(&cast.expr)
        }
        value => value,
    };
    match limit {
        Expr::Lit(value) => matches!(&value.lit, syn::Lit::Int(_)),
        Expr::Path(path) => path.qself.is_none() && path.path.get_ident() != Some(length),
        _ => false,
    }
}

fn chunk_slice(expression: &Expr, buffer: &Ident, count: &Ident) -> bool {
    let Expr::Reference(reference) = strip_parens(expression) else {
        return false;
    };
    let Expr::Index(index) = strip_parens(&reference.expr) else {
        return false;
    };
    let Expr::Range(range) = strip_parens(&index.index) else {
        return false;
    };
    reference.mutability.is_none()
        && ident(&index.expr) == Some(buffer)
        && matches!(range.limits, RangeLimits::HalfOpen(_))
        && range.start.is_none()
        && range.end.as_deref().and_then(ident) == Some(count)
}

fn metadata_guard(statement: &Stmt, metadata: &Ident) -> bool {
    let Some(Expr::If(guard)) = expr(statement) else {
        return false;
    };
    let Expr::Binary(test) = strip_parens(&guard.cond) else {
        return false;
    };
    guard.else_branch.is_none()
        && matches!(test.op, BinOp::Gt(_))
        && len_of(&test.left, metadata)
        && matches!(
            guard.then_branch.stmts.as_slice(),
            [Stmt::Expr(Expr::Return(_), _)]
        )
}

fn capacity_from_len(statement: &Stmt, output: &Ident, metadata: &Ident) -> bool {
    let Some((binding, Expr::Call(call))) = local(statement) else {
        return false;
    };
    let Expr::Path(path) = strip_parens(&call.func) else {
        return false;
    };
    if binding != output
        || path.qself.is_some()
        || !path_matches(
            &path.path,
            &[
                "Vec::with_capacity",
                "std::vec::Vec::with_capacity",
                "alloc::vec::Vec::with_capacity",
            ],
        )
        || call.args.len() != 1
    {
        return false;
    }
    let value = strip_parens(&call.args[0]);
    let length = match value {
        Expr::Cast(cast) => &*cast.expr,
        other => other,
    };
    len_of(length, metadata)
}

pub(super) fn metadata_only_buffering(block: &Block, index: usize) -> Option<usize> {
    let Some(Expr::Loop(repeated)) = expr(block.stmts.get(index)?) else {
        return None;
    };
    let [first, eof, rest @ .., last] = repeated.body.stmts.as_slice() else {
        return None;
    };
    if rest.len() > 1 || repeated.body.stmts.iter().any(conditional_statement) {
        return None;
    }
    let (count, read) = local(first)?;
    let read = awaited_method(read)?;
    if read.method != "read" || read.args.len() != 1 {
        return None;
    }
    let reader = ident(&read.receiver)?;
    let Expr::Reference(reference) = strip_parens(&read.args[0]) else {
        return None;
    };
    reference.mutability?;
    let buffer = ident(&reference.expr)?;
    if reader == count || [reader, count].contains(&buffer) {
        return None;
    }
    let Some(Expr::If(eof)) = expr(eof) else {
        return None;
    };
    let Expr::Binary(test) = strip_parens(&eof.cond) else {
        return None;
    };
    let Expr::Lit(zero) = strip_parens(&test.right) else {
        return None;
    };
    if !matches!(test.op, BinOp::Eq(_))
        || ident(&test.left) != Some(count)
        || !matches!(&zero.lit, syn::Lit::Int(value) if matches!(value.base10_parse::<u64>(), Ok(0)))
        || eof.else_branch.is_some()
        || !matches!(eof.then_branch.stmts.as_slice(), [Stmt::Expr(Expr::Break(value), _)] if value.label.is_none() && value.expr.is_none())
    {
        return None;
    }
    let append = method(expr(last)?)?;
    let output = ident(&append.receiver)?;
    if append.method != "extend_from_slice"
        || append.args.len() != 1
        || !chunk_slice(&append.args[0], buffer, count)
        || [reader, buffer, count].contains(&output)
    {
        return None;
    }
    // Only the witnessed optional checksum update is admitted, not additional
    // statements that could enforce a budget or change the reader.
    let checksum = if let [extra] = rest {
        let update = method(expr(extra)?)?;
        let checksum = ident(&update.receiver)?;
        if update.method != "update"
            || update.args.len() != 1
            || [reader, output, buffer, count].contains(&checksum)
            || !chunk_slice(&update.args[0], buffer, count)
        {
            return None;
        }
        Some(checksum)
    } else {
        None
    };
    // The same reader supplied a checked metadata length and the same output
    // allocated from it. Accommodate a small number of scratch locals only.
    for start in index.saturating_sub(5)..index {
        let [metadata, guard, capacity, scratch @ ..] = &block.stmts[start..index] else {
            continue;
        };
        if scratch.len() > 2 || block.stmts[start..=index].iter().any(conditional_statement) {
            continue;
        }
        let Some((metadata, value)) = local(metadata) else {
            continue;
        };
        let Some(call) = awaited_method(value) else {
            continue;
        };
        if [reader, buffer, count, output].contains(&metadata)
            || call.method != "metadata"
            || !call.args.is_empty()
            || ident(&call.receiver) != Some(reader)
            || !metadata_guard(guard, metadata)
            || !capacity_from_len(capacity, output, metadata)
        {
            continue;
        }
        let mut buffer_seen = false;
        let mut checksum_seen = checksum.is_none();
        let mut supported = true;
        for statement in scratch {
            let Some((name, value)) = local(statement) else {
                supported = false;
                break;
            };
            if name == buffer
                && !buffer_seen
                && matches!(value, Expr::Macro(macro_expr) if path_matches(&macro_expr.mac.path, &["vec", "std::vec", "alloc::vec"]))
            {
                buffer_seen = true;
            } else if Some(name) == checksum
                && !checksum_seen
                && matches!(value, Expr::Call(constructor) if constructor.args.is_empty() && matches!(strip_parens(&constructor.func), Expr::Path(path) if path.qself.is_none() && path.path.segments.last().is_some_and(|part| part.ident == "new")))
            {
                checksum_seen = true;
            } else {
                supported = false;
                break;
            }
        }
        if !supported || !buffer_seen || !checksum_seen {
            continue;
        }
        return Some(append.method.span().start().line);
    }
    None
}

// A qualified filesystem call with immediate error propagation, optionally
// mapped to the owner's error. Only Tokio calls consume an await.
fn propagated_value(expression: &Expr) -> Option<(&Expr, bool)> {
    let Expr::Try(value) = strip_parens(expression) else {
        return None;
    };
    let mut value = strip_parens(&value.expr);
    if let Some(map) = method(value)
        && map.method == "map_err"
        && map.args.len() == 1
    {
        value = strip_parens(&map.receiver);
    }
    Some(match value {
        Expr::Await(value) => (strip_parens(&value.base), true),
        value => (value, false),
    })
}

fn propagated_call(expression: &Expr) -> Option<(&ExprCall, bool)> {
    let (value, awaited) = propagated_value(expression)?;
    let Expr::Call(call) = value else { return None };
    Some((call, awaited))
}

fn qualified_call(call: &ExprCall, paths: &[&str]) -> bool {
    matches!(strip_parens(&call.func), Expr::Path(path)
        if path.qself.is_none() && path_matches(&path.path, paths))
}

// Explicit root imports of std::fs, not a name-only guess. Qualified paths
// keep their existing recognition; aliases may only stand for standard fs.
fn imported_fs_call(call: &ExprCall, aliases: &BTreeSet<String>, suffix: &[&str]) -> bool {
    let Expr::Path(path) = strip_parens(&call.func) else {
        return false;
    };
    if path.qself.is_some()
        || path.path.leading_colon.is_some()
        || path.path.segments.len() != suffix.len() + 1
        || path
            .path
            .segments
            .iter()
            .any(|part| !part.arguments.is_empty())
    {
        return false;
    }
    let mut parts = path.path.segments.iter();
    let Some(root) = parts.next() else {
        return false;
    };
    aliases.contains(&root.ident.to_string())
        && parts
            .zip(suffix)
            .all(|(part, expected)| part.ident == *expected)
}

fn filesystem_call(call: &ExprCall, paths: &[&str], aliases: Option<&BTreeSet<String>>) -> bool {
    qualified_call(call, paths)
        || aliases.is_some_and(|aliases| {
            paths.iter().any(|path| {
                let Some(suffix) = path.strip_prefix("std::fs::") else {
                    return false;
                };
                let mut suffix = suffix.split("::");
                let Some(first) = suffix.next() else {
                    return false;
                };
                match suffix.next() {
                    Some(second) if suffix.next().is_none() => {
                        imported_fs_call(call, aliases, &[first, second])
                    }
                    None => imported_fs_call(call, aliases, &[first]),
                    _ => false,
                }
            })
        })
}

fn returning_expression(expression: &Expr) -> bool {
    match strip_parens(expression) {
        Expr::Return(_) => true,
        Expr::Block(block) if block.attrs.is_empty() && block.label.is_none() => matches!(
            block.block.stmts.as_slice(),
            [Stmt::Expr(Expr::Return(_), _)]
        ),
        _ => false,
    }
}

// The witnessed explicit Result match propagates every error and binds the
// unchanged metadata on success; arbitrary alternative values stay unknown.
fn matched_metadata_call(expression: &Expr) -> Option<(&ExprCall, bool)> {
    let Expr::Match(matched) = strip_parens(expression) else {
        return None;
    };
    if !matched.attrs.is_empty() || !(2..=4).contains(&matched.arms.len()) {
        return None;
    }
    let Expr::Call(call) = strip_parens(&matched.expr) else {
        return None;
    };
    let mut success = false;
    for arm in &matched.arms {
        if !arm.attrs.is_empty() {
            return None;
        }
        let (pattern, guarded) = match &arm.pat {
            Pat::Guard(guard) => (guard.pat.as_ref(), true),
            pattern => (pattern, false),
        };
        let Pat::TupleStruct(pattern) = pattern else {
            return None;
        };
        if pattern.qself.is_some() || pattern.elems.len() != 1 {
            return None;
        }
        if path_matches(&pattern.path, &["Ok", "Result::Ok"]) {
            let binding = plain_binding(pattern.elems.first()?)?;
            if success || guarded || ident(&arm.body) != Some(binding) {
                return None;
            }
            success = true;
        } else if !path_matches(&pattern.path, &["Err", "Result::Err"])
            || !returning_expression(&arm.body)
        {
            return None;
        }
    }
    success.then_some((call, false))
}

fn path_argument(expression: &Expr) -> Option<&Ident> {
    match strip_parens(expression) {
        Expr::Reference(reference) if reference.mutability.is_none() => ident(&reference.expr),
        expression => ident(expression),
    }
}

fn mutable_argument(expression: &Expr) -> Option<&Ident> {
    let Expr::Reference(reference) = strip_parens(expression) else {
        return None;
    };
    reference.mutability?;
    ident(&reference.expr)
}

// Allow only the visible pure metadata predicates from the real owner
// guards, not arbitrary calls/conditions that could mutate the path or file.
// An OR tree carries an upper bound if one of its alternatives does.
fn preflight_condition(expression: &Expr, metadata: &Ident, budget: &mut usize) -> Option<bool> {
    *budget = budget.checked_sub(1)?;
    match strip_parens(expression) {
        Expr::Binary(test) if matches!(test.op, BinOp::Or(_)) => {
            let left = preflight_condition(&test.left, metadata, budget)?;
            let right = preflight_condition(&test.right, metadata, budget)?;
            Some(left || right)
        }
        Expr::Binary(test) if len_of(&test.left, metadata) => {
            let limit = match strip_parens(&test.right) {
                Expr::Cast(cast) if matches!(&*cast.ty, syn::Type::Path(path) if path.qself.is_none() && path.path.is_ident("u64")) => {
                    strip_parens(&cast.expr)
                }
                value => value,
            };
            if matches!(test.op, BinOp::Gt(_) | BinOp::Ge(_))
                && matches!(
                    limit,
                    Expr::Lit(syn::ExprLit {
                        lit: syn::Lit::Int(_),
                        ..
                    }) | Expr::Path(_)
                )
            {
                Some(true)
            } else if matches!(test.op, BinOp::Eq(_))
                && matches!(limit, Expr::Lit(syn::ExprLit { lit: syn::Lit::Int(value), .. }) if value.base10_parse::<u64>().ok() == Some(0))
            {
                Some(false)
            } else {
                None
            }
        }
        Expr::Unary(test) if matches!(test.op, UnOp::Not(_)) => {
            let call = method(&test.expr)?;
            let same_file_type = method(&call.receiver).is_some_and(|kind| {
                kind.method == "file_type"
                    && kind.args.is_empty()
                    && kind.turbofish.is_none()
                    && kind.attrs.is_empty()
                    && ident(&kind.receiver) == Some(metadata)
            });
            (call.method == "is_file"
                && call.args.is_empty()
                && (ident(&call.receiver) == Some(metadata)
                    || (same_file_type && call.turbofish.is_none() && call.attrs.is_empty())))
            .then_some(false)
        }
        Expr::MethodCall(call) if call.method == "is_symlink" && call.args.is_empty() => {
            let kind = method(&call.receiver)?;
            (kind.method == "file_type"
                && kind.args.is_empty()
                && ident(&kind.receiver) == Some(metadata))
            .then_some(false)
        }
        _ => None,
    }
}

fn checked_file_preflight(
    statements: &[Stmt],
    path: &Ident,
    awaited: bool,
    aliases: Option<&BTreeSet<String>>,
) -> bool {
    // At most one metadata statement and three adjacent returning guards.
    for start in statements.len().saturating_sub(4)..statements.len() {
        let [metadata, guards @ ..] = &statements[start..] else {
            continue;
        };
        if guards.is_empty() || statements[start..].iter().any(conditional_statement) {
            continue;
        }
        let Some((metadata, init)) = local(metadata) else {
            continue;
        };
        let Some((call, metadata_awaited)) =
            propagated_call(init).or_else(|| aliases.and_then(|_| matched_metadata_call(init)))
        else {
            continue;
        };
        if metadata == path
            || call.args.len() != 1
            || metadata_awaited != awaited
            || path_argument(&call.args[0]) != Some(path)
            || !filesystem_call(
                call,
                if awaited {
                    &["tokio::fs::metadata", "tokio::fs::symlink_metadata"]
                } else {
                    &["std::fs::metadata", "std::fs::symlink_metadata"]
                },
                aliases,
            )
        {
            continue;
        }
        let mut bounded = false;
        let mut budget = 16;
        let all_guards = guards.iter().all(|statement| {
            let Some(Expr::If(guard)) = expr(statement) else {
                return false;
            };
            if guard.else_branch.is_some()
                || !matches!(
                    guard.then_branch.stmts.as_slice(),
                    [Stmt::Expr(Expr::Return(_), _)]
                )
            {
                return false;
            }
            let Some(has_limit) = preflight_condition(&guard.cond, metadata, &mut budget) else {
                return false;
            };
            bounded |= has_limit;
            true
        });
        if all_guards && bounded {
            return true;
        }
    }
    false
}

// Metadata alone cannot bound the subsequently read bytes. Recognize only
// the adjacent qualified whole-file helpers and the witnessed fresh standard
// reader/empty Vec/UFCS call, not arbitrary stored readers or indirect calls.
pub(super) fn metadata_only_full_read(block: &Block, index: usize) -> Option<usize> {
    let statement = block.stmts.get(index)?;
    if conditional_statement(statement) {
        return None;
    }
    if let Some((_, init)) = local(statement) {
        let (call, awaited) = propagated_call(init)?;
        if call.args.len() != 1
            || !qualified_call(
                call,
                if awaited {
                    &["tokio::fs::read", "tokio::fs::read_to_string"]
                } else {
                    &["std::fs::read", "std::fs::read_to_string"]
                },
            )
        {
            return None;
        }
        let path = path_argument(&call.args[0])?;
        return checked_file_preflight(&block.stmts[..index], path, awaited, None)
            .then(|| call.span().start().line);
    }
    let (read, awaited) = propagated_call(expr(statement)?)?;
    if awaited || read.args.len() != 2 || !qualified_call(read, &["std::io::Read::read_to_end"]) {
        return None;
    }
    let reader = mutable_argument(&read.args[0])?;
    let buffer = mutable_argument(&read.args[1])?;
    let before = index.checked_sub(2)?;
    let [open, allocation] = &block.stmts[before..index] else {
        return None;
    };
    if [open, allocation]
        .iter()
        .any(|stmt| conditional_statement(stmt))
    {
        return None;
    }
    let (opened, init) = local(open)?;
    let (allocated, Expr::Call(new)) = local(allocation)? else {
        return None;
    };
    let (open, awaited) = propagated_call(init)?;
    if reader != opened
        || buffer != allocated
        || reader == buffer
        || awaited
        || open.args.len() != 1
        || !qualified_call(open, &["std::fs::File::open"])
        || !new.args.is_empty()
        || !qualified_call(
            new,
            &["Vec::new", "std::vec::Vec::new", "alloc::vec::Vec::new"],
        )
    {
        return None;
    }
    let path = path_argument(&open.args[0])?;
    if [reader, buffer].contains(&path) {
        return None;
    }
    checked_file_preflight(&block.stmts[..before], path, false, None)
        .then(|| read.span().start().line)
}

// Direct returned Result, not an arbitrary adapter or deferred read.
fn returned_call(statement: &Stmt, last: bool) -> Option<&ExprCall> {
    let Stmt::Expr(value, semicolon) = statement else {
        return None;
    };
    let value = match strip_parens(value) {
        Expr::Return(ret) => strip_parens(ret.expr.as_deref()?),
        other if last && semicolon.is_none() => other,
        _ => return None,
    };
    let value = match value {
        Expr::MethodCall(mapped)
            if mapped.method == "map_err"
                && mapped.args.len() == 1
                && mapped.attrs.is_empty()
                && mapped.turbofish.is_none() =>
        {
            strip_parens(&mapped.receiver)
        }
        value => value,
    };
    let Expr::Call(call) = value else {
        return None;
    };
    Some(call)
}

fn alias_whole_read(block: &Block, index: usize, aliases: &BTreeSet<String>) -> Option<usize> {
    let statement = block.stmts.get(index)?;
    if conditional_statement(statement) {
        return None;
    }
    let whole = if let Some((_, init)) = local(statement) {
        let (call, awaited) = propagated_call(init)?;
        (!awaited).then_some(call)
    } else {
        returned_call(statement, index + 1 == block.stmts.len())
    };
    if let Some(call) = whole
        && call.args.len() == 1
        && (imported_fs_call(call, aliases, &["read"])
            || imported_fs_call(call, aliases, &["read_to_string"]))
    {
        let path = path_argument(call.args.first()?)?;
        return checked_file_preflight(&block.stmts[..index], path, false, Some(aliases))
            .then(|| call.span().start().line);
    }
    // Adjacent named standard File and empty Vec. A take/buffer adapter or
    // intervening statement deliberately makes this shape unknown.
    let (value, awaited) = propagated_value(expr(statement)?)?;
    let read = method(value)?;
    if awaited
        || read.method != "read_to_end"
        || read.args.len() != 1
        || !read.attrs.is_empty()
        || read.turbofish.is_some()
    {
        return None;
    }
    let reader = ident(&read.receiver)?;
    let buffer = mutable_argument(read.args.first()?)?;
    let before = index.checked_sub(2)?;
    let [open, allocation] = &block.stmts[before..index] else {
        return None;
    };
    if [open, allocation].into_iter().any(conditional_statement) {
        return None;
    }
    let (opened, init) = local(open)?;
    let (allocated, Expr::Call(new)) = local(allocation)? else {
        return None;
    };
    let (open, awaited) = propagated_call(init)?;
    if reader != opened
        || buffer != allocated
        || reader == buffer
        || awaited
        || open.args.len() != 1
        || !imported_fs_call(open, aliases, &["File", "open"])
        || !new.args.is_empty()
        || !qualified_call(
            new,
            &["Vec::new", "std::vec::Vec::new", "alloc::vec::Vec::new"],
        )
    {
        return None;
    }
    let path = path_argument(open.args.first()?)?;
    if [reader, buffer].contains(&path) {
        return None;
    }
    checked_file_preflight(&block.stmts[..before], path, false, Some(aliases))
        .then(|| read.method.span().start().line)
}

fn imported_root(block: &Block, aliases: &BTreeSet<String>, output: &mut Vec<usize>) {
    if block.stmts.iter().any(|stmt| match stmt {
        Stmt::Item(syn::Item::Const(constant)) => {
            constant.ident == "std" || aliases.contains(&constant.ident.to_string())
        }
        Stmt::Item(_) => true,
        _ => false,
    }) {
        return;
    }
    for index in 0..block.stmts.len() {
        output.extend(alias_whole_read(block, index, aliases));
    }
}

fn alias_shadow(generics: &syn::Generics, aliases: &BTreeSet<String>) -> bool {
    generics.params.iter().any(|param| match param {
        syn::GenericParam::Type(value) => aliases.contains(&value.ident.to_string()),
        syn::GenericParam::Const(value) => aliases.contains(&value.ident.to_string()),
        syn::GenericParam::Lifetime(_) => false,
    })
}

pub(super) fn imported_file_preflights(
    file: &syn::File,
    lines: &[crate::source::SourceLine<'_>],
) -> Vec<usize> {
    if is_test_item(&file.attrs) || !lines.iter().any(|line| line.syntax.contains("metadata")) {
        return Vec::new();
    }
    let aliases = blocking_helpers::fs_aliases(file, true);
    if aliases.is_empty() || file.items.iter().any(|item| matches!(item, syn::Item::Mod(module) if module.ident == "std" || aliases.contains(&module.ident.to_string()))) { return Vec::new(); }
    let supported = |attrs: &[syn::Attribute], generics: &syn::Generics| {
        !is_test_item(attrs) && !conditional_attributes(attrs) && !alias_shadow(generics, &aliases)
    };
    let mut output = Vec::new();
    for item in &file.items {
        match item {
            syn::Item::Fn(function) if supported(&function.attrs, &function.sig.generics) => {
                imported_root(&function.block, &aliases, &mut output)
            }
            syn::Item::Impl(implementation)
                if supported(&implementation.attrs, &implementation.generics) =>
            {
                for member in &implementation.items {
                    if let syn::ImplItem::Fn(method) = member
                        && supported(&method.attrs, &method.sig.generics)
                    {
                        imported_root(&method.block, &aliases, &mut output);
                    }
                }
            }
            _ => {}
        }
    }
    output
}
