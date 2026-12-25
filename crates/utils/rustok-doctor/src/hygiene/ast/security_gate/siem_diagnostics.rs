//! Exact SIEM owner diagnostic boundary: URLs may contain signed or credential
//! query data. Reqwest's request-error Display/Debug may retain the URL too.
use super::http_public_error::direct;
use super::{AstFinding, Severity, binding, ident, imports, path_matches};
use crate::catalog::rule::BOUNDED_OWNER_FACTS;
use crate::syntax::conditional_attributes;
use proc_macro2::{TokenStream, TokenTree};
use std::collections::BTreeSet;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Expr, Item, Member, Pat, Stmt, Type};

pub(super) fn type_path(ty: &Type, names: &[&str]) -> bool {
    matches!(ty, Type::Path(path) if path.qself.is_none()
        && path_matches(&path.path, names)
        && path.path.segments.iter().all(|part| part.arguments.is_empty()))
}

pub(super) fn field_type(file: &syn::File, owner: &str, field: &str, ty: &[&str]) -> bool {
    let mut declarations = file.items.iter().filter_map(|item| match item {
        Item::Struct(item) if item.ident == owner => Some(item),
        _ => None,
    });
    let Some(item) = declarations.next() else {
        return false;
    };
    declarations.next().is_none()
        && !conditional_attributes(&item.attrs)
        && item.fields.iter().any(|candidate| {
            candidate.ident.as_ref().is_some_and(|name| name == field)
                && !conditional_attributes(&candidate.attrs)
                && type_path(&candidate.ty, ty)
        })
}

pub(super) fn webhook_variant(file: &syn::File) -> bool {
    let mut declarations = file.items.iter().filter_map(|item| match item {
        Item::Enum(item) if item.ident == "SiemConfig" => Some(item),
        _ => None,
    });
    let Some(item) = declarations.next() else {
        return false;
    };
    declarations.next().is_none()
        && !conditional_attributes(&item.attrs)
        && item.variants.iter().any(|variant| {
            variant.ident == "Webhook"
                && !conditional_attributes(&variant.attrs)
                && variant.fields.len() == 1
                && variant
                    .fields
                    .iter()
                    .next()
                    .is_some_and(|field| type_path(&field.ty, &["SiemWebhookConfig"]))
        })
}

fn admitted(file: &syn::File) -> bool {
    if !field_type(file, "SiemWebhookConfig", "url", &["String"])
        || !field_type(
            file,
            "SiemWebhookExporter",
            "config",
            &["SiemWebhookConfig"],
        )
        || !field_type(
            file,
            "SiemWebhookExporter",
            "client",
            &["reqwest", "Client"],
        )
        || !field_type(file, "SecurityAudit", "siem", &["SiemConfig"])
        || !webhook_variant(file)
    {
        return false;
    }
    let roots = [
        "tracing",
        "reqwest",
        "warn",
        "info",
        "debug",
        "String",
        "SiemWebhookConfig",
        "SiemConfig",
        "SiemWebhookExporter",
        "SecurityAudit",
        "Err",
    ];
    unshadowed_roots(file, &roots)
}

pub(super) fn unshadowed_roots(file: &syn::File, roots: &[&str]) -> bool {
    roots.iter().all(|root| {
        let mut budget = 1024;
        !file.items.iter().any(|item| match item {
            Item::Use(item) => {
                !(!conditional_attributes(&item.attrs)
                    && ((["warn", "info", "debug"].contains(root)
                        && imports(&item.tree, &["tracing", root]))
                        || (*root == "mpsc" && imports(&item.tree, &["tokio", "sync", "mpsc"]))))
                    && super::super::rust_patterns::imports_possible_root_shadow(
                        &item.tree,
                        root,
                        &mut budget,
                    )
            }
            Item::Mod(item) => item.ident == *root,
            Item::Struct(item) => {
                item.ident == *root
                    && ![
                        "SiemWebhookConfig",
                        "SiemWebhookExporter",
                        "SecurityAudit",
                        "AuditEvent",
                        "AuditLogger",
                    ]
                    .contains(root)
            }
            Item::Enum(item) => item.ident == *root && *root != "SiemConfig",
            Item::Type(item) => item.ident == *root,
            Item::Fn(item) => item.sig.ident == *root,
            Item::Const(item) => item.ident == *root,
            Item::Static(item) => item.ident == *root,
            Item::Trait(item) => item.ident == *root,
            Item::TraitAlias(item) => item.ident == *root,
            Item::ExternCrate(item) => {
                item.rename.as_ref().map_or(&item.ident, |(_, name)| name) == *root
            }
            Item::Macro(item) => item.ident.as_ref().is_none_or(|name| name == *root),
            _ => false,
        })
    })
}

