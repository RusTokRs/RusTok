//! The remote secret resolver's constructor-selected workload token and CA
//! files have a separate size contract from tenant-selected mounted secrets.
//! Do not infer path injection or prohibit projected-volume symlink rotation.
use std::path::Path;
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

// Operator-selected setup credentials have the same whole-file resource
// boundary, but are not tenant-selected paths or fixed in-cluster CA files.
fn direct_setup_read(expr: &Expr, expected_path: &str) -> Option<usize> {
    let Expr::Try(propagate) = expr else {
        return None;
    };
    let map = method(&propagate.expr, "map_err", 1)?;
    if conditional_attributes(&propagate.attrs)
        || !matches!(&map.args[0], Expr::Closure(closure) if !conditional_attributes(&closure.attrs))
    {
        return None;
    }
    let read = qualified_call(&map.receiver, &["std", "fs", "read_to_string"], 1)?;
    path_expr(&read.args[0], &[expected_path]).then_some(read.span().start().line)
}

fn plain_binding(pat: &Pat, name: &str) -> bool {
    matches!(pat, Pat::Ident(binding) if binding.ident == name
        && binding.by_ref.is_none() && binding.mutability.is_none()
        && binding.subpat.is_none() && !conditional_attributes(&binding.attrs))
}

fn none_pattern(pat: &Pat) -> bool {
    plain_binding(pat, "None")
        || matches!(pat, Pat::Path(path) if path.qself.is_none()
            && !conditional_attributes(&path.attrs) && path.path.is_ident("None"))
}

fn vault_setup_read(function: &syn::ItemFn) -> Option<usize> {
    if !parameter_at(function, 0, "token_env") || !parameter_at(function, 1, "token_file") {
        return None;
    }
    let first = function.block.stmts.first()?;
    let Expr::Match(selection) = named_local(first, "token", true)? else {
        return None;
    };
    let Expr::Tuple(pair) = selection.expr.as_ref() else {
        return None;
    };
    if conditional_attributes(&selection.attrs)
        || conditional_attributes(&pair.attrs)
        || pair.elems.len() != 2
        || !path_expr(&pair.elems[0], &["token_env"])
        || !path_expr(&pair.elems[1], &["token_file"])
    {
        return None;
    }
    for arm in &selection.arms {
        let Pat::Tuple(pattern) = &arm.pat else {
            continue;
        };
        if conditional_attributes(&arm.attrs)
            || conditional_attributes(&pattern.attrs)
            || pattern.elems.len() != 2
            || !none_pattern(&pattern.elems[0])
            || !matches!(&pattern.elems[1], Pat::TupleStruct(some) if some.qself.is_none()
                && some.path.is_ident("Some") && !conditional_attributes(&some.attrs)
                && some.elems.len() == 1 && plain_binding(&some.elems[0], "path"))
        {
            continue;
        }
        let Some(value) = qualified_call(&arm.body, &["Some"], 1)
            .and_then(|some| qualified_call(&some.args[0], &["SecretString", "from"], 1))
            .and_then(|secret| method(&secret.args[0], "to_string", 0))
            .and_then(|owned| method(&owned.receiver, "trim", 0))
            .and_then(|trim| direct_setup_read(&trim.receiver, "path"))
        else {
            continue;
        };
        return Some(value);
    }
    None
}

fn parameter_at(function: &syn::ItemFn, index: usize, name: &str) -> bool {
    matches!(function.sig.inputs.iter().nth(index), Some(syn::FnArg::Typed(arg))
        if !conditional_attributes(&arg.attrs) && plain_binding(&arg.pat, name))
}

fn installer_setup_read(function: &syn::ItemFn, dotenv: bool) -> Option<usize> {
    let target = if dotenv { "contents" } else { "value" };
    let path_index = if dotenv {
        // The visible owner splits the reference at '#' before inspecting
        // the path/key and directly materializing contents. Require that
        // origin; a reassigned or unrelated path is not inferred.
        if !parameter_at(function, 0, "reference_key") {
            return None;
        }
        let Stmt::Local(split) = function.block.stmts.first()? else {
            return None;
        };
        let Pat::Tuple(pair) = &split.pat else {
            return None;
        };
        let init = split.init.as_ref()?;
        if conditional_attributes(&split.attrs)
            || conditional_attributes(&pair.attrs)
            || pair.elems.len() != 2
            || !plain_binding(&pair.elems[0], "path")
            || !plain_binding(&pair.elems[1], "key")
            || init.diverge.is_some()
        {
            return None;
        }
        let fallback = method(&init.expr, "unwrap_or", 1)?;
        let split = method(&fallback.receiver, "split_once", 1)?;
        if !path_expr(&split.receiver, &["reference_key"])
            || !matches!(&split.args[0], Expr::Lit(literal) if matches!(&literal.lit, syn::Lit::Char(ch) if ch.value() == '#'))
            || !matches!(
                function.block.stmts.get(1),
                Some(Stmt::Expr(Expr::If(_), _))
            )
        {
            return None;
        }
        2
    } else {
        if !parameter_at(function, 0, "path") {
            return None;
        }
        0
    };
    named_local(function.block.stmts.get(path_index)?, target, true)
        .and_then(|expr| direct_setup_read(expr, "path"))
}

