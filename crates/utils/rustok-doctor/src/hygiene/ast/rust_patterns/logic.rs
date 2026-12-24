use super::{RustPatternVisitor, local_path_name, predicate_method_name, strip_parens};
use crate::catalog::rule::*;
use crate::hygiene::flow_diagnostics;
use syn::spanned::Spanned;
use syn::{
    BinOp, Block, Expr, ExprBinary, ExprForLoop, ExprIf, ExprMatch, ExprMethodCall, ExprStruct,
    Ident, Lit, Pat, Stmt, UnOp,
};

#[derive(PartialEq, Eq)]
enum Predicate<'a> {
    Name(&'a Ident),
    Equality(&'a Ident, &'a Ident),
}

// Only direct names and ordinary equality comparisons; no calls, field reads,
// indexing, dereferencing, pattern bindings, or inferred arithmetic relations.
fn predicate(expr: &Expr) -> Option<(Predicate<'_>, bool)> {
    if super::conditional_expression(expr) {
        return None;
    }
    match strip_parens(expr) {
        Expr::Path(path) if path.attrs.is_empty() => {
            Some((Predicate::Name(local_path_name(expr)?), true))
        }
        Expr::Unary(unary) if unary.attrs.is_empty() && matches!(&unary.op, UnOp::Not(_)) => {
            let (key, positive) = predicate(&unary.expr)?;
            Some((key, !positive))
        }
        Expr::Binary(binary) if binary.attrs.is_empty() => {
            let positive = match &binary.op {
                BinOp::Eq(_) => true,
                BinOp::Ne(_) => false,
                _ => return None,
            };
            Some((
                Predicate::Equality(name(&binary.left)?, name(&binary.right)?),
                positive,
            ))
        }
        _ => None,
    }
}

fn name(expr: &Expr) -> Option<&Ident> {
    if super::conditional_expression(expr) {
        return None;
    }
    match strip_parens(expr) {
        Expr::Path(path) if path.attrs.is_empty() => local_path_name(expr),
        _ => None,
    }
}

fn tail_name(block: &Block) -> Option<&Ident> {
    let [Stmt::Expr(expr, None)] = block.stmts.as_slice() else {
        return None;
    };
    name(expr)
}

fn discarded(statement: &Stmt) -> Option<&Expr> {
    match statement {
        Stmt::Expr(expr, Some(_)) => Some(expr),
        Stmt::Local(local) if local.attrs.is_empty() && matches!(&local.pat, Pat::Wild(_)) => {
            let init = local.init.as_ref()?;
            init.diverge.is_none().then_some(init.expr.as_ref())
        }
        _ => None,
    }
}

fn call_name(expr: &Expr) -> Option<&Ident> {
    if super::conditional_expression(expr) {
        return None;
    }
    match strip_parens(expr) {
        Expr::Await(awaited) if awaited.attrs.is_empty() => call_name(&awaited.base),
        Expr::MethodCall(call) if call.attrs.is_empty() => Some(&call.method),
        Expr::Call(call) if call.attrs.is_empty() => {
            let Expr::Path(path) = strip_parens(&call.func) else {
                return None;
            };
            path.path.segments.last().map(|segment| &segment.ident)
        }
        _ => None,
    }
}

fn direct_return(block: &Block) -> Option<&Expr> {
    let [statement @ Stmt::Expr(Expr::Return(ret), _)] = block.stmts.as_slice() else {
        return None;
    };
    if super::conditional_statement(statement) || !ret.attrs.is_empty() {
        return None;
    }
    ret.expr.as_deref()
}

fn result_constructor(expr: &Expr, constructor: &str) -> bool {
    let Some(argument) = constructor_argument(expr, constructor) else {
        return false;
    };
    constructor != "Ok"
        || matches!(strip_parens(argument), Expr::Tuple(tuple) if tuple.elems.is_empty() && tuple.attrs.is_empty())
}

fn literal(expr: &Expr) -> bool {
    !super::conditional_expression(expr)
        && matches!(strip_parens(expr), Expr::Lit(value) if value.attrs.is_empty() && matches!(&value.lit, Lit::Bool(_) | Lit::Int(_) | Lit::Float(_) | Lit::Str(_) | Lit::Char(_) | Lit::Byte(_)))
}

fn simple_operand(expr: &Expr) -> bool {
    name(expr).is_some() || literal(expr)
}

fn local_binding(statement: &Stmt) -> Option<(&Ident, &Expr)> {
    let Stmt::Local(local) = statement else {
        return None;
    };
    if !local.attrs.is_empty() {
        return None;
    }
    let pattern = match &local.pat {
        Pat::Type(typed) if typed.attrs.is_empty() => typed.pat.as_ref(),
        Pat::Type(_) => return None,
        pattern => pattern,
    };
    let Pat::Ident(binding) = pattern else {
        return None;
    };
    let init = local.init.as_ref()?;
    if !binding.attrs.is_empty()
        || binding.by_ref.is_some()
        || binding.subpat.is_some()
        || init.diverge.is_some()
        || super::conditional_expression(&init.expr)
    {
        return None;
    }
    Some((&binding.ident, &init.expr))
}

fn config_field(expr: &Expr) -> bool {
    let Expr::Field(field) = strip_parens(expr) else {
        return false;
    };
    field.attrs.is_empty()
        && name(&field.base).is_some_and(|base| base == "config" || base == "settings")
}

fn literal_assignment(statement: &Stmt) -> Option<(&Ident, &Expr)> {
    let (binding, value) = assignment(statement)?;
    literal(value).then_some((binding, value))
}

fn arithmetic(expr: &Expr) -> bool {
    matches!(strip_parens(expr), Expr::Binary(binary)
        if binary.attrs.is_empty()
            && matches!(&binary.op, BinOp::Add(_) | BinOp::Sub(_) | BinOp::Mul(_) | BinOp::Div(_) | BinOp::Rem(_))
            && simple_operand(&binary.left) && simple_operand(&binary.right))
}

#[derive(PartialEq, Eq)]
struct SimpleCall<'a> {
    receiver: Option<&'a Ident>,
    method: &'a Ident,
    argument: &'a Ident,
    awaited: bool,
}

struct ParsedSimpleCall<'a> {
    shape: SimpleCall<'a>,
    #[cfg(test)]
    receiver_expr: Option<&'a Expr>,
    #[cfg(test)]
    argument_expr: &'a Expr,
}

// Track only one simple argument and a simple receiver or unqualified function.
// In particular, do not compare arbitrary expressions that can execute code.
fn parse_simple_call(expr: &Expr) -> Option<ParsedSimpleCall<'_>> {
    if super::conditional_expression(expr) {
        return None;
    }
    let mut expr = strip_parens(expr);
    let awaited = if let Expr::Await(value) = expr {
        if !value.attrs.is_empty() || super::conditional_expression(&value.base) {
            return None;
        }
        expr = strip_parens(&value.base);
        true
    } else {
        false
    };
    let (receiver, method, argument) = match expr {
        Expr::MethodCall(call)
            if call.attrs.is_empty() && call.turbofish.is_none() && call.args.len() == 1 =>
        {
            (
                Some(call.receiver.as_ref()),
                &call.method,
                call.args.first()?,
            )
        }
        Expr::Call(call) if call.attrs.is_empty() && call.args.len() == 1 => {
            (None, name(&call.func)?, call.args.first()?)
        }
        _ => return None,
    };
    Some(ParsedSimpleCall {
        shape: SimpleCall {
            receiver: match receiver {
                Some(expr) => Some(name(expr)?),
                None => None,
            },
            method,
            argument: name(argument)?,
            awaited,
        },
        #[cfg(test)]
        receiver_expr: receiver,
        #[cfg(test)]
        argument_expr: argument,
    })
}

fn simple_call(expr: &Expr) -> Option<SimpleCall<'_>> {
    Some(parse_simple_call(expr)?.shape)
}

fn mutation_name(method: &Ident) -> bool {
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

fn admission_name(method: &Ident) -> bool {
    let method = method.to_string();
    ["authorize", "is_authorized", "can_access", "has_permission"]
        .iter()
        .any(|prefix| {
            method == *prefix
                || method
                    .strip_prefix(*prefix)
                    .is_some_and(|suffix| suffix.starts_with('_'))
        })
}

fn fallible_mutation(statement: &Stmt) -> Option<SimpleCall<'_>> {
    let call = propagated_call(statement)?;
    mutation_name(call.method).then_some(call)
}

fn rejection_guard(statement: &Stmt) -> Option<&Expr> {
    let Stmt::Expr(expr, _) = statement else {
        return None;
    };
    let Expr::If(guard) = strip_parens(expr) else {
        return None;
    };
    if !guard.attrs.is_empty() || guard.else_branch.is_some() {
        return None;
    }
    let rejected = direct_return(&guard.then_branch)?;
    (result_constructor(rejected, "Err") || name(rejected).is_some_and(|ident| ident == "None"))
        .then_some(guard.cond.as_ref())
}

fn negative_validation(statement: &Stmt) -> Option<SimpleCall<'_>> {
    let Expr::Unary(negated) = strip_parens(rejection_guard(statement)?) else {
        return None;
    };
    if !negated.attrs.is_empty() || !matches!(&negated.op, UnOp::Not(_)) {
        return None;
    }
    let call = simple_call(&negated.expr)?;
    predicate_method_name(&call.method.to_string()).then_some(call)
}

fn checked_receiver(statement: &Stmt) -> Option<&Ident> {
    let Expr::MethodCall(check) = strip_parens(rejection_guard(statement)?) else {
        return None;
    };
    if !check.attrs.is_empty()
        || !check.args.is_empty()
        || check.turbofish.is_some()
        || !matches!(check.method.to_string().as_str(), "is_none" | "is_err")
    {
        return None;
    }
    name(&check.receiver)
}

fn unwrapped_receiver(statement: &Stmt) -> Option<&Ident> {
    let expr = match statement {
        Stmt::Expr(expr, _) => expr,
        Stmt::Local(local) if local.attrs.is_empty() => {
            let init = local.init.as_ref()?;
            if init.diverge.is_some() {
                return None;
            }
            &init.expr
        }
        _ => return None,
    };
    let Expr::MethodCall(call) = strip_parens(expr) else {
        return None;
    };
    if !call.attrs.is_empty()
        || call.turbofish.is_some()
        || !(call.method == "unwrap" && call.args.is_empty()
            || call.method == "expect"
                && call.args.len() == 1
                && matches!(call.args.first().map(strip_parens), Some(Expr::Lit(lit)) if lit.attrs.is_empty() && matches!(&lit.lit, Lit::Str(_))))
    {
        return None;
    }
    name(&call.receiver)
}

fn successful_exit(statement: &Stmt) -> bool {
    match statement {
        Stmt::Expr(Expr::Return(ret), _) if ret.attrs.is_empty() => ret
            .expr
            .as_deref()
            .is_some_and(|expr| result_constructor(expr, "Ok")),
        Stmt::Expr(expr, None) => result_constructor(expr, "Ok"),
        _ => false,
    }
}

fn assignment(statement: &Stmt) -> Option<(&Ident, &Expr)> {
    let Stmt::Expr(Expr::Assign(assign), Some(_)) = statement else {
        return None;
    };
    if !assign.attrs.is_empty() {
        return None;
    }
    Some((name(&assign.left)?, &assign.right))
}

fn bool_literal(expr: &Expr) -> bool {
    matches!(strip_parens(expr), Expr::Lit(value) if value.attrs.is_empty() && matches!(&value.lit, Lit::Bool(_)))
}

fn replacement(statement: &Stmt) -> Option<(&Ident, &Expr)> {
    local_binding(statement).or_else(|| assignment(statement))
}

pub(in crate::hygiene) fn validation_result_replacement<'a>(
    first: &'a Stmt,
    second: &'a Stmt,
) -> Option<(&'a Expr, &'a Expr)> {
    let (binding, expr) = local_binding(first)?;
    if !call_name(expr).is_some_and(|method| predicate_method_name(&method.to_string())) {
        return None;
    }
    let (next_binding, value) = replacement(second)?;
    (binding == next_binding && bool_literal(value)).then_some((expr, value))
}

fn changed_name(statement: &Stmt) -> Option<&Ident> {
    let (binding, value) = replacement(statement)?;
    (literal(value) || name(value).is_some_and(|other| other != binding)).then_some(binding)
}

fn validation_call(expr: &Expr) -> Option<SimpleCall<'_>> {
    let call = simple_call(expr)?;
    predicate_method_name(&call.method.to_string()).then_some(call)
}

fn negative_name_guard(statement: &Stmt) -> Option<&Ident> {
    let Expr::Unary(negated) = strip_parens(rejection_guard(statement)?) else {
        return None;
    };
    if !negated.attrs.is_empty() || !matches!(&negated.op, UnOp::Not(_)) {
        return None;
    }
    name(&negated.expr)
}

pub(in crate::hygiene) fn stale_validation_pair<'a>(
    first: &'a Stmt,
    second: &'a Stmt,
    rest: &'a [Stmt],
) -> Option<(&'a Stmt, &'a Stmt)> {
    let changed = changed_name(second)?;
    let (guard_statement, target) = if let Some(guard) = negative_validation(first) {
        if guard.argument != changed || guard.receiver == Some(changed) {
            return None;
        }
        (first, rest.first())
    } else if let Some((decision, expr)) = local_binding(first)
        && let Some(check) = validation_call(expr)
        && check.argument == changed
        && decision != changed
        && check.receiver != Some(changed)
        && check.argument != decision
        && check.receiver != Some(decision)
        && rest
            .first()
            .filter(|stmt| !super::conditional_statement(stmt))
            .and_then(negative_name_guard)
            == Some(decision)
    {
        (&rest[0], rest.get(1))
    } else {
        return None;
    };
    let target = target.filter(|stmt| !super::conditional_statement(stmt))?;
    fallible_mutation(target)
        .is_some_and(|call| call.argument == changed)
        .then_some((guard_statement, target))
}

fn transaction_name(receiver: &Ident) -> bool {
    receiver == "tx" || receiver == "txn" || receiver == "transaction"
}

