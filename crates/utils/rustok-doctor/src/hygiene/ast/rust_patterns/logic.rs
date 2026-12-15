use super::{RustPatternVisitor, local_path_name, predicate_method_name, strip_parens};
use crate::catalog::rule::*;
use syn::spanned::Spanned;
use syn::{BinOp, Block, Expr, ExprBinary, ExprIf, Ident, Lit, Pat, Stmt, UnOp};

#[derive(PartialEq, Eq)]
enum Predicate<'a> {
    Name(&'a Ident),
    Equality(&'a Ident, &'a Ident),
}

// Only direct names and ordinary equality comparisons; no calls, field reads,
// indexing, dereferencing, pattern bindings, or inferred arithmetic relations.
fn predicate(expr: &Expr) -> Option<(Predicate<'_>, bool)> {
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
            Some((Predicate::Equality(name(&binary.left)?, name(&binary.right)?), positive))
        }
        _ => None,
    }
}

fn name(expr: &Expr) -> Option<&Ident> {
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
    let [Stmt::Expr(Expr::Return(ret), _)] = block.stmts.as_slice() else {
        return None;
    };
    if !ret.attrs.is_empty() {
        return None;
    }
    ret.expr.as_deref()
}

fn result_constructor(expr: &Expr, constructor: &str) -> bool {
    let Expr::Call(call) = strip_parens(expr) else {
        return false;
    };
    if !call.attrs.is_empty() || call.args.len() != 1 {
        return false;
    }
    let Expr::Path(path) = strip_parens(&call.func) else {
        return false;
    };
    if path.qself.is_some() || !path.path.is_ident(constructor) {
        return false;
    }
    constructor != "Ok"
        || matches!(call.args.first().map(strip_parens), Some(Expr::Tuple(tuple)) if tuple.elems.is_empty() && tuple.attrs.is_empty())
}

fn literal(expr: &Expr) -> bool {
    matches!(strip_parens(expr), Expr::Lit(value) if value.attrs.is_empty() && matches!(&value.lit, Lit::Bool(_) | Lit::Int(_) | Lit::Float(_) | Lit::Str(_) | Lit::Char(_) | Lit::Byte(_)))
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
        Pat::Type(typed) => typed.pat.as_ref(),
        pattern => pattern,
    };
    let Pat::Ident(binding) = pattern else {
        return None;
    };
    let init = local.init.as_ref()?;
    if binding.by_ref.is_some() || binding.subpat.is_some() || init.diverge.is_some() {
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

// Track only one simple argument and a simple receiver or unqualified function.
// In particular, do not compare arbitrary expressions that can execute code.
fn simple_call(expr: &Expr) -> Option<SimpleCall<'_>> {
    match strip_parens(expr) {
        Expr::Await(awaited) if awaited.attrs.is_empty() => {
            let mut call = simple_call(&awaited.base)?;
            if call.awaited {
                return None;
            }
            call.awaited = true;
            Some(call)
        }
        Expr::MethodCall(call)
            if call.attrs.is_empty() && call.turbofish.is_none() && call.args.len() == 1 =>
        {
            Some(SimpleCall {
                receiver: Some(name(&call.receiver)?),
                method: &call.method,
                argument: name(call.args.first()?)?,
                awaited: false,
            })
        }
        Expr::Call(call) if call.attrs.is_empty() && call.args.len() == 1 => {
            Some(SimpleCall {
                receiver: None,
                method: name(&call.func)?,
                argument: name(call.args.first()?)?,
                awaited: false,
            })
        }
        _ => None,
    }
}

fn mutation_name(method: &Ident) -> bool {
    let method = method.to_string();
    ["save", "insert", "update", "delete", "remove", "persist"]
        .iter()
        .any(|prefix| method == *prefix || method.strip_prefix(*prefix).is_some_and(|suffix| suffix.starts_with('_')))
}

fn admission_name(method: &Ident) -> bool {
    let method = method.to_string();
    ["authorize", "is_authorized", "can_access", "has_permission"]
        .iter()
        .any(|prefix| method == *prefix || method.strip_prefix(*prefix).is_some_and(|suffix| suffix.starts_with('_')))
}

