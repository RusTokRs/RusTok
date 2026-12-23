//! Whole-object reads through a file-local, explicitly typed StorageRuntime
//! field. No receiver-name guessing or type propagation across modules.
use super::{
    conditional_attributes, conditional_expression, conditional_statement, is_test_item,
    path_matches, strip_parens,
};
use std::collections::{BTreeMap, BTreeSet};
use syn::{Expr, ExprMethodCall, GenericParam, Generics, Item, Member, Stmt, Type, UseTree};

fn imports(tree: &UseTree, root: &str, name: &str) -> bool {
    let UseTree::Path(path) = tree else {
        return false;
    };
    path.ident == root
        && match path.tree.as_ref() {
            UseTree::Name(item) => item.ident == name,
            UseTree::Group(group) => group
                .items
                .iter()
                .any(|item| matches!(item, UseTree::Name(item) if item.ident == name)),
            _ => false,
        }
}

fn root_name(name: &syn::Ident) -> bool {
    name == "rustok_storage" || name == "object_store"
}

fn imports_root_name(tree: &UseTree, remaining: &mut usize) -> bool {
    let Some(next) = remaining.checked_sub(1) else {
        // Fail closed for an exceptionally large unresolved import tree.
        return true;
    };
    *remaining = next;
    match tree {
        UseTree::Path(path) => imports_root_name(&path.tree, remaining),
        UseTree::Name(name) => root_name(&name.ident),
        UseTree::Rename(rename) => root_name(&rename.rename),
        UseTree::Group(group) => group
            .items
            .iter()
            .any(|item| imports_root_name(item, remaining)),
        UseTree::Glob(_) => false,
    }
}

fn shadowed(generics: &Generics) -> bool {
    generics.params.iter().any(|param| match param {
        GenericParam::Type(param) => {
            param.ident == "StorageRuntime" || param.ident == "rustok_storage"
        }
        GenericParam::Const(param) => {
            param.ident == "StorageRuntime" || param.ident == "rustok_storage"
        }
        GenericParam::Lifetime(_) => false,
    })
}

fn supported(attrs: &[syn::Attribute], generics: &Generics) -> bool {
    !is_test_item(attrs) && !conditional_attributes(attrs) && !shadowed(generics)
}

fn storage_type(ty: &Type, imported: bool) -> bool {
    matches!(ty, Type::Path(path) if path.qself.is_none()
        && path.path.segments.iter().all(|segment| segment.arguments.is_empty())
        && (path_matches(&path.path, &["rustok_storage::StorageRuntime"])
            || (imported && path.path.is_ident("StorageRuntime"))))
}

// Accept precisely an awaited, propagated method (optionally map_err).
fn awaited(expression: &Expr) -> Option<&ExprMethodCall> {
    if conditional_expression(expression) {
        return None;
    }
    let Expr::Try(tried) = strip_parens(expression) else {
        return None;
    };
    if !tried.attrs.is_empty() {
        return None;
    }
    let mut value = strip_parens(&tried.expr);
    if let Expr::MethodCall(map) = value
        && map.method == "map_err"
        && map.attrs.is_empty()
        && map.args.len() == 1
        && map.turbofish.is_none()
    {
        value = strip_parens(&map.receiver);
    }
    let Expr::Await(awaited) = value else {
        return None;
    };
    if !awaited.attrs.is_empty() {
        return None;
    }
    let Expr::MethodCall(method) = strip_parens(&awaited.base) else {
        return None;
    };
    (method.attrs.is_empty() && method.turbofish.is_none()).then_some(method)
}

