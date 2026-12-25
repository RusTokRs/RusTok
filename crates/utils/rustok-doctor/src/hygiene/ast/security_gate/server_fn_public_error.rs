//! Bounded Leptos HTTP server-function error adapters. Only a visible typed
//! internal error mapper returned by a concrete server endpoint is reviewed.
mod brand;
mod local_service;
mod pages_route;
mod profiles;
mod region;
mod storefront_read;
use super::http_public_error::{direct, raw_message};
use super::public_error_common::{ai_management_arity, error_arm};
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

fn default_server(attr: &Attribute, ai_client: bool) -> bool {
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
        let Meta::NameValue(value) = arg else { return false };
        let Some(key) = value.path.get_ident() else { return false };
        if !keys.insert(key.to_string()) {
            return false;
        }
        if key == "prefix" || key == "endpoint" {
            return matches!(&value.value, Expr::Lit(lit) if matches!(&lit.lit, syn::Lit::Str(_)));
        }
        // Only the reviewed AI owner permits this exact client type. It changes
        // browser request metadata, not the server protocol/error encoder.
        ai_client && key == "client"
            && matches!(&value.value, Expr::Path(client)
                if client.qself.is_none()
                    && path_matches(&client.path, &["rustok_auth_ui", "ui", "leptos", "AuthorizedBrowserClient"])
                    && client.path.segments.iter().all(|part| part.arguments.is_empty()))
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
    search_imports: bool,
}

impl<'ast> Visit<'ast> for Shadow<'_> {
    fn visit_item(&mut self, item: &'ast Item) {
        // Search's SSR block imports explicit context/tenant helpers.
        // No competing mapper, codec, owner root or wildcard is admitted.
        if self.search_imports
            && let Item::Use(item) = item
            && !conditional_attributes(&item.attrs)
        {
            let mut names = BTreeSet::new();
            if imported_names(&item.tree, &mut names)
                && !names.iter().any(|name| {
                    RESERVED.contains(&name.as_str())
                        || self.mapper == name.as_str()
                        || name == "rustok_core"
                        || name == "rustok_search"
                })
            {
                return;
            }
        }
        self.found = true;
    }

    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        self.found |= reserved(&pat.ident) || &pat.ident == self.mapper;
        visit::visit_pat_ident(self, pat);
    }
}

