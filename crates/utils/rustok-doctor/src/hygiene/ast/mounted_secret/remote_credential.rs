//! The remote secret resolver's constructor-selected workload token and CA
//! files have a separate size contract from tenant-selected mounted secrets.
//! Do not infer path injection or prohibit projected-volume symlink rotation.
use syn::spanned::Spanned;
use syn::{Expr, Item, Member, Pat, Stmt, UseTree};

use super::{AstFinding, Severity, local, method, named_local, path_expr, path_is};
use crate::catalog::rule::RUST_FULL_STREAM_BUFFER;
use crate::syntax::conditional_attributes;

const CA_FILE: &str = "/var/run/secrets/kubernetes.io/serviceaccount/ca.crt";

fn mapped_operation<'a>(expr: &'a Expr, mapper: &str, asynchronous: bool) -> Option<&'a Expr> {
    let Expr::Try(propagate) = expr else {
        return None;
    };
    let map = method(&propagate.expr, "map_err", 1)?;
    if conditional_attributes(&propagate.attrs) || !path_expr(&map.args[0], &[mapper]) {
        return None;
    }
    if asynchronous {
        let Expr::Await(wait) = map.receiver.as_ref() else {
            return None;
        };
        (!conditional_attributes(&wait.attrs)).then_some(wait.base.as_ref())
    } else {
        Some(&map.receiver)
    }
}

fn qualified_call<'a>(expr: &'a Expr, path: &[&str], arity: usize) -> Option<&'a syn::ExprCall> {
    let Expr::Call(call) = expr else { return None };
    (call.args.len() == arity
        && !conditional_attributes(&call.attrs)
        && path_expr(&call.func, path))
    .then_some(call)
}

fn self_field_reference(expr: &Expr, name: &str) -> bool {
    matches!(expr, Expr::Reference(reference) if reference.mutability.is_none()
        && !conditional_attributes(&reference.attrs)
        && matches!(reference.expr.as_ref(), Expr::Field(field) if
            !conditional_attributes(&field.attrs)
            && matches!(&field.member, Member::Named(member) if member == name)
            && path_expr(&field.base, &["self"])))
}

fn binding_expr(expr: &Expr, name: &syn::Ident) -> bool {
    matches!(expr, Expr::Path(path) if path.qself.is_none()
        && !conditional_attributes(&path.attrs) && path.path.get_ident() == Some(name))
}

fn ca_file(expr: &Expr) -> bool {
    matches!(expr, Expr::Lit(literal) if !conditional_attributes(&literal.attrs)
        && matches!(&literal.lit, syn::Lit::Str(path) if path.value() == CA_FILE))
}

fn vault_token_line(method: &syn::ImplItemFn) -> Option<usize> {
    let [Stmt::Expr(Expr::Match(selection), None)] = method.block.stmts.as_slice() else {
        return None;
    };
    if conditional_attributes(&selection.attrs) || !self_field_reference(&selection.expr, "auth") {
        return None;
    }
    for arm in &selection.arms {
        let Pat::Struct(pattern) = &arm.pat else {
            continue;
        };
        if conditional_attributes(&arm.attrs)
            || conditional_attributes(&pattern.attrs)
            || pattern.qself.is_some()
            || !path_is(&pattern.path, &["VaultAuth", "Kubernetes"])
            || !pattern.fields.iter().any(|field| {
                !conditional_attributes(&field.attrs)
                    && matches!(&field.member, Member::Named(name) if name == "service_account_token_path")
                    && matches!(field.pat.as_ref(), Pat::Ident(binding)
                        if binding.ident == "service_account_token_path"
                            && binding.by_ref.is_none() && binding.mutability.is_none()
                            && binding.subpat.is_none() && !conditional_attributes(&binding.attrs))
            })
        {
            continue;
        }
        let Expr::Block(block) = arm.body.as_ref() else {
            continue;
        };
        if conditional_attributes(&block.attrs) {
            continue;
        }
        let Some(first) = block.block.stmts.first() else {
            continue;
        };
        let Some(read) = named_local(first, "jwt", true)
            .and_then(|expr| mapped_operation(expr, "vault_error", true))
            .and_then(|expr| qualified_call(expr, &["tokio", "fs", "read_to_string"], 1))
        else {
            continue;
        };
        if path_expr(&read.args[0], &["service_account_token_path"]) {
            return Some(read.span().start().line);
        }
    }
    None
}

fn async_kubernetes_read(method: &syn::ImplItemFn, ca: bool) -> Option<usize> {
    let (name, read_name) = if ca {
        ("ca", "read")
    } else {
        ("token", "read_to_string")
    };
    method.block.stmts.iter().find_map(|stmt| {
        let expr = named_local(stmt, name, true)?;
        let operation = mapped_operation(expr, "kubernetes_error", true)?;
        let read = qualified_call(operation, &["tokio", "fs", read_name], 1)?;
        (if ca {
            ca_file(&read.args[0])
        } else {
            self_field_reference(&read.args[0], "token_path")
        })
        .then_some(read.span().start().line)
    })
}