fn whole_object(expression: &Expr, fields: &BTreeSet<String>) -> Option<usize> {
    let bytes = awaited(expression)?;
    if bytes.method != "bytes" || !bytes.args.is_empty() {
        return None;
    }
    let get = awaited(&bytes.receiver)?;
    if get.method != "get" || get.args.len() != 1 {
        return None;
    }
    let Expr::Field(objects) = strip_parens(&get.receiver) else {
        return None;
    };
    if !objects.attrs.is_empty()
        || !matches!(&objects.member, Member::Named(name) if name == "objects")
    {
        return None;
    }
    let Expr::Field(storage) = strip_parens(&objects.base) else {
        return None;
    };
    if !storage.attrs.is_empty()
        || !matches!(&storage.member, Member::Named(name) if fields.contains(&name.to_string()))
        || !matches!(strip_parens(&storage.base), Expr::Path(path)
            if path.attrs.is_empty() && path.qself.is_none() && path.path.is_ident("self"))
    {
        return None;
    }
    Some(bytes.method.span().start().line)
}

pub(super) fn scan(file: &syn::File, lines: &[crate::source::SourceLine<'_>]) -> Vec<usize> {
    if is_test_item(&file.attrs)
        || !lines
            .iter()
            .any(|line| line.syntax.contains("StorageRuntime"))
        || !lines.iter().any(|line| line.syntax.contains("bytes"))
        || file.items.iter().any(|item| match item {
            Item::Mod(module) => root_name(&module.ident),
            Item::ExternCrate(item) => item
                .rename
                .as_ref()
                .is_some_and(|(_, name)| root_name(name)),
            Item::Use(item) => imports_root_name(&item.tree, &mut 256),
            _ => false,
        })
    {
        return Vec::new();
    }
    let imported = |root, name| {
        file.items.iter().any(|item| {
            matches!(item, Item::Use(item)
        if item.attrs.is_empty() && imports(&item.tree, root, name))
        })
    };
    if !imported("object_store", "ObjectStoreExt") {
        return Vec::new();
    }
    let imported_storage = imported("rustok_storage", "StorageRuntime");
    let mut owners = BTreeMap::new();
    for item in &file.items {
        if let Item::Struct(owner) = item
            && supported(&owner.attrs, &owner.generics)
        {
            let fields: BTreeSet<_> = owner
                .fields
                .iter()
                .filter_map(|field| {
                    if conditional_attributes(&field.attrs)
                        || !storage_type(&field.ty, imported_storage)
                    {
                        return None;
                    }
                    field.ident.as_ref().map(ToString::to_string)
                })
                .collect();
            if !fields.is_empty() {
                owners.insert(owner.ident.to_string(), fields);
            }
        }
    }
    let mut output = Vec::new();
    for item in &file.items {
        let Item::Impl(implementation) = item else {
            continue;
        };
        if implementation.trait_.is_some()
            || !supported(&implementation.attrs, &implementation.generics)
        {
            continue;
        }
        let Type::Path(owner) = implementation.self_ty.as_ref() else {
            continue;
        };
        if owner.qself.is_some()
            || owner.path.leading_colon.is_some()
            || owner.path.segments.len() != 1
        {
            continue;
        }
        let Some(fields) = owners.get(&owner.path.segments[0].ident.to_string()) else {
            continue;
        };
        for member in &implementation.items {
            let syn::ImplItem::Fn(method) = member else {
                continue;
            };
            if method.sig.asyncness.is_none()
                || !supported(&method.attrs, &method.sig.generics)
                || !method.sig.receiver().is_some_and(|receiver| {
                    matches!(&receiver.kind, syn::ReceiverKind::Reference(_, _, None))
                        && receiver.attrs.is_empty()
                })
                || method
                    .block
                    .stmts
                    .iter()
                    .any(|stmt| matches!(stmt, Stmt::Item(_)))
            {
                continue;
            }
            for statement in &method.block.stmts {
                let Stmt::Local(local) = statement else {
                    continue;
                };
                if conditional_statement(statement) {
                    continue;
                }
                if let Some(init) = &local.init
                    && init.diverge.is_none()
                {
                    output.extend(whole_object(&init.expr, fields));
                }
            }
        }
    }
    output
}