fn unshadowed(function: &syn::ItemFn, mapper: &syn::Ident, search_imports: bool) -> bool {
    if !function.sig.generics.params.is_empty() {
        return false;
    }
    let mut shadow = Shadow {
        mapper,
        found: false,
        search_imports,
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
        || !unshadowed(function, &function.sig.ident, false)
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

fn endpoint(function: &syn::ItemFn, ai_client: bool) -> bool {
    function.sig.asyncness.is_some()
        && endpoint_result(&function.sig.output)
        && function
            .attrs
            .iter()
            .filter(|attr| default_server(attr, ai_client))
            .count()
            == 1
        && function.attrs.iter().all(|attr| {
            default_server(attr, ai_client) || attr.path().is_ident("doc") || ssr_only(attr)
        })
}

fn returned_mappers(function: &syn::ItemFn) -> Vec<&syn::Ident> {
    if !endpoint(function, false) {
        return Vec::new();
    }
    if let Some(mapper) = tail(&function.block).and_then(mapper_call) {
        return vec![mapper];
    }
    ssr_block(function)
        .and_then(tail)
        .and_then(mapper_call)
        .into_iter()
        .collect()
}

// SSR branches may occur as the explicit alternative to a non-SSR tail.
fn ssr_block(function: &syn::ItemFn) -> Option<&syn::Block> {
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
        _ => return None,
    };
    let Stmt::Expr(Expr::Block(block), None) = selected else {
        return None;
    };
    Some(&block.block)
}

fn search_mapping_module(file: &syn::File) -> bool {
    let mut modules = file.items.iter().filter_map(|item| {
        let Item::Mod(module) = item else {
            return None;
        };
        (module.ident == "mapping").then_some(module)
    });
    let Some(module) = modules.next() else {
        return false;
    };
    modules.next().is_none() && module.content.is_none() && module.attrs.len() == 2
        && module.attrs.iter().any(ssr_only)
        && module.attrs.iter().any(|attr| matches!(&attr.meta, Meta::NameValue(value)
            if value.path.is_ident("path") && matches!(&value.value, Expr::Lit(lit)
                if matches!(&lit.lit, syn::Lit::Str(text) if text.value() == "native_server_adapter/mapping.rs"))))
}

fn search_mapping_glob(item: &syn::ItemUse) -> bool {
    item.attrs.len() == 1
        && ssr_only(&item.attrs[0])
        && matches!(&item.tree, UseTree::Path(path) if path.ident == "mapping"
            && matches!(&*path.tree, UseTree::Glob(_)))
}

fn search_whole_mapper(
    function: &syn::ItemFn,
    imported: &BTreeSet<String>,
    declarations: &BTreeMap<String, usize>,
) -> Option<Vec<usize>> {
    if function.sig.ident != "map_core_error"
        || !function
            .attrs
            .iter()
            .all(|attr| attr.path().is_ident("doc") || ssr_only(attr))
        || function.sig.asyncness.is_some()
        || function.sig.inputs.len() != 1
        || function.block.stmts.len() != 1
        || !unshadowed(function, &function.sig.ident, false)
        || !matches!(&function.sig.output, syn::ReturnType::Type(_, ty) if error_type(ty))
        || imported.contains("rustok_core")
        || declarations.contains_key("rustok_core")
    {
        return None;
    }
    let Some(syn::FnArg::Typed(arg)) = function.sig.inputs.first() else {
        return None;
    };
    let parameter = binding(&arg.pat)?;
    if !matches!(&*arg.ty, syn::Type::Path(ty) if ty.qself.is_none()
        && path_matches(&ty.path, &["rustok_core", "Error"])
        && ty.path.segments.iter().all(|part| part.arguments.is_empty()))
    {
        return None;
    }
    raw_mapper_body(function, parameter)
}

fn raw_mapper_body(function: &syn::ItemFn, parameter: &syn::Ident) -> Option<Vec<usize>> {
    let Expr::Call(call) = direct(tail(&function.block)?)? else {
        return None;
    };
    let Expr::Path(path) = direct(&call.func)? else {
        return None;
    };
    (path.qself.is_none()
        && (path_matches(&path.path, &["ServerFnError", "new"])
            || path_matches(&path.path, &["ServerFnError", "ServerError"]))
        && path
            .path
            .segments
            .iter()
            .all(|part| part.arguments.is_empty())
        && call.args.len() == 1
        && raw_message(&call.args[0], parameter))
    .then_some(vec![call.span().start().line])
}

// Selected owners share a Display mapper for both validation and internal
// errors. Only a concrete reviewed owner-result propagation establishes a finding.
fn display_mapper(function: &syn::ItemFn) -> Option<Vec<usize>> {
    if function.sig.ident != "server_error"
        || !function
            .attrs
            .iter()
            .all(|attr| attr.path().is_ident("doc") || ssr_only(attr))
        || function.sig.asyncness.is_some()
        || function.sig.inputs.len() != 1
        || function.block.stmts.len() != 1
        || !unshadowed(function, &function.sig.ident, false)
        || !matches!(&function.sig.output, syn::ReturnType::Type(_, ty) if error_type(ty))
    {
        return None;
    }
    let Some(syn::FnArg::Typed(arg)) = function.sig.inputs.first() else {
        return None;
    };
    let parameter = binding(&arg.pat)?;
    let syn::Type::ImplTrait(ty) = &*arg.ty else {
        return None;
    };
    if ty.bounds.len() != 1
        || !matches!(ty.bounds.first(), Some(syn::TypeParamBound::Trait(bound))
            if bound.lifetimes.is_none()
                && bound.modifiers.require_empty().is_ok()
                && path_matches(&bound.path, &["std", "fmt", "Display"])
                && bound.path.segments.iter().all(|part| part.arguments.is_empty()))
    {
        return None;
    }
    raw_mapper_body(function, parameter)
}

fn awaited_owner_call(expr: &Expr) -> Option<(&syn::Path, usize)> {
    let Expr::Await(wait) = direct(expr)? else {
        return None;
    };
    let Expr::Call(call) = direct(&wait.base)? else {
        return None;
    };
    let Expr::Path(path) = direct(&call.func)? else {
        return None;
    };
    (path.qself.is_none()
        && path
            .path
            .segments
            .iter()
            .all(|part| part.arguments.is_empty()))
    .then_some((&path.path, call.args.len()))
}

fn settings_result(expr: &Expr) -> bool {
    awaited_owner_call(expr).is_some_and(|(path, arity)| {
        arity == 2
            && path_matches(
                path,
                &["rustok_search", "SearchSettingsService", "load_effective"],
            )
    })
}

fn storefront_result(expr: &Expr) -> bool {
    awaited_owner_call(expr).is_some_and(|(path, arity)| {
        arity == 5 && path_matches(path, &["rustok_search", "execute_audience_eligible_search"])
    })
}

fn ai_result(expr: &Expr) -> bool {
    awaited_owner_call(expr).is_some_and(|(path, arity)| {
        path.segments.len() == 3
            && path.segments[0].ident == "rustok_ai"
            && path.segments[1].ident == "AiManagementService"
            && ai_management_arity(&path.segments[2].ident) == Some(arity)
    })
}

// Actual selected services return rustok_core::Result and perform database
// reads. Restrict the new propagated proof to these known direct reads.
fn search_result(expr: &Expr) -> bool {
    let Some((path, actual_arity)) = awaited_owner_call(expr) else {
        return false;
    };
    if path.segments.len() != 3 || path.segments[0].ident != "rustok_search" {
        return false;
    }
    let arity = match (
        path.segments[1].ident.to_string().as_str(),
        path.segments[2].ident.to_string().as_str(),
    ) {
        ("SearchDiagnosticsService", "snapshot" | "lagging_documents")
        | ("SearchDictionaryService", "transform_query") => 3,
        ("SearchAnalyticsService", "snapshot") => 4,
        _ => return false,
    };
    actual_arity == arity
}

fn propagated_calls(function: &syn::ItemFn, ai_client: bool) -> Vec<&syn::ExprMethodCall> {
    if !endpoint(function, ai_client) {
        return Vec::new();
    }
    let Some(block) = ssr_block(function) else {
        return Vec::new();
    };
    block
        .stmts
        .iter()
        .filter_map(|stmt| {
            let expr = match stmt {
                Stmt::Local(local) if !conditional_attributes(&local.attrs) => {
                    let init = local.init.as_ref()?;
                    if init.diverge.is_some() {
                        return None;
                    }
                    init.expr.as_ref()
                }
                Stmt::Expr(expr, _) => expr,
                _ => return None,
            };
            let Expr::Try(propagate) = expr else {
                return None;
            };
            if conditional_attributes(&propagate.attrs) {
                return None;
            }
            let Expr::MethodCall(mapped) = direct(&propagate.expr)? else {
                return None;
            };
            (mapped.method == "map_err" && mapped.turbofish.is_none() && mapped.args.len() == 1)
                .then_some(mapped)
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MapperKind {
    Variant,
    SearchWhole,
    StorefrontWhole,
    SearchSettings,
    AiWhole,
    Region,
    Brand,
    PagesRoute,
    Profiles,
    StorefrontRead,
}

pub(super) fn scan(path: &std::path::Path, file: &syn::File) -> Vec<AstFinding> {
    let search_admin = path
        .ends_with("crates/modules/rustok-search/admin/src/transport/native_server_adapter.rs")
        && search_mapping_module(file);
    let search_storefront = path.ends_with(
        "crates/modules/rustok-search/storefront/src/transport/native_server_adapter.rs",
    );
    let ai_admin =
        path.ends_with("crates/modules/rustok-ai/admin/src/transport/native_server_adapter.rs");
    let region_admin =
        path.ends_with("crates/modules/rustok-region/admin/src/transport/native_server_adapter.rs");
    let brand_admin =
        path.ends_with("crates/modules/rustok-brand/admin/src/transport/native_server_adapter.rs");
    let pages_route = path
        .ends_with("crates/modules/rustok-pages/storefront/src/transport/host_route_adapter.rs");
    let profiles_storefront = path.ends_with(
        "crates/modules/rustok-profiles/storefront/src/transport/native_server_adapter.rs",
    );
    let storefront_read = if path
        .ends_with("crates/modules/rustok-pages/storefront/src/transport/native_server_adapter.rs")
    {
        Some(storefront_read::Surface::Pages)
    } else if path.ends_with(
        "crates/modules/rustok-navigation/storefront/src/transport/native_server_adapter.rs",
    ) {
        Some(storefront_read::Surface::Navigation)
    } else {
        None
    };
    let mut imported = BTreeSet::new();
    let mut declarations = BTreeMap::new();
    let mut prelude = false;
    for item in &file.items {
        if let Item::Use(item) = item {
            if prelude_glob(&item.tree) && !conditional_attributes(&item.attrs) {
                prelude = true;
            } else if search_admin && search_mapping_glob(item) {
                // The canonical mapping module exports DTO conversion helpers,
                // not a competing owner root, error carrier or mapper.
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
    let search_roots =
        !imported.contains("rustok_search") && !declarations.contains_key("rustok_search");
    let ai_admin = ai_admin
        && ["rustok_ai", "rustok_auth_ui"]
            .iter()
            .all(|root| !imported.contains(*root) && !declarations.contains_key(*root));
    let region_lines = if region_admin
        && ["rustok_region", "RegionService"]
            .iter()
            .all(|root| !imported.contains(*root) && !declarations.contains_key(*root))
    {
        region::lines(
            file,
            !imported.contains("load_region_detail")
                && declarations.get("load_region_detail") == Some(&1),
        )
    } else {
        Vec::new()
    };
    let brand_lines = if brand_admin
        && ["rustok_brand", "BrandService", "BrandPort"]
            .iter()
            .all(|root| !imported.contains(*root) && !declarations.contains_key(*root))
    {
        brand::lines(file)
    } else {
        Vec::new()
    };
    let pages_route_lines = if pages_route
        && [
            "rustok_pages",
            "rustok_tenant",
            "PageRouteService",
            "PageService",
            "PageBuilderArtifactService",
            "TenantService",
            "Err",
        ]
        .iter()
        .all(|root| !imported.contains(*root) && !declarations.contains_key(*root))
    {
        pages_route::lines(file)
    } else {
        Vec::new()
    };
    let profile_lines = if profiles_storefront
        && ["rustok_profiles", "ProfilePresentationService", "Err"]
            .iter()
            .all(|root| !imported.contains(*root) && !declarations.contains_key(*root))
    {
        profiles::lines(file)
    } else {
        Vec::new()
    };
    let storefront_read_lines = storefront_read
        .filter(|_| {
            [
                "rustok_pages",
                "rustok_navigation",
                "rustok_tenant",
                "PageService",
                "PageBuilderArtifactService",
                "MenuBindingService",
                "TenantService",
                "Err",
            ]
            .iter()
            .all(|root| !imported.contains(*root) && !declarations.contains_key(*root))
        })
        .map_or_else(Vec::new, |surface| storefront_read::lines(file, surface));
    let mut candidates = BTreeMap::new();
    for item in &file.items {
        let Item::Fn(function) = item else { continue };
        let name = function.sig.ident.to_string();
        if declarations.get(&name) == Some(&1)
            && !imported.contains(&name)
            && let Some(candidate) = mapper_lines(function, &imported, &declarations)
                .map(|lines| (lines, MapperKind::Variant))
                .or_else(|| {
                    (search_admin
                        && !imported.contains("rustok_search")
                        && !declarations.contains_key("rustok_search"))
                    .then(|| search_whole_mapper(function, &imported, &declarations))
                    .flatten()
                    .map(|lines| (lines, MapperKind::SearchWhole))
                })
                .or_else(|| {
                    (ai_admin || (search_storefront && search_roots))
                        .then(|| display_mapper(function))
                        .flatten()
                        .map(|lines| {
                            (
                                lines,
                                if ai_admin {
                                    MapperKind::AiWhole
                                } else {
                                    MapperKind::StorefrontWhole
                                },
                            )
                        })
                })
        {
            candidates.insert(name, candidate);
        }
    }
    if candidates.is_empty()
        && region_lines.is_empty()
        && brand_lines.is_empty()
        && pages_route_lines.is_empty()
        && profile_lines.is_empty()
        && storefront_read_lines.is_empty()
        && !(search_admin && search_roots)
    {
        return Vec::new();
    }
    let mut selected = BTreeSet::new();
    let mut settings_lines = BTreeSet::new();
    for item in &file.items {
        let Item::Fn(function) = item else { continue };
        for mapper in returned_mappers(function) {
            let name = mapper.to_string();
            if candidates
                .get(&name)
                .is_some_and(|(_, kind)| *kind == MapperKind::Variant)
                && unshadowed(function, mapper, false)
            {
                selected.insert(name);
            }
        }
        if ai_admin || (search_roots && (search_admin || search_storefront)) {
            for mapped in propagated_calls(function, ai_admin) {
                let Some(argument) = mapped.args.first().and_then(direct) else {
                    continue;
                };
                if let Some(mapper) = ident(argument) {
                    let name = mapper.to_string();
                    let admitted = if search_admin {
                        mapper == "map_core_error"
                            && search_result(&mapped.receiver)
                            && candidates
                                .get(&name)
                                .is_some_and(|(_, kind)| *kind == MapperKind::SearchWhole)
                    } else if ai_admin {
                        mapper == "server_error"
                            && ai_result(&mapped.receiver)
                            && candidates
                                .get(&name)
                                .is_some_and(|(_, kind)| *kind == MapperKind::AiWhole)
                    } else {
                        mapper == "server_error"
                            && storefront_result(&mapped.receiver)
                            && candidates
                                .get(&name)
                                .is_some_and(|(_, kind)| *kind == MapperKind::StorefrontWhole)
                    };
                    if admitted && unshadowed(function, mapper, !ai_admin) {
                        selected.insert(name);
                    }
                } else if search_admin
                    && settings_result(&mapped.receiver)
                    && let Expr::Path(constructor) = argument
                    && constructor.qself.is_none()
                    && path_matches(&constructor.path, &["ServerFnError", "new"])
                    && constructor
                        .path
                        .segments
                        .iter()
                        .all(|part| part.arguments.is_empty())
                    && unshadowed(function, &constructor.path.segments[0].ident, true)
                {
                    settings_lines.insert(mapped.method.span().start().line);
                }
            }
        }
    }
    selected.into_iter().flat_map(|name| {
        candidates.remove(&name).into_iter().flat_map(|(lines, kind)| lines.into_iter().map(move |line| (line, kind)))
    }).chain(settings_lines.into_iter().map(|line| (line, MapperKind::SearchSettings)))
    .chain(region_lines.into_iter().map(|line| (line, MapperKind::Region)))
    .chain(brand_lines.into_iter().map(|line| (line, MapperKind::Brand)))
    .chain(pages_route_lines.into_iter().map(|line| (line, MapperKind::PagesRoute)))
    .chain(profile_lines.into_iter().map(|line| (line, MapperKind::Profiles)))
    .chain(storefront_read_lines.into_iter().map(|line| (line, MapperKind::StorefrontRead)))
    .map(|(line, kind)| AstFinding {
        line,
        pattern_id: RUST_HTTP_INTERNAL_ERROR_DISCLOSURE,
        rule_name: "Internal Diagnostic Forwarded to HTTP Message",
        severity: Severity::High,
        message: if kind == MapperKind::SearchWhole {
            "The recognized Search admin mapper forwards the whole core error to ServerFnError, and an admitted database-backed endpoint propagates that failure. The core Database variant retains the underlying diagnostic."
        } else if kind == MapperKind::StorefrontWhole {
            "The recognized Search storefront Display mapper forwards an entire error to ServerFnError; an admitted audience-search endpoint immediately propagates the reviewed core result."
        } else if kind == MapperKind::AiWhole {
            "The recognized AI admin Display mapper forwards an entire AiError to ServerFnError, and an admitted management endpoint immediately propagates it. Runtime and other internal variants retain the backing diagnostic."
        } else if kind == MapperKind::StorefrontRead {
            "The recognized public Pages or Navigation storefront endpoint propagates raw database-backed owner errors via ServerFnError. The owner Database variant retains its backing diagnostic."
        } else if kind == MapperKind::Profiles {
            "The recognized public Profiles presentation endpoint returns the raw error from a reviewed database-backed ProfilePresentationService result. ProfileError::Database transparently retains the underlying diagnostic."
        } else if kind == MapperKind::PagesRoute {
            "The recognized public Pages route endpoint propagates a raw diagnostic from a reviewed database-backed Pages or Tenant service into ServerFnError. The Database variants retain the underlying diagnostic."
        } else if kind == MapperKind::Brand {
            "The recognized Brand admin endpoint propagates a database-backed BrandService BrandPort result via a raw ServerFnError closure. The BrandError Database variant retains the underlying diagnostic."
        } else if kind == MapperKind::Region {
            "The recognized Region admin endpoint propagates a database-backed RegionService result via ServerFnError::new. The RegionError Database variant transparently retains the underlying diagnostic."
        } else if kind == MapperKind::SearchSettings {
            "The recognized Search admin endpoint directly maps the database-backed settings result to ServerFnError::new and propagates it. The constructor formats the DbErr without a bounded public message."
        } else {
            "A file-local typed backend error mapper directly forwards an internal variant's raw diagnostic to a Leptos ServerFnError returned by a recognized HTTP server endpoint."
        }.to_owned(),
        suggested_fix: "Map the internal variant to an owner-approved bounded public message. Preserve appropriate internal diagnostics and keep deliberate validation errors distinct.".to_owned(),
    }).collect()
}