fn root_shadowed(file: &syn::File, root: &str) -> bool {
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
            super::super::rust_patterns::imports_possible_root_shadow(&item.tree, root, &mut budget)
        }
        _ => false,
    })
}

// The host's deployment YAML is distinct from the bounded JWT keyring file.
// Inspect the direct adjacent path/read/parser chain, not arbitrary Tokio calls
// or path selection logic. No tenant-controlled path is inferred.
fn host_yaml_line(function: &syn::ItemFn) -> Option<usize> {
    if function.sig.ident != "load_config"
        || function.sig.asyncness.is_none()
        || !function.sig.inputs.is_empty()
        || !function.sig.generics.params.is_empty()
        || conditional_attributes(&function.attrs)
        || function
            .block
            .stmts
            .iter()
            .any(|stmt| matches!(stmt, Stmt::Item(_)))
    {
        return None;
    }
    let [.., path, read, Stmt::Expr(parsed, None)] = function.block.stmts.as_slice() else {
        return None;
    };
    let join = method(named_local(path, "path", true)?, "join", 1)?;
    let Expr::Macro(format) = &join.args[0] else {
        return None;
    };
    if !path_expr(&join.receiver, &["config_dir"])
        || conditional_attributes(&format.attrs)
        || !format.mac.path.is_ident("format")
        || !format
            .mac
            .parse_body::<syn::LitStr>()
            .is_ok_and(|lit| lit.value() == "{environment}.yaml")
    {
        return None;
    }
    let Expr::Try(propagate) = named_local(read, "raw", true)? else {
        return None;
    };
    let map = method(&propagate.expr, "map_err", 1)?;
    if conditional_attributes(&propagate.attrs)
        || !matches!(&map.args[0], Expr::Closure(closure) if !conditional_attributes(&closure.attrs))
    {
        return None;
    }
    let Expr::Await(wait) = map.receiver.as_ref() else {
        return None;
    };
    if conditional_attributes(&wait.attrs) {
        return None;
    }
    let read = qualified_call(&wait.base, &["tokio", "fs", "read_to_string"], 1)?;
    let parse = qualified_call(parsed, &["parse_host_config"], 2)?;
    let borrowed = |expr: &Expr, name: &str| {
        matches!(expr, Expr::Reference(reference) if reference.mutability.is_none()
            && !conditional_attributes(&reference.attrs)
            && path_expr(&reference.expr, &[name]))
    };
    (borrowed(&read.args[0], "path")
        && borrowed(&parse.args[0], "raw")
        && borrowed(&parse.args[1], "path"))
    .then_some(read.span().start().line)
}

fn scan_host_yaml(file: &syn::File) -> Vec<AstFinding> {
    if root_shadowed(file, "tokio") {
        return Vec::new();
    }
    file.items.iter().filter_map(|item| {
        let Item::Fn(function) = item else { return None; };
        Some(AstFinding {
            line: host_yaml_line(function)?,
            pattern_id: RUST_FULL_STREAM_BUFFER,
            rule_name: "Host Deployment YAML Materialized Without Visible Byte Limit",
            severity: Severity::Medium,
            message: "The recognized host deployment configuration reader consumes the selected YAML file to completion before parsing, without a visible enforced byte budget. Strict schema validation and redacted parser diagnostics do not bound that read.".to_owned(),
            suggested_fix: "Enforce an owner-approved byte limit on the admitted file descriptor, reading at most the limit plus one byte and rejecting oversized or invalid UTF-8 inputs before YAML parsing. Preserve startup failure and secret-redacted parser diagnostics.".to_owned(),
        })
    }).collect()
}

pub(in crate::hygiene) fn scan_startup(path: &Path, file: &syn::File) -> Vec<AstFinding> {
    if path.ends_with("apps/server/src/host.rs") {
        return scan_host_yaml(file);
    }
    let ai = path.ends_with("crates/modules/rustok-ai/src/runtime_extensions.rs");
    let installer = path.ends_with("crates/utils/rustok-installer/src/secrets.rs");
    if (!ai && !installer) || root_shadowed(file, "std") {
        return Vec::new();
    }
    file.items.iter().filter_map(|item| {
        let Item::Fn(function) = item else { return None };
        if conditional_attributes(&function.attrs)
            || !function.sig.generics.params.is_empty()
            || function.sig.asyncness.is_some()
        {
            return None;
        }
        let (line, name) = match (ai, function.sig.ident.to_string().as_str()) {
            (true, "vault_auth") => (vault_setup_read(function)?, "Vault Token File Materialized Without Visible Byte Limit"),
            (false, "read_secret_file") => (installer_setup_read(function, false)?, "Installer Secret File Materialized Without Visible Byte Limit"),
            (false, "read_dotenv_secret") => (installer_setup_read(function, true)?, "Installer Dotenv File Materialized Without Visible Byte Limit"),
            _ => return None,
        };
        Some(AstFinding {
            line,
            pattern_id: RUST_FULL_STREAM_BUFFER,
            rule_name: name,
            severity: Severity::Medium,
            message: "The recognized setup credential reader consumes an operator-selected file to completion without a visible enforced byte budget. Subsequent credential validation or dotenv key selection does not bound that read.".to_owned(),
            suggested_fix: "Use an owner-approved regular-file and maximum-plus-one byte admission policy before materializing the credential or dotenv file, preserving UTF-8, newline, key selection and typed failure behavior.".to_owned(),
        })
    }).collect()
}
