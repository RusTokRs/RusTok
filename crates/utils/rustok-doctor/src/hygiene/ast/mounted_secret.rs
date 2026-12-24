//! Review the documented mounted-secret owner, not arbitrary filesystem paths.
//! The recognized containment check is not a guarantee against later path
//! replacement, and metadata length is not a limit on a subsequent read.
use syn::spanned::Spanned;
use syn::{Expr, Item, Member, Pat, Stmt, UnOp};

use super::{AstFinding, Severity};
use crate::catalog::rule::MOUNTED_SECRET_READ_BOUNDARY;
use crate::syntax::{conditional_attributes, expression_attributes};

mod manifest_file;
mod remote_credential;
pub(in crate::hygiene) use manifest_file::scan as scan_manifest_files;
pub(in crate::hygiene) use remote_credential::{scan as scan_remote, scan_startup};

fn qualified_call<'a>(expr: &'a Expr, path: &[&str], arity: usize) -> Option<&'a syn::ExprCall> {
    let Expr::Call(call) = expr else { return None };
    (call.args.len() == arity
        && !conditional_attributes(&call.attrs)
        && path_expr(&call.func, path))
    .then_some(call)
}

fn plain_binding(pat: &Pat, name: &str) -> bool {
    matches!(pat, Pat::Ident(binding) if binding.ident == name
        && binding.by_ref.is_none() && binding.mutability.is_none()
        && binding.subpat.is_none() && !conditional_attributes(&binding.attrs))
}

fn root_shadowed(
    file: &syn::File,
    root: &str,
    admitted_import: impl Fn(&syn::ItemUse) -> bool,
) -> bool {
    let mut budget = 1024;
    file.items.iter().any(|item| match item {
        Item::Mod(module) => module.ident == root,
        Item::Type(ty) => ty.ident == root,
        Item::Struct(item) => item.ident == root,
        Item::Enum(item) => item.ident == root,
        Item::Union(item) => item.ident == root,
        Item::Trait(item) => item.ident == root,
        Item::ExternCrate(item) => item.rename.as_ref().is_some_and(|(_, name)| name == root),
        Item::Use(item) => {
            !admitted_import(item)
                && super::rust_patterns::imports_possible_root_shadow(&item.tree, root, &mut budget)
        }
        _ => false,
    })
}

fn path_is(path: &syn::Path, names: &[&str]) -> bool {
    path.segments.len() == names.len()
        && path
            .segments
            .iter()
            .zip(names)
            .all(|(part, name)| part.ident == *name && part.arguments.is_empty())
}

fn path_expr(expr: &Expr, names: &[&str]) -> bool {
    matches!(expr, Expr::Path(path) if path.qself.is_none() && path_is(&path.path, names))
}

fn borrowed(expr: &Expr, name: &str) -> bool {
    path_expr(expr, &[name])
        || matches!(expr, Expr::Reference(reference)
            if reference.mutability.is_none() && path_expr(&reference.expr, &[name]))
}

fn method<'a>(expr: &'a Expr, name: &str, arity: usize) -> Option<&'a syn::ExprMethodCall> {
    let Expr::MethodCall(call) = expr else {
        return None;
    };
    (call.method == name
        && call.args.len() == arity
        && call.turbofish.is_none()
        && !conditional_attributes(&call.attrs))
    .then_some(call)
}

fn root_expr(expr: &Expr, legacy: bool) -> bool {
    if legacy {
        matches!(expr, Expr::Field(field) if matches!(&field.member, Member::Named(name) if name == "root")
            && path_expr(&field.base, &["self"]))
    } else {
        path_expr(expr, &["root"])
    }
}

// Recognize only the direct result/await adapter chain used by the owner.
// Unknown transforms, closures and conditional expressions are not followed.
fn direct_operation(mut expr: &Expr) -> Option<&Expr> {
    for _ in 0..16 {
        if conditional_attributes(expression_attributes(expr)) {
            return None;
        }
        expr = match expr {
            Expr::Try(inner) => &inner.expr,
            Expr::Await(inner) => &inner.base,
            Expr::Paren(inner) => &inner.expr,
            Expr::MethodCall(call) if call.method == "map_err" && call.args.len() == 1 => {
                &call.receiver
            }
            _ => return Some(expr),
        };
    }
    None
}

