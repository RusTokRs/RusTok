//! Local composition and package manifests are a distinct file-size boundary.
//! Select only the server manifest owners, not every TOML parser or path.
use std::path::Path;

use syn::spanned::Spanned;
use syn::{Expr, FnArg, Item, Pat, Stmt, Type, UseTree};

use super::{
    AstFinding, Severity, method, named_local, path_expr, path_is, plain_binding, qualified_call,
    root_shadowed,
};
use crate::catalog::rule::RUST_FULL_STREAM_BUFFER;
use crate::syntax::conditional_attributes;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Owner {
    Manager,
    Corequisites,
    Validation,
}

fn admitted_glob(import: &syn::ItemUse, owner: Owner) -> bool {
    // The manager deliberately reexports its three local contract modules.
    // Validation imports the sibling types; none of them exports these roots.
    // No arbitrary wildcard import is admitted.
    if conditional_attributes(&import.attrs) {
        return false;
    }
    let UseTree::Path(path) = &import.tree else {
        return false;
    };
    match owner {
        Owner::Manager => {
            matches!(import.vis, syn::Visibility::Public(_))
                && ["plans", "types", "validation"]
                    .iter()
                    .any(|name| path.ident == *name)
                && matches!(path.tree.as_ref(), UseTree::Glob(_))
        }
        Owner::Validation => {
            path.ident == "super"
                && matches!(path.tree.as_ref(), UseTree::Path(types)
                if types.ident == "types" && matches!(types.tree.as_ref(), UseTree::Glob(_)))
        }
        Owner::Corequisites => false,
    }
}

fn admitted_signature(sig: &syn::Signature, attrs: &[syn::Attribute], body: &syn::Block) -> bool {
    !conditional_attributes(attrs)
        && sig.generics.params.is_empty()
        && !body.stmts.iter().any(|stmt| matches!(stmt, Stmt::Item(_)))
}

fn parameter(sig: &syn::Signature, index: usize, name: &str) -> bool {
    matches!(sig.inputs.iter().nth(index), Some(FnArg::Typed(arg))
        if !conditional_attributes(&arg.attrs) && plain_binding(&arg.pat, name))
}

fn borrowed(expr: &Expr, name: &str) -> bool {
    matches!(expr, Expr::Reference(reference)
        if reference.mutability.is_none() && !conditional_attributes(&reference.attrs)
            && path_expr(&reference.expr, &[name]))
}

