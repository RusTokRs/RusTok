//! Narrow per-item captured-collection linear searches. Mapping and for-loop
//! shapes share predicate and initializer recognition, not inferred types.
use super::{
    conditional_expression, conditional_statement, local_path_name, plain_binding, strip_parens,
};
use syn::{BinOp, Expr, ExprMethodCall, Ident, Member, Stmt, UnOp};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Mapping,
    For,
}

fn unary_closure(expr: &Expr) -> Option<(&Ident, &Expr)> {
    let Expr::Closure(closure) = strip_parens(expr) else {
        return None;
    };
    if !closure.attrs.is_empty() || closure.asyncness.is_some() || closure.inputs.len() != 1 {
        return None;
    }
    Some((plain_binding(closure.inputs.first()?)?, &closure.body))
}

fn key_root(expr: &Expr, scope: Scope) -> Option<&Ident> {
    // Mapping retains its original one-field, no-method contract. Only the
    // witnessed for-loop shape adds a second named field or one accessor.
    let mut expr = match strip_parens(expr) {
        Expr::Reference(reference)
            if reference.attrs.is_empty() && reference.mutability.is_none() =>
        {
            &*reference.expr
        }
        Expr::Unary(unary) if unary.attrs.is_empty() && matches!(unary.op, UnOp::Deref(_)) => {
            &*unary.expr
        }
        expr => expr,
    };
    if scope == Scope::For
        && let Expr::MethodCall(accessor) = strip_parens(expr)
    {
        if conditional_expression(expr)
            || !accessor.attrs.is_empty()
            || !accessor.args.is_empty()
            || accessor.turbofish.is_some()
        {
            return None;
        }
        expr = &accessor.receiver;
    }
    for _ in 0..if scope == Scope::For { 2 } else { 1 } {
        match strip_parens(expr) {
            Expr::Field(field)
                if field.attrs.is_empty() && matches!(field.member, Member::Named(_)) =>
            {
                expr = &field.base
            }
            _ => break,
        }
    }
    local_path_name(expr)
}

fn captured_root(expr: &Expr, scope: Scope) -> Option<&Ident> {
    if scope == Scope::For
        && let Expr::Field(field) = strip_parens(expr)
        && field.attrs.is_empty()
        && matches!(field.member, Member::Named(_))
    {
        return local_path_name(&field.base);
    }
    local_path_name(expr)
}

fn pair_equality(expression: &Expr, inner: &Ident, outer: &Ident, scope: Scope) -> bool {
    let Expr::Binary(equal) = strip_parens(expression) else {
        return false;
    };
    if !equal.attrs.is_empty() || !matches!(equal.op, BinOp::Eq(_)) || inner == outer {
        return false;
    }
    matches!((key_root(&equal.left, scope), key_root(&equal.right, scope)), (Some(a), Some(b))
        if (a == inner && b == outer) || (a == outer && b == inner))
}

fn key_predicate(expression: &Expr, inner: &Ident, outer: &Ident, scope: Scope) -> bool {
    let predicate = if scope == Scope::For
        && let Expr::Block(block) = strip_parens(expression)
    {
        if !block.attrs.is_empty() || block.label.is_some() {
            return false;
        }
        let [Stmt::Expr(tail, None)] = block.block.stmts.as_slice() else {
            return false;
        };
        tail
    } else {
        expression
    };
    pair_equality(predicate, inner, outer, scope)
        || (scope == Scope::For
            && matches!(strip_parens(predicate), Expr::Binary(binary)
            if binary.attrs.is_empty() && matches!(binary.op, BinOp::And(_))
                && pair_equality(&binary.left, inner, outer, scope)
                && pair_equality(&binary.right, inner, outer, scope)))
}

fn search(init: &Expr, outer: &Ident, earlier: &[Option<&Ident>], scope: Scope) -> Option<usize> {
    if conditional_expression(init) {
        return None;
    }
    let mut expr = init;
    // Search only a short post-find consumer chain; the mapping scope keeps
    // the original five-step limit and supported adapters.
    for _ in 0..if scope == Scope::For { 7 } else { 5 } {
        match strip_parens(expr) {
            Expr::Try(tried) if tried.attrs.is_empty() => expr = &tried.expr,
            Expr::MethodCall(call) if call.attrs.is_empty() && call.turbofish.is_none() => {
                if call.method == "find" && call.args.len() == 1 {
                    let Expr::MethodCall(iter) = strip_parens(&call.receiver) else {
                        return None;
                    };
                    if iter.method != "iter"
                        || !iter.attrs.is_empty()
                        || !iter.args.is_empty()
                        || iter.turbofish.is_some()
                    {
                        return None;
                    }
                    let captured = captured_root(&iter.receiver, scope)?;
                    if captured == outer || earlier.iter().flatten().any(|name| *name == captured) {
                        return None;
                    }
                    let (inner, predicate) = unary_closure(call.args.first()?)?;
                    return key_predicate(predicate, inner, outer, scope)
                        .then_some(call.method.span().start().line);
                }
                let adapter = match call.args.len() {
                    0 => call.method == "cloned" || call.method == "copied",
                    1 => {
                        ["and_then", "map", "ok_or_else"]
                            .iter()
                            .any(|name| call.method == *name)
                            || (scope == Scope::For
                                && ["ok_or", "or", "unwrap_or", "unwrap_or_else"]
                                    .iter()
                                    .any(|name| call.method == *name))
                    }
                    _ => false,
                };
                if !adapter {
                    return None;
                }
                expr = &call.receiver;
            }
            _ => return None,
        }
    }
    None
}

