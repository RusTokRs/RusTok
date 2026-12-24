//! Separate direct input-context rejection from the post-hoc database-row heuristic.
//! This is a narrow syntactic classification, not a proof of authorization.
use std::collections::BTreeSet;

use syn::spanned::Spanned;
use syn::{Expr, FnArg, ImplItem, Item, Member, Pat, Signature, Stmt, Type, UseTree};

use crate::syntax::{conditional_attributes, is_test_item};

fn path_is(path: &syn::Path, names: &[&str]) -> bool {
    path.segments.len() == names.len()
        && path
            .segments
            .iter()
            .zip(names)
            .all(|(segment, name)| segment.ident == *name && segment.arguments.is_empty())
}

fn use_binds(tree: &UseTree, parent: Option<&syn::Ident>, name: &str) -> bool {
    match tree {
        UseTree::Path(path) => use_binds(&path.tree, Some(&path.ident), name),
        UseTree::Group(group) => group.items.iter().any(|tree| use_binds(tree, parent, name)),
        UseTree::Name(item) if item.ident == "self" => parent.is_some_and(|id| id == name),
        UseTree::Name(item) => item.ident == name,
        UseTree::Rename(item) => item.rename == name,
        UseTree::Glob(_) => false,
    }
}

fn exact_import(tree: &UseTree, names: &[&str]) -> bool {
    match (tree, names) {
        (UseTree::Path(path), [first, rest @ ..]) if path.ident == *first => {
            exact_import(&path.tree, rest)
        }
        (UseTree::Group(group), _) => group.items.iter().any(|tree| exact_import(tree, names)),
        (UseTree::Name(item), [name]) => item.ident == *name,
        _ => false,
    }
}

fn contains_glob(tree: &UseTree) -> bool {
    match tree {
        UseTree::Path(path) => contains_glob(&path.tree),
        UseTree::Group(group) => group.items.iter().any(contains_glob),
        UseTree::Glob(_) => true,
        _ => false,
    }
}

fn known_prelude(tree: &UseTree) -> bool {
    matches!(tree, UseTree::Path(path) if path.ident == "leptos"
        && matches!(path.tree.as_ref(), UseTree::Path(prelude) if prelude.ident == "prelude"
            && matches!(prelude.tree.as_ref(), UseTree::Glob(_))))
}

fn unmodeled_attributes(attrs: &[syn::Attribute]) -> bool {
    is_test_item(attrs)
        || attrs.iter().any(|attr| {
            !["cfg", "doc", "inline", "allow", "expect", "must_use"]
                .iter()
                .any(|name| attr.path().is_ident(name))
        })
}

fn named_item(item: &Item, name: &str) -> bool {
    match item {
        Item::Mod(item) => item.ident == name,
        Item::Struct(item) => item.ident == name,
        Item::Enum(item) => item.ident == name,
        Item::Union(item) => item.ident == name,
        Item::Trait(item) => item.ident == name,
        Item::TraitAlias(item) => item.ident == name,
        Item::Type(item) => item.ident == name,
        Item::ExternCrate(item) => {
            item.rename
                .as_ref()
                .map_or(&item.ident, |(_, rename)| rename)
                == name
        }
        _ => false,
    }
}

struct TypeName {
    root: &'static str,
    name: &'static str,
    qualified: bool,
    short: bool,
}

impl TypeName {
    fn new(file: &syn::File, root: &'static str, name: &'static str) -> Self {
        // Resolve explicit import evidence once per file, not once per function.
        let mut qualified = true;
        let mut short = true;
        let mut imports = 0;
        for item in &file.items {
            qualified &= !named_item(item, root);
            short &= !named_item(item, name);
            if let Item::Use(item) = item {
                qualified &= !use_binds(&item.tree, None, root)
                    && (!contains_glob(&item.tree) || known_prelude(&item.tree));
                if use_binds(&item.tree, None, name) {
                    if conditional_attributes(&item.attrs)
                        || !exact_import(&item.tree, &[root, name])
                    {
                        short = false;
                    }
                    imports += 1;
                }
            }
        }
        Self {
            root,
            name,
            qualified,
            short: qualified && short && imports == 1,
        }
    }

    fn matches(&self, ty: &Type) -> bool {
        let Type::Path(ty) = ty else { return false };
        ty.qself.is_none()
            && ((self.qualified && path_is(&ty.path, &[self.root, self.name]))
                || (self.short && ty.path.is_ident(self.name)))
    }
}

struct ContextTypes {
    tenant: TypeName,
    auth: TypeName,
    request: TypeName,
}

