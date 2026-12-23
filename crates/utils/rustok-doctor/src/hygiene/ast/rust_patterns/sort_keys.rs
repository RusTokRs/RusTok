//! One private file-root string-producing helper at a direct sort statement.
//! No transitive calls, arbitrary callback resolution or name-based costs.
use super::{
    conditional_expression, local_path_name, path_matches, plain_binding, string_key_component,
    strip_parens,
};
use std::collections::{BTreeMap, BTreeSet};
use syn::visit::{self, Visit};
use syn::{Expr, FnArg, GenericParam, Item, Member, Pat, ReturnType, Signature, Stmt, Type};

fn string_type(ty: &Type) -> bool {
    matches!(ty, Type::Path(path)
        if path.qself.is_none() && path_matches(&path.path, &["String", "std::string::String", "alloc::string::String"]))
}

fn allocating_helper(item: &syn::ItemFn) -> bool {
    let sig = &item.sig;
    if !item.attrs.is_empty()
        || !matches!(item.vis, syn::Visibility::Inherited)
        || sig.asyncness.is_some()
        || sig.constness.is_some()
        || !matches!(sig.safety, syn::Safety::Default)
        || sig.abi.is_some()
        || sig.variadic.is_some()
        || !sig.generics.params.is_empty()
        || sig.generics.where_clause.is_some()
        || sig.inputs.len() != 1
    {
        return false;
    }
    let Some(FnArg::Typed(arg)) = sig.inputs.first() else {
        return false;
    };
    let Some(binding) = plain_binding(&arg.pat) else {
        return false;
    };
    if !arg.attrs.is_empty()
        || !matches!(&*arg.ty, Type::Reference(reference) if reference.mutability.is_none())
    {
        return false;
    }
    let [Stmt::Expr(tail, None)] = item.block.stmts.as_slice() else {
        return false;
    };
    let ReturnType::Type(_, output) = &sig.output else {
        return false;
    };
    if string_type(output) {
        return string_key_component(tail, binding).is_some();
    }
    let (Type::Tuple(types), Expr::Tuple(tuple)) = (output.as_ref(), strip_parens(tail)) else {
        return false;
    };
    tuple.attrs.is_empty()
        && tuple.elems.len() == types.elems.len()
        && tuple.elems.len() <= 8
        && tuple
            .elems
            .iter()
            .zip(&types.elems)
            .any(|(expr, ty)| string_type(ty) && string_key_component(expr, binding).is_some())
}

struct Shadowed<'a> {
    helpers: &'a BTreeSet<syn::Ident>,
    names: BTreeSet<syn::Ident>,
    unknown: bool,
}

impl<'ast> Visit<'ast> for Shadowed<'_> {
    fn visit_pat_ident(&mut self, binding: &'ast syn::PatIdent) {
        if self.helpers.contains(&binding.ident) {
            self.names.insert(binding.ident.clone());
        }
        visit::visit_pat_ident(self, binding);
    }

    fn visit_pat(&mut self, pat: &'ast Pat) {
        if matches!(pat, Pat::Macro(_)) {
            self.unknown = true;
        } else {
            visit::visit_pat(self, pat);
        }
    }
}

fn signature_names<'a>(
    sig: &Signature,
    outer: Option<&syn::Generics>,
    helpers: &'a BTreeSet<syn::Ident>,
) -> Shadowed<'a> {
    let mut result = Shadowed {
        helpers,
        names: BTreeSet::new(),
        unknown: false,
    };
    for generic in sig
        .generics
        .params
        .iter()
        .chain(outer.into_iter().flat_map(|g| &g.params))
    {
        match generic {
            GenericParam::Type(param) => {
                if helpers.contains(&param.ident) {
                    result.names.insert(param.ident.clone());
                }
            }
            GenericParam::Const(param) => {
                if helpers.contains(&param.ident) {
                    result.names.insert(param.ident.clone());
                }
            }
            GenericParam::Lifetime(_) => {}
        }
    }
    for arg in &sig.inputs {
        if let FnArg::Typed(arg) = arg {
            result.visit_pat(&arg.pat);
        }
    }
    result
}

