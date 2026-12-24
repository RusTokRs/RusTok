//! Bounded Leptos HTTP server-function error adapters. Only a visible typed
//! internal error mapper returned by a concrete server endpoint is reviewed.
use super::http_public_error::{direct, raw_message};
use super::public_error_common::error_arm;
use super::{AstFinding, Severity, binding, ident, path_matches};
use crate::catalog::rule::RUST_HTTP_INTERNAL_ERROR_DISCLOSURE;
use crate::syntax::conditional_attributes;
use std::collections::{BTreeMap, BTreeSet};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Attribute, Expr, Item, Meta, Stmt, Token, UseTree};

const RESERVED: &[&str] = &[
    "ServerFnError",
    "Result",
    "server",
    "format",
    "leptos",
    "std",
];

fn prelude_glob(tree: &UseTree) -> bool {
    matches!(tree, UseTree::Path(root) if root.ident == "leptos"
        && matches!(&*root.tree, UseTree::Path(path) if path.ident == "prelude"
            && matches!(&*path.tree, UseTree::Glob(_))))
}

fn imported_names(tree: &UseTree, names: &mut BTreeSet<String>) -> bool {
    match tree {
        UseTree::Path(path) => imported_names(&path.tree, names),
        UseTree::Name(name) if name.ident == "self" => false,
        UseTree::Name(name) => {
            names.insert(name.ident.to_string());
            true
        }
        UseTree::Rename(rename) => {
            names.insert(rename.rename.to_string());
            true
        }
        UseTree::Group(group) => group.items.iter().all(|item| imported_names(item, names)),
        UseTree::Glob(_) => false,
    }
}

fn declared_name(item: &Item) -> Option<&syn::Ident> {
    match item {
        Item::Const(item) => Some(&item.ident),
        Item::Enum(item) => Some(&item.ident),
        Item::ExternCrate(item) => Some(item.rename.as_ref().map_or(&item.ident, |(_, name)| name)),
        Item::Fn(item) => Some(&item.sig.ident),
        Item::Macro(item) => item.ident.as_ref(),
        Item::Mod(item) => Some(&item.ident),
        Item::Static(item) => Some(&item.ident),
        Item::Struct(item) => Some(&item.ident),
        Item::Trait(item) => Some(&item.ident),
        Item::TraitAlias(item) => Some(&item.ident),
        Item::Type(item) => Some(&item.ident),
        Item::Union(item) => Some(&item.ident),
        _ => None,
    }
}

fn ssr_feature(meta: &Meta) -> bool {
    matches!(meta, Meta::NameValue(value) if value.path.is_ident("feature")
        && matches!(&value.value, Expr::Lit(lit) if matches!(&lit.lit, syn::Lit::Str(text) if text.value() == "ssr")))
}

fn ssr_only(attr: &Attribute) -> bool {
    attr.path().is_ident("cfg")
        && attr
            .parse_args::<Meta>()
            .is_ok_and(|meta| ssr_feature(&meta))
}

fn non_ssr_only(attr: &Attribute) -> bool {
    attr.path().is_ident("cfg")
        && matches!(attr.parse_args::<Meta>(),
        Ok(Meta::List(list)) if list.path.is_ident("not")
            && list.parse_args::<Meta>().is_ok_and(|meta| ssr_feature(&meta)))
}

fn default_server(attr: &Attribute) -> bool {
    if !attr.path().is_ident("server") {
        return false;
    }
    let Meta::List(list) = &attr.meta else {
        return matches!(attr.meta, Meta::Path(_));
    };
    let Ok(args) = list.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated) else {
        return false;
    };
    let mut keys = BTreeSet::new();
    args.iter().all(|arg| {
        matches!(arg, Meta::NameValue(value)
            if value.path.get_ident().is_some_and(|key|
                (key == "prefix" || key == "endpoint") && keys.insert(key.to_string()))
            && matches!(&value.value, Expr::Lit(lit) if matches!(&lit.lit, syn::Lit::Str(_))))
    })
}

fn error_type(ty: &syn::Type) -> bool {
    matches!(ty, syn::Type::Path(path) if path.qself.is_none()
        && path.path.is_ident("ServerFnError"))
}

