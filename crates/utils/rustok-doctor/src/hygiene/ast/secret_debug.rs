//! Review direct Debug exposure at the documented configuration-owner boundary.
//! This is not a general sensitive-data detector or a proof of logging flow.
use std::path::Path;

use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{Expr, FnArg, GenericArgument, ImplItem, Item, Member, Pat, Stmt, Token, Type};

use super::{AstFinding, Severity};
use crate::catalog::rule::DEBUG_CONFIG_SECRET_REDACTION;
use crate::syntax::conditional_attributes;

type Owners = &'static [(&'static str, &'static [&'static str])];

const SETTINGS: Owners = &[
    ("RegistryRemoteExecutorSettings", &["shared_token"]),
    ("CacheSettings", &["redis_url"]), // Historical owner; now CacheDeploymentSettings.
    ("EmailSettings", &["from", "reset_base_url"]),
    ("SmtpSettings", &["username", "password"]),
    ("SearchSettings", &["url", "api_key"]),
];
const HOST: Owners = &[
    ("HostConfig", &["settings"]),
    ("DatabaseConfig", &["uri"]),
    ("JwtConfig", &["mac_root"]),
];
const CACHE: Owners = &[("CacheDeploymentSettings", &["redis_url"])];

fn path_names(path: &syn::Path, names: &[&str]) -> bool {
    path.segments.len() == names.len()
        && path
            .segments
            .iter()
            .zip(names)
            .all(|(part, name)| part.ident == *name)
}

fn plain_path(path: &syn::Path, names: &[&str]) -> bool {
    path_names(path, names) && path.segments.iter().all(|part| part.arguments.is_empty())
}

fn debug_path(path: &syn::Path) -> bool {
    plain_path(path, &["Debug"])
        || plain_path(path, &["std", "fmt", "Debug"])
        || plain_path(path, &["core", "fmt", "Debug"])
        || plain_path(path, &["fmt", "Debug"])
}

fn string_type(ty: &Type) -> bool {
    matches!(ty, Type::Path(p) if p.qself.is_none()
        && (plain_path(&p.path, &["String"]) || plain_path(&p.path, &["std", "string", "String"])
            || plain_path(&p.path, &["alloc", "string", "String"])))
}

fn raw_type(ty: &Type) -> bool {
    if string_type(ty) {
        return true;
    }
    let Type::Path(p) = ty else {
        return false;
    };
    if p.qself.is_some() {
        return false;
    }
    if plain_path(&p.path, &["serde_json", "Value"]) {
        return true;
    }
    if !(path_names(&p.path, &["Option"])
        || path_names(&p.path, &["std", "option", "Option"])
        || path_names(&p.path, &["core", "option", "Option"]))
        || p.path
            .segments
            .iter()
            .rev()
            .skip(1)
            .any(|part| !part.arguments.is_empty())
    {
        return false;
    }
    matches!(
        p.path.segments.last().map(|part| &part.arguments),
        Some(syn::PathArguments::AngleBracketed(args)) if args.args.len() == 1
            && matches!(args.args.first(), Some(GenericArgument::Type(ty)) if string_type(ty))
    )
}

fn derives_debug(attr: &syn::Attribute) -> bool {
    attr.path().is_ident("derive")
        && attr
            .parse_args_with(Punctuated::<syn::Path, Token![,]>::parse_terminated)
            .is_ok_and(|paths| paths.iter().any(debug_path))
}

fn expr_ident(expr: &Expr, name: &syn::Ident) -> bool {
    matches!(expr, Expr::Path(p) if p.qself.is_none() && p.path.is_ident(name))
}

fn raw_self_field(expr: &Expr, fields: &[&syn::Ident]) -> bool {
    let mut expr = expr;
    // Bounded peeling of references and parentheses; other transformations
    // (including formatting, helper calls and aliases) are not inferred.
    for _ in 0..16 {
        expr = match expr {
            Expr::Reference(r) => &r.expr,
            Expr::Paren(p) => &p.expr,
            Expr::Group(g) => &g.expr,
            _ => break,
        };
    }
    matches!(expr, Expr::Field(field)
        if matches!(&field.member, Member::Named(name) if fields.contains(&name))
            && matches!(field.base.as_ref(), Expr::Path(p) if p.qself.is_none() && p.path.is_ident("self")))
}