fn transaction_finalizer(statement: &Stmt) -> Option<&Ident> {
    let Stmt::Expr(expr, Some(_)) = statement else {
        return None;
    };
    let Expr::Try(tried) = strip_parens(expr) else {
        return None;
    };
    if !tried.attrs.is_empty() {
        return None;
    }
    let expression = match strip_parens(&tried.expr) {
        Expr::Await(awaited) if awaited.attrs.is_empty() => strip_parens(&awaited.base),
        expression => expression,
    };
    let Expr::MethodCall(call) = expression else {
        return None;
    };
    if !call.attrs.is_empty()
        || call.turbofish.is_some()
        || !call.args.is_empty()
        || !(call.method == "commit" || call.method == "rollback")
    {
        return None;
    }
    name(&call.receiver).filter(|receiver| transaction_name(receiver))
}

fn retry_on_error(statement: &Stmt) -> Option<(&Ident, SimpleCall<'_>)> {
    let Stmt::Expr(expr, _) = statement else {
        return None;
    };
    let Expr::If(guard) = strip_parens(expr) else {
        return None;
    };
    if !guard.attrs.is_empty() || guard.else_branch.is_some() {
        return None;
    }
    let Expr::MethodCall(check) = strip_parens(&guard.cond) else {
        return None;
    };
    if !check.attrs.is_empty()
        || check.turbofish.is_some()
        || !check.args.is_empty()
        || check.method != "is_err"
    {
        return None;
    }
    let [retry] = guard.then_branch.stmts.as_slice() else {
        return None;
    };
    if super::conditional_statement(retry) {
        return None;
    }
    Some((name(&check.receiver)?, fallible_mutation(retry)?))
}

fn success_field_receiver(statement: &Stmt) -> Option<&Ident> {
    let Stmt::Expr(Expr::Assign(assign), Some(_)) = statement else {
        return None;
    };
    if !assign.attrs.is_empty()
        || !matches!(strip_parens(&assign.right),
        Expr::Lit(value) if value.attrs.is_empty() && matches!(&value.lit, Lit::Bool(value) if value.value))
    {
        return None;
    }
    let Expr::Field(field) = strip_parens(&assign.left) else {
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
    {
        return None;
    }
    name(&field.base)
}

fn constructor_argument<'a>(expr: &'a Expr, constructor: &str) -> Option<&'a Expr> {
    if super::conditional_expression(expr) {
        return None;
    }
    let Expr::Call(call) = strip_parens(expr) else {
        return None;
    };
    let Expr::Path(path) = strip_parens(&call.func) else {
        return None;
    };
    if !call.attrs.is_empty()
        || !path.attrs.is_empty()
        || path.qself.is_some()
        || !path.path.is_ident(constructor)
        || call.args.len() != 1
    {
        return None;
    }
    call.args.first()
}

fn variant_pattern<'a>(pat: &'a Pat, variant: &str) -> Option<&'a Pat> {
    let Pat::TupleStruct(pattern) = pat else {
        return None;
    };
    if !pattern.attrs.is_empty()
        || pattern.qself.is_some()
        || !pattern.path.is_ident(variant)
        || pattern.elems.len() != 1
    {
        return None;
    }
    pattern.elems.first()
}

fn plain_pattern(pat: &Pat) -> Option<&Ident> {
    let Pat::Ident(binding) = pat else {
        return None;
    };
    if !binding.attrs.is_empty()
        || binding.by_ref.is_some()
        || binding.mutability.is_some()
        || binding.subpat.is_some()
    {
        return None;
    }
    Some(&binding.ident)
}

fn direct_tail(expr: &Expr) -> Option<&Expr> {
    if super::conditional_expression(expr) {
        return None;
    }
    match strip_parens(expr) {
        Expr::Block(block) if block.attrs.is_empty() && block.label.is_none() => {
            let [statement @ Stmt::Expr(value, None)] = block.block.stmts.as_slice() else {
                return None;
            };
            if super::conditional_statement(statement) {
                return None;
            }
            Some(strip_parens(value))
        }
        expression => Some(expression),
    }
}

fn true_literal(expr: &Expr) -> bool {
    matches!(strip_parens(expr), Expr::Lit(value) if value.attrs.is_empty()
        && matches!(&value.lit, Lit::Bool(value) if value.value))
}

/// The same literal success fallback may be spelled eager, lazy, or as
/// identity map_or. Keep this selector shared with the preview producer.
pub(in crate::hygiene) fn validation_success_fallback(item: &ExprMethodCall) -> bool {
    if !item.attrs.is_empty() || item.turbofish.is_some() {
        return false;
    }
    if item.method == "unwrap_or" {
        return item.args.len() == 1 && true_literal(&item.args[0]);
    }
    let closure = if item.method == "unwrap_or_else" && item.args.len() == 1 {
        &item.args[0]
    } else if item.method == "map_or" && item.args.len() == 2 && true_literal(&item.args[0]) {
        &item.args[1]
    } else {
        return false;
    };
    let Expr::Closure(closure) = strip_parens(closure) else {
        return false;
    };
    if !closure.attrs.is_empty() || closure.asyncness.is_some() {
        return false;
    }
    let Some(body) = direct_tail(&closure.body) else {
        return false;
    };
    if item.method == "unwrap_or_else" {
        return true_literal(body)
            && (closure.inputs.is_empty()
                || (closure.inputs.len() == 1
                    && closure.inputs.first().is_some_and(|pat| {
                        matches!(pat, Pat::Wild(wild) if wild.attrs.is_empty())
                            || plain_pattern(pat).is_some()
                    })));
    }
    closure.inputs.len() == 1
        && closure
            .inputs
            .first()
            .and_then(plain_pattern)
            .is_some_and(|binding| name(body) == Some(binding))
}

// A Result<Option<_>> boundary is different from Result::ok(): here a
// failed lookup can be presented as a successfully established absence.
// Only direct Ok payloads (including explicit return) are modeled.
fn optional_result_payload(expr: &Expr) -> Option<&Expr> {
    if super::conditional_expression(expr) {
        return None;
    }
    let expression = match strip_parens(expr) {
        Expr::Block(block) if block.attrs.is_empty() && block.label.is_none() => {
            direct_return(&block.block).or_else(|| direct_tail(expr))?
        }
        _ => direct_tail(expr)?,
    };
    let expression = match strip_parens(expression) {
        Expr::Return(ret) if ret.attrs.is_empty() => ret.expr.as_deref()?,
        expression => expression,
    };
    constructor_argument(expression, "Ok")
}

fn absent_result_arm(expr: &Expr) -> bool {
    optional_result_payload(expr)
        .and_then(name)
        .is_some_and(|ident| ident == "None")
}

fn present_result_arm(expr: &Expr) -> bool {
    optional_result_payload(expr)
        .and_then(|value| constructor_argument(value, "Some"))
        .is_some()
}

// A bare Result-to-Option conversion can be a deliberate presentation or
// parsing policy. Require both a lookup-shaped source and a visible
// successful absence boundary; do not follow arbitrary aliases.
fn lookup_error_erased(expr: &Expr) -> bool {
    if super::conditional_expression(expr) {
        return false;
    }
    let Expr::MethodCall(conversion) = strip_parens(expr) else {
        return false;
    };
    if !conversion.attrs.is_empty()
        || conversion.method != "ok"
        || !conversion.args.is_empty()
        || conversion.turbofish.is_some()
    {
        return false;
    }
    call_name(&conversion.receiver).is_some_and(lookup_source_name)
}

fn lookup_source_name(method: &Ident) -> bool {
    let method = method.to_string();
    ["get", "load", "lookup", "find", "fetch", "read", "query"]
        .iter()
        .any(|prefix| {
            method == *prefix
                || method
                    .strip_prefix(*prefix)
                    .is_some_and(|suffix| suffix.starts_with('_') && !suffix.starts_with("_or_"))
        })
}

fn successful_absence_guard(local: &syn::Local) -> Option<&Expr> {
    if !local.attrs.is_empty() || plain_pattern(variant_pattern(&local.pat, "Some")?).is_none() {
        return None;
    }
    let init = local.init.as_ref()?;
    let (_, alternative) = init.diverge.as_ref()?;
    let Expr::Block(block) = strip_parens(alternative) else {
        return None;
    };
    if !block.attrs.is_empty() || block.label.is_some() {
        return None;
    }
    let returned = direct_return(&block.block)?;
    (constructor_argument(returned, "Ok")
        .and_then(name)
        .is_some_and(|ident| ident == "None"))
    .then_some(&init.expr)
}

fn literal_default(expr: &Expr) -> bool {
    if literal(expr)
        || matches!(strip_parens(expr), Expr::Tuple(tuple) if tuple.attrs.is_empty() && tuple.elems.is_empty())
    {
        return true;
    }
    matches!(strip_parens(expr), Expr::Call(call) if call.attrs.is_empty() && call.args.is_empty()
        && matches!(strip_parens(&call.func), Expr::Path(path) if path.attrs.is_empty()
            && path.qself.is_none() && super::path_matches(&path.path, &["Default::default", "std::default::Default::default", "core::default::Default::default"])))
}

fn unchecked_upper_bound(statement: &Stmt) -> Option<(&Ident, &Ident)> {
    let Expr::Binary(comparison) = strip_parens(rejection_guard(statement)?) else {
        return None;
    };
    if !comparison.attrs.is_empty() || !matches!(&comparison.op, BinOp::Gt(_)) {
        return None;
    }
    let Expr::MethodCall(length) = strip_parens(&comparison.right) else {
        return None;
    };
    if !length.attrs.is_empty()
        || length.method != "len"
        || !length.args.is_empty()
        || length.turbofish.is_some()
    {
        return None;
    }
    Some((name(&comparison.left)?, name(&length.receiver)?))
}

fn index_access(statement: &Stmt) -> Option<(&Ident, &Ident)> {
    let expr = match statement {
        Stmt::Expr(expr, _) => expr,
        Stmt::Local(local) if local.attrs.is_empty() => {
            let init = local.init.as_ref()?;
            if init.diverge.is_some() {
                return None;
            }
            &init.expr
        }
        _ => return None,
    };
    let expr = match strip_parens(expr) {
        Expr::Reference(reference) if reference.attrs.is_empty() => strip_parens(&reference.expr),
        expr => expr,
    };
    let Expr::Index(index) = expr else {
        return None;
    };
    if !index.attrs.is_empty() {
        return None;
    }
    Some((name(&index.index)?, name(&index.expr)?))
}

fn clone_receiver(expr: &Expr) -> Option<&Ident> {
    let Expr::MethodCall(call) = strip_parens(expr) else {
        return None;
    };
    if !call.attrs.is_empty()
        || call.method != "clone"
        || !call.args.is_empty()
        || call.turbofish.is_some()
    {
        return None;
    }
    name(&call.receiver)
}

fn returned_ok_name(statement: &Stmt) -> Option<&Ident> {
    let expr = match statement {
        Stmt::Expr(Expr::Return(ret), _) if ret.attrs.is_empty() => ret.expr.as_deref()?,
        Stmt::Expr(expr, None) => expr,
        _ => return None,
    };
    name(constructor_argument(expr, "Ok")?)
}

fn field_name(expr: &Expr) -> Option<(&Ident, &Ident)> {
    let Expr::Field(field) = strip_parens(expr) else {
        return None;
    };
    let syn::Member::Named(member) = &field.member else {
        return None;
    };
    if !field.attrs.is_empty() {
        return None;
    }
    Some((name(&field.base)?, member))
}