fn plain_param(arg: &FnArg) -> Option<(&syn::Ident, &Type)> {
    let FnArg::Typed(arg) = arg else { return None };
    let Pat::Ident(pat) = arg.pat.as_ref() else {
        return None;
    };
    (pat.by_ref.is_none()
        && pat.mutability.is_none()
        && pat.subpat.is_none()
        && !conditional_attributes(&arg.attrs)
        && !conditional_attributes(&pat.attrs))
    .then_some((&pat.ident, arg.ty.as_ref()))
}

fn ident(expr: &Expr) -> Option<&syn::Ident> {
    let Expr::Path(path) = expr else { return None };
    (path.qself.is_none() && !conditional_attributes(&path.attrs))
        .then(|| path.path.get_ident())
        .flatten()
}

fn rejecting_guard(stmt: &Stmt) -> Option<&syn::ExprIf> {
    let Stmt::Expr(Expr::If(guard), _) = stmt else {
        return None;
    };
    if conditional_attributes(&guard.attrs) || guard.else_branch.is_some() {
        return None;
    }
    let [Stmt::Expr(Expr::Return(exit), _)] = guard.then_branch.stmts.as_slice() else {
        return None;
    };
    let Some(Expr::Call(call)) = exit.expr.as_deref() else {
        return None;
    };
    (ident(&call.func).is_some_and(|name| name == "Err")
        && call.args.len() == 1
        && !conditional_attributes(&exit.attrs)
        && !conditional_attributes(&call.attrs))
    .then_some(guard)
}

fn classify(
    types: &ContextTypes,
    sig: &Signature,
    block: &syn::Block,
    lines: &mut BTreeSet<usize>,
) {
    // No generic, mutable, destructured, or aliased arguments are inferred.
    if !sig.generics.params.is_empty() {
        return;
    }
    let params: Vec<_> = sig.inputs.iter().filter_map(plain_param).collect();
    if !params
        .iter()
        .any(|(id, ty)| *id == "tenant_id" && types.tenant.matches(ty))
    {
        return;
    }
    let contexts: Vec<_> = params
        .iter()
        .filter_map(|(id, ty)| {
            let Type::Reference(reference) = ty else {
                return None;
            };
            (reference.mutability.is_none()
                && (types.auth.matches(&reference.elem) || types.request.matches(&reference.elem)))
            .then_some(*id)
        })
        .collect();
    if contexts.is_empty() {
        return;
    }
    // Only the leading sequence of direct error-return guards is eligible.
    // Stop before any binding, opaque helper, or other operation.
    for stmt in &block.stmts {
        let Some(guard) = rejecting_guard(stmt) else {
            break;
        };
        let Expr::Binary(condition) = guard.cond.as_ref() else {
            continue;
        };
        if !matches!(condition.op, syn::BinOp::Ne(_))
            || conditional_attributes(&condition.attrs)
            || !ident(&condition.right).is_some_and(|name| name == "tenant_id")
        {
            continue;
        }
        let Expr::Field(field) = condition.left.as_ref() else {
            continue;
        };
        let line = guard.if_token.span().start().line;
        if condition.span().start().line == line
            && condition.span().end().line == line
            && !conditional_attributes(&field.attrs)
            && matches!(&field.member, Member::Named(name) if name == "tenant_id")
            && ident(&field.base).is_some_and(|id| contexts.contains(&id))
        {
            lines.insert(line);
        }
    }
}

pub(in crate::hygiene) fn lines(file: &syn::File) -> BTreeSet<usize> {
    let mut lines = BTreeSet::new();
    let types = ContextTypes {
        tenant: TypeName::new(file, "uuid", "Uuid"),
        auth: TypeName::new(file, "rustok_api", "AuthContext"),
        request: TypeName::new(file, "rustok_api", "RequestContext"),
    };
    for item in &file.items {
        match item {
            Item::Fn(function) if !unmodeled_attributes(&function.attrs) => {
                classify(&types, &function.sig, &function.block, &mut lines);
            }
            Item::Impl(implementation)
                if !unmodeled_attributes(&implementation.attrs)
                    && implementation.trait_.is_none()
                    && implementation.generics.params.is_empty() =>
            {
                for item in &implementation.items {
                    if let ImplItem::Fn(method) = item
                        && !unmodeled_attributes(&method.attrs)
                    {
                        classify(&types, &method.sig, &method.block, &mut lines);
                    }
                }
            }
            _ => {}
        }
    }
    lines
}
