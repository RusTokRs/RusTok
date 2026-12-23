//! Narrow manual buffering evidence: a metadata preflight is not a limit on
//! bytes accumulated later. Deliberately leave other reader/loop shapes open.
use super::{conditional_statement, path_matches, strip_parens};
use syn::{BinOp, Block, Expr, ExprMethodCall, Ident, Pat, RangeLimits, Stmt};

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