fn local(stmt: &Stmt) -> Option<(&syn::PatIdent, &Expr)> {
    let Stmt::Local(local) = stmt else {
        return None;
    };
    let Pat::Ident(binding) = &local.pat else {
        return None;
    };
    let init = local.init.as_ref()?;
    (!conditional_attributes(&local.attrs)
        && !conditional_attributes(&binding.attrs)
        && binding.by_ref.is_none()
        && binding.subpat.is_none()
        && init.diverge.is_none())
    .then_some((binding, init.expr.as_ref()))
}

fn named_local<'a>(stmt: &'a Stmt, name: &str, immutable: bool) -> Option<&'a Expr> {
    let (binding, expr) = local(stmt)?;
    (binding.ident == name && (!immutable || binding.mutability.is_none())).then_some(expr)
}

fn canonicalized(expr: &Expr, receiver: impl Fn(&Expr) -> bool) -> bool {
    matches!(expr, Expr::Try(_))
        && direct_operation(expr)
            .and_then(|expr| method(expr, "canonicalize", 0))
            .is_some_and(|call| receiver(&call.receiver))
}

fn containment(stmt: &Stmt, legacy: bool) -> bool {
    if legacy {
        let Stmt::Expr(Expr::If(guard), _) = stmt else {
            return false;
        };
        let Expr::Unary(condition) = guard.cond.as_ref() else {
            return false;
        };
        guard.else_branch.is_none()
            && !conditional_attributes(&guard.attrs)
            && matches!(condition.op, UnOp::Not(_))
            && method(&condition.expr, "starts_with", 1).is_some_and(|call| {
                path_expr(&call.receiver, &["path"]) && borrowed(&call.args[0], "root")
            })
            && matches!(&guard.then_branch.stmts[..], [Stmt::Expr(Expr::Return(ret), _)]
                if matches!(ret.expr.as_deref(), Some(Expr::Call(call))
                    if path_expr(&call.func, &["Err"]) && call.args.len() == 1))
    } else {
        named_local(stmt, "relative", true).is_some_and(|expr| {
            matches!(expr, Expr::Try(_))
                && direct_operation(expr)
                    .and_then(|expr| method(expr, "strip_prefix", 1))
                    .is_some_and(|call| {
                        path_expr(&call.receiver, &["path"]) && borrowed(&call.args[0], "root")
                    })
        })
    }
}

fn canonical_prefix(stmts: &[Stmt], legacy: bool) -> bool {
    let [join, root, path, guard, ..] = stmts else {
        return false;
    };
    named_local(join, "path", true)
        .and_then(|expr| method(expr, "join", 1))
        .is_some_and(|call| root_expr(&call.receiver, legacy) && path_expr(&call.args[0], &["key"]))
        && named_local(root, "root", true)
            .is_some_and(|expr| canonicalized(expr, |expr| root_expr(expr, legacy)))
        && named_local(path, "path", true)
            .is_some_and(|expr| canonicalized(expr, |expr| path_expr(expr, &["path"])))
        && containment(guard, legacy)
}

fn path_reopen(expr: &Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    call.args.len() == 1
        && borrowed(&call.args[0], "path")
        && [
            &["std", "fs", "read_to_string"][..],
            &["tokio", "fs", "read_to_string"][..],
            &["std", "fs", "read"][..],
            &["tokio", "fs", "read"][..],
            &["std", "fs", "File", "open"][..],
            &["tokio", "fs", "File", "open"][..],
            &["File", "open"][..],
        ]
        .iter()
        .any(|names| path_expr(&call.func, names))
}

fn descriptor_open(expr: &Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    call.args.len() == 2
        && path_expr(&call.func, &["open_mounted_secret"])
        && borrowed(&call.args[0], "root")
        && path_expr(&call.args[1], &["relative"])
}

fn read_receiver(expr: &Expr) -> Option<&Expr> {
    let call = method(expr, "read_to_string", 1).or_else(|| method(expr, "read_to_end", 1))?;
    matches!(&call.args[0], Expr::Reference(reference) if reference.mutability.is_some())
        .then_some(call.receiver.as_ref())
}

#[derive(Clone, Copy)]
enum Boundary {
    PathReopen,
    UnboundedDescriptor,
    TruncatingCap,
}