fn called_helper(expression: &Expr) -> Option<&syn::Ident> {
    if let Some(helper) = local_path_name(expression) {
        return Some(helper);
    }
    let Expr::Closure(closure) = strip_parens(expression) else {
        return None;
    };
    if !closure.attrs.is_empty()
        || closure.asyncness.is_some()
        || closure.capture.is_some()
        || closure.constness.is_some()
        || closure.inputs.len() != 1
    {
        return None;
    }
    let outer = plain_binding(closure.inputs.first()?)?;
    let Expr::Call(call) = strip_parens(&closure.body) else {
        return None;
    };
    if !call.attrs.is_empty() || call.args.len() != 1 {
        return None;
    }
    let helper = local_path_name(&call.func)?;
    if helper == outer {
        return None;
    }
    let argument = strip_parens(call.args.first()?);
    if local_path_name(argument) == Some(outer) {
        return Some(helper);
    }
    let Expr::Reference(reference) = argument else {
        return None;
    };
    let Expr::Field(field) = strip_parens(&reference.expr) else {
        return None;
    };
    (reference.attrs.is_empty()
        && reference.mutability.is_none()
        && field.attrs.is_empty()
        && matches!(field.member, Member::Named(_))
        && local_path_name(&field.base) == Some(outer))
    .then_some(helper)
}

fn scan_body(
    block: &syn::Block,
    sig: &Signature,
    outer: Option<&syn::Generics>,
    helpers: &BTreeSet<syn::Ident>,
    output: &mut Vec<usize>,
) {
    // Nested items are visible across the block, even if textually later.
    // A statement macro can introduce a binding; don't guess.
    if block
        .stmts
        .iter()
        .any(|stmt| matches!(stmt, Stmt::Item(_) | Stmt::Macro(_)))
    {
        return;
    }
    let mut shadow = signature_names(sig, outer, helpers);
    for stmt in &block.stmts {
        match stmt {
            Stmt::Local(local) => shadow.visit_pat(&local.pat),
            Stmt::Expr(expr, _) if !shadow.unknown && !conditional_expression(expr) => {
                let Expr::MethodCall(sort) = strip_parens(expr) else {
                    continue;
                };
                if sort.attrs.is_empty()
                    && sort.turbofish.is_none()
                    && sort.args.len() == 1
                    && matches!(
                        sort.method.to_string().as_str(),
                        "sort_by_key" | "sort_unstable_by_key"
                    )
                    && let Some(helper) = sort.args.first().and_then(called_helper)
                    && helpers.contains(helper)
                    && !shadow.names.contains(helper)
                {
                    output.push(sort.method.span().start().line);
                }
            }
            _ => {}
        }
    }
}

pub(super) fn scan(file: &syn::File) -> Vec<usize> {
    // Build the name table only for possible allocating helpers. Files
    // without them pay no binding/body scan or per-function allocation.
    let mut candidates: BTreeMap<_, usize> = file
        .items
        .iter()
        .filter_map(|item| {
            let Item::Fn(function) = item else {
                return None;
            };
            allocating_helper(function).then(|| (function.sig.ident.clone(), 0))
        })
        .collect();
    let mut output = Vec::new();
    if candidates.is_empty() {
        return output;
    }
    for item in &file.items {
        if let Item::Fn(function) = item
            && let Some(count) = candidates.get_mut(&function.sig.ident)
        {
            *count += 1;
        }
    }
    let helpers: BTreeSet<_> = candidates
        .into_iter()
        .filter_map(|(name, count)| (count == 1).then_some(name))
        .collect();
    if helpers.is_empty() {
        return output;
    }
    for item in &file.items {
        match item {
            Item::Fn(function) if !super::is_test_item(&function.attrs) => {
                scan_body(&function.block, &function.sig, None, &helpers, &mut output);
            }
            Item::Impl(item) if !super::is_test_item(&item.attrs) => {
                for member in &item.items {
                    if let syn::ImplItem::Fn(function) = member
                        && !super::is_test_item(&function.attrs)
                    {
                        scan_body(
                            &function.block,
                            &function.sig,
                            Some(&item.generics),
                            &helpers,
                            &mut output,
                        );
                    }
                }
            }
            _ => {}
        }
    }
    output
}