fn identity_field(field: &Ident) -> bool {
    matches!(
        field.to_string().as_str(),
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
}

fn missing_field(expr: &Expr) -> Option<(&Ident, &Ident)> {
    let Expr::MethodCall(call) = strip_parens(expr) else {
        return None;
    };
    if !call.attrs.is_empty()
        || !call.args.is_empty()
        || call.turbofish.is_some()
        || !(call.method == "is_none" || call.method == "is_empty")
    {
        return None;
    }
    field_name(&call.receiver)
}

fn integer_bound(expr: &Expr) -> Option<(&Ident, bool, u128, &str)> {
    let Expr::Binary(compare) = strip_parens(expr) else {
        return None;
    };
    if !compare.attrs.is_empty() {
        return None;
    }
    let below = match &compare.op {
        BinOp::Lt(_) => true,
        BinOp::Gt(_) => false,
        _ => return None,
    };
    let (value, suffix) = super::unsigned_literal(&compare.right)?;
    Some((name(&compare.left)?, below, value, suffix))
}

fn nonempty_rejection_receiver(statement: &Stmt) -> Option<&Ident> {
    let Expr::Unary(negated) = strip_parens(rejection_guard(statement)?) else {
        return None;
    };
    if !negated.attrs.is_empty() || !matches!(&negated.op, UnOp::Not(_)) {
        return None;
    }
    let Expr::MethodCall(call) = strip_parens(&negated.expr) else {
        return None;
    };
    if !call.attrs.is_empty()
        || call.method != "is_empty"
        || !call.args.is_empty()
        || call.turbofish.is_some()
    {
        return None;
    }
    name(&call.receiver)
}

fn zero_index_receiver(statement: &Stmt) -> Option<&Ident> {
    let expr = match statement {
        Stmt::Expr(expr, _) => expr,
        Stmt::Local(local) if local.attrs.is_empty() => {
            let init = local.init.as_ref()?;
            if init.diverge.is_some() {
                return None;
            }
            &init.expr
        }
        _ => return None,
    };
    let expr = match strip_parens(expr) {
        Expr::Reference(reference) if reference.attrs.is_empty() => strip_parens(&reference.expr),
        expr => expr,
    };
    let Expr::Index(index) = expr else {
        return None;
    };
    if !index.attrs.is_empty() || super::unsigned_literal(&index.index)?.0 != 0 {
        return None;
    }
    name(&index.expr)
}

fn explicit_identity_default(expr: &Expr) -> bool {
    let Expr::Call(call) = strip_parens(expr) else {
        return false;
    };
    let Expr::Path(path) = strip_parens(&call.func) else {
        return false;
    };
    call.attrs.is_empty()
        && call.args.is_empty()
        && path.attrs.is_empty()
        && path.qself.is_none()
        && super::path_matches(
            &path.path,
            &[
                "Default::default",
                "std::default::Default::default",
                "core::default::Default::default",
                "Uuid::nil",
                "uuid::Uuid::nil",
                "Uuid::default",
                "uuid::Uuid::default",
            ],
        )
}

fn named(expr: &Expr, candidates: &[&str]) -> bool {
    name(expr).is_some_and(|ident| candidates.contains(&ident.to_string().as_str()))
}

fn unit_suffix(ident: &Ident) -> Option<(&'static str, &'static str)> {
    let ident = ident.to_string();
    let (_, suffix) = ident.rsplit_once('_')?;
    match suffix {
        "ns" => Some(("time", "ns")),
        "us" => Some(("time", "us")),
        "ms" => Some(("time", "ms")),
        "secs" | "seconds" => Some(("time", "seconds")),
        "mins" | "minutes" => Some(("time", "minutes")),
        "hours" => Some(("time", "hours")),
        "bytes" => Some(("storage", "bytes")),
        "kib" => Some(("storage", "kib")),
        "mib" => Some(("storage", "mib")),
        "gib" => Some(("storage", "gib")),
        _ => None,
    }
}

fn percentage_name(expr: &Expr) -> bool {
    named(
        expr,
        &[
            "percent",
            "percentage",
            "discount_percent",
            "tax_percent",
            "rate_percent",
        ],
    )
}

fn money_name(expr: &Expr) -> bool {
    named(
        expr,
        &[
            "price_cents",
            "amount_cents",
            "total_cents",
            "balance_cents",
            "cost_cents",
            "price_minor",
            "amount_minor",
            "total_minor",
            "balance_minor",
            "cost_minor",
        ],
    )
}

fn number_is(expr: &Expr, expected: u128) -> bool {
    super::unsigned_literal(expr).is_some_and(|(value, _)| value == expected)
        || matches!(strip_parens(expr), Expr::Lit(lit) if lit.attrs.is_empty()
            && matches!(&lit.lit, Lit::Float(value) if value.base10_parse::<f64>().ok() == Some(expected as f64)))
}

fn zero_or_default_checked_fallback(item: &ExprMethodCall) -> bool {
    if !item.attrs.is_empty() || item.turbofish.is_some() {
        return false;
    }
    let fallback = (item.method == "unwrap_or_default" && item.args.is_empty())
        || (item.method == "unwrap_or"
            && item.args.len() == 1
            && item.args.first().is_some_and(|arg| number_is(arg, 0)));
    if !fallback {
        return false;
    }
    let Expr::MethodCall(checked) = strip_parens(&item.receiver) else {
        return false;
    };
    checked.attrs.is_empty()
        && checked.turbofish.is_none()
        && checked.args.len() == 1
        && name(&checked.receiver).is_some()
        && checked.args.first().is_some_and(simple_operand)
        && matches!(
            checked.method.to_string().as_str(),
            "checked_add" | "checked_sub" | "checked_mul" | "checked_div" | "checked_rem"
        )
}

fn rounded_money(expr: &Expr) -> bool {
    let Expr::MethodCall(call) = strip_parens(expr) else {
        return false;
    };
    call.attrs.is_empty()
        && call.turbofish.is_none()
        && call.args.is_empty()
        && matches!(
            call.method.to_string().as_str(),
            "round" | "floor" | "ceil" | "trunc"
        )
        && named(
            &call.receiver,
            &["price", "amount", "total", "cost", "balance"],
        )
}

fn page_size(expr: &Expr) -> bool {
    named(expr, &["page_size", "per_page"])
}

fn page_number(expr: &Expr) -> bool {
    named(expr, &["page", "page_number", "page_index"])
}

fn one_based_page(expr: &Expr) -> bool {
    matches!(strip_parens(expr), Expr::Binary(binary) if binary.attrs.is_empty()
        && matches!(&binary.op, BinOp::Sub(_))
        && page_number(&binary.left) && number_is(&binary.right, 1))
}

fn numeric_binding(statement: &Stmt) -> Option<(&Ident, &Expr)> {
    let (binding, value) = replacement(statement)?;
    let value = match strip_parens(value) {
        Expr::Cast(cast) if cast.attrs.is_empty() => strip_parens(&cast.expr),
        value => value,
    };
    Some((binding, value))
}

fn propagated_call(statement: &Stmt) -> Option<SimpleCall<'_>> {
    let Stmt::Expr(expr, Some(_)) = statement else {
        return None;
    };
    propagated_expression(expr)
}

fn parse_propagated_expression(expr: &Expr) -> Option<ParsedSimpleCall<'_>> {
    let Expr::Try(tried) = strip_parens(expr) else {
        return None;
    };
    if !tried.attrs.is_empty() {
        return None;
    }
    parse_simple_call(&tried.expr)
}

fn propagated_expression(expr: &Expr) -> Option<SimpleCall<'_>> {
    Some(parse_propagated_expression(expr)?.shape)
}

fn event_receiver(receiver: &Ident) -> bool {
    matches!(
        receiver.to_string().as_str(),
        "events" | "event_bus" | "event_dispatcher" | "event_sink" | "events_port" | "publisher"
    )
}

fn is_event_publication(call: &SimpleCall<'_>) -> bool {
    call.receiver.is_some_and(event_receiver)
        && matches!(
            call.method.to_string().as_str(),
            "publish" | "dispatch" | "emit"
        )
}

fn event_publication(statement: &Stmt) -> Option<SimpleCall<'_>> {
    let call = propagated_call(statement)?;
    is_event_publication(&call).then_some(call)
}

fn cache_receiver(receiver: &Ident) -> bool {
    matches!(
        receiver.to_string().as_str(),
        "cache" | "local_cache" | "redis_cache"
    )
}

fn is_cache_invalidation(call: &SimpleCall<'_>) -> bool {
    call.receiver.is_some_and(cache_receiver)
        && matches!(
            call.method.to_string().as_str(),
            "invalidate" | "evict" | "remove"
        )
}

fn cache_invalidation(statement: &Stmt) -> Option<SimpleCall<'_>> {
    let call = propagated_call(statement)?;
    is_cache_invalidation(&call).then_some(call)
}

// Expose the original operand nodes to the shared flow query; the same
// shape policy drives adjacent legacy review and the dormant preview.
#[cfg(test)]
pub(in crate::hygiene) fn select_ordered_state_effect(
    expr: &Expr,
) -> Option<(&Expr, Option<&Expr>)> {
    let call = parse_propagated_expression(expr)?;
    (is_event_publication(&call.shape)
        || is_cache_invalidation(&call.shape)
        || mutation_name(call.shape.method))
    .then_some((call.argument_expr, call.receiver_expr))
}

#[cfg(test)]
pub(in crate::hygiene) fn ordered_state_effect_rule(
    first: &Expr,
    second: &Expr,
    same_receiver: bool,
) -> Option<crate::catalog::Rule> {
    let first = propagated_expression(first)?;
    let second = propagated_expression(second)?;
    if is_event_publication(&first) {
        if same_receiver && is_event_publication(&second) && first == second {
            return Some(RUST_REPEATED_EVENT_PUBLICATION);
        }
        if !same_receiver && first.receiver != second.receiver && mutation_name(second.method) {
            return Some(RUST_EVENT_BEFORE_MUTATION);
        }
    }
    (!same_receiver
        && first.receiver != second.receiver
        && is_cache_invalidation(&first)
        && mutation_name(second.method))
    .then_some(RUST_CACHE_INVALIDATION_BEFORE_MUTATION)
}

fn is_cache_lookup(call: &SimpleCall<'_>) -> bool {
    call.receiver.is_some_and(cache_receiver)
        && matches!(call.method.to_string().as_str(), "get" | "lookup" | "fetch")
}

fn cached_lookup(expr: &Expr) -> Option<SimpleCall<'_>> {
    let call = propagated_expression(expr)?;
    is_cache_lookup(&call).then_some(call)
}

// Discovery only: ask the existing shape policy about the first
// operation. A matching shape says nothing about a reachable second call.
#[cfg(test)]
pub(in crate::hygiene) fn is_state_effect_source(expr: &Expr) -> bool {
    propagated_expression(expr).is_some_and(|call| {
        is_event_publication(&call) || is_cache_invalidation(&call) || is_cache_lookup(&call)
    })
}

#[cfg(test)]
pub(in crate::hygiene) fn select_cached_predecessor_effect(
    expr: &Expr,
) -> Option<(&Expr, Option<&Expr>)> {
    let call = parse_propagated_expression(expr)?;
    (is_cache_lookup(&call.shape) || mutation_name(call.shape.method))
        .then_some((call.argument_expr, call.receiver_expr))
}

#[cfg(test)]
pub(in crate::hygiene) fn cached_predecessor_pair(
    first: &Expr,
    second: &Expr,
    same_receiver: bool,
) -> bool {
    if same_receiver {
        return false;
    }
    cached_lookup(first)
        .zip(propagated_expression(second))
        .is_some_and(|(lookup, mutation)| {
            lookup.receiver != mutation.receiver && mutation_name(mutation.method)
        })
}

#[cfg(test)]
pub(in crate::hygiene) fn cached_predecessor_return(expr: &Expr) -> Option<&Expr> {
    let value = match expr {
        Expr::Return(ret) if ret.attrs.is_empty() => ret.expr.as_deref()?,
        Expr::Return(_) => return None,
        value => value,
    };
    let argument = constructor_argument(value, "Ok")?;
    name(argument)?;
    Some(argument)
}

fn no_argument_method(expr: &Expr) -> Option<(&Ident, &Ident)> {
    let Expr::MethodCall(call) = strip_parens(expr) else {
        return None;
    };
    if !call.attrs.is_empty() || call.turbofish.is_some() || !call.args.is_empty() {
        return None;
    }
    Some((name(&call.receiver)?, &call.method))
}

fn finalized_resource(statement: &Stmt) -> Option<&Ident> {
    let Stmt::Expr(expr, Some(_)) = statement else {
        return None;
    };
    let Expr::Try(tried) = strip_parens(expr) else {
        return None;
    };
    if !tried.attrs.is_empty() {
        return None;
    }
    let value = match strip_parens(&tried.expr) {
        Expr::Await(awaited) if awaited.attrs.is_empty() => awaited.base.as_ref(),
        value => value,
    };
    let (receiver, method) = no_argument_method(value)?;
    (method == "close"
        && matches!(
            receiver.to_string().as_str(),
            "conn" | "connection" | "stream" | "socket" | "channel" | "writer" | "reader"
        ))
    .then_some(receiver)
}

fn resource_reused(statement: &Stmt, receiver: &Ident) -> bool {
    propagated_call(statement).is_some_and(|call| {
        call.receiver == Some(receiver)
            && matches!(
                call.method.to_string().as_str(),
                "write" | "write_all" | "send" | "read" | "read_exact"
            )
    })
}

pub(in crate::hygiene) fn result_spawn(expr: &Expr) -> bool {
    let Expr::Call(call) = strip_parens(expr) else {
        return false;
    };
    if !call.attrs.is_empty() || !super::is_tokio_spawn(call) {
        return false;
    }
    let Some(argument) = call.args.first() else {
        return false;
    };
    if super::conditional_expression(argument) {
        return false;
    }
    let Expr::Async(block) = strip_parens(argument) else {
        return false;
    };
    if !block.attrs.is_empty() {
        return false;
    }
    let Some(statement @ Stmt::Expr(tail, None)) = block.block.stmts.last() else {
        return false;
    };
    !super::conditional_statement(statement)
        && (constructor_argument(tail, "Ok").is_some()
            || constructor_argument(tail, "Err").is_some())
}

fn singly_joined(statement: &Stmt) -> Option<&Ident> {
    name(singly_joined_handle(discarded(statement)?)?)
}

pub(in crate::hygiene) fn singly_joined_handle(expr: &Expr) -> Option<&Expr> {
    let Expr::Try(tried) = strip_parens(expr) else {
        return None;
    };
    if !tried.attrs.is_empty() {
        return None;
    };
    let Expr::Await(awaited) = strip_parens(&tried.expr) else {
        return None;
    };
    if !awaited.attrs.is_empty() {
        return None;
    };
    Some(&awaited.base)
}

fn counter_direction(statement: &Stmt) -> Option<(&Ident, bool)> {
    let Stmt::Expr(Expr::Binary(binary), Some(_)) = statement else {
        return None;
    };
    if !binary.attrs.is_empty() || super::unsigned_literal(&binary.right)?.0 != 1 {
        return None;
    }
    let increases = match &binary.op {
        BinOp::AddAssign(_) => true,
        BinOp::SubAssign(_) => false,
        _ => return None,
    };
    Some((name(&binary.left)?, increases))
}

fn collection_direction(statement: &Stmt) -> Option<(&Ident, bool)> {
    let Stmt::Expr(expr, Some(_)) = statement else {
        return None;
    };
    let Expr::MethodCall(call) = strip_parens(expr) else {
        return None;
    };
    if !call.attrs.is_empty() || call.turbofish.is_some() {
        return None;
    }
    let increases = if call.method == "push"
        && call.args.len() == 1
        && call.args.first().is_some_and(simple_operand)
    {
        true
    } else if call.method == "remove"
        && call.args.len() == 1
        && call.args.first().is_some_and(simple_operand)
    {
        false
    } else {
        return None;
    };
    Some((name(&call.receiver)?, increases))
}

fn collection_count(collection: &Ident, counter: &Ident) -> bool {
    matches!(
        (
            collection.to_string().as_str(),
            counter.to_string().as_str()
        ),
        ("items", "item_count" | "items_count")
            | ("entries", "entry_count" | "entries_count")
            | ("records", "record_count" | "records_count")
            | ("messages", "message_count" | "messages_count")
    )
}

fn data_field(field: &Ident) -> bool {
    matches!(
        field.to_string().as_str(),
        "name"
            | "title"
            | "description"
            | "email"
            | "phone"
            | "address"
            | "metadata"
            | "settings"
            | "tags"
    )
}