fn finding(line: usize, boundary: Boundary) -> AstFinding {
    let (rule_name, message) = match boundary {
        Boundary::PathReopen => (
            "Mounted Secret Reopened By Path After Containment",
            "The recognized canonical mount path is reopened by name after its containment check; the checked path can be replaced before the open.",
        ),
        Boundary::UnboundedDescriptor => (
            "Mounted Secret Descriptor Read Without Byte Budget",
            "The recognized mount descriptor is read to completion without a bounded reader. Metadata length does not bound subsequent bytes.",
        ),
        Boundary::TruncatingCap => (
            "Mounted Secret Read Cap Cannot Detect Oversize",
            "The recognized mount descriptor is read with a cap equal to the maximum accepted size. An oversized value cannot be distinguished from a value exactly at the limit by the returned length.",
        ),
    };
    AstFinding {
        line,
        pattern_id: MOUNTED_SECRET_READ_BOUNDARY,
        rule_name,
        severity: Severity::High,
        message: message.to_owned(),
        suggested_fix: "Use the owner root-relative descriptor open without substituted symlinks on Unix, verify regular-file metadata, enforce the byte budget while reading up to the maximum plus one, and reject oversize before returning a secret.".to_owned(),
    }
}

fn scan_body(stmts: &[Stmt], legacy: bool, findings: &mut Vec<AstFinding>) {
    if !canonical_prefix(stmts, legacy) {
        return;
    }
    let mut descriptor = false;
    for stmt in &stmts[4..] {
        // The immutable path/root bindings are understood only while they
        // remain in scope, and a recognized opened descriptor is not followed
        // through arbitrary aliases or new bindings.
        let expr = if matches!(stmt, Stmt::Local(_)) {
            let Some((binding, init)) = local(stmt) else {
                break;
            };
            if binding.ident == "root" || binding.ident == "path" || binding.ident == "relative" {
                break;
            }
            if binding.ident == "file" {
                descriptor = !legacy
                    && matches!(init, Expr::Try(_))
                    && direct_operation(init).is_some_and(descriptor_open);
            }
            init
        } else if let Stmt::Expr(expr, _) = stmt {
            if matches!(expr, Expr::Assign(assign) if path_expr(&assign.left, &["file"])) {
                descriptor = false;
            }
            expr
        } else {
            break;
        };
        let Some(operation) = direct_operation(expr) else {
            continue;
        };
        if path_reopen(operation) {
            findings.push(finding(operation.span().start().line, Boundary::PathReopen));
            continue;
        }
        if descriptor && let Some(receiver) = read_receiver(operation) {
            if path_expr(receiver, &["file"]) {
                findings.push(finding(
                    operation.span().start().line,
                    Boundary::UnboundedDescriptor,
                ));
            } else if method(receiver, "take", 1).is_some_and(|take| {
                path_expr(&take.receiver, &["file"])
                    && path_expr(&take.args[0], &["MAX_MOUNTED_SECRET_BYTES"])
            }) {
                findings.push(finding(
                    operation.span().start().line,
                    Boundary::TruncatingCap,
                ));
            }
        }
    }
}

pub(in crate::hygiene) fn scan(file: &syn::File) -> Vec<AstFinding> {
    let mut findings = Vec::new();
    for item in &file.items {
        match item {
            Item::Impl(implementation)
                if !conditional_attributes(&implementation.attrs)
                    && implementation
                        .trait_
                        .as_ref()
                        .is_some_and(|(path, _)| path_is(path, &["SecretResolver"]))
                    && matches!(implementation.self_ty.as_ref(), syn::Type::Path(path)
                        if path.qself.is_none() && path_is(&path.path, &["MountedFileResolver"])) =>
            {
                for item in &implementation.items {
                    if let syn::ImplItem::Fn(method) = item
                        && method.sig.ident == "resolve"
                        && !conditional_attributes(&method.attrs)
                    {
                        scan_body(&method.block.stmts, true, &mut findings);
                    }
                }
            }
            Item::Fn(function)
                if function.sig.ident == "read_mounted_secret"
                    && !conditional_attributes(&function.attrs) =>
            {
                scan_body(&function.block.stmts, false, &mut findings);
            }
            _ => {}
        }
    }
    findings
}