fn mapped(expr: &Expr, propagate: bool) -> Option<&Expr> {
    let expr = if propagate {
        let Expr::Try(propagate) = expr else {
            return None;
        };
        if conditional_attributes(&propagate.attrs) {
            return None;
        }
        propagate.expr.as_ref()
    } else {
        expr
    };
    let map = method(expr, "map_err", 1)?;
    matches!(&map.args[0], Expr::Closure(closure) if !conditional_attributes(&closure.attrs))
        .then_some(map.receiver.as_ref())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadShape {
    AsyncValue,
    SyncValue,
    SyncReference,
}

fn read_call(expr: &Expr, shape: ReadShape) -> Option<usize> {
    let (expr, root) = if shape == ReadShape::AsyncValue {
        let Expr::Await(wait) = expr else { return None };
        if conditional_attributes(&wait.attrs) {
            return None;
        }
        (wait.base.as_ref(), "tokio")
    } else {
        (expr, "std")
    };
    let read = qualified_call(expr, &[root, "fs", "read_to_string"], 1)?;
    (if shape == ReadShape::SyncReference {
        borrowed(&read.args[0], "path")
    } else {
        path_expr(&read.args[0], &["path"])
    })
    .then_some(read.span().start().line)
}

fn parse_call(expr: &Expr, parser: &[&str], propagate: bool) -> bool {
    mapped(expr, propagate)
        .and_then(|expr| qualified_call(expr, parser, 1))
        .is_some_and(|parse| borrowed(&parse.args[0], "raw"))
}

fn manager_read(method_item: &syn::ImplItemFn) -> Option<usize> {
    let sig = &method_item.sig;
    let asynchronous = sig.asyncness.is_some();
    if !admitted_signature(sig, &method_item.attrs, &method_item.block)
        || sig.inputs.len() != 1
        || !parameter(sig, 0, "path")
        || !(if asynchronous {
            sig.ident == "load_from_path_async"
        } else {
            sig.ident == "load_from_path" || sig.ident == "read_module_package_manifest"
        })
    {
        return None;
    }
    let [path, read, Stmt::Expr(parsed, None)] = method_item.block.stmts.as_slice() else {
        return None;
    };
    if !method(named_local(path, "path", true)?, "as_ref", 0)
        .is_some_and(|call| path_expr(&call.receiver, &["path"]))
        || !parse_call(parsed, &["toml", "from_str"], false)
    {
        return None;
    }
    read_call(
        mapped(named_local(read, "raw", true)?, true)?,
        if asynchronous {
            ReadShape::AsyncValue
        } else {
            ReadShape::SyncValue
        },
    )
}

fn tuple_binding(pattern: &Pat, constructor: &str, name: &str) -> bool {
    matches!(pattern, Pat::TupleStruct(pattern)
        if pattern.qself.is_none() && pattern.path.is_ident(constructor)
            && !conditional_attributes(&pattern.attrs) && pattern.elems.len() == 1
            && plain_binding(&pattern.elems[0], name))
}

fn package_path(stmt: &Stmt) -> bool {
    let Stmt::Local(local) = stmt else {
        return false;
    };
    let Some(init) = &local.init else {
        return false;
    };
    !conditional_attributes(&local.attrs)
        && tuple_binding(&local.pat, "Some", "path")
        && init.diverge.is_some()
        && qualified_call(&init.expr, &["module_package_manifest_path"], 1)
            .is_some_and(|call| path_expr(&call.args[0], &["spec"]))
}

fn exists_guard(stmt: &Stmt) -> bool {
    let Stmt::Expr(Expr::If(guard), _) = stmt else {
        return false;
    };
    let Expr::Unary(condition) = guard.cond.as_ref() else {
        return false;
    };
    !conditional_attributes(&guard.attrs)
        && !conditional_attributes(&condition.attrs)
        && matches!(condition.op, syn::UnOp::Not(_))
        && guard.else_branch.is_none()
        && method(&condition.expr, "exists", 0)
            .is_some_and(|call| path_expr(&call.receiver, &["path"]))
        && matches!(
            guard.then_branch.stmts.as_slice(),
            [Stmt::Expr(Expr::Return(_), _)]
        )
}

fn typed_package_parser(stmt: &Stmt) -> bool {
    let Stmt::Local(local) = stmt else {
        return false;
    };
    let Pat::Type(binding) = &local.pat else {
        return false;
    };
    let Some(init) = &local.init else {
        return false;
    };
    !conditional_attributes(&local.attrs)
        && !conditional_attributes(&binding.attrs)
        && plain_binding(&binding.pat, "package_manifest")
        && matches!(binding.ty.as_ref(), Type::Path(ty)
            if ty.qself.is_none() && ty.path.is_ident("ModulePackageManifest"))
        && init.diverge.is_none()
        && parse_call(&init.expr, &["toml", "from_str"], true)
}

fn optional_read(expr: &Expr) -> Option<usize> {
    let Expr::Match(matched) = expr else {
        return None;
    };
    if conditional_attributes(&matched.attrs) {
        return None;
    }
    // The first success arm forwards the same raw string. The match handles
    // missing and other I/O errors separately, but cannot bound the read.
    let [success, rest @ ..] = matched.arms.as_slice() else {
        return None;
    };
    if rest.is_empty()
        || conditional_attributes(&success.attrs)
        || !tuple_binding(&success.pat, "Ok", "raw")
        || !path_expr(&success.body, &["raw"])
        || !rest.iter().all(|arm| {
            let pattern = match &arm.pat {
                Pat::Guard(guard) if !conditional_attributes(&guard.attrs) => guard.pat.as_ref(),
                other => other,
            };
            !conditional_attributes(&arm.attrs) && tuple_binding(pattern, "Err", "error")
        })
    {
        return None;
    }
    read_call(&matched.expr, ReadShape::SyncReference)
}

fn package_read(function: &syn::ItemFn, owner: Owner) -> Option<usize> {
    let sig = &function.sig;
    if !admitted_signature(sig, &function.attrs, &function.block) || sig.asyncness.is_some() {
        return None;
    }
    match owner {
        Owner::Corequisites
            if sig.ident == "load_package_corequisites"
                && sig.inputs.len() == 1
                && parameter(sig, 0, "spec") =>
        {
            let [path, guard, read, Stmt::Expr(parsed, None)] = function.block.stmts.as_slice()
            else {
                return None;
            };
            if !package_path(path)
                || !exists_guard(guard)
                || !parse_call(
                    parsed,
                    &["rustok_manifest", "parse_package_corequisites"],
                    false,
                )
            {
                return None;
            }
            read_call(
                mapped(named_local(read, "raw", true)?, true)?,
                ReadShape::SyncReference,
            )
        }
        Owner::Validation
            if sig.ident == "module_package_ui_surface_flags"
                && sig.inputs.len() == 1
                && parameter(sig, 0, "spec") =>
        {
            let [path, guard, read, parsed, ..] = function.block.stmts.as_slice() else {
                return None;
            };
            if !package_path(path) || !exists_guard(guard) || !typed_package_parser(parsed) {
                return None;
            }
            read_call(
                mapped(named_local(read, "raw", true)?, true)?,
                ReadShape::SyncReference,
            )
        }
        Owner::Validation
            if sig.ident == "apply_module_package_manifest_inner"
                && sig.inputs.len() == 3
                && parameter(sig, 1, "spec") =>
        {
            let [path, read, parsed, ..] = function.block.stmts.as_slice() else {
                return None;
            };
            if !package_path(path) || !typed_package_parser(parsed) {
                return None;
            }
            optional_read(named_local(read, "raw", true)?)
        }
        _ => None,
    }
}

fn finding(line: usize) -> AstFinding {
    AstFinding {
        line,
        pattern_id: RUST_FULL_STREAM_BUFFER,
        rule_name: "Module Manifest Materialized Without Visible Byte Limit",
        severity: Severity::Medium,
        message: "The recognized server composition or package manifest reader consumes the selected file to completion before parsing without a visible enforced byte budget. Manifest schema, package availability and error handling do not bound the read.".to_owned(),
        suggested_fix: "Enforce an owner-approved byte limit on the admitted regular-file descriptor, reading at most the limit plus one byte and rejecting oversized or invalid UTF-8 inputs before parsing. Preserve missing-package and other I/O error distinctions and manifest ownership.".to_owned(),
    }
}

pub(in crate::hygiene) fn scan(path: &Path, file: &syn::File) -> Vec<AstFinding> {
    let owner = if path.ends_with("apps/server/src/modules/manifest/mod.rs") {
        Owner::Manager
    } else if path.ends_with("apps/server/src/modules/manifest/corequisites.rs") {
        Owner::Corequisites
    } else if path.ends_with("apps/server/src/modules/manifest/validation.rs") {
        Owner::Validation
    } else {
        return Vec::new();
    };
    if ["std", "tokio", "toml", "rustok_manifest"]
        .iter()
        .any(|root| root_shadowed(file, root, |import| admitted_glob(import, owner)))
    {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for item in &file.items {
        match item {
            Item::Impl(implementation)
                if owner == Owner::Manager
                    && !conditional_attributes(&implementation.attrs)
                    && implementation.trait_.is_none()
                    && implementation.generics.params.is_empty()
                    && matches!(implementation.self_ty.as_ref(), Type::Path(ty) if ty.qself.is_none() && path_is(&ty.path, &["ManifestManager"])) =>
            {
                for item in &implementation.items {
                    if let syn::ImplItem::Fn(method) = item {
                        findings.extend(manager_read(method).map(finding));
                    }
                }
            }
            Item::Fn(function) if owner != Owner::Manager => {
                findings.extend(package_read(function, owner).map(finding))
            }
            _ => {}
        }
    }
    findings
}
