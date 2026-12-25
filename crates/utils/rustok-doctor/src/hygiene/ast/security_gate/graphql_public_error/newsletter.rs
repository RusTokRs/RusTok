//! Newsletter owner-local GraphQL services retain DbErr in NewsletterError.
//! Admit the exact typed runtime and immediately following service operation.
use super::{
    Symbols, admitted_graphql_context, binding, direct, ident, imports, path_matches, raw_argument,
    sink_call,
};
use crate::syntax::{conditional_attributes, is_test_item};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Expr, Item, Stmt, Type, UseTree};

const ROOTS: &[&str] = &[
    "async_graphql",
    "std",
    "Object",
    "Context",
    "Error",
    "FieldError",
    "SubscriberService",
    "CampaignService",
    "NewsletterGraphqlRuntimeData",
];

fn glob(tree: &UseTree, segments: &[&str]) -> bool {
    match (tree, segments) {
        (UseTree::Glob(_), []) => true,
        (UseTree::Path(path), [name, rest @ ..]) if path.ident == *name => glob(&path.tree, rest),
        _ => false,
    }
}

fn expected_import(tree: &UseTree, name: &str) -> bool {
    match name {
        "Object" | "Context" | "Error" | "FieldError" => imports(tree, &["async_graphql", name]),
        "SubscriberService" | "CampaignService" => imports(tree, &["crate", "services", name]),
        "NewsletterGraphqlRuntimeData" => imports(tree, &["crate", name]),
        _ => false,
    }
}

struct Origins {
    graphql_glob: bool,
    subscriber: bool,
    campaign: bool,
    context: bool,
}

impl Origins {
    fn from_file(file: &syn::File) -> Option<Self> {
        let admitted = |predicate: &dyn Fn(&UseTree) -> bool| {
            file.items.iter().any(|item| {
                matches!(item, Item::Use(import)
                if !conditional_attributes(&import.attrs) && predicate(&import.tree))
            })
        };
        let graphql_glob = admitted(&|tree| glob(tree, &["async_graphql"]));
        let imported = |name| admitted(&|tree| expected_import(tree, name));
        if !imported("NewsletterGraphqlRuntimeData") || !(graphql_glob || imported("Object")) {
            return None;
        }
        // Only the verified GraphQL prelude and owner DTO reexport may bind
        // names via glob. The DTO owner exports no competing selected roots.
        for name in ROOTS {
            let mut budget = 1024;
            if file.items.iter().any(|item| match item {
                Item::Mod(item) => item.ident == *name,
                Item::Struct(item) => item.ident == *name,
                Item::Enum(item) => item.ident == *name,
                Item::Type(item) => item.ident == *name,
                Item::Trait(item) => item.ident == *name,
                Item::Union(item) => item.ident == *name,
                Item::ExternCrate(item) => item
                    .rename
                    .as_ref()
                    .is_some_and(|(_, alias)| alias == *name),
                Item::Use(import) => {
                    let trusted = !conditional_attributes(&import.attrs)
                        && (glob(&import.tree, &["async_graphql"])
                            || glob(&import.tree, &["crate", "graphql", "types"])
                            || expected_import(&import.tree, name));
                    !trusted
                        && super::super::super::rust_patterns::imports_possible_root_shadow(
                            &import.tree,
                            name,
                            &mut budget,
                        )
                }
                _ => false,
            }) {
                return None;
            }
        }
        Some(Self {
            graphql_glob,
            subscriber: imported("SubscriberService"),
            campaign: imported("CampaignService"),
            context: graphql_glob || imported("Context"),
        })
    }
}

fn local<'a>(statement: &'a Stmt, name: &str) -> Option<&'a Expr> {
    let Stmt::Local(local) = statement else {
        return None;
    };
    let init = local.init.as_ref()?;
    (!conditional_attributes(&local.attrs)
        && binding(&local.pat).is_some_and(|binding| binding == name)
        && init.diverge.is_none())
    .then_some(&init.expr)
}

fn method<'a>(expr: &'a Expr, name: &str, arity: usize) -> Option<&'a syn::ExprMethodCall> {
    let Expr::MethodCall(call) = direct(expr)? else {
        return None;
    };
    (call.method == name && call.args.len() == arity && call.turbofish.is_none()).then_some(call)
}

fn runtime_data(statement: &Stmt) -> bool {
    let Some(Expr::Try(propagate)) = local(statement, "runtime").and_then(direct) else {
        return false;
    };
    let Some(Expr::MethodCall(data)) = direct(&propagate.expr) else {
        return false;
    };
    let Some(args) = &data.turbofish else {
        return false;
    };
    if data.method != "data"
        || !data.args.is_empty()
        || args.args.len() != 1
        || !ident(&data.receiver).is_some_and(|name| name == "ctx")
    {
        return false;
    }
    let Some(syn::GenericArgument::Type(Type::Path(ty))) = args.args.first() else {
        return false;
    };
    if ty.qself.is_some()
        || !path_matches(&ty.path, &["std", "sync", "Arc"])
        || ty
            .path
            .segments
            .iter()
            .take(2)
            .any(|part| !part.arguments.is_empty())
    {
        return false;
    }
    matches!(&ty.path.segments[2].arguments, syn::PathArguments::AngleBracketed(args)
        if args.args.len() == 1 && matches!(args.args.first(),
            Some(syn::GenericArgument::Type(Type::Path(inner))) if inner.qself.is_none()
                && inner.path.is_ident("NewsletterGraphqlRuntimeData")))
}

#[derive(Clone, Copy)]
enum Service {
    Subscriber,
    Campaign,
}