fn endpoint_result(ty: &syn::ReturnType) -> bool {
    let syn::ReturnType::Type(_, ty) = ty else {
        return false;
    };
    let syn::Type::Path(ty) = ty.as_ref() else {
        return false;
    };
    if ty.qself.is_some() || !path_matches(&ty.path, &["Result"]) {
        return false;
    }
    let Some(segment) = ty.path.segments.last() else {
        return false;
    };
    let syn::PathArguments::AngleBracketed(args) = &segment.arguments else {
        return false;
    };
    args.args.len() == 2
        && matches!(args.args.last(), Some(syn::GenericArgument::Type(ty)) if error_type(ty))
}

fn tail(block: &syn::Block) -> Option<&Expr> {
    match block.stmts.last()? {
        Stmt::Expr(expr, None) => Some(expr),
        _ => None,
    }
}

fn reserved(name: &syn::Ident) -> bool {
    RESERVED.iter().any(|candidate| name == *candidate)
}

struct Shadow<'a> {
    mapper: &'a syn::Ident,
    found: bool,
}

impl<'ast> Visit<'ast> for Shadow<'_> {
    fn visit_item(&mut self, _: &'ast Item) {
        self.found = true;
    }

    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        self.found |= reserved(&pat.ident) || &pat.ident == self.mapper;
        visit::visit_pat_ident(self, pat);
    }
}

fn unshadowed(function: &syn::ItemFn, mapper: &syn::Ident) -> bool {
    if !function.sig.generics.params.is_empty() {
        return false;
    }
    let mut shadow = Shadow {
        mapper,
        found: false,
    };
    shadow.visit_signature(&function.sig);
    shadow.visit_block(&function.block);
    !shadow.found
}

fn mapper_lines(
    function: &syn::ItemFn,
    imported: &BTreeSet<String>,
    declarations: &BTreeMap<String, usize>,
) -> Option<Vec<usize>> {
    if !function
        .attrs
        .iter()
        .all(|attr| attr.path().is_ident("doc") || ssr_only(attr))
        || function.sig.asyncness.is_some()
        || function.sig.inputs.len() != 1
        || function.block.stmts.len() != 1
        || !unshadowed(function, &function.sig.ident)
        || !matches!(&function.sig.output, syn::ReturnType::Type(_, ty) if error_type(ty))
    {
        return None;
    }
    let Some(syn::FnArg::Typed(arg)) = function.sig.inputs.first() else {
        return None;
    };
    let parameter = binding(&arg.pat)?;
    let syn::Type::Path(ty) = arg.ty.as_ref() else {
        return None;
    };
    // Explicit owner type and corresponding variant path, not a name-only
    // generic Error or standalone ServerFnError construction.
    let owner = ty.path.segments.first()?.ident.to_string();
    if ty.qself.is_some()
        || ty.path.segments.len() < 2
        || !owner.starts_with("rustok_")
        || imported.contains(&owner)
        || declarations.contains_key(&owner)
        || !ty
            .path
            .segments
            .last()?
            .ident
            .to_string()
            .ends_with("Error")
        || ty
            .path
            .segments
            .iter()
            .any(|segment| !segment.arguments.is_empty())
    {
        return None;
    }
    let Expr::Match(item) = direct(tail(&function.block)?)? else {
        return None;
    };
    if direct(&item.expr).and_then(ident) != Some(parameter) {
        return None;
    }
    let mut lines = Vec::new();
    for arm in &item.arms {
        if !arm.attrs.is_empty() {
            continue;
        }
        let syn::Pat::TupleStruct(pattern) = &arm.pat else {
            continue;
        };
        if pattern.path.segments.len() != ty.path.segments.len() + 1
            || !ty
                .path
                .segments
                .iter()
                .zip(&pattern.path.segments)
                .all(|(expected, actual)| {
                    expected.ident == actual.ident && actual.arguments.is_empty()
                })
        {
            continue;
        }
        let Some((error, true)) = error_arm(&arm.pat) else {
            continue;
        };
        let Some(Expr::Call(call)) = direct(&arm.body) else {
            continue;
        };
        let Some(Expr::Path(path)) = direct(&call.func) else {
            continue;
        };
        if path.qself.is_none()
            && path
                .path
                .segments
                .iter()
                .all(|segment| segment.arguments.is_empty())
            && (path_matches(&path.path, &["ServerFnError", "new"])
                || path_matches(&path.path, &["ServerFnError", "ServerError"]))
            && call.args.len() == 1
            && call.args.first().is_some_and(|arg| raw_message(arg, error))
        {
            lines.push(call.span().start().line);
        }
    }
    (!lines.is_empty()).then_some(lines)
}

