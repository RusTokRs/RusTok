//! Bounded JSON selection/iteration forms whose materialized input copy is
//! not subsequently consumed as a collection.
use super::{
    conditional_expression, local_path_name, path_matches, plain_binding, single_argument_call,
    strip_parens,
};
use syn::{Expr, ExprMethodCall, GenericArgument, Lit, PathArguments, Stmt, Type};

fn method<'a>(expr: &'a Expr, name: &str, count: usize) -> Option<&'a ExprMethodCall> {
    let Expr::MethodCall(call) = strip_parens(expr) else {
        return None;
    };
    (!conditional_expression(expr)
        && call.attrs.is_empty()
        && call.turbofish.is_none()
        && call.method == name
        && call.args.len() == count)
        .then_some(call)
}

fn closure(expr: &Expr, inputs: usize) -> Option<&syn::ExprClosure> {
    let Expr::Closure(closure) = strip_parens(expr) else {
        return None;
    };
    (closure.attrs.is_empty()
        && closure.asyncness.is_none()
        && closure.constness.is_none()
        && closure.lifetimes.is_none()
        && closure.capture.is_none()
        && matches!(closure.output, syn::ReturnType::Default)
        && closure.inputs.len() == inputs)
        .then_some(closure)
}

fn fallback_clone(argument: &Expr) -> Option<usize> {
    let fallback = method(argument, "unwrap_or_else", 1)?;
    let cloned = method(&fallback.receiver, "cloned", 0)?;
    let get = method(&cloned.receiver, "get", 1)?;
    let Expr::Lit(key) = strip_parens(get.args.first()?) else {
        return None;
    };
    if !key.attrs.is_empty() || !matches!(key.lit, Lit::Str(_)) {
        return None;
    }
    let base = local_path_name(&get.receiver)?;
    let fallback = closure(fallback.args.first()?, 0)?;
    let other = method(&fallback.body, "clone", 0)?;
    (local_path_name(&other.receiver) == Some(base)).then(|| cloned.method.span().start().line)
}

fn decode_argument(expr: &Expr) -> Option<&Expr> {
    if !single_argument_call(expr, &["serde_json::from_value"]) {
        return None;
    }
    let Expr::Call(call) = strip_parens(expr) else {
        return None;
    };
    call.args.first()
}

pub(super) fn selected_clone_decode(expr: &Expr) -> Option<usize> {
    fallback_clone(decode_argument(expr)?)
}

// Exact adjacent named owner followed by its direct consuming decode.
// Do not infer unknown uses, a separated consumer, or aliasing.
pub(super) fn adjacent_selected_decode(block: &syn::Block, index: usize) -> Option<usize> {
    let Stmt::Local(origin) = block.stmts.get(index)? else {
        return None;
    };
    let Stmt::Local(consumer) = block.stmts.get(index.checked_add(1)?)? else {
        return None;
    };
    if !origin.attrs.is_empty() || !consumer.attrs.is_empty() {
        return None;
    }
    let binding = plain_binding(&origin.pat)?;
    let origin = origin.init.as_ref()?;
    let consumer = consumer.init.as_ref()?;
    if origin.diverge.is_some() || consumer.diverge.is_some() {
        return None;
    }
    let line = fallback_clone(&origin.expr)?;
    let expr = match strip_parens(&consumer.expr) {
        Expr::Try(tried) if tried.attrs.is_empty() => tried.expr.as_ref(),
        other => other,
    };
    let result = method(expr, "map_err", 1).or_else(|| method(expr, "ok", 0))?;
    (local_path_name(decode_argument(&result.receiver)?) == Some(binding)).then_some(line)
}

fn json_value_arg(args: &syn::AngleBracketedGenericArguments) -> bool {
    args.args.len() == 1
        && matches!(args.args.first(), Some(GenericArgument::Type(Type::Path(ty)))
            if ty.qself.is_none() && path_matches(&ty.path, &["serde_json::Value"]))
}