fn finding(line: usize, derived: bool) -> AstFinding {
    AstFinding {
        line,
        pattern_id: DEBUG_CONFIG_SECRET_REDACTION,
        rule_name: if derived {
            "Derived Debug On Secret-Bearing Configuration"
        } else {
            "Raw Configuration Field In Debug Formatter"
        },
        severity: Severity::High,
        message: if derived {
            "A documented secret-bearing configuration type derives Debug while retaining a recognized raw credential or configuration field."
        } else {
            "A recognized raw credential or configuration field is passed directly to the owner's Debug formatter."
        }
        .to_owned(),
        suggested_fix: "Use an explicit Debug field allowlist and configured-state facts or omission for sensitive fields. Verify compact and pretty formatting with independent synthetic sentinels."
            .to_owned(),
    }
}

fn scan_formatter(
    implementation: &syn::ItemImpl,
    owner: &syn::Ident,
    fields: &[&syn::Ident],
    findings: &mut Vec<AstFinding>,
) {
    if conditional_attributes(&implementation.attrs)
        || !implementation
            .trait_
            .as_ref()
            .is_some_and(|(path, _)| debug_path(path))
        || !matches!(implementation.self_ty.as_ref(), Type::Path(p) if p.qself.is_none() && p.path.is_ident(owner))
    {
        return;
    }
    for item in &implementation.items {
        let ImplItem::Fn(method) = item else {
            continue;
        };
        if method.sig.ident != "fmt" || conditional_attributes(&method.attrs) {
            continue;
        }
        let Some(FnArg::Typed(arg)) = method.sig.inputs.iter().nth(1) else {
            continue;
        };
        let Pat::Ident(formatter) = arg.pat.as_ref() else {
            continue;
        };
        let Some(Stmt::Expr(expr, None)) = method.block.stmts.last() else {
            continue;
        };
        let Expr::MethodCall(finish) = expr else {
            continue;
        };
        if finish.method != "finish" || !finish.args.is_empty() {
            continue;
        }
        let mut current = finish.receiver.as_ref();
        let mut lines = Vec::new();
        // Admit only the direct formatter.debug_struct(...).field(...).finish()
        // chain. Unknown builder aliases, write! and other flows stay owner review.
        for _ in 0..64 {
            let Expr::MethodCall(call) = current else {
                break;
            };
            if call.method == "debug_struct"
                && call.args.len() == 1
                && expr_ident(&call.receiver, &formatter.ident)
            {
                findings.extend(lines.into_iter().map(|line| finding(line, false)));
                break;
            }
            if call.method != "field" || call.args.len() != 2 {
                break;
            }
            if call
                .args
                .iter()
                .nth(1)
                .is_some_and(|arg| raw_self_field(arg, fields))
            {
                lines.push(call.method.span().start().line);
            }
            current = &call.receiver;
        }
    }
}

pub(in crate::hygiene) fn scan(path: &Path, file: &syn::File) -> Vec<AstFinding> {
    let owners = if path.ends_with("apps/server/src/common/settings.rs") {
        SETTINGS
    } else if path.ends_with("apps/server/src/host.rs") {
        HOST
    } else if path.ends_with("crates/modules/rustok-cache/src/settings.rs") {
        CACHE
    } else {
        return Vec::new();
    };
    let mut findings = Vec::new();
    // Only top-level, unconditional owner declarations and recognized raw
    // types. A redacting wrapper or unrelated same-named type is not selected.
    for item in &file.items {
        let Item::Struct(item) = item else {
            continue;
        };
        if conditional_attributes(&item.attrs) {
            continue;
        }
        let Some((_, names)) = owners.iter().find(|(name, _)| item.ident == *name) else {
            continue;
        };
        let fields: Vec<_> = item
            .fields
            .iter()
            .filter_map(|field| {
                let name = field.ident.as_ref()?;
                (!conditional_attributes(&field.attrs)
                    && names.iter().any(|expected| name == *expected)
                    && raw_type(&field.ty))
                .then_some(name)
            })
            .collect();
        if fields.is_empty() {
            continue;
        }
        if let Some(attr) = item.attrs.iter().find(|attr| derives_debug(attr)) {
            findings.push(finding(attr.span().start().line, true));
        }
        for item_impl in &file.items {
            if let Item::Impl(implementation) = item_impl {
                scan_formatter(implementation, &item.ident, &fields, &mut findings);
            }
        }
    }
    findings
}
