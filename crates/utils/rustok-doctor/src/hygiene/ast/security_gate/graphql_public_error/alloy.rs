//! Selected Alloy storage and execution-log methods expose ScriptResult;
//! unlike AlloyAuthoringError and cron review errors, ScriptError::Storage
//! retains its backing diagnostic in Display. This is not general def-use.
use super::{admitted_graphql_context, binding, direct, ident, imports, path_matches};
use crate::syntax::conditional_attributes;
use syn::visit::{self, Visit};
use syn::{Expr, Item, Stmt};

pub(super) struct Imports {
    runtime: bool,
    context: bool,
}

impl Imports {
    pub(super) fn from_file(file: &syn::File) -> Self {
        let imported = |path: &[&str]| {
            file.items.iter().any(|item| {
                matches!(item, Item::Use(item)
                if !conditional_attributes(&item.attrs) && imports(&item.tree, path))
            })
        };
        Self {
            runtime: imported(&["super", "runtime_from_graphql_ctx"]),
            context: imported(&["async_graphql", "Context"]),
        }
    }
}

// A visible single immutable owner binding is required. An ambiguous
// nested/local binding or macro reference invalidates that owner proof.
struct Shadows<'a> {
    root: &'a syn::Ident,
    found: bool,
}

impl<'ast> Visit<'ast> for Shadows<'_> {
    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        self.found |= pat.ident == *self.root || pat.ident == "ctx";
        visit::visit_pat_ident(self, pat);
    }
    fn visit_item(&mut self, _: &'ast Item) {
        self.found = true;
    }
    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        let mut pending = vec![mac.tokens.clone().into_iter()];
        while let Some(iter) = pending.last_mut() {
            match iter.next() {
                Some(proc_macro2::TokenTree::Ident(name))
                    if name == *self.root || name == "ctx" =>
                {
                    self.found = true;
                    return;
                }
                Some(proc_macro2::TokenTree::Group(group)) => {
                    pending.push(group.stream().into_iter())
                }
                Some(_) => {}
                None => {
                    pending.pop();
                }
            }
        }
    }
}

fn runtime_binding(statement: &Stmt, imported: bool) -> Option<&syn::Ident> {
    let Stmt::Local(local) = statement else {
        return None;
    };
    let name = binding(&local.pat)?;
    let init = local.init.as_ref()?;
    if conditional_attributes(&local.attrs) || init.diverge.is_some() {
        return None;
    }
    let Some(Expr::Try(propagate)) = direct(&init.expr) else {
        return None;
    };
    let Some(Expr::Call(call)) = direct(&propagate.expr) else {
        return None;
    };
    let Some(Expr::Path(path)) = direct(&call.func) else {
        return None;
    };
    (path.qself.is_none()
        && ((imported && path.path.is_ident("runtime_from_graphql_ctx"))
            || path_matches(&path.path, &["super", "runtime_from_graphql_ctx"]))
        && call.args.len() == 1
        && call
            .args
            .first()
            .and_then(ident)
            .is_some_and(|name| name == "ctx"))
    .then_some(name)
}

pub(super) fn root<'a>(
    imports: &Imports,
    sig: &syn::Signature,
    block: &'a syn::Block,
) -> Option<(usize, &'a syn::Ident)> {
    if !admitted_graphql_context(sig, imports.context) {
        return None;
    }
    let mut bindings = block.stmts.iter().enumerate().filter_map(|(index, stmt)| {
        runtime_binding(stmt, imports.runtime).map(|name| (index, name))
    });
    let (index, name) = bindings.next()?;
    if bindings.next().is_some() {
        return None;
    }
    let mut shadow = Shadows {
        root: name,
        found: false,
    };
    for (current, stmt) in block.stmts.iter().enumerate() {
        if current != index {
            shadow.visit_stmt(stmt);
            if shadow.found {
                return None;
            }
        }
    }
    Some((index, name))
}

fn awaited_result(expr: &Expr, root: &syn::Ident) -> bool {
    let Some(Expr::Await(wait)) = direct(expr) else {
        return false;
    };
    let Some(Expr::MethodCall(call)) = direct(&wait.base) else {
        return false;
    };
    let Some(Expr::Field(field)) = direct(&call.receiver) else {
        return false;
    };
    let syn::Member::Named(member) = &field.member else {
        return false;
    };
    if ident(&field.base) != Some(root) || call.turbofish.is_some() {
        return false;
    }
    let arity = match (
        member.to_string().as_str(),
        call.method.to_string().as_str(),
    ) {
        (
            "storage",
            "get"
            | "get_by_name"
            | "delete"
            | "save"
            | "review"
            | "get_deleted_evidence_retention"
            | "update_deleted_evidence_retention",
        ) => 1,
        ("storage", "list_reviews") => 2,
        ("storage", "find_paginated") => 3,
        ("execution_log", "count_recent_for_tenant") => 1,
        ("execution_log", "count_for_script_for_tenant" | "list_recent_for_tenant") => 2,
        ("execution_log", "list_for_script_for_tenant" | "list_recent_for_tenant_paginated") => 3,
        ("execution_log", "list_for_script_for_tenant_paginated") => 4,
        _ => return false,
    };
    call.args.len() == arity
}

pub(super) fn result(expr: &Expr, root: &syn::Ident) -> bool {
    if awaited_result(expr, root) {
        return true;
    }
    match direct(expr) {
        // Result::map transforms the success value, not ScriptError.
        Some(Expr::MethodCall(call))
            if call.method == "map" && call.args.len() == 1 && call.turbofish.is_none() =>
        {
            awaited_result(&call.receiver, root)
        }
        // The execution-history resolver selects one direct storage read
        // in each arm. Do not follow aliases or unknown branch results.
        Some(Expr::Match(selection)) if selection.arms.len() == 2 => {
            selection.arms.iter().all(|arm| {
                arm.attrs.is_empty()
                    && !matches!(&arm.pat, syn::Pat::Guard(_))
                    && awaited_result(&arm.body, root)
            })
        }
        _ => false,
    }
}