fn typed_row_json(expr: &Expr) -> bool {
    let Expr::Try(tried) = strip_parens(expr) else {
        return false;
    };
    let Some(mapped) = method(&tried.expr, "map_err", 1) else {
        return false;
    };
    matches!(strip_parens(&mapped.receiver), Expr::MethodCall(get)
        if get.attrs.is_empty() && get.method == "try_get" && get.args.len() == 2
            && get.turbofish.as_ref().is_some_and(json_value_arg))
}

fn parsed_json(expr: &Expr) -> bool {
    let Some(ok) = method(expr, "ok", 0) else {
        return false;
    };
    let Expr::Call(call) = strip_parens(&ok.receiver) else {
        return false;
    };
    call.attrs.is_empty()
        && call.args.len() == 1
        && matches!(call.func.as_ref(), Expr::Path(path)
            if path.qself.is_none() && path_matches(&path.path, &["serde_json::from_str"])
                && path.path.segments.last().is_some_and(|segment| matches!(&segment.arguments, PathArguments::AngleBracketed(args) if json_value_arg(args))))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ArrayProjection {
    Text,
    Decode,
}

fn projection(filter: &ExprMethodCall) -> Option<ArrayProjection> {
    let consumer = closure(filter.args.first()?, 1)?;
    let binding = plain_binding(consumer.inputs.first()?)?;
    if let Some(map) = method(&consumer.body, "map", 1)
        && let Some(text) = method(&map.receiver, "as_str", 0)
        && local_path_name(&text.receiver) == Some(binding)
        && matches!(strip_parens(map.args.first()?), Expr::Path(path)
        if path.qself.is_none() && path_matches(&path.path, &[
            "ToOwned::to_owned", "std::borrow::ToOwned::to_owned",
            "ToString::to_string", "std::string::ToString::to_string"
        ]))
    {
        return Some(ArrayProjection::Text);
    }
    let Expr::Match(matched) = strip_parens(&consumer.body) else {
        return None;
    };
    (matched.attrs.is_empty() && local_path_name(decode_argument(&matched.expr)?) == Some(binding))
        .then_some(ArrayProjection::Decode)
}

/// Consume only the exact collected projection; a lazy iterator could
/// intentionally require its owned buffer to keep data alive.
pub(super) fn cloned_array_projection(
    collect: &ExprMethodCall,
) -> Option<(usize, ArrayProjection)> {
    if collect.method != "collect" || !collect.attrs.is_empty() || !collect.args.is_empty() {
        return None;
    }
    let filter = method(&collect.receiver, "filter_map", 1)?;
    let projected = projection(filter)?;
    let iter = method(&filter.receiver, "into_iter", 0)?;
    let default = method(&iter.receiver, "unwrap_or_default", 0)?;
    if let Some(cloned) = method(&default.receiver, "cloned", 0) {
        let direct_typed = method(&cloned.receiver, "as_array", 0)
            .is_some_and(|array| typed_row_json(&array.receiver));
        let borrowed_decode = projected == ArrayProjection::Decode
            && method(&cloned.receiver, "and_then", 1).is_some_and(|array| {
                matches!(array.args.first(), Some(Expr::Path(path))
                    if path.qself.is_none() && path_matches(&path.path, &["Value::as_array", "serde_json::Value::as_array"]))
            });
        if direct_typed || borrowed_decode {
            return Some((cloned.method.span().start().line, projected));
        }
    }
    // A parsed JSON value is consumed by the callback, which clones the
    // borrowed array before it drops. The later projection still needs
    // only the strings, not the entire copied JSON array.
    let callback = method(&default.receiver, "and_then", 1)?;
    if projected != ArrayProjection::Text || !parsed_json(&callback.receiver) {
        return None;
    }
    let callback = closure(callback.args.first()?, 1)?;
    let binding = plain_binding(callback.inputs.first()?)?;
    let cloned = method(&callback.body, "cloned", 0)?;
    let array = method(&cloned.receiver, "as_array", 0)?;
    (local_path_name(&array.receiver) == Some(binding))
        .then(|| (cloned.method.span().start().line, projected))
}