fn fallible_mutation(statement: &Stmt) -> Option<SimpleCall<'_>> {
    let Stmt::Expr(expr, Some(_)) = statement else {
        return None;
    };
    let Expr::Try(tried) = strip_parens(expr) else {
        return None;
    };
    if !tried.attrs.is_empty() {
        return None;
    }
    let call = simple_call(&tried.expr)?;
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
    if !check.attrs.is_empty() || !check.args.is_empty() || check.turbofish.is_some()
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
    if !call.attrs.is_empty() || call.turbofish.is_some()
        || !(call.method == "unwrap" && call.args.is_empty()
            || call.method == "expect" && call.args.len() == 1
                && matches!(call.args.first().map(strip_parens), Some(Expr::Lit(lit)) if lit.attrs.is_empty() && matches!(&lit.lit, Lit::Str(_))))
    {
        return None;
    }
    name(&call.receiver)
}

fn successful_exit(statement: &Stmt) -> bool {
    match statement {
        Stmt::Expr(Expr::Return(ret), _) if ret.attrs.is_empty() =>
            ret.expr.as_deref().is_some_and(|expr| result_constructor(expr, "Ok")),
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


impl RustPatternVisitor<'_> {
    pub(super) fn check_logic_binary(&mut self, item: &ExprBinary) {
        if !item.attrs.is_empty() {
            return;
        }
        let line = item.span().start().line;
        if matches!(&item.op, BinOp::Eq(_) | BinOp::Ne(_) | BinOp::Lt(_) | BinOp::Le(_) | BinOp::Gt(_) | BinOp::Ge(_))
            && name(&item.left).is_some()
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
        let line = item.span().start().line;
        if let Some((_, otherwise)) = &item.else_branch {
            match strip_parens(otherwise) {
                Expr::If(next) if next.attrs.is_empty() => {
                    if let (Some(first), Some(second)) = (predicate(&item.cond), predicate(&next.cond))
                        && first == second
                    {
                        self.add(
                            next.span().start().line, RUST_REPEATED_CONDITION, "Repeated Else-If Condition", super::Severity::Medium,
                            "An adjacent else-if repeats the previous simple predicate after it failed.",
                            "Check whether the second branch should use another condition. Preserve intentional custom comparison behavior.",
                        );
                    }
                }
                Expr::Block(other) if other.attrs.is_empty() && other.label.is_none()
                    && predicate(&item.cond).is_some() => {
                    if tail_name(&item.then_branch).is_some()
                        && tail_name(&item.then_branch) == tail_name(&other.block)
                    {
                        self.add(
                            line, RUST_IDENTICAL_VALUE_BRANCHES, "Conditional Branches Return Same Name", super::Severity::Medium,
                            "Both branches return the same simple name with no other visible statements.",
                            "Verify whether branch-specific behavior is missing. Preserve evaluation of the condition and ownership effects.",
                        );
                    }
                }
                _ => {}
            }
        }
        let Expr::MethodCall(check) = strip_parens(&item.cond) else {
            return;
        };
        if !check.attrs.is_empty() || !check.args.is_empty() || check.turbofish.is_some()
            || name(&check.receiver).is_none()
        {
            return;
        }
        if let Some(result) = direct_return(&item.then_branch)
            && ((check.method == "is_err" && result_constructor(result, "Ok"))
                || (check.method == "is_ok" && result_constructor(result, "Err")))
        {
            self.add(
                line, RUST_INVERTED_RESULT_GUARD, "Result Guard Returns Opposite Outcome", super::Severity::High,
                "A direct is_err guard returns Ok(()) or an is_ok guard returns Err. The visible return reverses the conventional result status.",
                "Verify the owner contract and polarity. Preserve deliberate recovery, compensation, or error translation; otherwise propagate the correct outcome.",
            );
        }
    }

    pub(super) fn check_logic_statement(&mut self, statement: &Stmt) {
        let Some(expr) = discarded(statement) else {
            return;
        };
        let line = expr.span().start().line;
        if call_name(expr).is_some_and(|method| predicate_method_name(&method.to_string())) {
            self.add(
                line, RUST_IGNORED_VALIDATION_RESULT, "Validation-Like Call Result Discarded", super::Severity::High,
                "A validation- or admission-shaped call is used as a statement or assigned to a wildcard, without visible propagation or inspection of its result.",
                "Verify the actual return contract. Propagate errors or enforce the boolean decision; retain intentional unit-returning or side-effect-only validation.",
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


    fn check_flow_pair(&mut self, first: &Stmt, second: &Stmt) {
        let line = second.span().start().line;
        let overwritten = local_binding(first).zip(local_binding(second))
            .or_else(|| assignment(first).zip(assignment(second)))
            .or_else(|| local_binding(first).zip(assignment(second)));
        if let Some(((original, value), (replacement, new_value))) = overwritten
            && original == replacement && arithmetic(value) && literal(new_value)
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
                self.add(
                    line, RUST_VALIDATION_BEFORE_SUCCESS, "Named Validation Result Before Unconditional Success", super::Severity::High,
                    "A validation-like result is bound to a name immediately before returning Ok(()), without inspecting or propagating it.",
                    "Review the actual validation contract. Enforce the returned decision or propagate its error; retain intentional unit-returning validation and explicitly justified success policies.",
                );
            }
            if let Some(value) = discarded(first).or_else(|| local_binding(first).map(|(_, value)| value))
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
            && admission_name(guard.method) && guard.argument != operation.argument
        {
            self.add(
                line, RUST_GUARD_TARGET_MISMATCH, "Admission Check and Mutation Use Different Names", super::Severity::High,
                "A rejecting authorization-like guard checks one simple argument, but the immediately following mutation uses a different one.",
                "Verify that the admission decision covers the actual mutation target and tenant/scope. An actor, parent or capability may deliberately differ from the target; names alone cannot prove a bypass.",
            );
        }

        if let (Some(checked), Some(consumed)) = (checked_receiver(first), unwrapped_receiver(second))
            && checked != consumed
        {
            self.add(
                line, RUST_GUARD_TARGET_MISMATCH, "Guard and Unwrap Use Different Names", super::Severity::Medium,
                "An early rejection guard checks one named Option/Result-like receiver, but the next unwrap or expect consumes a different receiver.",
                "Verify which value the guard is meant to protect. Use the matching checked value or establish an independent invariant for the consumed receiver.",
            );
        }

        if let Some(operation) = fallible_mutation(first)
            && let Some(guard) = negative_validation(second)
            && operation.argument == guard.argument
        {
            self.add(
                line, RUST_MUTATION_BEFORE_VALIDATION, "Mutation Precedes Rejecting Validation", super::Severity::High,
                "A mutation-shaped call propagates its own error before a rejecting validation/admission guard checks the same simple argument.",
                "Verify whether this check is a precondition or postcondition. Enforce preconditions before side effects; for postconditions preserve transactional rollback or explicit recovery.",
            );
        }

        if let (Some(first_call), Some(second_call)) = (fallible_mutation(first), fallible_mutation(second))
            && first_call == second_call
        {
            self.add(
                line, RUST_REPEATED_MUTATION, "Adjacent Identical Mutation Calls", super::Severity::High,
                "Two adjacent fallible mutation-shaped calls use the same syntactic function or receiver, method and simple argument.",
                "Check whether the second effect is accidental. Preserve deliberate idempotent retries, repeated writes and operation-specific semantics.",
            );
        }
    }

    pub(super) fn check_logic_block(&mut self, block: &Block) {
        for pair in block.stmts.windows(2) {
            self.check_flow_pair(&pair[0], &pair[1]);
            if let (Some((first, value)), Some((second, replacement))) =
                (local_binding(&pair[0]), local_binding(&pair[1]))
                && first == second && config_field(value) && literal(replacement)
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