fn explicit_empty_data(expr: &Expr) -> bool {
    named(expr, &["None"])
        || matches!(strip_parens(expr), Expr::Lit(value) if value.attrs.is_empty()
            && matches!(&value.lit, Lit::Str(value) if value.value().is_empty()))
        || matches!(strip_parens(expr), Expr::Call(call) if call.attrs.is_empty() && call.args.is_empty()
            && matches!(strip_parens(&call.func), Expr::Path(path) if path.attrs.is_empty()
                && path.qself.is_none() && super::path_matches(&path.path,
                    &["Default::default", "std::default::Default::default", "core::default::Default::default",
                      "String::new", "Vec::new"])))
}

fn patch_default_source(expr: &Expr) -> Option<(&Ident, &Ident)> {
    let Expr::MethodCall(call) = strip_parens(expr) else {
        return None;
    };
    if !call.attrs.is_empty()
        || call.turbofish.is_some()
        || !((call.method == "unwrap_or_default" && call.args.is_empty())
            || (call.method == "unwrap_or"
                && call.args.len() == 1
                && call.args.first().is_some_and(explicit_empty_data)))
    {
        return None;
    }
    let (source, field) = field_name(&call.receiver)?;
    matches!(
        source.to_string().as_str(),
        "patch" | "update" | "input" | "request"
    )
    .then_some((source, field))
}

fn rows_affected_receiver(expr: &Expr) -> Option<&Ident> {
    if let Some((receiver, field)) = field_name(expr) {
        return (field == "rows_affected").then_some(receiver);
    }
    let (receiver, method) = no_argument_method(expr)?;
    (method == "rows_affected").then_some(receiver)
}

fn zero_rows_guard(statement: &Stmt) -> Option<&Ident> {
    let Stmt::Expr(expr, _) = statement else {
        return None;
    };
    let Expr::If(guard) = strip_parens(expr) else {
        return None;
    };
    if !guard.attrs.is_empty()
        || guard.else_branch.is_some()
        || !direct_return(&guard.then_branch).is_some_and(|value| result_constructor(value, "Ok"))
    {
        return None;
    }
    let Expr::Binary(compare) = strip_parens(&guard.cond) else {
        return None;
    };
    if !compare.attrs.is_empty() || !matches!(&compare.op, BinOp::Eq(_)) {
        return None;
    }
    if super::unsigned_literal(&compare.right).is_some_and(|(value, _)| value == 0) {
        rows_affected_receiver(&compare.left)
    } else if super::unsigned_literal(&compare.left).is_some_and(|(value, _)| value == 0) {
        rows_affected_receiver(&compare.right)
    } else {
        None
    }
}

fn mutation_binding(statement: &Stmt) -> Option<&Ident> {
    let (binding, value) = local_binding(statement)?;
    let call = propagated_expression(value)?;
    (mutation_name(call.method) && call.receiver != Some(binding) && call.argument != binding)
        .then_some(binding)
}

fn discarded_filter(statement: &Stmt) -> Option<&Ident> {
    let (filtered, value) = local_binding(statement)?;
    let Expr::MethodCall(filter) = strip_parens(value) else {
        return None;
    };
    if !filter.attrs.is_empty()
        || filter.turbofish.is_some()
        || filter.method != "filter"
        || filter.args.len() != 1
    {
        return None;
    }
    let receiver = clone_receiver(&filter.receiver)?;
    (receiver != filtered
        && matches!(
            receiver.to_string().as_str(),
            "query" | "select" | "base_query"
        ))
    .then_some(receiver)
}

fn executed_query(statement: &Stmt) -> Option<&Ident> {
    let expr = local_binding(statement)
        .map(|(_, value)| value)
        .or_else(|| discarded(statement))?;
    let call = propagated_expression(expr)?;
    matches!(
        call.method.to_string().as_str(),
        "all" | "one" | "fetch_all" | "fetch_one" | "fetch_optional"
    )
    .then_some(call.receiver?)
}

fn json_string_source(expr: &Expr) -> Option<&Expr> {
    let Expr::Try(tried) = strip_parens(expr) else {
        return None;
    };
    let Expr::Call(call) = strip_parens(&tried.expr) else {
        return None;
    };
    let Expr::Path(path) = strip_parens(&call.func) else {
        return None;
    };
    if !tried.attrs.is_empty()
        || !call.attrs.is_empty()
        || !path.attrs.is_empty()
        || path.qself.is_some()
        || call.args.len() != 1
        || !super::path_matches(
            &path.path,
            &["serde_json::to_string", "serde_json::to_string_pretty"],
        )
    {
        return None;
    }
    let argument = call.args.first()?;
    match strip_parens(argument) {
        Expr::Reference(reference)
            if reference.attrs.is_empty() && reference.mutability.is_none() =>
        {
            Some(&reference.expr)
        }
        expression => Some(expression),
    }
}

fn expected_version(expr: &Expr) -> bool {
    named(expr, &["expected_version", "expected_revision"])
}

fn current_version(expr: &Expr) -> bool {
    named(expr, &["current_version", "current_revision"])
        || field_name(expr).is_some_and(|(_, field)| field == "version" || field == "revision")
}

fn matching_version_kind(left: &Expr, right: &Expr) -> bool {
    let kind = |expr: &Expr| {
        name(expr)
            .or_else(|| field_name(expr).map(|(_, field)| field))
            .map(|ident| ident.to_string().ends_with("revision"))
    };
    kind(left)
        .zip(kind(right))
        .is_some_and(|(left, right)| left == right)
}

fn conflict_error(expr: &Expr) -> bool {
    let path = match strip_parens(expr) {
        Expr::Path(path) => path,
        Expr::Call(call) if call.attrs.is_empty() => {
            let Expr::Path(path) = strip_parens(&call.func) else {
                return false;
            };
            path
        }
        _ => return false,
    };
    path.attrs.is_empty()
        && path.qself.is_none()
        && path.path.segments.last().is_some_and(|segment| {
            matches!(
                segment.ident.to_string().as_str(),
                "Conflict"
                    | "VersionConflict"
                    | "RevisionConflict"
                    | "StaleVersion"
                    | "StaleRevision"
            )
        })
}

fn forwarding_inputs(signature: &syn::Signature) -> Option<Vec<&Ident>> {
    if signature.abi.is_some()
        || signature.variadic.is_some()
        || !signature.generics.params.is_empty()
        || signature.generics.where_clause.is_some()
    {
        return None;
    }
    let inputs: Vec<_> = signature
        .inputs
        .iter()
        .filter_map(|input| match input {
            syn::FnArg::Typed(argument) => Some(argument),
            syn::FnArg::Receiver(_) => None,
        })
        .collect();
    inputs
        .into_iter()
        .map(|argument| {
            if !argument.attrs.is_empty() {
                return None;
            }
            let binding = plain_pattern(&argument.pat)?;
            (!binding.to_string().starts_with('_')).then_some(binding)
        })
        .collect()
}

// Restrict comparison to a single direct delegation to a same-named member
// or qualified function. Do not interpret arbitrary expressions as arguments.
fn forwarding_arguments<'a>(
    signature: &syn::Signature,
    block: &'a Block,
) -> Option<(
    &'a syn::punctuated::Punctuated<Expr, syn::Token![,]>,
    Option<&'a Ident>,
)> {
    let [statement @ Stmt::Expr(expr, ending)] = block.stmts.as_slice() else {
        return None;
    };
    if super::conditional_statement(statement) {
        return None;
    }
    let expr = match strip_parens(expr) {
        Expr::Return(ret) if ret.attrs.is_empty() => ret.expr.as_deref()?,
        expr if ending.is_none() => expr,
        _ => return None,
    };
    let expr = match strip_parens(expr) {
        Expr::Await(awaited) if awaited.attrs.is_empty() => strip_parens(&awaited.base),
        expr => expr,
    };
    match expr {
        Expr::MethodCall(call)
            if call.attrs.is_empty()
                && call.turbofish.is_none()
                && call.method == signature.ident
                && (name(&call.receiver).is_some_and(|receiver| {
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
                }) || field_name(&call.receiver).is_some_and(|(base, _)| base == "self")) =>
        {
            Some((&call.args, name(&call.receiver)))
        }
        Expr::Call(call) if call.attrs.is_empty() => {
            let Expr::Path(path) = strip_parens(&call.func) else {
                return None;
            };
            if !path.attrs.is_empty()
                || path.qself.is_some()
                || path.path.segments.len() < 2
                || !path
                    .path
                    .segments
                    .last()
                    .is_some_and(|segment| segment.ident == signature.ident)
                || path
                    .path
                    .segments
                    .iter()
                    .any(|segment| !matches!(&segment.arguments, syn::PathArguments::None))
            {
                return None;
            }
            Some((&call.args, None))
        }
        _ => None,
    }
}

fn authority_parameter(binding: &Ident) -> bool {
    matches!(
        binding.to_string().as_str(),
        "tenant_id"
            | "actor_id"
            | "actor"
            | "principal"
            | "auth"
            | "auth_context"
            | "authorization"
    )
}

fn query_parameter(binding: &Ident) -> bool {
    matches!(
        binding.to_string().as_str(),
        "filter"
            | "filters"
            | "sort"
            | "sort_by"
            | "order_by"
            | "pagination"
            | "page"
            | "page_size"
            | "cursor"
            | "limit"
            | "offset"
    )
}

fn config_parameter(binding: &Ident) -> bool {
    matches!(
        binding.to_string().as_str(),
        "config"
            | "settings"
            | "timeout"
            | "timeout_ms"
            | "max_retries"
            | "retry_limit"
            | "enabled"
            | "strict"
            | "verify"
    )
}

fn variant_path_name(path: &syn::Path) -> Option<&Ident> {
    if path.segments.len() < 2
        || path
            .segments
            .iter()
            .any(|segment| !matches!(&segment.arguments, syn::PathArguments::None))
    {
        return None;
    }
    path.segments.last().map(|segment| &segment.ident)
}

fn mapped_variant(pat: &Pat) -> Option<&Ident> {
    match pat {
        Pat::Path(path) if path.attrs.is_empty() && path.qself.is_none() => {
            variant_path_name(&path.path)
        }
        Pat::TupleStruct(pattern)
            if pattern.attrs.is_empty()
                && pattern.qself.is_none()
                && pattern
                    .elems
                    .iter()
                    .all(|elem| matches!(elem, Pat::Wild(wild) if wild.attrs.is_empty())) =>
        {
            variant_path_name(&pattern.path)
        }
        _ => None,
    }
}

fn error_variant(expr: &Expr) -> Option<&Ident> {
    let expr = direct_tail(expr)?;
    let expr = match expr {
        Expr::Return(ret) if ret.attrs.is_empty() => ret.expr.as_deref()?,
        expr => expr,
    };
    let value = constructor_argument(expr, "Err")?;
    match strip_parens(value) {
        Expr::Path(path) if path.attrs.is_empty() && path.qself.is_none() => {
            variant_path_name(&path.path)
        }
        Expr::Call(call) if call.attrs.is_empty() => {
            let Expr::Path(path) = strip_parens(&call.func) else {
                return None;
            };
            (path.attrs.is_empty() && path.qself.is_none()).then_some(())?;
            variant_path_name(&path.path)
        }
        _ => None,
    }
}

// Unconditional translation of an operational Result failure into absence
// differs from concealing a specifically classified access-denial variant.
fn not_found_value(expr: &Expr) -> bool {
    if super::conditional_expression(expr) {
        return false;
    }
    let path = match strip_parens(expr) {
        Expr::Path(path) if path.attrs.is_empty() && path.qself.is_none() => &path.path,
        Expr::Call(call) if call.attrs.is_empty() => {
            let Expr::Path(path) = strip_parens(&call.func) else {
                return false;
            };
            if !path.attrs.is_empty() || path.qself.is_some() {
                return false;
            }
            &path.path
        }
        Expr::Struct(value) if value.attrs.is_empty() && value.qself.is_none() => &value.path,
        _ => return false,
    };
    variant_path_name(path).is_some_and(|name| {
        let name = name.to_string();
        name.ends_with("NotFound") || name == "not_found" || name.ends_with("_not_found")
    })
}

fn access_lookup_name(method: &Ident) -> bool {
    if admission_name(method) {
        return true;
    }
    let name = method.to_string();
    ["ensure_", "check_", "require_", "verify_"]
        .iter()
        .any(|prefix| {
            name.strip_prefix(prefix).is_some_and(|suffix| {
                suffix.split('_').any(|part| {
                    matches!(
                        part,
                        "visible" | "visibility" | "access" | "authorized" | "permission"
                    )
                })
            })
        })
}

fn direct_operational_source(expr: &Expr) -> bool {
    if super::conditional_expression(expr) {
        return false;
    }
    let expr = match strip_parens(expr) {
        Expr::Await(wait) if wait.attrs.is_empty() => strip_parens(&wait.base),
        expr => expr,
    };
    if super::conditional_expression(expr) {
        return false;
    }
    if let Expr::Call(call) = expr
        && call.attrs.is_empty()
        && let Expr::Path(path) = strip_parens(&call.func)
        && path.attrs.is_empty()
        && path.qself.is_none()
        && super::path_matches(
            &path.path,
            &[
                "std::env::var",
                "std::fs::canonicalize",
                "tokio::fs::canonicalize",
            ],
        )
    {
        return true;
    }
    if let Expr::MethodCall(call) = expr
        && call.attrs.is_empty()
        && call.method == "canonicalize"
        && call.args.is_empty()
        && call.turbofish.is_none()
    {
        return true;
    }
    call_name(expr).is_some_and(|method| lookup_source_name(method) || access_lookup_name(method))
}

fn operational_source(expr: &Expr) -> bool {
    if direct_operational_source(expr) {
        return true;
    }
    // Result::map preserves the original Err. The standard environment
    // resolver wraps the successful string once before its error adapter.
    let Expr::MethodCall(map) = strip_parens(expr) else {
        return false;
    };
    map.attrs.is_empty()
        && map.method == "map"
        && map.turbofish.is_none()
        && map.args.len() == 1
        && matches!(map.args.first().map(strip_parens), Some(Expr::Path(path)) if path.attrs.is_empty() && path.qself.is_none())
        && direct_operational_source(&map.receiver)
}