pub(super) fn field_chain(expr: &Expr, names: &[&str]) -> bool {
    let Some((last, rest)) = names.split_last() else {
        return false;
    };
    if rest.is_empty() {
        return direct(expr)
            .and_then(ident)
            .is_some_and(|name| name == *last)
            || (*last == "self"
                && matches!(direct(expr), Some(Expr::Path(path)) if path.path.is_ident("self")));
    }
    matches!(direct(expr), Some(Expr::Field(field))
        if matches!(&field.member, Member::Named(name) if name == *last)
            && field_chain(&field.base, rest))
}

pub(super) fn method<'a>(
    expr: &'a Expr,
    name: &str,
    count: usize,
) -> Option<&'a syn::ExprMethodCall> {
    let Expr::MethodCall(call) = direct(expr)? else {
        return None;
    };
    (call.method == name && call.turbofish.is_none() && call.args.len() == count).then_some(call)
}

fn shallow_value(value: &[TokenTree]) -> bool {
    // Only short field paths or a zero-argument method such as events.len().
    // Never feed opaque nested groups or flat operator chains to syn.
    if value.len() > 12 {
        return false;
    }
    let path = if matches!(value.last(), Some(TokenTree::Group(group))
        if group.delimiter() == proc_macro2::Delimiter::Parenthesis && group.stream().is_empty())
    {
        &value[..value.len() - 1]
    } else {
        value
    };
    !path.is_empty()
        && path.len() % 2 == 1
        && path.iter().enumerate().all(|(i, token)| {
            if i % 2 == 0 {
                matches!(token, TokenTree::Ident(_))
            } else {
                matches!(token, TokenTree::Punct(punct) if punct.as_char() == '.')
            }
        })
}

fn named_fields(mac: &syn::Macro) -> Vec<(String, Expr)> {
    // Top-level commas only; do not parse arbitrary macro token trees.
    if mac.tokens.clone().into_iter().take(129).count() > 128 {
        return Vec::new();
    }
    let mut fields = Vec::new();
    let mut part = Vec::new();
    for token in mac
        .tokens
        .clone()
        .into_iter()
        .chain(std::iter::once(TokenTree::Punct(proc_macro2::Punct::new(
            ',',
            proc_macro2::Spacing::Alone,
        ))))
    {
        if matches!(&token, TokenTree::Punct(punct) if punct.as_char() == ',') {
            if let [TokenTree::Ident(name), TokenTree::Punct(eq), rest @ ..] = part.as_slice()
                && eq.as_char() == '='
            {
                let value = match rest {
                    [TokenTree::Punct(prefix), value @ ..]
                        if matches!(prefix.as_char(), '%' | '?') =>
                    {
                        value
                    }
                    value => value,
                };
                if shallow_value(value) {
                    let stream: TokenStream = value.iter().cloned().collect();
                    if let Ok(expr) = syn::parse2::<Expr>(stream) {
                        fields.push((name.to_string(), expr));
                    }
                }
            }
            part.clear();
        } else {
            part.push(token);
        }
    }
    fields
}

pub(super) fn tracing_macro(file: &syn::File, mac: &syn::Macro) -> bool {
    ["debug", "info", "warn", "error", "trace"]
        .iter()
        .any(|name| {
            path_matches(&mac.path, &["tracing", name])
                || (mac.path.is_ident(name)
                    && file.items.iter().any(|item| {
                        matches!(item, Item::Use(item) if !conditional_attributes(&item.attrs)
                    && imports(&item.tree, &["tracing", name]))
                    }))
        })
}