fn service_constructor(statement: &Stmt, origins: &Origins) -> Option<Service> {
    let Expr::Call(call) = direct(local(statement, "service")?)? else {
        return None;
    };
    let Expr::Path(path) = direct(&call.func)? else {
        return None;
    };
    if path.qself.is_some()
        || call.args.len() != 1
        || path
            .path
            .segments
            .iter()
            .any(|part| !part.arguments.is_empty())
    {
        return None;
    }
    let clone = method(&call.args[0], "clone", 0)?;
    let Expr::Field(field) = direct(&clone.receiver)? else {
        return None;
    };
    if !matches!(&field.member, syn::Member::Named(name) if name == "db")
        || !ident(&field.base).is_some_and(|name| name == "runtime")
    {
        return None;
    }
    if origins.subscriber && path_matches(&path.path, &["SubscriberService", "new"]) {
        Some(Service::Subscriber)
    } else if origins.campaign && path_matches(&path.path, &["CampaignService", "new"]) {
        Some(Service::Campaign)
    } else {
        None
    }
}

fn service_result(expr: &Expr, service: Service) -> bool {
    let Some(Expr::Await(wait)) = direct(expr) else {
        return false;
    };
    let Some(Expr::MethodCall(call)) = direct(&wait.base) else {
        return false;
    };
    let arity = match (service, call.method.to_string().as_str()) {
        (_, "get" | "list" | "delete") => 2,
        (Service::Subscriber, "subscribe" | "unsubscribe") => 2,
        (Service::Campaign, "create" | "cancel") => 2,
        (_, "update") | (Service::Subscriber, "confirm") | (Service::Campaign, "schedule") => 3,
        _ => return false,
    };
    call.turbofish.is_none()
        && call.args.len() == arity
        && ident(&call.receiver).is_some_and(|name| name == "service")
}

fn mapped_error(
    statement: &Stmt,
    service: Service,
    origins: &Origins,
    symbols: &Symbols,
) -> Option<usize> {
    let expr = match statement {
        Stmt::Local(local) if !conditional_attributes(&local.attrs) => {
            let init = local.init.as_ref()?;
            if init.diverge.is_some() {
                return None;
            }
            &*init.expr
        }
        Stmt::Expr(expr, _) => expr,
        _ => return None,
    };
    let Expr::Try(propagate) = direct(expr)? else {
        return None;
    };
    let mapped = method(&propagate.expr, "map_err", 1)?;
    if !service_result(&mapped.receiver, service) {
        return None;
    }
    let Expr::Closure(closure) = direct(&mapped.args[0])? else {
        return None;
    };
    if closure.asyncness.is_some() || closure.inputs.len() != 1 {
        return None;
    }
    let error = closure.inputs.first().and_then(binding)?;
    let sink = sink_call(&closure.body)?;
    let known_glob_sink = origins.graphql_glob
        && sink.args.len() == 1
        && matches!(direct(&sink.func), Some(Expr::Path(path)) if path.qself.is_none()
            && (path_matches(&path.path, &["Error", "new"]) || path_matches(&path.path, &["FieldError", "new"])));
    ((symbols.sink(sink).is_some() || known_glob_sink)
        && sink
            .args
            .first()
            .is_some_and(|arg| raw_argument(arg, error)))
    .then_some(sink.span().start().line)
}

#[derive(Default)]
struct Shadows {
    found: bool,
}

impl<'ast> Visit<'ast> for Shadows {
    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        self.found |= pat.ident == "runtime"
            || pat.ident == "ctx"
            || ROOTS.iter().any(|name| pat.ident == *name);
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
                    if name == "runtime"
                        || name == "ctx"
                        || ROOTS.iter().any(|root| name == *root) =>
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

fn resolver(method: &syn::ImplItemFn, origins: &Origins, symbols: &Symbols) -> Option<usize> {
    if is_test_item(&method.attrs)
        || conditional_attributes(&method.attrs)
        || method.sig.asyncness.is_none()
        || !method.sig.generics.params.is_empty()
        || !admitted_graphql_context(&method.sig, origins.context)
    {
        return None;
    }
    let (runtime, rest) = method.block.stmts.split_first()?;
    if !runtime_data(runtime) {
        return None;
    }
    let mut shadows = Shadows::default();
    for pair in rest.windows(2) {
        if let Some(service) = service_constructor(&pair[0], origins) {
            shadows.visit_stmt(&pair[1]);
            return (!shadows.found)
                .then(|| mapped_error(&pair[1], service, origins, symbols))
                .flatten();
        }
        shadows.visit_stmt(&pair[0]);
        if shadows.found {
            return None;
        }
    }
    None
}

pub(super) fn scan(path: &std::path::Path, file: &syn::File, symbols: &Symbols) -> Vec<usize> {
    let root = if path.ends_with("crates/modules/rustok-newsletter/src/graphql/query.rs") {
        "NewsletterQuery"
    } else if path.ends_with("crates/modules/rustok-newsletter/src/graphql/mutation.rs") {
        "NewsletterMutation"
    } else {
        return Vec::new();
    };
    let Some(origins) = Origins::from_file(file) else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    for item in &file.items {
        let Item::Impl(implementation) = item else {
            continue;
        };
        if conditional_attributes(&implementation.attrs)
            || implementation.trait_.is_some()
            || !implementation.generics.params.is_empty()
            || !implementation
                .attrs
                .iter()
                .any(|attr| attr.path().is_ident("Object"))
            || !matches!(implementation.self_ty.as_ref(), Type::Path(ty)
                if ty.qself.is_none() && ty.path.is_ident(root))
        {
            continue;
        }
        for item in &implementation.items {
            if let syn::ImplItem::Fn(method) = item {
                lines.extend(resolver(method, &origins, symbols));
            }
        }
    }
    lines
}