fn unconditional_missing_error(call: &ExprMethodCall) -> bool {
    if !call.attrs.is_empty()
        || call.method != "map_err"
        || call.turbofish.is_some()
        || call.args.len() != 1
    {
        return false;
    }
    let Some(Expr::Closure(closure)) = call.args.first().map(strip_parens) else {
        return false;
    };
    closure.attrs.is_empty()
        && closure.asyncness.is_none()
        && closure.inputs.len() == 1
        // A named error may still be retained in a NotFound payload.
        // Require a wildcard instead of inferring that a binding is unused.
        && matches!(closure.inputs.first(), Some(Pat::Wild(wild)) if wild.attrs.is_empty())
        && direct_tail(&closure.body).is_some_and(not_found_value)
        && operational_source(&call.receiver)
}

fn has_whole_error_check(expr: &Expr) -> bool {
    // Only OR alternatives: a check here is independently sufficient to
    // enter the missing-entity branch when evaluated. Bound the walk.
    let mut pending = vec![expr];
    for _ in 0..16 {
        let Some(expr) = pending.pop() else {
            return false;
        };
        if super::conditional_expression(expr) {
            continue;
        }
        match strip_parens(expr) {
            Expr::Binary(binary)
                if binary.attrs.is_empty() && matches!(binary.op, BinOp::Or(_)) =>
            {
                pending.push(&binary.right);
                pending.push(&binary.left);
            }
            Expr::MethodCall(call)
                if call.attrs.is_empty()
                    && call.method == "is_err"
                    && call.turbofish.is_none()
                    && call.args.is_empty()
                    && direct_operational_source(&call.receiver) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

fn grpc_status_name(expr: &Expr) -> Option<&Ident> {
    let value = direct_tail(expr)?;
    let value = match value {
        Expr::Return(ret) if ret.attrs.is_empty() => ret.expr.as_deref()?,
        value => value,
    };
    let Expr::Call(call) = strip_parens(constructor_argument(value, "Err")?) else {
        return None;
    };
    let Expr::Path(path) = strip_parens(&call.func) else {
        return None;
    };
    if !call.attrs.is_empty()
        || !path.attrs.is_empty()
        || path.qself.is_some()
        || call.args.len() != 1
        || path.path.segments.len() != 3
        || path.path.segments[0].ident != "tonic"
        || path.path.segments[1].ident != "Status"
    {
        return None;
    }
    variant_path_name(&path.path)
}

impl RustPatternVisitor<'_> {
    fn check_numeric_binary(&mut self, item: &ExprBinary) {
        if matches!(
            &item.op,
            BinOp::Add(_)
                | BinOp::Sub(_)
                | BinOp::Eq(_)
                | BinOp::Ne(_)
                | BinOp::Lt(_)
                | BinOp::Le(_)
                | BinOp::Gt(_)
                | BinOp::Ge(_)
        ) && let (Some(left), Some(right)) = (
            name(&item.left).and_then(unit_suffix),
            name(&item.right).and_then(unit_suffix),
        ) && left.0 == right.0
            && left.1 != right.1
        {
            self.add(
                item.span().start().line, RUST_MIXED_NAMED_UNITS, "Arithmetic or Comparison Mixes Named Units", super::Severity::Medium,
                "Two simple names with different conventional time or binary storage unit suffixes are directly added, subtracted or compared.",
                "Verify the actual units and normalize both values to one explicit unit before the operation. Names and overloaded operators are not resolved.",
            );
        }
    }

    pub(super) fn check_logic_cast(&mut self, item: &syn::ExprCast) {
        if !item.attrs.is_empty() || !super::float_cast_target(&item.ty) {
            return;
        }
        let line = item.span().start().line;
        if money_name(&item.expr) {
            self.add(
                line, RUST_MONEY_MINOR_UNITS_FLOAT, "Exact Money Minor Units Cast to Float", super::Severity::Medium,
                "A conventional integer minor-unit money name is cast directly to f32/f64. Large amounts or subsequent arithmetic can lose precision.",
                "Keep exact minor units or decimal arithmetic in domain calculations. Preserve intentional bounded display or approximate analytics conversions.",
            );
        }
        if !super::conditional_expression(&item.expr)
            && let Expr::Binary(divided) = strip_parens(&item.expr)
            && divided.attrs.is_empty()
            && matches!(&divided.op, BinOp::Div(_))
            && percentage_name(&divided.left)
            && super::unsigned_literal(&divided.right)
                .is_some_and(|(value, suffix)| value == 100 && !matches!(suffix, "f32" | "f64"))
        {
            self.add(
                line, RUST_PERCENT_DIVISION_BEFORE_FLOAT, "Percentage Divided Before Float Conversion", super::Severity::Medium,
                "A conventional percentage name is divided by 100 before the quotient is cast to float. If the source is integral, fractions can already be lost.",
                "Verify the source type and intended scale. Convert before dividing for fractional rates or use exact decimal/fixed-point arithmetic.",
            );
        }
    }

    fn check_numeric_binding(&mut self, statement: &Stmt) {
        let Some((binding, value)) = numeric_binding(statement) else {
            return;
        };
        let Expr::Binary(binary) = value else {
            return;
        };
        if !binary.attrs.is_empty() {
            return;
        }
        let binding = binding.to_string();
        let line = statement.span().start().line;
        if matches!(
            binding.as_str(),
            "amount_cents" | "price_cents" | "total_cents" | "cost_cents" | "balance_cents"
        ) && matches!(&binary.op, BinOp::Mul(_))
            && ((rounded_money(&binary.left) && number_is(&binary.right, 100))
                || (rounded_money(&binary.right) && number_is(&binary.left, 100)))
        {
            self.add(
                line, RUST_MONEY_ROUNDED_BEFORE_SCALING, "Money Rounded Before Minor-Unit Scaling", super::Severity::High,
                "A whole-unit money name is rounded before multiplication by 100 into a cents-shaped binding. Fractional currency units may be lost before scaling.",
                "Review the required rounding policy and currency exponent. Scale before rounding when appropriate, using an exact representation for domain amounts.",
            );
        }

        if matches!(binding.as_str(), "discount_amount" | "tax_amount")
            && matches!(&binary.op, BinOp::Mul(_))
            && ((named(&binary.left, &["price", "amount", "subtotal", "total"])
                && percentage_name(&binary.right))
                || (named(&binary.right, &["price", "amount", "subtotal", "total"])
                    && percentage_name(&binary.left)))
        {
            self.add(
                line, RUST_PERCENT_SCALE_OMITTED, "Percentage Amount Multiplied Without Visible Scaling", super::Severity::Medium,
                "A discount/tax amount binding directly multiplies a money-shaped name by a percentage-shaped name without a visible scale conversion.",
                "Confirm whether the rate is a whole percentage or normalized fraction, and apply the correct scale and rounding once.",
            );
        }

        if matches!(
            binding.as_str(),
            "remaining" | "remaining_qty" | "remaining_quantity" | "remaining_stock"
        ) && matches!(&binary.op, BinOp::Add(_))
            && ((named(&binary.left, &["total", "stock", "quantity", "available"])
                && named(&binary.right, &["used", "consumed", "sold", "reserved"]))
                || (named(&binary.right, &["total", "stock", "quantity", "available"])
                    && named(&binary.left, &["used", "consumed", "sold", "reserved"])))
        {
            self.add(
                line, RUST_REMAINING_ADDS_CONSUMPTION, "Remaining Amount Adds Consumption", super::Severity::Medium,
                "A remaining-shaped binding adds a total/stock-shaped name and a consumed/reserved-shaped name.",
                "Verify sign conventions and stock ownership. Subtract consumption when it is represented as a positive amount; retain deliberate signed deltas.",
            );
        }

        if matches!(binding.as_str(), "offset" | "page_offset")
            && ((matches!(&binary.op, BinOp::Div(_))
                && page_number(&binary.left)
                && page_size(&binary.right))
                || (matches!(&binary.op, BinOp::Add(_))
                    && ((one_based_page(&binary.left) && page_size(&binary.right))
                        || (one_based_page(&binary.right) && page_size(&binary.left)))))
        {
            self.add(
                line, RUST_PAGINATION_OFFSET_OPERATOR, "Pagination Offset Uses Unusual Operator", super::Severity::Medium,
                "An offset-shaped binding divides page by page size or adds page size to page minus one, rather than multiplying the page index by size.",
                "Verify page numbering, offset units, overflow and bounds. Use the correct zero-based index and checked multiplication when needed.",
            );
        }

        if matches!(
            binding.as_str(),
            "elapsed"
                | "elapsed_ms"
                | "elapsed_seconds"
                | "duration"
                | "duration_ms"
                | "duration_seconds"
        ) && matches!(&binary.op, BinOp::Sub(_))
            && ((named(&binary.left, &["start", "started_at"])
                && named(&binary.right, &["end", "ended_at"]))
                || (named(&binary.left, &["start_ms"]) && named(&binary.right, &["end_ms"]))
                || (named(&binary.left, &["start_seconds"])
                    && named(&binary.right, &["end_seconds"])))
        {
            self.add(
                line, RUST_REVERSED_ELAPSED_SUBTRACTION, "Elapsed Duration Subtracts End From Start", super::Severity::Medium,
                "An elapsed/duration-shaped binding subtracts an end-shaped name from a matching start-shaped name.",
                "Verify timestamp direction and clock semantics. For ordinary forward elapsed time, subtract start from end and handle invalid ordering explicitly.",
            );
        }
    }

    pub(super) fn check_logic_binary(&mut self, item: &ExprBinary) {
        if !item.attrs.is_empty() {
            return;
        }
        self.check_numeric_binary(item);
        let line = item.span().start().line;
        if matches!(
            &item.op,
            BinOp::Eq(_) | BinOp::Ne(_) | BinOp::Lt(_) | BinOp::Le(_) | BinOp::Gt(_) | BinOp::Ge(_)
        ) && name(&item.left).is_some()
            && name(&item.left) == name(&item.right)
        {
            self.add(
                line, RUST_SELF_COMPARISON, "Value Compared With Itself", super::Severity::Medium,
                "Both operands of a comparison are the same simple name. The comparison may omit a required independent value; floating-point NaN checks and custom comparisons can be intentional.",
                "Check the intended operands and type semantics. Use an explicit is_nan check when that is the intended floating-point predicate.",
            );
        }
        if !matches!(&item.op, BinOp::And(_) | BinOp::Or(_)) {
            return;
        }
        if let (Some((left, left_positive)), Some((right, right_positive))) =
            (predicate(&item.left), predicate(&item.right))
            && left == right
        {
            if left_positive == right_positive {
                self.add(
                    line, RUST_REPEATED_CONDITION, "Repeated Logical Operand", super::Severity::Medium,
                    "Both short-circuit operands repeat the same simple predicate.",
                    "Verify whether a distinct condition was intended. Preserve deliberate repeated evaluation and custom comparison behavior.",
                );
            } else {
                self.add(
                    line, RUST_CONTRADICTORY_CONDITION, "Complementary Logical Operands", super::Severity::High,
                    "A short-circuit expression combines the same simple predicate with opposite polarity. Ordinary boolean/equality semantics make this a contradiction or tautology.",
                    "Review the intended conjunction/disjunction and independent operands. Custom Not or comparison implementations are not resolved.",
                );
            }
        }
    }

    pub(super) fn check_logic_if(&mut self, item: &ExprIf) {
        if !item.attrs.is_empty() {
            return;
        }
        self.check_domain_guard(item);
        self.check_version_guard(item);
        let line = item.span().start().line;
        if item.else_branch.is_none()
            && direct_return(&item.then_branch)
                .and_then(|value| constructor_argument(value, "Err"))
                .is_some_and(not_found_value)
            && has_whole_error_check(&item.cond)
        {
            self.report_operation_error_as_not_found(line);
        }
        if let Some((_, otherwise)) = &item.else_branch {
            match strip_parens(otherwise) {
                Expr::If(next) if next.attrs.is_empty() => {
                    if let (Some(first), Some(second)) =
                        (predicate(&item.cond), predicate(&next.cond))
                        && first == second
                    {
                        self.add(
                            next.span().start().line, RUST_REPEATED_CONDITION, "Repeated Else-If Condition", super::Severity::Medium,
                            "An adjacent else-if repeats the previous simple predicate after it failed.",
                            "Check whether the second branch should use another condition. Preserve intentional custom comparison behavior.",
                        );
                    }
                }
                Expr::Block(other)
                    if other.attrs.is_empty()
                        && other.label.is_none()
                        && predicate(&item.cond).is_some()
                        && tail_name(&item.then_branch)
                            .is_some_and(|name| Some(name) == tail_name(&other.block)) =>
                {
                    self.add(
                        line, RUST_IDENTICAL_VALUE_BRANCHES, "Conditional Branches Return Same Name", super::Severity::Medium,
                        "Both branches return the same simple name with no other visible statements.",
                        "Verify whether branch-specific behavior is missing. Preserve evaluation of the condition and ownership effects.",
                    );
                }
                _ => {}
            }
        }
        let Expr::MethodCall(check) = strip_parens(&item.cond) else {
            return;
        };
        if !check.attrs.is_empty()
            || !check.args.is_empty()
            || check.turbofish.is_some()
            || name(&check.receiver).is_none()
        {
            return;
        }
        if let Some(result) = direct_return(&item.then_branch)
            && ((check.method == "is_err" && result_constructor(result, "Ok"))
                || (check.method == "is_ok" && result_constructor(result, "Err")))
        {
            self.add_at(
                (item.span(), item.cond.span(), item.then_branch.span()),
                flow_diagnostics::INVERTED_RESULT_GUARD,
            );
        }
    }

    pub(super) fn check_logic_statement(&mut self, statement: &Stmt) {
        if super::conditional_statement(statement) {
            return;
        }
        self.check_numeric_binding(statement);
        self.check_patch_assignment(statement);
        let Some(expr) = discarded(statement) else {
            return;
        };
        let line = expr.span().start().line;
        if matches!(strip_parens(expr), Expr::Async(block) if block.attrs.is_empty() && !block.block.stmts.is_empty())
        {
            self.add(
                line, RUST_DISCARDED_ASYNC_BLOCK, "Explicit Async Block Discarded Without Polling", super::Severity::High,
                "An explicit nonempty async block is used as a discarded statement or wildcard initializer. Constructing a future does not execute its body.",
                "Await, return or transfer the future to a supervised task when work is required. Preserve deliberate unused-future examples and capture/drop semantics.",
            );
        }
        if call_name(expr).is_some_and(|method| predicate_method_name(&method.to_string())) {
            self.add_at(
                (expr.span(), expr.span(), expr.span()),
                flow_diagnostics::IGNORED_VALIDATION_RESULT,
            );
        }
        if arithmetic(expr) {
            self.add(
                line, RUST_DISCARDED_CALCULATION, "Arithmetic Result Discarded", super::Severity::Medium,
                "An ordinary arithmetic expression over simple names or literals discards its result without storing or returning it.",
                "Check whether an assignment or returned value is missing. Preserve intentional overflow checks, destructor timing, and overloaded operator effects.",
            );
        }
    }

    fn report_erased_lookup_absence(&mut self, line: usize) {
        self.add(
            line, RUST_MATCH_ERROR_FALLBACK, "Lookup Error Replaced With Successful Absence", super::Severity::High,
            "A direct lookup-shaped call discards its error with .ok() at a visible successful-absence boundary. Failed lookup may become indistinguishable from a successful absence.",
            "Preserve typed operational failures and map only the documented missing-entity outcome to None. Verify any intended best-effort or concealment policy.",
        );
    }

    pub(super) fn check_lookup_absence_local(&mut self, local: &syn::Local) {
        if successful_absence_guard(local).is_some_and(lookup_error_erased) {
            self.report_erased_lookup_absence(local.span().start().line);
        }
    }

    pub(super) fn check_lookup_absence_wrap(&mut self, call: &syn::ExprCall) {
        if !call.attrs.is_empty() || call.args.len() != 1 {
            return;
        }
        if matches!(strip_parens(&call.func), Expr::Path(path)
            if path.attrs.is_empty() && path.qself.is_none() && path.path.is_ident("Ok"))
            && call.args.first().is_some_and(lookup_error_erased)
        {
            self.report_erased_lookup_absence(call.span().start().line);
        }
    }

    fn check_flow_pair(&mut self, first: &Stmt, second: &Stmt) {
        let line = second.span().start().line;
        if let Stmt::Local(local) = second
            && let Some(source) = successful_absence_guard(local)
            && let Some((binding, value)) = local_binding(first)
            && name(source) == Some(binding)
            && lookup_error_erased(value)
        {
            self.report_erased_lookup_absence(line);
        }
        let overwritten = local_binding(first)
            .zip(local_binding(second))
            .or_else(|| assignment(first).zip(assignment(second)))
            .or_else(|| local_binding(first).zip(assignment(second)));
        if let Some(((original, value), (replacement, new_value))) = overwritten
            && original == replacement
            && arithmetic(value)
            && literal(new_value)
        {
            self.add(
                line, RUST_CALCULATION_OVERWRITTEN, "Calculated Value Immediately Overwritten", super::Severity::Medium,
                "A simple arithmetic result is stored and immediately replaced by a literal in the same name. The first value has no visible intervening consumer.",
                "Check whether the computed value was intended to survive. Preserve intentional shadowing, overflow checks, operator effects and drop semantics.",
            );
        }

        if successful_exit(second) {
            if let Some((_, value)) = local_binding(first)
                && call_name(value).is_some_and(|method| predicate_method_name(&method.to_string()))
            {
                self.add_at(
                    (second.span(), value.span(), second.span()),
                    flow_diagnostics::VALIDATION_BEFORE_SUCCESS,
                );
            }
            if let Some(value) =
                discarded(first).or_else(|| local_binding(first).map(|(_, value)| value))
                && let Some(call) = simple_call(value)
                && mutation_name(call.method)
            {
                self.add(
                    line, RUST_MUTATION_BEFORE_SUCCESS, "Mutation Result Ignored Before Success", super::Severity::High,
                    "A mutation-shaped call result is discarded or bound immediately before returning Ok(()), with no visible error propagation.",
                    "Verify whether the operation is fallible. Propagate required failures or implement an explicit best-effort policy and reconciliation.",
                );
            }
        }

        if let Some(guard) = negative_validation(first)
            && let Some(operation) = fallible_mutation(second)
            && admission_name(guard.method)
            && guard.argument != operation.argument
        {
            self.add_at(
                (second.span(), first.span(), second.span()),
                flow_diagnostics::ADMISSION_TARGET_MISMATCH,
            );
        }

        if let (Some(checked), Some(consumed)) =
            (checked_receiver(first), unwrapped_receiver(second))
            && checked != consumed
        {
            self.add_at(
                (second.span(), first.span(), second.span()),
                flow_diagnostics::UNWRAP_TARGET_MISMATCH,
            );
        }

        if let Some(operation) = fallible_mutation(first)
            && let Some(guard) = negative_validation(second)
            && operation.argument == guard.argument
        {
            self.add_at(
                (second.span(), second.span(), first.span()),
                flow_diagnostics::MUTATION_BEFORE_VALIDATION,
            );
        }

        if let (Some(first_call), Some(second_call)) =
            (fallible_mutation(first), fallible_mutation(second))
            && first_call == second_call
        {
            self.add(
                line, RUST_REPEATED_MUTATION, "Adjacent Identical Mutation Calls", super::Severity::High,
                "Two adjacent fallible mutation-shaped calls use the same syntactic function or receiver, method and simple argument.",
                "Check whether the second effect is accidental. Preserve deliberate idempotent retries, repeated writes and operation-specific semantics.",
            );
        }
    }

    fn check_effect_pair(&mut self, first: &Stmt, second: &Stmt) {
        let line = second.span().start().line;
        if let Some((expr, value)) = validation_result_replacement(first, second) {
            self.add_at(
                (second.span(), expr.span(), value.span()),
                flow_diagnostics::VALIDATION_RESULT_REPLACED,
            );
        }

        if let (Some(previous), Some(next)) = (fallible_mutation(first), fallible_mutation(second))
            && let (Some(previous_receiver), Some(next_receiver)) = (previous.receiver, next.receiver)
            && previous_receiver != next_receiver && previous.argument == next.argument
            && !transaction_name(previous_receiver) && !transaction_name(next_receiver)
            // Prefer the more specific cache-order diagnostic when applicable.
            && cache_invalidation(first).is_none()
        {
            self.add(
                line, RUST_PARTIAL_MUTATION_SEQUENCE, "Separate Mutation Receivers With Shared Target", super::Severity::Medium,
                "Two adjacent mutation-like calls on different named receivers propagate errors and use the same named target. If the second fails, the first may already have taken effect.",
                "Review shared transaction ownership, idempotency, outbox or compensation. Distinct receivers do not prove distinct resources or missing atomicity.",
            );
        }

        if let Some(receiver) = transaction_finalizer(first)
            && (transaction_finalizer(second) == Some(receiver)
                || fallible_mutation(second).is_some_and(|call| call.receiver == Some(receiver)))
        {
            self.add(
                line, RUST_TRANSACTION_AFTER_FINALIZATION, "Transaction-Like Receiver Reused After Finalization", super::Severity::High,
                "The same transaction-named receiver is immediately finalized again or used for a mutation after a successful commit/rollback-like call.",
                "Verify the transaction type and lifecycle. Finalize once and begin a new transaction for subsequent transactional work, unless the API explicitly permits reuse.",
            );
        }

        if let Some((binding, value)) = local_binding(first)
            && let Some(original) = simple_call(value)
            && mutation_name(original.method)
            && let Some((checked, retry)) = retry_on_error(second)
            && checked == binding
            && original == retry
            && original.receiver != Some(binding)
            && original.argument != binding
        {
            self.add(
                line, RUST_RETRY_UNCLASSIFIED_MUTATION, "Mutation Retried On Any Error", super::Severity::High,
                "A mutation-like result is checked only with is_err and the same call is retried once, without visible error classification.",
                "Check whether the first attempt could have committed despite returning an error. Retry only with an appropriate failure policy and an idempotency or reconciliation contract.",
            );
        }

        if let Some(receiver) = success_field_receiver(first)
            && fallible_mutation(second).is_some_and(|call| call.receiver != Some(receiver))
        {
            self.add(
                line, RUST_SUCCESS_BEFORE_MUTATION, "Success Flag Set Before Fallible Mutation", super::Severity::Medium,
                "A success-shaped field is set to true before a separate mutation-like call that can return early through ?.",
                "Review which state is externally observable on failure. Publish success after required work completes or restore/reconcile state on failure.",
            );
        }
    }

    fn check_stale_validation(&mut self, first: &Stmt, second: &Stmt, rest: &[Stmt]) {
        let Some((guard_statement, target)) = stale_validation_pair(first, second, rest) else {
            return;
        };
        self.add_at(
            (target.span(), guard_statement.span(), target.span()),
            flow_diagnostics::STALE_VALIDATION,
        );
    }

    // Extend only existing loss-of-result rules across up to three simple
    // literal bindings. Stop at every other statement, including calls, uses,
    // macros, branches and rebinding of the value being tracked.
    fn check_literal_gap(&mut self, first: &Stmt, rest: &[Stmt]) {
        let tracked = local_binding(first).or_else(|| assignment(first));
        if tracked.is_none() && discarded(first).is_none() {
            return;
        }
        for (offset, next) in rest.iter().take(4).enumerate() {
            if super::conditional_statement(next) {
                break;
            }
            if offset > 0 {
                if successful_exit(next) {
                    self.check_flow_pair(first, next);
                    break;
                }
                if let (Some((binding, value)), Some((next_binding, new_value))) =
                    (tracked, replacement(next))
                    && binding == next_binding
                    && arithmetic(value)
                    && literal(new_value)
                {
                    self.check_flow_pair(first, next);
                    break;
                }
            }
            let Some((binding, value)) = local_binding(next) else {
                break;
            };
            if !literal(value) || tracked.is_some_and(|(tracked, _)| tracked == binding) {
                break;
            }
        }
    }

    pub(super) fn check_logic_forwarding(&mut self, signature: &syn::Signature, block: &Block) {
        let (Some(mut inputs), Some((args, receiver))) = (
            forwarding_inputs(signature),
            forwarding_arguments(signature, block),
        ) else {
            return;
        };
        // A parameter used as the receiver has been consumed by the delegation
        // even though it is absent from the explicit argument list.
        inputs.retain(|binding| Some(*binding) != receiver);
        if inputs.is_empty()
            || args.len() > inputs.len()
            || args.iter().any(|arg| {
                !literal(arg)
                    && !named(arg, &["None"])
                    && !name(arg).is_some_and(|binding| inputs.contains(&binding))
            })
        {
            return;
        }
        let missing: Vec<_> = inputs
            .iter()
            .copied()
            .filter(|binding| !args.iter().any(|arg| name(arg) == Some(*binding)))
            .collect();
        let line = signature.ident.span().start().line;
        if missing.iter().any(|binding| authority_parameter(binding)) {
            self.add(
                line, RUST_FORWARDING_AUTHORITY_OMITTED, "Authority Input Missing From Direct Delegation", super::Severity::High,
                "A same-named direct delegation omits an explicit tenant/actor/authorization-shaped parameter.",
                "Verify whether authority is already bound to the receiver or must be forwarded. Preserve the canonical tenant and actor scope; do not infer a bypass from names alone.",
            );
        }
        if missing.iter().any(|binding| query_parameter(binding)) {
            self.add(
                line, RUST_FORWARDING_QUERY_PARAMETER_OMITTED, "Query Input Missing From Direct Delegation", super::Severity::Medium,
                "A same-named direct delegation omits an explicit filter/sort/pagination-shaped parameter.",
                "Verify whether the delegated boundary is required to preserve filtering, ordering and pagination. Keep intentional fixed policy explicit.",
            );
        }
        if inputs.len() == args.len()
            && inputs.iter().zip(args).any(|(binding, arg)| {
                config_parameter(binding) && missing.contains(binding) && literal(arg)
            })
        {
            self.add(
                line, RUST_FORWARDING_CONFIG_LITERAL, "Configuration Input Replaced by Literal During Delegation", super::Severity::Medium,
                "A same-named direct delegation replaces a configuration-shaped parameter at its corresponding position with a literal.",
                "Verify configuration precedence and whether an explicit fixed policy is intended. Forward the caller's admitted configuration when required.",
            );
        }
        if args.len() < inputs.len()
            && args.iter().all(|arg| name(arg).is_some())
            && missing.iter().any(|binding| {
                !authority_parameter(binding)
                    && !query_parameter(binding)
                    && !config_parameter(binding)
            })
        {
            self.add(
                line, RUST_FORWARDING_INPUT_OMITTED, "Input Missing From Same-Named Direct Delegation", super::Severity::Medium,
                "A same-named direct delegation passes fewer arguments than the wrapper receives, and a simple non-policy input has no visible use.",
                "Verify whether the receiver supplies the missing input or the delegated contract deliberately differs. Preserve required caller inputs.",
            );
        }
        if inputs.len() == args.len()
            && missing.is_empty()
            && inputs
                .iter()
                .zip(args)
                .any(|(binding, arg)| name(arg) != Some(*binding))
        {
            self.add(
                line, RUST_FORWARDING_ARGUMENT_ORDER, "Direct Delegation Reorders Inputs", super::Severity::Medium,
                "A same-named direct delegation passes every simple input exactly once but in a different order from the wrapper signature.",
                "Verify the actual delegated parameter order and semantics. A deliberate adapter reorder is valid when the contracts differ.",
            );
        }
        // With equally many input slots, every argument a named input, and
        // at least one missing input, a repeated argument necessarily exists.
        // For mixed literal/name arguments, compare only actual input slots;
        // the accepted bare None constructor is not a forwarded parameter.
        if inputs.len() == args.len()
            && !missing.is_empty()
            && args
                .iter()
                .filter(|arg| {
                    name(arg).is_some_and(|binding| binding != "None" || inputs.contains(&binding))
                })
                .count()
                > inputs.len() - missing.len()
        {
            self.add(
                line, RUST_FORWARDING_DUPLICATE_ARGUMENT, "Direct Delegation Repeats Input and Omits Another", super::Severity::Medium,
                "A same-named direct delegation repeats a simple input while another wrapper parameter is absent.",
                "Verify the delegated argument mapping. Preserve deliberate fan-out or shared-argument contracts when documented.",
            );
        }
    }

    fn check_error_mapping(&mut self, item: &ExprMatch) {
        if !item.attrs.is_empty() {
            return;
        }
        for arm in &item.arms {
            // Guarded patterns are not plain Path/TupleStruct patterns in Syn 3.
            if !arm.attrs.is_empty() {
                continue;
            }
            let pattern = variant_pattern(&arm.pat, "Err").unwrap_or(&arm.pat);
            let Some(source) = mapped_variant(pattern) else {
                continue;
            };
            if matches!(
                source.to_string().as_str(),
                "Forbidden" | "PermissionDenied" | "Unauthorized" | "Unauthenticated"
            ) && error_variant(&arm.body).is_some_and(|target| target == "NotFound")
            {
                self.add(
                    arm.span().start().line, RUST_AUTH_ERROR_AS_NOT_FOUND, "Access Error Translated Into Missing Entity", super::Severity::Medium,
                    "An explicit access-denial or authentication error variant maps to a NotFound error variant.",
                    "Verify the public concealment policy and internal error observability. Intentional non-disclosure is valid; preserve the distinction at the owning boundary.",
                );
            }
            if let Some(status) = grpc_status_name(&arm.body)
                && matches!(
                    (source.to_string().as_str(), status.to_string().as_str()),
                    ("NotFound", "already_exists")
                        | ("AlreadyExists", "not_found")
                        | ("InvalidArgument", "unavailable")
                        | ("Unavailable", "invalid_argument")
                )
            {
                self.add(
                    arm.span().start().line, RUST_GRPC_ERROR_STATUS_MISMATCH, "Error Variant Translated to Incompatible gRPC Status", super::Severity::Medium,
                    "An explicit conventionally named error variant maps to a qualified tonic Status with a contrasting existence or input/availability meaning.",
                    "Verify the actual domain and transport status contract, including client retry behavior. Preserve intentional translation only when documented.",
                );
            }
        }
    }

    pub(super) fn check_logic_match(&mut self, item: &ExprMatch) {
        self.check_error_mapping(item);
        if !item.attrs.is_empty()
            || item.arms.len() != 2
            || item.arms.iter().any(|arm| !arm.attrs.is_empty())
        {
            return;
        }
        let mut success = None;
        let mut failure = None;
        for arm in &item.arms {
            if let Some(pat) = variant_pattern(&arm.pat, "Ok") {
                success = Some((pat, arm));
            } else if let Some(pat) = variant_pattern(&arm.pat, "Err")
                && (matches!(pat, Pat::Wild(wild) if wild.attrs.is_empty())
                    || plain_pattern(pat).is_some_and(|name| name.to_string().starts_with('_')))
            {
                failure = Some((pat, arm));
            }
        }
        let (Some((success_pat, success)), Some((failure_pat, failure))) = (success, failure)
        else {
            return;
        };
        if present_result_arm(&success.body) && absent_result_arm(&failure.body) {
            self.add(
                failure.span().start().line, RUST_MATCH_ERROR_FALLBACK, "Lookup Error Replaced With Successful Absence", super::Severity::High,
                "A Result match returns Ok(Some(...)) on success but turns an unclassified error into Ok(None). Failed lookup is indistinguishable from a successful absence at this boundary.",
                "Preserve typed operational failures and map only the documented missing-entity outcome to None. Verify any intentional concealment policy and internal observability.",
            );
            return;
        }
        // Preserve the existing literal/default rule and its finding identity.
        if !matches!(failure_pat, Pat::Wild(wild) if wild.attrs.is_empty()) {
            return;
        }
        let (Some(success_body), Some(failure_body)) =
            (direct_tail(&success.body), direct_tail(&failure.body))
        else {
            return;
        };
        let both_ok = constructor_argument(success_body, "Ok").is_some()
            && constructor_argument(failure_body, "Ok").is_some_and(literal_default);
        let default_value = plain_pattern(success_pat)
            .is_some_and(|binding| name(success_body) == Some(binding))
            && literal_default(failure_body);
        if both_ok || default_value {
            self.add(
                failure.span().start().line, RUST_MATCH_ERROR_FALLBACK, "Match Error Replaced With Success or Default", super::Severity::High,
                "An unguarded Err(_) arm drops the error and returns a literal/default fallback or successful result, while the Ok arm preserves success.",
                "Verify whether the owner permits this fallback. Preserve typed failures or explicitly document and observe intentional recovery.",
            );
        }
    }

    fn report_operation_error_as_not_found(&mut self, line: usize) {
        self.add(
            line, RUST_OPERATION_ERROR_AS_NOT_FOUND, "Operational Failure Translated Into Missing Entity", super::Severity::High,
            "A lookup, visibility check or recognized I/O operation translates every error into a missing-entity error without classifying its cause. Operational failure may be indistinguishable from actual absence.",
            "Preserve internal error classification and map only documented missing or deliberately concealed outcomes to NotFound. Keep public messages non-disclosing and retain retry/availability evidence.",
        );
    }

    pub(super) fn check_logic_method(&mut self, item: &ExprMethodCall) {
        if unconditional_missing_error(item) {
            self.report_operation_error_as_not_found(item.span().start().line);
        }
        if zero_or_default_checked_fallback(item) {
            self.add(
                item.span().start().line, RUST_CHECKED_ARITHMETIC_ZERO_FALLBACK, "Checked Arithmetic Failure Replaced With Zero or Default", super::Severity::High,
                "A checked arithmetic operation on a simple name directly defaults its failed result instead of preserving the failure.",
                "Verify whether overflow, underflow or division failure may legitimately map to zero/default. Propagate a typed arithmetic error when failure must remain observable.",
            );
        }
        if validation_success_fallback(item)
            && call_name(&item.receiver)
                .is_some_and(|method| predicate_method_name(&method.to_string()))
        {
            self.add(
                item.span().start().line, RUST_VALIDATION_FAIL_OPEN, "Validation Fallback Permits Success", super::Severity::High,
                if item.method == "unwrap_or" {
                    "A direct validation/admission-shaped call uses unwrap_or(true), which can convert an absent decision or an error into acceptance."
                } else {
                    "A direct validation/admission-shaped call uses a literal true fallback, which can convert an absent decision or an error into acceptance."
                },
                "Confirm the actual return type and admission policy. Fail closed or propagate an unavailable decision unless an explicit owner policy permits acceptance.",
            );
        }
        if !item.attrs.is_empty() || item.turbofish.is_some() || item.args.len() != 1 {
            return;
        }
        let Some(argument) = item.args.first() else {
            return;
        };
        if super::conditional_expression(argument) {
            return;
        }
        let Expr::Closure(closure) = strip_parens(argument) else {
            return;
        };
        if !closure.attrs.is_empty()
            || closure.asyncness.is_some()
            || closure.inputs.len() != 1
            || !closure
                .inputs
                .first()
                .is_some_and(|pat| matches!(pat, Pat::Wild(wild) if wild.attrs.is_empty()))
        {
            return;
        }
        let Some(body) = direct_tail(&closure.body) else {
            return;
        };
        if matches!(item.method.to_string().as_str(), "all" | "any") && bool_literal(body) {
            self.add(
                item.span().start().line, RUST_CONSTANT_QUANTIFIER, "Collection Predicate Ignores Every Element", super::Severity::Medium,
                "An all/any closure ignores its element and returns a constant boolean. The result cannot establish an element-specific invariant.",
                "Review the intended quantifier and element checks, including empty collections. Keep deliberate emptiness or constant-policy checks when required.",
            );
        }
        if item.method == "dedup_by_key" && literal(body) {
            self.add(
                item.span().start().line, RUST_CONSTANT_DEDUP_KEY, "Deduplication Key Ignores Every Element", super::Severity::Medium,
                "A dedup_by_key closure ignores its element and returns one literal key. Ordinary consecutive deduplication can collapse all elements to one.",
                "Verify the actual identity key. Preserve deliberate single-element reduction and custom deduplication semantics.",
            );
        }
        if item.method == "filter_map" && name(body).is_some_and(|ident| ident == "None") {
            self.add(
                item.span().start().line, RUST_FILTER_MAP_ALWAYS_NONE, "Filter Map Discards Every Element", super::Severity::Medium,
                "A filter_map closure ignores the element and always returns None, with no other visible statements.",
                "Verify the intended transformation or filtering policy. Retain deliberate empty projections and iterator-consumption behavior if required.",
            );
        }
    }

    pub(super) fn check_logic_for(&mut self, item: &ExprForLoop) {
        if !item.attrs.is_empty() {
            return;
        }
        let [first, second] = item.body.stmts.as_slice() else {
            return;
        };
        if super::conditional_statement(first) || super::conditional_statement(second) {
            return;
        }
        if let Some(binding) = plain_pattern(&item.pat)
            && fallible_mutation(first).is_some_and(|call| call.argument == binding)
            && matches!(second, Stmt::Expr(Expr::Return(_), _))
            && successful_exit(second)
        {
            self.add(
                second.span().start().line, RUST_LOOP_FIRST_SUCCESS, "Loop Returns Success After First Mutation", super::Severity::Medium,
                "A for loop has only a fallible mutation of its current item and an unconditional return Ok(()). Later elements cannot be processed on that success path.",
                "Verify whether the contract processes one item or the entire collection. Move the success return outside the loop when every item must be handled.",
            );
        }
    }

    fn check_invariant_sequence(&mut self, first: &Stmt, second: &Stmt, third: Option<&Stmt>) {
        if let (Some(checked), Some(accessed)) =
            (unchecked_upper_bound(first), index_access(second))
            && checked == accessed
        {
            self.add(
                second.span().start().line, RUST_INDEX_UPPER_BOUND_GAP, "Upper Bound Guard Allows Index Equal to Length", super::Severity::High,
                "An index > collection.len() rejection guard immediately precedes indexing the same collection with that index. Equality is not rejected.",
                "Use >= for ordinary zero-based indexing, or use get/get_mut and handle absence. Verify custom indexing semantics.",
            );
        }
        if let Some((snapshot, expr)) = local_binding(first)
            && let Some(receiver) = clone_receiver(expr)
            && snapshot != receiver
            && fallible_mutation(second)
                .is_some_and(|call| call.receiver == Some(receiver) && call.argument != snapshot)
            && third.and_then(returned_ok_name) == Some(snapshot)
        {
            self.add(
                third.map_or(second.span().start().line, |stmt| stmt.span().start().line),
                RUST_PRE_MUTATION_SNAPSHOT_RETURNED, "Pre-Mutation Snapshot Returned After Mutation", super::Severity::Medium,
                "A named receiver is cloned, immediately mutated, and the earlier clone is returned as Ok(snapshot). The returned value may not represent the updated state.",
                "Review the return contract (predecessor versus successor) and clone semantics. Return authoritative updated state if required; retain intentional previous-value results.",
            );
        }
    }

    fn check_domain_guard(&mut self, item: &ExprIf) {
        if !item.attrs.is_empty()
            || item.else_branch.is_some()
            || !direct_return(&item.then_branch).is_some_and(|expr| result_constructor(expr, "Err"))
        {
            return;
        }
        let Expr::Binary(condition) = strip_parens(&item.cond) else {
            return;
        };
        if !condition.attrs.is_empty() {
            return;
        }
        let line = item.span().start().line;
        if matches!(&condition.op, BinOp::And(_)) {
            if let (Some((base, left)), Some((other_base, right))) = (
                missing_field(&condition.left),
                missing_field(&condition.right),
            ) && base == other_base
                && left != right
            {
                self.add(
                    line, RUST_REQUIRED_FIELDS_CONJUNCTION, "Missing-Field Guard Requires Both Fields Missing", super::Severity::Medium,
                    "A rejecting guard combines missing/empty checks on two distinct fields of the same named object with &&. One missing field alone does not trigger rejection.",
                    "Verify whether both fields are individually mandatory or at least one is sufficient. Use disjunction for independently required fields.",
                );
            }
            if let (
                Some((left, left_below, left_value, left_suffix)),
                Some((right, right_below, right_value, right_suffix)),
            ) = (
                integer_bound(&condition.left),
                integer_bound(&condition.right),
            ) && left == right
                && left_below != right_below
                && left_suffix == right_suffix
                && ((left_below && left_value <= right_value)
                    || (!left_below && right_value <= left_value))
            {
                self.add(
                    line, RUST_IMPOSSIBLE_RANGE_REJECTION, "Range Rejection Requires Incompatible Bounds", super::Severity::High,
                    "A rejecting guard requires a simple value to be strictly below one integer literal and strictly above an equal or greater integer literal at the same time.",
                    "Verify the intended lower and upper bounds and boolean operator. For ordinary numeric ranges, use disjunction to reject either out-of-range side.",
                );
            }
        }
        if matches!(&condition.op, BinOp::Eq(_) | BinOp::Ne(_))
            && let (Some((left_base, left_field)), Some((right_base, right_field))) =
                (field_name(&condition.left), field_name(&condition.right))
            && left_base == right_base
            && left_field == right_field
            && identity_field(left_field)
        {
            self.add(
                line, RUST_IDENTITY_FIELD_SELF_CHECK, "Identity Guard Compares Same Field", super::Severity::High,
                "A rejecting identity-shaped guard compares the same named field of the same named object on both sides.",
                "Compare the target identity with the independently established authority or expected identity. Custom equality semantics are unresolved.",
            );
        }
    }

    pub(super) fn check_logic_struct(&mut self, item: &ExprStruct) {
        if !item.attrs.is_empty() {
            return;
        }
        // Only reciprocal field mappings from the same simple source.
        // A single intentionally renamed field is not enough evidence.
        // Index the last eligible occurrence of each directed mapping:
        // a finding belongs to the earlier field only, exactly as in
        // the suffix search. Borrow identifier keys and never iterate
        // the hash map when producing findings.
        let mut mappings = std::collections::HashMap::new();
        for (index, field) in item.fields.iter().enumerate() {
            if !field.attrs.is_empty() {
                continue;
            }
            let syn::Member::Named(destination) = &field.member else {
                continue;
            };
            if let Some((source, source_field)) = field_name(&field.expr)
                && destination != source_field
            {
                mappings.insert((source, destination, source_field), index);
            }
        }
        for (index, field) in item.fields.iter().enumerate() {
            let syn::Member::Named(destination) = &field.member else {
                continue;
            };
            if !field.attrs.is_empty() {
                continue;
            }
            if item.rest.as_ref().is_some_and(|base| {
                name(base).is_some_and(|ident| {
                    matches!(
                        ident.to_string().as_str(),
                        "existing" | "previous" | "current" | "entity" | "record" | "model"
                    )
                })
            }) && data_field(destination)
                && explicit_empty_data(&field.expr)
            {
                self.add(
                    field.span().start().line, RUST_DATA_FIELD_RESET_ON_UPDATE, "Stored Data Field Reset in Struct Update", super::Severity::Medium,
                    "A conventional data field is explicitly set to None, an empty string or an empty/default constructor while other fields are preserved from an existing-object-shaped struct update base.",
                    "Verify whether clearing this field is part of the update contract. Preserve omitted values and distinguish intentional clearing from accidental data loss.",
                );
            }
            if item.rest.as_ref().is_some_and(|base| name(base).is_some())
                && identity_field(destination)
                && explicit_identity_default(&field.expr)
            {
                self.add(
                    field.span().start().line, RUST_IDENTITY_RESET_ON_UPDATE, "Identity Reset in Struct Update", super::Severity::High,
                    "An explicit identity-shaped field uses a default/nil constructor while the remaining fields are preserved from a named struct update base.",
                    "Review whether this is an update of the same entity or construction of a distinct entity. Preserve canonical identity and tenant ownership for updates.",
                );
            }
            let Some((source, source_field)) = field_name(&field.expr) else {
                continue;
            };
            if destination == source_field {
                continue;
            }
            if identity_field(destination)
                && destination == "tenant_id"
                && identity_field(source_field)
            {
                self.add(
                    field.span().start().line, RUST_TENANT_FIELD_IDENTITY_MISMATCH, "Tenant Field Receives Different Identity Role", super::Severity::High,
                    "A tenant_id initializer reads a different conventionally named identity field from a simple source object.",
                    "Verify the mapping from canonical tenant authority. Different identity roles may deliberately share values, but must not be substituted without a contract.",
                );
            }
            if mappings
                .get(&(source, source_field, destination))
                .is_some_and(|&last| last > index)
            {
                self.add(
                    field.span().start().line, RUST_RECIPROCAL_FIELD_MAPPING, "Reciprocal Field Mapping", super::Severity::Medium,
                    "Two destination fields receive each other's correspondingly named fields from the same source object.",
                    "Check whether the mapping accidentally swaps source fields. Preserve deliberate reversal, direction changes, and adapter contracts.",
                );
            }
        }
    }

    fn check_domain_sequence(&mut self, first: &Stmt, second: &Stmt) {
        if let (Some(checked), Some(accessed)) = (
            nonempty_rejection_receiver(first),
            zero_index_receiver(second),
        ) && checked == accessed
        {
            self.add(
                second.span().start().line, RUST_INVERTED_EMPTY_GUARD, "Nonempty Collection Rejected Before First Index", super::Severity::High,
                "An early rejecting !is_empty guard is followed by direct index zero access of the same named collection. Ordinary collections reach the access only when empty.",
                "Verify guard polarity and use is_empty rejection or get/first with explicit absence handling. Custom method and index semantics are unresolved.",
            );
        }
    }

    fn check_async_state_sequence(&mut self, first: &Stmt, second: &Stmt, third: Option<&Stmt>) {
        let line = second.span().start().line;

        if let Some((handle, value)) = local_binding(first)
            && result_spawn(value)
            && singly_joined(second) == Some(handle)
        {
            self.add(
                line, RUST_JOIN_INNER_RESULT_DISCARDED, "Spawned Task Inner Result Discarded", super::Severity::High,
                "A qualified Tokio spawn of an explicit async block with a direct Result-shaped tail is joined with a single ? and its remaining result discarded. The join error and the task's returned error are different layers.",
                "Handle or propagate the task's inner result as well as the join failure. Preserve an explicit policy for best-effort work.",
            );
        }

        if let (Some(publication), Some(mutation)) =
            (event_publication(first), fallible_mutation(second))
            && publication.argument == mutation.argument
            && publication.receiver != mutation.receiver
        {
            self.add(
                line, RUST_EVENT_BEFORE_MUTATION, "Event Published Before Related Mutation", super::Severity::Medium,
                "A direct fallible publication on an event-shaped receiver precedes a mutation-shaped call on a different receiver with the same named argument.",
                "Verify whether the event announces committed state or is a deliberate command/precondition. Use the owner transaction/outbox contract for committed-state events.",
            );
        }

        if let (Some(previous), Some(next)) = (event_publication(first), event_publication(second))
            && previous == next
        {
            self.add(
                line, RUST_REPEATED_EVENT_PUBLICATION, "Adjacent Identical Event Publications", super::Severity::High,
                "Two adjacent fallible event publications have identical simple receiver, method, argument and await shape.",
                "Verify delivery and idempotency contracts. Remove accidental duplicate publication or explicitly document intentional repeated delivery.",
            );
        }

        if let (Some(invalidation), Some(mutation)) =
            (cache_invalidation(first), fallible_mutation(second))
            && invalidation.argument == mutation.argument
            && invalidation.receiver != mutation.receiver
        {
            self.add(
                line, RUST_CACHE_INVALIDATION_BEFORE_MUTATION, "Cache Invalidated Before Related Mutation", super::Severity::Medium,
                "A cache-named receiver invalidates, evicts or removes a named key immediately before a fallible mutation using that name on a different receiver.",
                "Verify whether a reader can refill the cache with old state before the mutation completes. Follow the owner's post-commit invalidation or versioning contract; deliberate pre-invalidation can be valid.",
            );
        }

        if let Some((cached, value)) = local_binding(first)
            && let Some(lookup) = cached_lookup(value)
            && lookup.argument != cached
            && lookup.receiver != Some(cached)
            && fallible_mutation(second).is_some_and(|call| {
                call.argument == lookup.argument
                    && call.receiver != lookup.receiver
                    && call.receiver != Some(cached)
            })
            && let Some(exit) = third
            && returned_ok_name(exit) == Some(cached)
        {
            self.add(
                exit.span().start().line, RUST_CACHED_PRE_MUTATION_RETURNED, "Cached Value Returned After Related Mutation", super::Severity::Medium,
                "A named cached lookup is followed by a fallible mutation on another receiver using the same named key, then the original cached value is returned as Ok.",
                "Verify predecessor versus successor semantics and freshness. Return the authoritative updated value when the contract requires it.",
            );
        }

        if let Some(receiver) = finalized_resource(first)
            && resource_reused(second, receiver)
        {
            self.add(
                line, RUST_RESOURCE_USED_AFTER_CLOSE, "Resource-Like Receiver Used After Close", super::Severity::High,
                "A conventionally named resource receiver is closed with error propagation and immediately reused for a fallible read/write/send-like call.",
                "Verify the resource type and close semantics. Reopen or acquire a new resource before use unless the API explicitly permits reuse.",
            );
        }

        if let (Some((collection, grows)), Some((counter, increases))) =
            (collection_direction(first), counter_direction(second))
            && grows != increases
            && collection_count(collection, counter)
        {
            self.add(
                line, RUST_COLLECTION_COUNTER_DIRECTION, "Collection and Named Counter Move in Opposite Directions", super::Severity::Medium,
                "A push or remove on a conventionally named collection is followed by an opposite +/-= 1 update of its corresponding named counter.",
                "Verify whether the counter measures collection size or an inverse quantity. Keep size-derived counters synchronized with actual successful changes.",
            );
        }
    }

    fn check_data_sequence(&mut self, first: &Stmt, second: &Stmt) {
        let line = second.span().start().line;
        if let Some(binding) = mutation_binding(first)
            && zero_rows_guard(second) == Some(binding)
        {
            self.add(
                line, RUST_ZERO_AFFECTED_ROWS_SUCCESS, "Zero Affected Rows Reported as Success", super::Severity::Medium,
                "A propagated mutation result is followed by an explicit zero rows_affected guard returning Ok(()). No changed row is required on this path.",
                "Verify whether zero rows means not found, stale version, denied scope or an intentional idempotent no-op. Preserve that distinction in the owner contract.",
            );
        }

        if let Some(receiver) = discarded_filter(first)
            && executed_query(second) == Some(receiver)
        {
            self.add(
                line, RUST_FILTERED_QUERY_NOT_EXECUTED, "Original Query Executed Instead of Filtered Clone", super::Severity::High,
                "A query-like name is cloned and filtered into a distinct binding, but the next statement executes the original query rather than the filtered binding.",
                "Verify whether the filter is required for the executed query, particularly tenant, authorization or pagination constraints. Keep intentional independent queries explicit.",
            );
        }

        if let Some((encoded, value)) = local_binding(first)
            && json_string_source(value).is_some()
            && let Some((_, encoded_again)) = local_binding(second)
            && json_string_source(encoded_again).and_then(name) == Some(encoded)
        {
            self.add(
                line, RUST_JSON_STRING_DOUBLE_ENCODING, "Serialized JSON String Encoded Again", super::Severity::Medium,
                "A string produced by qualified serde_json serialization is immediately serialized again as the next binding's input. This normally creates a quoted and escaped JSON string rather than the original JSON document.",
                "Check the wire/storage schema. Serialize once unless the consumer deliberately expects JSON text inside a JSON string.",
            );
        }

        if successful_exit(second)
            && let Some(value) =
                discarded(first).or_else(|| local_binding(first).map(|(_, value)| value))
            && rows_affected_receiver(value).is_some()
        {
            self.add(
                line, RUST_AFFECTED_ROWS_DISCARDED, "Affected Row Count Ignored Before Success", super::Severity::Medium,
                "A direct rows_affected field or method result is discarded or bound immediately before returning Ok(()), without inspecting the count.",
                "Verify the required affected-row cardinality and distinguish stale/missing targets from successful writes where the contract requires it.",
            );
        }
    }

    fn check_patch_assignment(&mut self, statement: &Stmt) {
        let Stmt::Expr(Expr::Assign(assign), Some(_)) = statement else {
            return;
        };
        if !assign.attrs.is_empty() {
            return;
        }
        if let (Some((target, field)), Some((source, patch_field))) = (
            field_name(&assign.left),
            patch_default_source(&assign.right),
        ) && target != source
            && field == patch_field
            && data_field(field)
            && matches!(
                target.to_string().as_str(),
                "existing" | "current" | "entity" | "model" | "record"
            )
        {
            self.add(
                statement.span().start().line, RUST_PATCH_ABSENCE_DEFAULT_OVERWRITE, "Patch Absence Overwrites Existing Field With Default", super::Severity::Medium,
                "An existing-object field is assigned from the corresponding patch/input field using an empty/default fallback. Missing input can replace the stored value rather than leave it unchanged.",
                "Verify the update contract, including omitted versus explicitly cleared fields. Preserve existing data on absence when patch semantics require it.",
            );
        }
    }

    fn check_version_guard(&mut self, item: &ExprIf) {
        if !item.attrs.is_empty() || item.else_branch.is_some() {
            return;
        }
        let Some(error) =
            direct_return(&item.then_branch).and_then(|value| constructor_argument(value, "Err"))
        else {
            return;
        };
        let Expr::Binary(compare) = strip_parens(&item.cond) else {
            return;
        };
        if !compare.attrs.is_empty()
            || !matches!(&compare.op, BinOp::Eq(_))
            || !conflict_error(error)
        {
            return;
        }
        if matching_version_kind(&compare.left, &compare.right)
            && ((expected_version(&compare.left) && current_version(&compare.right))
                || (expected_version(&compare.right) && current_version(&compare.left)))
        {
            self.add(
                item.span().start().line, RUST_VERSION_CONFLICT_ON_EQUALITY, "Matching Version Rejected as Conflict", super::Severity::High,
                "A direct equality comparison of expected and current version/revision returns a conflict-shaped error when they match.",
                "Verify optimistic concurrency polarity and the owner contract. A conventional equality check should permit the matching version and reject mismatches.",
            );
        }
    }

    pub(super) fn check_logic_block(&mut self, block: &Block) {
        for (index, pair) in block.stmts.windows(2).enumerate() {
            if pair.iter().any(super::conditional_statement) {
                continue;
            }
            let third = block
                .stmts
                .get(index + 2)
                .filter(|stmt| !super::conditional_statement(stmt));
            self.check_flow_pair(&pair[0], &pair[1]);
            self.check_effect_pair(&pair[0], &pair[1]);
            self.check_data_sequence(&pair[0], &pair[1]);
            self.check_async_state_sequence(&pair[0], &pair[1], third);
            self.check_domain_sequence(&pair[0], &pair[1]);
            self.check_invariant_sequence(&pair[0], &pair[1], third);
            self.check_stale_validation(&pair[0], &pair[1], &block.stmts[index + 2..]);
            self.check_literal_gap(&pair[0], &block.stmts[index + 1..]);
            if let (Some((first, value)), Some((second, replacement))) =
                (local_binding(&pair[0]), local_binding(&pair[1]))
                && first == second
                && config_field(value)
                && literal(replacement)
            {
                self.add(
                    pair[1].span().start().line, RUST_CONFIG_SHADOWED_BY_LITERAL, "Configuration Read Shadowed by Literal", super::Severity::Medium,
                    "A direct config or settings field read is immediately shadowed by a literal binding of the same name.",
                    "Verify configuration precedence. Keep intentional fixed policy explicit rather than silently replacing an owner setting.",
                );
            }
            if let (Some((first, _)), Some((second, _))) =
                (literal_assignment(&pair[0]), literal_assignment(&pair[1]))
                && first == second
            {
                self.add(
                    pair[1].span().start().line, RUST_IMMEDIATE_STATE_OVERWRITE, "Adjacent Literal Assignments to Same Name", super::Severity::Medium,
                    "Two adjacent assignments overwrite the same simple name with literals, with no intervening statement to observe the first assignment.",
                    "Check transition ordering and whether the first assignment or an intermediate effect is missing. This is not a state-machine proof.",
                );
            }
        }
    }
}