fn arm_macros(arm: &syn::Arm) -> impl Iterator<Item = &syn::Macro> {
    let block = match arm.body.as_ref() {
        Expr::Block(block) if block.attrs.is_empty() && block.label.is_none() => Some(&block.block),
        _ => None,
    };
    block
        .into_iter()
        .flat_map(|block| block.stmts.iter())
        .filter_map(|stmt| match stmt {
            Stmt::Macro(mac) if mac.attrs.is_empty() => Some(&mac.mac),
            Stmt::Expr(Expr::Macro(mac), _) if mac.attrs.is_empty() => Some(&mac.mac),
            _ => None,
        })
}

struct Scope<'a> {
    local: &'a str,
    bindings: usize,
    ambiguous: bool,
}
impl<'ast> Visit<'ast> for Scope<'_> {
    fn visit_item(&mut self, _: &'ast Item) {
        self.ambiguous = true;
    }
    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        if pat.ident == self.local {
            self.bindings += 1;
        }
        self.ambiguous |= [
            "warn",
            "debug",
            "info",
            "tracing",
            "reqwest",
            "Err",
            "SiemConfig",
        ]
        .iter()
        .any(|name| pat.ident == *name);
        visit::visit_pat_ident(self, pat);
    }
}

fn unshadowed_arm(arm: &syn::Arm, local: &syn::Ident) -> bool {
    let mut scope = Scope {
        local: &local.to_string(),
        bindings: 0,
        ambiguous: false,
    };
    scope.visit_expr(&arm.body);
    !scope.ambiguous && scope.bindings == 0
}

fn reqwest_send(method_fn: &syn::ImplItemFn, file: &syn::File) -> Vec<usize> {
    let mut scope = Scope {
        local: "req",
        bindings: 0,
        ambiguous: false,
    };
    scope.visit_signature(&method_fn.sig);
    scope.visit_block(&method_fn.block);
    if scope.ambiguous || scope.bindings != 1 {
        return Vec::new();
    }
    let mut proven = false;
    let mut lines = Vec::new();
    for stmt in &method_fn.block.stmts {
        if let Stmt::Local(local) = stmt
            && !conditional_attributes(&local.attrs)
            && matches!(&local.pat, Pat::Ident(name) if name.ident == "req" && name.by_ref.is_none() && name.subpat.is_none())
            && let Some(init) = &local.init
            && init.diverge.is_none()
            && let Some(json) = method(&init.expr, "json", 1)
            && let Some(post) = method(&json.receiver, "post", 1)
            && field_chain(&post.receiver, &["self", "client"])
            && matches!(post.args.first().and_then(direct), Some(Expr::Reference(reference))
                if field_chain(&reference.expr, &["self", "config", "url"]))
        {
            proven = true;
        }
        let Stmt::Expr(Expr::Match(matched), _) = stmt else {
            continue;
        };
        if !proven
            || !matched.attrs.is_empty()
            || !matches!(direct(&matched.expr), Some(Expr::Await(wait))
                if method(&wait.base, "send", 0).is_some_and(|send| field_chain(&send.receiver, &["req"])))
        {
            continue;
        }
        for arm in &matched.arms {
            if !arm.attrs.is_empty() {
                continue;
            }
            let error = match &arm.pat {
                Pat::TupleStruct(pat)
                    if pat.attrs.is_empty()
                        && pat.qself.is_none()
                        && pat.path.is_ident("Err")
                        && pat.elems.len() == 1 =>
                {
                    pat.elems.first().and_then(binding)
                }
                _ => None,
            };
            let error = error.filter(|name| unshadowed_arm(arm, name));
            for mac in arm_macros(arm).filter(|mac| tracing_macro(file, mac)) {
                let fields = named_fields(mac);
                let count = fields.iter().any(|(name, value)| {
                    name == "count"
                        && method(value, "len", 0)
                            .is_some_and(|len| field_chain(&len.receiver, &["events"]))
                });
                let raw = fields.iter().any(|(_, value)| {
                    field_chain(value, &["self", "config", "url"])
                        || error.is_some_and(|error| direct(value).and_then(ident) == Some(error))
                });
                if count && raw {
                    lines.push(mac.span().start().line);
                }
            }
        }
    }
    lines
}

