//! The AI owner selects one of two Db-backed AiResult reads and immediately
//! formats the same joined failure. No general alias or data-flow analysis.
use super::{
    Symbols, admitted_graphql_context, ai_management_result, binding, direct, ident, path_matches,
    raw_argument, sink_call,
};
use crate::syntax::conditional_attributes;
use syn::spanned::Spanned;
use syn::{Expr, Pat, Stmt};

fn method<'a>(expr: &'a Expr, name: &str, arity: usize) -> Option<&'a syn::ExprMethodCall> {
    let Expr::MethodCall(call) = direct(expr)? else {
        return None;
    };
    (call.method == name && call.args.len() == arity && call.turbofish.is_none()).then_some(call)
}

fn assignment_call<'a>(expr: &'a Expr, name: &str) -> Option<&'a syn::ExprCall> {
    // Only value-producing branches, not return, deferred or multi-statement
    // blocks. Reuse the admitted AI management calls and arity contract.
    let expr = match expr {
        Expr::Block(block) if block.label.is_none() && !conditional_attributes(&block.attrs) => {
            let [Stmt::Expr(tail, None)] = block.block.stmts.as_slice() else {
                return None;
            };
            tail
        }
        other => other,
    };
    let Expr::Await(wait) = expr else { return None };
    if !ai_management_result(expr) {
        return None;
    }
    let Expr::Call(call) = direct(&wait.base)? else {
        return None;
    };
    let Expr::Path(path) = direct(&call.func)? else {
        return None;
    };
    path_matches(&path.path, &["crate", "AiManagementService", name]).then_some(call)
}

fn assignment_join(statement: &Stmt) -> Option<&syn::Ident> {
    let Stmt::Local(local) = statement else {
        return None;
    };
    let name = binding(&local.pat)?;
    let init = local.init.as_ref()?;
    if conditional_attributes(&local.attrs) || init.diverge.is_some() {
        return None;
    }
    let Expr::Match(selection) = direct(&init.expr)? else {
        return None;
    };
    if !ident(&selection.expr).is_some_and(|name| name == "agent_principal_id") {
        return None;
    }
    let [some, none] = selection.arms.as_slice() else {
        return None;
    };
    let Pat::TupleStruct(pattern) = &some.pat else {
        return None;
    };
    if conditional_attributes(&some.attrs)
        || conditional_attributes(&none.attrs)
        || conditional_attributes(&pattern.attrs)
        || pattern.qself.is_some()
        || !pattern.path.is_ident("Some")
        || pattern.elems.len() != 1
        || !(binding(&none.pat).is_some_and(|name| name == "None")
            || matches!(&none.pat, Pat::Path(path) if path.qself.is_none()
                && path.path.is_ident("None") && !conditional_attributes(&path.attrs)))
    {
        return None;
    }
    let principal = pattern.elems.first().and_then(binding)?;
    let specific = assignment_call(&some.body, "list_agent_model_assignments")?;
    let all = assignment_call(&none.body, "list_tenant_agent_model_assignments")?;
    (specific.args.get(2).and_then(ident) == Some(principal) && all.args.len() == 2).then_some(name)
}

pub(super) fn scan(
    sig: &syn::Signature,
    block: &syn::Block,
    imported_context: bool,
    symbols: &Symbols,
) -> Option<usize> {
    if sig.ident != "ai_agent_model_assignments"
        || sig.inputs.len() != 3
        || !admitted_graphql_context(sig, imported_context)
        || !matches!(sig.inputs.last(), Some(syn::FnArg::Typed(arg))
            if !conditional_attributes(&arg.attrs)
                && binding(&arg.pat).is_some_and(|name| name == "agent_principal_id"))
    {
        return None;
    }
    // The result must be consumed by the immediately adjacent returned Ok,
    // with the current fixed success-value collection chain.
    let [.., statement, Stmt::Expr(tail, None)] = block.stmts.as_slice() else {
        return None;
    };
    let assignments = assignment_join(statement)?;
    let Expr::Call(ok) = direct(tail)? else {
        return None;
    };
    if !direct(&ok.func)
        .and_then(ident)
        .is_some_and(|name| name == "Ok")
        || ok.args.len() != 1
    {
        return None;
    }
    let collect = method(&ok.args[0], "collect", 0)?;
    let convert = method(&collect.receiver, "map", 1)?;
    if !matches!(direct(&convert.args[0]), Some(Expr::Path(path))
        if path.qself.is_none() && path_matches(&path.path, &["Into", "into"]))
    {
        return None;
    }
    let iterator = method(&convert.receiver, "into_iter", 0)?;
    let Expr::Try(propagate) = direct(&iterator.receiver)? else {
        return None;
    };
    let map = method(&propagate.expr, "map_err", 1)?;
    if direct(&map.receiver).and_then(ident) != Some(assignments) {
        return None;
    }
    let Expr::Closure(closure) = direct(&map.args[0])? else {
        return None;
    };
    if closure.asyncness.is_some() || closure.inputs.len() != 1 {
        return None;
    }
    let error = closure.inputs.first().and_then(binding)?;
    let sink = sink_call(&closure.body)?;
    (symbols.sink(sink).is_some()
        && sink
            .args
            .first()
            .is_some_and(|arg| raw_argument(arg, error)))
    .then_some(sink.span().start().line)
}
