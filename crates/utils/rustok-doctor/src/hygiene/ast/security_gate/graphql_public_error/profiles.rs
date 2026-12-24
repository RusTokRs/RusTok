//! The exact Profiles GraphQL adapters classify errors after materializing the
//! whole Display message. An internal code is not message redaction.
use super::{Sink, Symbols, binding, direct, ident, imports, path_matches, raw_argument};
use crate::syntax::conditional_attributes;
use syn::spanned::Spanned;
use syn::{Expr, Item, Pat, Stmt, UseTree};

#[derive(Clone, Copy)]
enum Root {
    ProfileError,
    FieldError,
    GraphQlError,
    AsyncGraphql,
    RustokApi,
}

const ROOTS: &[Root] = &[
    Root::ProfileError,
    Root::FieldError,
    Root::GraphQlError,
    Root::AsyncGraphql,
    Root::RustokApi,
];

impl Root {
    fn name(self) -> &'static str {
        match self {
            Self::ProfileError => "ProfileError",
            Self::FieldError => "FieldError",
            Self::GraphQlError => "GraphQLError",
            Self::AsyncGraphql => "async_graphql",
            Self::RustokApi => "rustok_api",
        }
    }

    fn expected_import(self, tree: &UseTree) -> bool {
        match self {
            Self::ProfileError => imports(tree, &["crate", self.name()]),
            Self::FieldError => imports(tree, &["async_graphql", self.name()]),
            Self::GraphQlError => imports(tree, &["rustok_api", "graphql", self.name()]),
            Self::AsyncGraphql | Self::RustokApi => false,
        }
    }
}

fn types_glob(tree: &UseTree) -> bool {
    matches!(tree, UseTree::Path(path) if path.ident == "types"
        && matches!(&*path.tree, UseTree::Glob(_)))
}

// The canonical DTO module exports GqlProfile*, not competing error types.
// Admit only the exact owner glob or the actual MODULE_SLUG alongside it.
fn dto_import(tree: &UseTree) -> bool {
    let UseTree::Path(root) = tree else {
        return false;
    };
    root.ident == "super"
        && (types_glob(&root.tree)
            || matches!(&*root.tree, UseTree::Group(group)
            if group.items.len() == 2
                && group.items.iter().any(types_glob)
                && group.items.iter().any(|item| matches!(item, UseTree::Name(name) if name.ident == "MODULE_SLUG"))))
}

fn admitted_imports(file: &syn::File) -> bool {
    if ![Root::ProfileError, Root::FieldError, Root::GraphQlError]
        .iter()
        .all(|root| {
            file.items
                .iter()
                .filter(|item| {
                    matches!(item, Item::Use(import)
            if !conditional_attributes(&import.attrs) && root.expected_import(&import.tree))
                })
                .count()
                == 1
        })
    {
        return false;
    }
    ROOTS.iter().all(|root| {
        let name = root.name();
        let mut budget = 1024;
        !file.items.iter().any(|item| match item {
            Item::Mod(item) => item.ident == name,
            Item::Struct(item) => item.ident == name,
            Item::Enum(item) => item.ident == name,
            Item::Type(item) => item.ident == name,
            Item::Trait(item) => item.ident == name,
            Item::TraitAlias(item) => item.ident == name,
            Item::Union(item) => item.ident == name,
            Item::Macro(item) => item.ident.as_ref().is_none_or(|ident| ident == name),
            Item::ExternCrate(item) => {
                item.rename.as_ref().map_or(&item.ident, |(_, alias)| alias) == name
            }
            Item::Use(import) => {
                !((root.expected_import(&import.tree) || dto_import(&import.tree))
                    && !conditional_attributes(&import.attrs))
                    && super::super::super::rust_patterns::imports_possible_root_shadow(
                        &import.tree,
                        name,
                        &mut budget,
                    )
            }
            _ => false,
        })
    })
}