fn read_import(tree: &UseTree) -> bool {
    matches!(tree, UseTree::Path(std) if std.ident == "std"
        && matches!(std.tree.as_ref(), UseTree::Path(io) if io.ident == "io"
            && matches!(io.tree.as_ref(), UseTree::Name(read) if read.ident == "Read")))
}

fn sync_ca_block(expr: &Expr) -> Option<usize> {
    let Expr::Block(block) = expr else {
        return None;
    };
    if conditional_attributes(&block.attrs) {
        return None;
    }
    let [
        Stmt::Item(Item::Use(import)),
        file,
        buffer,
        Stmt::Expr(read, _),
        Stmt::Expr(tail, None),
    ] = block.block.stmts.as_slice()
    else {
        return None;
    };
    if !import.attrs.is_empty() || !read_import(&import.tree) {
        return None;
    }
    let (file, opened) = local(file)?;
    let (buffer, allocated) = local(buffer)?;
    let open = qualified_call(
        mapped_operation(opened, "kubernetes_error", false)?,
        &["std", "fs", "File", "open"],
        1,
    )?;
    let read = method(
        mapped_operation(read, "kubernetes_error", false)?,
        "read_to_end",
        1,
    )?;
    if ca_file(&open.args[0])
        && file.mutability.is_some()
        && buffer.mutability.is_some()
        && file.ident != buffer.ident
        && qualified_call(allocated, &["Vec", "new"], 0).is_some()
        && binding_expr(&read.receiver, &file.ident)
        && matches!(&read.args[0], Expr::Reference(reference) if reference.mutability.is_some()
            && !conditional_attributes(&reference.attrs)
            && binding_expr(&reference.expr, &buffer.ident))
        && binding_expr(tail, &buffer.ident)
    {
        Some(read.method.span().start().line)
    } else {
        None
    }
}

fn finding(line: usize) -> AstFinding {
    AstFinding {
        line,
        pattern_id: RUST_FULL_STREAM_BUFFER,
        rule_name: "Workload Credential Or Trust File Materialized Without Visible Byte Limit",
        severity: Severity::Medium,
        message: "The recognized remote secret resolver reads its service-account token or CA file to completion without a visible enforced byte budget. Trusted configuration and a projected-volume path do not themselves limit bytes read from a misconfigured input.".to_owned(),
        suggested_fix: "Verify an admitted regular-file descriptor and enforce an owner-approved byte limit plus one byte, rejecting oversized values and preserving projected-volume credential rotation, file error handling and encoding.".to_owned(),
    }
}

#[derive(Clone, Copy)]
enum Owner {
    Vault,
    Kubernetes,
}

pub(in crate::hygiene) fn scan(file: &syn::File) -> Vec<AstFinding> {
    let mut findings = Vec::new();
    for item in &file.items {
        let Item::Impl(implementation) = item else {
            continue;
        };
        if conditional_attributes(&implementation.attrs)
            || !implementation.generics.params.is_empty()
        {
            continue;
        }
        let syn::Type::Path(ty) = implementation.self_ty.as_ref() else {
            continue;
        };
        if ty.qself.is_some() {
            continue;
        }
        let owner = if path_is(&ty.path, &["VaultResolver"]) {
            Owner::Vault
        } else if path_is(&ty.path, &["KubernetesSecretResolver"]) {
            Owner::Kubernetes
        } else {
            continue;
        };
        let inherent = implementation.trait_.is_none();
        let resolver = implementation
            .trait_
            .as_ref()
            .is_some_and(|(path, _)| path_is(path, &["SecretResolver"]));
        for item in &implementation.items {
            let syn::ImplItem::Fn(method) = item else {
                continue;
            };
            if conditional_attributes(&method.attrs) || !method.sig.generics.params.is_empty() {
                continue;
            }
            let asynchronous = method.sig.asyncness.is_some();
            let line = match (owner, inherent, resolver, asynchronous) {
                (Owner::Vault, true, _, true) if method.sig.ident == "token" => {
                    vault_token_line(method)
                }
                (Owner::Kubernetes, true, _, true) if method.sig.ident == "in_cluster_async" => {
                    async_kubernetes_read(method, true)
                }
                (Owner::Kubernetes, true, _, false) if method.sig.ident == "in_cluster" => method
                    .block
                    .stmts
                    .iter()
                    .find_map(|stmt| named_local(stmt, "ca", true).and_then(sync_ca_block)),
                (Owner::Kubernetes, _, true, true) if method.sig.ident == "resolve" => {
                    async_kubernetes_read(method, false)
                }
                _ => None,
            };
            findings.extend(line.map(finding));
        }
    }
    findings
}
