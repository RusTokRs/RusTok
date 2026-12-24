//! Exact BrandPort native admin calls, including the returned command match.
use super::local_service::{Owner, path, raw_call, service_local, statement_expr};
use super::{binding, direct, endpoint, ident, path_matches, raw_message, ssr_block, tail};
use std::collections::BTreeSet;
use syn::{Expr, Item, Pat, Stmt};

fn raw_closure(expr: &Expr) -> bool {
    let Some(Expr::Closure(closure)) = direct(expr) else {
        return false;
    };
    if !closure.attrs.is_empty()
        || closure.asyncness.is_some()
        || closure.constness.is_some()
        || closure.lifetimes.is_some()
        || closure.inputs.len() != 1
        || !matches!(closure.output, syn::ReturnType::Default)
    {
        return false;
    }
    let Some(parameter) = closure.inputs.first().and_then(binding) else {
        return false;
    };
    let Some(Expr::Call(call)) = direct(&closure.body) else {
        return false;
    };
    path(&call.func, &["ServerFnError", "new"])
        && call.args.len() == 1
        && call
            .args
            .first()
            .is_some_and(|arg| raw_message(arg, parameter))
}

fn command_arms(block: &syn::Block) -> Vec<(&[Stmt], &'static str, usize)> {
    let Some(Expr::Match(command)) = tail(block).and_then(direct) else {
        return Vec::new();
    };
    if ident(&command.expr).is_none_or(|name| name != "command") {
        return Vec::new();
    }
    command
        .arms
        .iter()
        .filter_map(|arm| {
            if !arm.attrs.is_empty() {
                return None;
            }
            let Pat::Struct(pattern) = &arm.pat else {
                return None;
            };
            if !pattern.attrs.is_empty()
                || pattern.qself.is_some()
                || pattern
                    .path
                    .segments
                    .iter()
                    .any(|part| !part.arguments.is_empty())
            {
                return None;
            }
            let (method, arity) = if path_matches(&pattern.path, &["BrandAdminCommand", "Create"]) {
                ("create_brand", 2)
            } else if path_matches(&pattern.path, &["BrandAdminCommand", "Update"]) {
                ("update_brand", 3)
            } else if path_matches(&pattern.path, &["BrandAdminCommand", "Delete"]) {
                ("delete_brand", 2)
            } else {
                return None;
            };
            let Expr::Block(body) = arm.body.as_ref() else {
                return None;
            };
            (body.attrs.is_empty() && body.label.is_none()).then_some((
                body.block.stmts.as_slice(),
                method,
                arity,
            ))
        })
        .collect()
}

pub(super) fn lines(file: &syn::File) -> Vec<usize> {
    let mut selected = BTreeSet::new();
    for item in &file.items {
        let Item::Fn(function) = item else { continue };
        if !endpoint(function, false) {
            continue;
        }
        let Some(block) = ssr_block(function) else {
            continue;
        };
        let Some(index) = service_local(block, function, Owner::Brand) else {
            continue;
        };
        for expr in block.stmts[index + 1..].iter().filter_map(statement_expr) {
            if let Some(line) = raw_call(
                expr,
                "service",
                &[("get_brand", 3), ("list_brands", 5)],
                raw_closure,
            ) {
                selected.insert(line);
            }
        }
        for (stmts, method, arity) in command_arms(block) {
            for expr in stmts.iter().filter_map(statement_expr) {
                if let Some(line) = raw_call(expr, "service", &[(method, arity)], raw_closure) {
                    selected.insert(line);
                }
            }
        }
    }
    selected.into_iter().collect()
}