pub(super) fn mapping(mapping: &ExprMethodCall) -> Option<usize> {
    if !mapping.attrs.is_empty()
        || mapping.turbofish.is_some()
        || mapping.args.len() != 1
        || !matches!(strip_parens(&mapping.receiver), Expr::MethodCall(iter)
            if (iter.method == "iter" || iter.method == "into_iter")
                && iter.attrs.is_empty() && iter.args.is_empty() && iter.turbofish.is_none())
    {
        return None;
    }
    let (outer, body) = unary_closure(mapping.args.first()?)?;
    let Expr::Block(body) = strip_parens(body) else {
        return None;
    };
    if !body.attrs.is_empty() || body.label.is_some() {
        return None;
    }
    let Stmt::Local(first) = body.block.stmts.first()? else {
        return None;
    };
    let init = first.init.as_ref()?;
    if !first.attrs.is_empty() || init.diverge.is_some() {
        return None;
    }
    search(&init.expr, outer, &[], Scope::Mapping)
}

// A direct struct projection with a leading optional-key field. Scope is
// exact: the outer item supplies the Option, its unshadowed callback key
// is compared with the inner item's field in a captured collection.
pub(super) fn mapping_optional_position(mapping: &ExprMethodCall) -> Option<usize> {
    if !mapping.attrs.is_empty()
        || mapping.turbofish.is_some()
        || mapping.args.len() != 1
        || !matches!(strip_parens(&mapping.receiver), Expr::MethodCall(iter)
            if (iter.method == "iter" || iter.method == "into_iter")
                && iter.attrs.is_empty() && iter.args.is_empty() && iter.turbofish.is_none())
    {
        return None;
    }
    let (outer, body) = unary_closure(mapping.args.first()?)?;
    let Expr::Struct(projected) = strip_parens(body) else {
        return None;
    };
    let field = projected.fields.first()?;
    if !projected.attrs.is_empty() || !field.attrs.is_empty() || projected.rest.is_some() {
        return None;
    }
    let Expr::MethodCall(option) = strip_parens(&field.expr) else {
        return None;
    };
    let Expr::Field(key_field) = strip_parens(&option.receiver) else {
        return None;
    };
    if option.method != "and_then"
        || !option.attrs.is_empty()
        || option.turbofish.is_some()
        || option.args.len() != 1
        || !key_field.attrs.is_empty()
        || !matches!(key_field.member, Member::Named(_))
        || local_path_name(&key_field.base) != Some(outer)
    {
        return None;
    }
    let (key, body) = unary_closure(option.args.first()?)?;
    if key == outer {
        return None;
    }
    let body = match strip_parens(body) {
        Expr::Block(block) if block.attrs.is_empty() && block.label.is_none() => {
            let [Stmt::Expr(tail, None)] = block.block.stmts.as_slice() else {
                return None;
            };
            tail
        }
        body => body,
    };
    let Expr::MethodCall(position) = strip_parens(body) else {
        return None;
    };
    let Expr::MethodCall(iter) = strip_parens(&position.receiver) else {
        return None;
    };
    if position.method != "position"
        || !position.attrs.is_empty()
        || position.turbofish.is_some()
        || position.args.len() != 1
        || iter.method != "iter"
        || !iter.attrs.is_empty()
        || iter.turbofish.is_some()
        || !iter.args.is_empty()
    {
        return None;
    }
    let captured = captured_root(&iter.receiver, Scope::For)?;
    let (inner, predicate) = unary_closure(position.args.first()?)?;
    if captured == outer || captured == key || captured == inner || inner == outer || inner == key {
        return None;
    }
    let Expr::Binary(equal) = strip_parens(predicate) else {
        return None;
    };
    if !equal.attrs.is_empty() || !matches!(equal.op, BinOp::Eq(_)) {
        return None;
    }
    let is_inner_field = |expr: &Expr| {
        matches!(strip_parens(expr), Expr::Field(field)
        if field.attrs.is_empty() && matches!(field.member, Member::Named(_))
            && local_path_name(&field.base) == Some(inner))
    };
    ((is_inner_field(&equal.left) && local_path_name(&equal.right) == Some(key))
        || (is_inner_field(&equal.right) && local_path_name(&equal.left) == Some(key)))
    .then(|| position.method.span().start().line)
}