fn mapper_call(expr: &Expr) -> Option<&syn::Ident> {
    let Expr::MethodCall(call) = direct(expr)? else {
        return None;
    };
    if call.method != "map_err" || call.turbofish.is_some() || call.args.len() != 1 {
        return None;
    }
    ident(direct(call.args.first()?)?)
}

fn returned_mappers(function: &syn::ItemFn) -> Vec<&syn::Ident> {
    if function.sig.asyncness.is_none()
        || !endpoint_result(&function.sig.output)
        || function
            .attrs
            .iter()
            .filter(|attr| default_server(attr))
            .count()
            != 1
        || !function
            .attrs
            .iter()
            .all(|attr| default_server(attr) || attr.path().is_ident("doc") || ssr_only(attr))
    {
        return Vec::new();
    }
    if let Some(mapper) = tail(&function.block).and_then(mapper_call) {
        return vec![mapper];
    }
    // SSR branches may occur as the explicit alternative to a non-SSR
    // tail. Do not treat intermediate or discarded map_err results as
    // endpoint returns.
    let ssr = |stmt: &Stmt| {
        matches!(stmt, Stmt::Expr(Expr::Block(block), None)
        if block.label.is_none() && block.attrs.len() == 1 && ssr_only(&block.attrs[0]))
    };
    let not_ssr = |stmt: &Stmt| {
        matches!(stmt, Stmt::Expr(Expr::Block(block), None)
        if block.label.is_none() && block.attrs.len() == 1 && non_ssr_only(&block.attrs[0]))
    };
    let selected = match function.block.stmts.as_slice() {
        [one] if ssr(one) => one,
        [one, other] if ssr(one) && not_ssr(other) => one,
        [other, one] if ssr(one) && not_ssr(other) => one,
        _ => return Vec::new(),
    };
    let Stmt::Expr(Expr::Block(block), None) = selected else {
        return Vec::new();
    };
    tail(&block.block)
        .and_then(mapper_call)
        .into_iter()
        .collect()
}

pub(super) fn scan(file: &syn::File) -> Vec<AstFinding> {
    let mut imported = BTreeSet::new();
    let mut declarations = BTreeMap::new();
    let mut prelude = false;
    for item in &file.items {
        if let Item::Use(item) = item {
            if prelude_glob(&item.tree) && !conditional_attributes(&item.attrs) {
                prelude = true;
            } else if !imported_names(&item.tree, &mut imported) {
                // Unresolved competing glob imports could change the constructor/macro.
                return Vec::new();
            }
        }
        if matches!(item, Item::Macro(mac) if mac.ident.is_none()) {
            // Item-generating macros may establish competing bindings.
            return Vec::new();
        }
        if let Some(name) = declared_name(item) {
            if reserved(name) {
                return Vec::new();
            }
            *declarations.entry(name.to_string()).or_insert(0usize) += 1;
        }
    }
    if !prelude || RESERVED.iter().any(|name| imported.contains(*name)) {
        return Vec::new();
    }
    let mut candidates = BTreeMap::new();
    for item in &file.items {
        let Item::Fn(function) = item else { continue };
        let name = function.sig.ident.to_string();
        if declarations.get(&name) == Some(&1)
            && !imported.contains(&name)
            && let Some(lines) = mapper_lines(function, &imported, &declarations)
        {
            candidates.insert(name, lines);
        }
    }
    if candidates.is_empty() {
        return Vec::new();
    }
    let mut selected = BTreeSet::new();
    for item in &file.items {
        let Item::Fn(function) = item else { continue };
        for mapper in returned_mappers(function) {
            let name = mapper.to_string();
            if candidates.contains_key(&name) && unshadowed(function, mapper) {
                selected.insert(name);
            }
        }
    }
    selected.into_iter().flat_map(|name| candidates.remove(&name).into_iter().flatten()).map(|line| AstFinding {
        line,
        pattern_id: RUST_HTTP_INTERNAL_ERROR_DISCLOSURE,
        rule_name: "Internal Diagnostic Forwarded to HTTP Message",
        severity: Severity::High,
        message: "A file-local typed backend error mapper directly forwards an internal variant's raw diagnostic to a Leptos ServerFnError returned by a recognized HTTP server endpoint.".to_owned(),
        suggested_fix: "Map the internal variant to an owner-approved bounded public message. Preserve appropriate internal diagnostics and keep deliberate validation errors distinct.".to_owned(),
    }).collect()
}