fn database_case(pat: &Pat) -> bool {
    matches!(pat, Pat::TupleStruct(case)
        if case.attrs.is_empty()
            && case.qself.is_none()
            && path_matches(&case.path, &["ProfileError", "Database"])
            && case.path.segments.iter().all(|part| part.arguments.is_empty())
            && case.elems.len() == 1
            && matches!(case.elems.first(), Some(Pat::Wild(wild)) if wild.attrs.is_empty()))
}

fn database_arm(pat: &Pat) -> bool {
    database_case(pat)
        || matches!(pat, Pat::Or(ors) if ors.attrs.is_empty()
        && ors.cases.iter().any(database_case))
}

fn adapter(function: &syn::ItemFn, symbols: &Symbols) -> Option<usize> {
    if function.sig.ident != "map_profile_error"
        || !function
            .attrs
            .iter()
            .all(|attr| attr.path().is_ident("doc"))
        || function.sig.asyncness.is_some()
        || !function.sig.generics.params.is_empty()
        || function.sig.inputs.len() != 1
    {
        return None;
    }
    let syn::ReturnType::Type(_, output) = &function.sig.output else {
        return None;
    };
    if !matches!(&**output, syn::Type::Path(ty) if ty.qself.is_none()
        && path_matches(&ty.path, &["async_graphql", "Error"])
        && ty.path.segments.iter().all(|part| part.arguments.is_empty()))
    {
        return None;
    }
    let syn::FnArg::Typed(arg) = function.sig.inputs.first()? else {
        return None;
    };
    let error = binding(&arg.pat)?;
    if ROOTS.iter().any(|root| error == root.name())
        || !matches!(&*arg.ty, syn::Type::Path(ty) if ty.qself.is_none() && ty.path.is_ident("ProfileError"))
    {
        return None;
    }
    let [Stmt::Local(local), Stmt::Expr(expr, semi)] = function.block.stmts.as_slice() else {
        return None;
    };
    if !local.attrs.is_empty() || semi.is_some() {
        return None;
    }
    let alias = binding(&local.pat)?;
    let init = local.init.as_ref()?;
    if alias == error
        || ROOTS.iter().any(|root| alias == root.name())
        || init.diverge.is_some()
        || !matches!(direct(&init.expr), Some(Expr::MethodCall(call))
            if call.method == "to_string" && call.args.is_empty() && call.turbofish.is_none()
                && direct(&call.receiver).and_then(ident) == Some(error))
    {
        return None;
    }
    let Expr::Match(matched) = direct(expr)? else {
        return None;
    };
    if direct(&matched.expr).and_then(ident) != Some(error) {
        return None;
    }
    // The explicit Database(_) alternative carries the backing DbErr;
    // other variants may deliberately use their own public Display.
    let mut database = matched
        .arms
        .iter()
        .filter(|arm| arm.attrs.is_empty() && database_arm(&arm.pat));
    let arm = database.next()?;
    if database.next().is_some() {
        return None;
    }
    let Expr::Call(call) = direct(&arm.body)? else {
        return None;
    };
    if symbols.sink(call) != Some(Sink::Internal)
        || !call
            .args
            .first()
            .is_some_and(|arg| raw_argument(arg, alias))
    {
        return None;
    }
    Some(call.span().start().line)
}

pub(super) fn scan(path: &std::path::Path, file: &syn::File, symbols: &Symbols) -> Option<usize> {
    if !(path.ends_with("crates/modules/rustok-profiles/src/graphql/query.rs")
        || path.ends_with("crates/modules/rustok-profiles/src/graphql/mutation.rs"))
        || !admitted_imports(file)
    {
        return None;
    }
    let mut functions = file.items.iter().filter_map(|item| match item {
        Item::Fn(function) if function.sig.ident == "map_profile_error" => Some(function),
        _ => None,
    });
    let function = functions.next()?;
    if functions.next().is_some() {
        return None;
    }
    adapter(function, symbols)
}