fn startup(method_fn: &syn::ImplItemFn, file: &syn::File) -> Vec<usize> {
    let mut scope = Scope {
        local: "cfg",
        bindings: 0,
        ambiguous: false,
    };
    scope.visit_signature(&method_fn.sig);
    scope.visit_block(&method_fn.block);
    if scope.ambiguous {
        return Vec::new();
    }
    let mut lines = Vec::new();
    for stmt in &method_fn.block.stmts {
        let Stmt::Local(local) = stmt else { continue };
        let Some(init) = &local.init else { continue };
        if conditional_attributes(&local.attrs)
            || init.diverge.is_some()
            || binding(&local.pat).is_none_or(|name| name != "exporter")
        {
            continue;
        }
        let Some(Expr::Match(matched)) = direct(&init.expr) else {
            continue;
        };
        if !matches!(direct(&matched.expr), Some(Expr::Reference(reference))
            if field_chain(&reference.expr, &["self", "siem"]))
        {
            continue;
        }
        for arm in &matched.arms {
            let Pat::TupleStruct(pat) = &arm.pat else {
                continue;
            };
            if !arm.attrs.is_empty()
                || !pat.attrs.is_empty()
                || pat.qself.is_some()
                || !path_matches(&pat.path, &["SiemConfig", "Webhook"])
                || pat.elems.len() != 1
            {
                continue;
            }
            let Some(cfg) = pat.elems.first().and_then(binding) else {
                continue;
            };
            if !unshadowed_arm(arm, cfg) {
                continue;
            }
            for mac in arm_macros(arm).filter(|mac| tracing_macro(file, mac)) {
                let fields = named_fields(mac);
                let raw = fields
                    .iter()
                    .any(|(_, value)| field_chain(value, &[&cfg.to_string(), "url"]));
                let bounded = fields.iter().any(|(name, value)| {
                    name == "batch_size" && field_chain(value, &[&cfg.to_string(), "batch_size"])
                });
                if raw && bounded {
                    lines.push(mac.span().start().line);
                }
            }
        }
    }
    lines
}

pub(super) fn scan(path: &std::path::Path, file: &syn::File) -> Vec<AstFinding> {
    if !path.ends_with("crates/libs/rustok-core/src/security/audit.rs") || !admitted(file) {
        return Vec::new();
    }
    let mut lines = BTreeSet::new();
    for item in &file.items {
        let Item::Impl(imp) = item else { continue };
        if imp.trait_.is_some()
            || conditional_attributes(&imp.attrs)
            || !imp.generics.params.is_empty()
        {
            continue;
        }
        for item in &imp.items {
            let syn::ImplItem::Fn(method_fn) = item else {
                continue;
            };
            if conditional_attributes(&method_fn.attrs)
                || crate::syntax::is_test_item(&method_fn.attrs)
                || method_fn.sig.asyncness.is_none()
                || method_fn.sig.receiver().is_none()
            {
                continue;
            }
            if type_path(&imp.self_ty, &["SiemWebhookExporter"])
                && method_fn.sig.ident == "send_batch"
            {
                lines.extend(reqwest_send(method_fn, file));
            } else if type_path(&imp.self_ty, &["SecurityAudit"]) && method_fn.sig.ident == "run" {
                lines.extend(startup(method_fn, file));
            }
        }
    }
    lines.into_iter().map(|line| AstFinding {
        line,
        pattern_id: BOUNDED_OWNER_FACTS,
        rule_name: "Raw Owner Value Logged Alongside Bounded Facts",
        severity: Severity::High,
        message: "The reviewed SIEM diagnostic emits the configured webhook URL or its request error alongside bounded batch facts. URL query/userinfo and reqwest error URLs can disclose credentials.".to_owned(),
        suggested_fix: "Log only bounded configured-state, batch and status/error-kind facts; omit full URLs and redact request error URLs before logging.".to_owned(),
    }).collect()
}