// A leading existential membership test in an iterator filter. Unlike an
// Option::filter, an iterator repeats the predicate for each outer element.
// Reject arbitrary boolean trees, effects before the search and row-local
// collections; the trailing conjunct need not be interpreted.
pub(super) fn filter_membership(filter: &ExprMethodCall) -> Option<usize> {
    if !filter.attrs.is_empty() || filter.turbofish.is_some() || filter.args.len() != 1 {
        return None;
    }
    let Expr::MethodCall(iter) = strip_parens(&filter.receiver) else {
        return None;
    };
    if !iter.attrs.is_empty()
        || iter.turbofish.is_some()
        || !iter.args.is_empty()
        || !(iter.method == "iter" || iter.method == "into_iter" || iter.method == "keys")
    {
        return None;
    }
    let source = captured_root(&iter.receiver, Scope::For)?;
    let (outer, body) = unary_closure(filter.args.first()?)?;
    let body = match strip_parens(body) {
        Expr::Block(block) if block.attrs.is_empty() && block.label.is_none() => {
            let [Stmt::Expr(tail, None)] = block.block.stmts.as_slice() else {
                return None;
            };
            tail
        }
        body => body,
    };
    let first = match strip_parens(body) {
        Expr::Binary(binary) if binary.attrs.is_empty() && matches!(binary.op, BinOp::And(_)) => {
            &*binary.left
        }
        body => body,
    };
    let first = match strip_parens(first) {
        Expr::Unary(unary) if unary.attrs.is_empty() && matches!(unary.op, UnOp::Not(_)) => {
            &*unary.expr
        }
        first => first,
    };
    let Expr::MethodCall(any) = strip_parens(first) else {
        return None;
    };
    if any.method != "any"
        || !any.attrs.is_empty()
        || any.turbofish.is_some()
        || any.args.len() != 1
    {
        return None;
    }
    let Expr::MethodCall(inner_iter) = strip_parens(&any.receiver) else {
        return None;
    };
    if inner_iter.method != "iter"
        || !inner_iter.attrs.is_empty()
        || inner_iter.turbofish.is_some()
        || !inner_iter.args.is_empty()
    {
        return None;
    }
    let captured = local_path_name(&inner_iter.receiver)?;
    if captured == outer || captured == source {
        return None;
    }
    let (inner, predicate) = unary_closure(any.args.first()?)?;
    let Expr::Binary(equal) = strip_parens(predicate) else {
        return None;
    };
    if !pair_equality(predicate, inner, outer, Scope::Mapping) {
        return None;
    }
    // Simple same-reference equality is the manual_contains lint's domain.
    // The witnessed distinct shapes project a field or dereference the
    // filter's additional reference level.
    let projected = |value: &Expr| {
        matches!(
            strip_parens(value),
            Expr::Field(_)
                | Expr::Unary(syn::ExprUnary {
                    op: UnOp::Deref(_),
                    ..
                })
        )
    };
    if !projected(&equal.left) && !projected(&equal.right) {
        return None;
    }
    Some(any.method.span().start().line)
}

fn direct_iterable(expr: &Expr) -> bool {
    let expr = match strip_parens(expr) {
        Expr::Reference(reference)
            if reference.attrs.is_empty() && reference.mutability.is_none() =>
        {
            &*reference.expr
        }
        other => other,
    };
    match strip_parens(expr) {
        Expr::MethodCall(iter)
            if iter.attrs.is_empty()
                && iter.args.is_empty()
                && iter.turbofish.is_none()
                && (iter.method == "iter" || iter.method == "into_iter") =>
        {
            captured_root(&iter.receiver, Scope::For).is_some()
        }
        expr => captured_root(expr, Scope::For).is_some(),
    }
}

/// At most three consecutive leading search initializers, optionally after a
/// returning rejection guard. Earlier local names are not captured collections.
pub(super) fn for_loop(item: &syn::ExprForLoop) -> [Option<usize>; 3] {
    let mut lines = [None; 3];
    let Some(outer) = plain_binding(&item.pat) else {
        return lines;
    };
    if !item.attrs.is_empty() || conditional_expression(&item.expr) || !direct_iterable(&item.expr)
    {
        return lines;
    }
    let mut stmts = item.body.stmts.as_slice();
    if let [Stmt::Expr(Expr::If(guard), _), rest @ ..] = stmts
        && !conditional_statement(&stmts[0])
        && guard.else_branch.is_none()
        && matches!(
            guard.then_branch.stmts.as_slice(),
            [Stmt::Expr(Expr::Return(_), _)]
        )
    {
        stmts = rest;
    }
    let mut earlier = [None; 3];
    for (index, stmt) in stmts.iter().take(lines.len()).enumerate() {
        let Stmt::Local(local) = stmt else {
            break;
        };
        let Some(binding) = plain_binding(&local.pat) else {
            break;
        };
        let Some(init) = &local.init else {
            break;
        };
        if !local.attrs.is_empty() || init.diverge.is_some() {
            break;
        }
        let Some(line) = search(&init.expr, outer, &earlier, Scope::For) else {
            break;
        };
        lines[index] = Some(line);
        if binding == outer {
            break;
        }
        earlier[index] = Some(binding);
    }
    lines
}
