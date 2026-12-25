//! A credential-bearing fixed-endpoint form POST is not destination-bound
//! when the client can replay its body on a 307/308 redirect.
use super::super::artifact_http::redirect_policy;
use super::http_public_error::direct;
use super::{AstFinding, Severity, binding, ident, path_matches};
use crate::catalog::rule::RUST_CREDENTIAL_FORM_REDIRECT;
use crate::syntax::{conditional_attributes, is_test_item};
use std::collections::{BTreeMap, BTreeSet};
use syn::parse::Parser;
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{Expr, Item, Member, Pat, Stmt, Token};

fn path_call(call: &syn::ExprCall, names: &[&str]) -> bool {
    matches!(direct(&call.func), Some(Expr::Path(path)) if path.qself.is_none()
        && path_matches(&path.path, names) && path.path.segments.iter().all(|segment| segment.arguments.is_empty()))
}

fn literal(expr: &Expr) -> Option<String> {
    match direct(expr)? {
        Expr::Lit(lit) => match &lit.lit {
            syn::Lit::Str(value) => Some(value.value()),
            _ => None,
        },
        _ => None,
    }
}

fn self_field(expr: &Expr, name: &str) -> bool {
    matches!(direct(expr), Some(Expr::Field(field))
        if matches!(&field.member, Member::Named(member) if member == name)
        && direct(&field.base).and_then(ident).is_some_and(|name| name == "self"))
}

fn type_path(ty: &syn::Type, names: &[&str]) -> bool {
    matches!(ty, syn::Type::Path(path) if path.qself.is_none()
        && path_matches(&path.path, names) && path.path.segments.iter().all(|segment| segment.arguments.is_empty()))
}

fn typed_fields(item: &syn::ItemStruct) -> Option<Vec<&str>> {
    let syn::Fields::Named(fields) = &item.fields else {
        return None;
    };
    if !item.generics.params.is_empty()
        || !fields.named.iter().any(|field| {
            field.ident.as_ref().is_some_and(|name| name == "client")
                && type_path(&field.ty, &["reqwest", "Client"])
                && !conditional_attributes(&field.attrs)
        })
    {
        return None;
    }
    let secrets: Vec<_> = ["secret_key", "client_secret", "password", "api_key"]
        .into_iter()
        .filter(|name| {
            fields.named.iter().any(|field| {
                field.ident.as_ref().is_some_and(|ident| ident == *name)
                    && type_path(&field.ty, &["String"])
                    && !conditional_attributes(&field.attrs)
            })
        })
        .collect();
    (!secrets.is_empty()).then_some(secrets)
}

// Last policy wins; unknown/custom policies and client-producing helpers
// are not assumed to be permissive. A default fallback independently
// admits the standard redirect policy.
pub(super) fn follows_redirects(mut expr: &Expr) -> Option<bool> {
    let mut built = false;
    let mut fallback = false;
    let mut policy = None;
    for _ in 0..12 {
        match direct(expr)? {
            Expr::Try(inner) if !built => expr = &inner.expr,
            Expr::MethodCall(call) if call.turbofish.is_none() => {
                match (call.method.to_string().as_str(), call.args.len()) {
                    ("unwrap_or_default", 0) if !built => fallback = true,
                    ("unwrap", 0) | ("expect", 1) | ("map_err", 1) if !built => {}
                    ("build", 0) if !built => built = true,
                    ("timeout" | "connect_timeout" | "https_only", 1) | ("no_proxy", 0)
                        if built => {}
                    ("redirect", 1) if built => {
                        let disabled = redirect_policy(call.args.first()?)?;
                        policy.get_or_insert(!disabled);
                    }
                    _ => return None,
                }
                expr = &call.receiver;
            }
            Expr::Call(call)
                if built
                    && call.args.is_empty()
                    && path_call(call, &["reqwest", "Client", "builder"]) =>
            {
                return Some(fallback || policy.unwrap_or(true));
            }
            Expr::Call(call)
                if !built
                    && call.args.is_empty()
                    && (path_call(call, &["reqwest", "Client", "new"])
                        || path_call(call, &["reqwest", "Client", "default"])) =>
            {
                return Some(true);
            }
            _ => return None,
        }
    }
    None
}

fn constructor(method: &syn::ImplItemFn) -> Option<usize> {
    if method.sig.ident != "new"
        || !method.sig.generics.params.is_empty()
        || method.sig.asyncness.is_some()
        || conditional_attributes(&method.attrs)
        || !matches!(&method.sig.output, syn::ReturnType::Type(_, ty) if type_path(ty, &["Self"]))
    {
        return None;
    }
    let [Stmt::Expr(expr, None)] = method.block.stmts.as_slice() else {
        return None;
    };
    let Expr::Struct(value) = direct(expr)? else {
        return None;
    };
    if !value.path.is_ident("Self") || value.rest.is_some() {
        return None;
    }
    let field = value
        .fields
        .iter()
        .find(|field| matches!(&field.member, Member::Named(name) if name == "client"))?;
    if conditional_attributes(&field.attrs) || !follows_redirects(&field.expr)? {
        return None;
    }
    Some(field.span().start().line)
}

fn credential_pair(expr: &Expr, fields: &[&str]) -> bool {
    let Some(Expr::Tuple(pair)) = direct(expr) else {
        return false;
    };
    if pair.elems.len() != 2 {
        return false;
    }
    let Some(key) = pair.elems.first().and_then(literal) else {
        return false;
    };
    let Some(Expr::MethodCall(value)) = pair.elems.last().and_then(direct) else {
        return false;
    };
    value.method == "as_str"
        && value.args.is_empty()
        && value.turbofish.is_none()
        && fields.iter().any(|field| {
            let expected = if *field == "secret_key" {
                "secret"
            } else {
                field
            };
            key == expected && self_field(&value.receiver, field)
        })
}

fn form_local<'a>(stmt: &'a Stmt, fields: &[&str]) -> Option<&'a syn::Ident> {
    let Stmt::Local(local) = stmt else {
        return None;
    };
    let Pat::Ident(var) = &local.pat else {
        return None;
    };
    if !local.attrs.is_empty()
        || !var.attrs.is_empty()
        || var.by_ref.is_some()
        || var.subpat.is_some()
    {
        return None;
    }
    let init = local.init.as_ref()?;
    if init.diverge.is_some() {
        return None;
    }
    let Expr::Macro(vector) = direct(&init.expr)? else {
        return None;
    };
    if !(vector.mac.path.is_ident("vec") || path_matches(&vector.mac.path, &["std", "vec"]))
        || vector.mac.tokens.clone().into_iter().take(65).count() > 64
    {
        return None;
    }
    let pairs = Punctuated::<Expr, Token![,]>::parse_terminated
        .parse2(vector.mac.tokens.clone())
        .ok()?;
    (pairs.len() <= 8 && pairs.iter().any(|pair| credential_pair(pair, fields)))
        .then_some(&var.ident)
}

fn declared_local(stmt: &Stmt) -> Option<&syn::Ident> {
    let Stmt::Local(local) = stmt else {
        return None;
    };
    if local.init.is_some() || !local.attrs.is_empty() {
        return None;
    }
    binding(&local.pat)
}

// The observed optional caller context is a single local assignment followed
// by a direct form push. Do not infer arbitrary intervening mutation/aliases.
fn optional_context(expr: &Expr, form: &syn::Ident, local: &syn::Ident) -> bool {
    let Some(Expr::If(item)) = direct(expr) else {
        return false;
    };
    if !item.attrs.is_empty() || item.else_branch.is_some() {
        return false;
    }
    let Some(Expr::Let(condition)) = direct(&item.cond) else {
        return false;
    };
    let Pat::TupleStruct(pat) = condition.pat.as_ref() else {
        return false;
    };
    if !pat.path.is_ident("Some")
        || pat.elems.len() != 1
        || direct(&condition.expr)
            .and_then(ident)
            .is_none_or(|name| name == form)
    {
        return false;
    }
    let Some(value) = pat.elems.first().and_then(binding) else {
        return false;
    };
    if value == form || value == local || local == form {
        return false;
    }
    let [
        Stmt::Expr(Expr::Assign(assign), Some(_)),
        Stmt::Expr(Expr::MethodCall(push), Some(_)),
    ] = item.then_branch.stmts.as_slice()
    else {
        return false;
    };
    if !assign.attrs.is_empty()
        || !push.attrs.is_empty()
        || direct(&assign.left).and_then(ident) != Some(local)
        || !matches!(direct(&assign.right), Some(Expr::MethodCall(call))
            if call.method == "to_string" && call.args.is_empty() && call.turbofish.is_none()
                && direct(&call.receiver).and_then(ident) == Some(value))
        || push.method != "push"
        || push.args.len() != 1
        || push.turbofish.is_some()
        || direct(&push.receiver).and_then(ident) != Some(form)
    {
        return false;
    }
    let Some(Expr::Tuple(pair)) = push.args.first().and_then(direct) else {
        return false;
    };
    pair.elems.len() == 2
        && pair
            .elems
            .first()
            .and_then(literal)
            .is_some_and(|key| key == "remoteip")
        && matches!(pair.elems.last().and_then(direct), Some(Expr::Reference(reference)) if reference.mutability.is_none()
            && direct(&reference.expr).and_then(ident) == Some(local))
}

fn sends_form(mut expr: &Expr, form: &syn::Ident) -> bool {
    for _ in 0..5 {
        let Some(inner) = direct(expr) else {
            return false;
        };
        expr = match inner {
            Expr::Try(inner) => &inner.expr,
            Expr::MethodCall(call)
                if call.method == "map_err" && call.args.len() == 1 && call.turbofish.is_none() =>
            {
                &call.receiver
            }
            Expr::Await(wait) => {
                let Some(Expr::MethodCall(send)) = direct(&wait.base) else {
                    return false;
                };
                let Some(Expr::MethodCall(form_call)) = direct(&send.receiver) else {
                    return false;
                };
                let Some(Expr::MethodCall(post)) = direct(&form_call.receiver) else {
                    return false;
                };
                return send.method == "send"
                    && send.args.is_empty()
                    && send.turbofish.is_none()
                    && form_call.method == "form"
                    && form_call.args.len() == 1
                    && form_call.turbofish.is_none()
                    && matches!(form_call.args.first().and_then(direct), Some(Expr::Reference(reference))
                        if reference.mutability.is_none() && direct(&reference.expr).and_then(ident) == Some(form))
                    && post.method == "post"
                    && post.args.len() == 1
                    && post.turbofish.is_none()
                    && post
                        .args
                        .first()
                        .and_then(literal)
                        .is_some_and(|url| url.starts_with("https://"))
                    && self_field(&post.receiver, "client");
            }
            _ => return false,
        };
    }
    false
}

fn credential_form_method(method: &syn::ImplItemFn, fields: &[&str]) -> bool {
    if method.sig.asyncness.is_none()
        || conditional_attributes(&method.attrs)
        || !method.sig.generics.params.is_empty()
        || !matches!(method.sig.inputs.first(), Some(syn::FnArg::Receiver(receiver)) if matches!(&receiver.kind, syn::ReceiverKind::Reference(_, _, None)) && receiver.mutability.is_none())
    {
        return false;
    }
    // The form begins the visible method's executable statements.
    let mut stmts = method.block.stmts.iter();
    let Some(form) = stmts.next().and_then(|stmt| form_local(stmt, fields)) else {
        return false;
    };
    let mut context = None;
    for stmt in stmts.take(4) {
        if let Some(local) = declared_local(stmt) {
            if local == form || context.is_some() {
                return false;
            }
            context = Some(local);
            continue;
        }
        match stmt {
            Stmt::Expr(expr, _)
                if context
                    .take()
                    .is_some_and(|local| optional_context(expr, form, local)) => {}
            Stmt::Expr(expr, _) => return sends_form(expr, form),
            Stmt::Local(local) if local.attrs.is_empty() => {
                return local
                    .init
                    .as_ref()
                    .is_some_and(|init| init.diverge.is_none() && sends_form(&init.expr, form));
            }
            _ => return false,
        }
    }
    false
}

fn impl_name(implementation: &syn::ItemImpl) -> Option<String> {
    if conditional_attributes(&implementation.attrs) || !implementation.generics.params.is_empty() {
        return None;
    }
    let syn::Type::Path(ty) = implementation.self_ty.as_ref() else {
        return None;
    };
    if ty.qself.is_some() {
        return None;
    }
    Some(ty.path.get_ident()?.to_string())
}

fn shadowing_import(tree: &syn::UseTree) -> bool {
    match tree {
        syn::UseTree::Path(path) => {
            matches!(&*path.tree, syn::UseTree::Name(name) if name.ident == "self" && (path.ident == "reqwest" || path.ident == "vec"))
                || shadowing_import(&path.tree)
        }
        syn::UseTree::Name(name) => name.ident == "reqwest" || name.ident == "vec",
        syn::UseTree::Rename(rename) => rename.rename == "reqwest" || rename.rename == "vec",
        syn::UseTree::Group(group) => group.items.iter().any(shadowing_import),
        syn::UseTree::Glob(_) => false,
    }
}

fn scan_items(items: &[Item], depth: usize, findings: &mut Vec<AstFinding>) {
    if depth == 0 {
        return;
    }
    // Explicit qualified reqwest paths are required; a local competing module
    // makes that identity unresolved.
    if items.iter().any(|item| matches!(item, Item::Mod(module) if module.ident == "reqwest")
        || matches!(item, Item::Use(item) if shadowing_import(&item.tree))
        || matches!(item, Item::Macro(mac) if mac.ident.as_ref().is_none_or(|name| name == "vec")))
    {
        return;
    }
    let mut owners = BTreeMap::new();
    for item in items {
        if let Item::Struct(item) = item
            && !conditional_attributes(&item.attrs)
            && let Some(fields) = typed_fields(item)
        {
            owners.insert(item.ident.to_string(), fields);
        }
    }
    let mut constructors = BTreeMap::<String, Vec<Option<usize>>>::new();
    let mut uses = BTreeSet::new();
    for item in items {
        let Item::Impl(implementation) = item else {
            continue;
        };
        let Some(name) = impl_name(implementation) else {
            continue;
        };
        let Some(fields) = owners.get(&name) else {
            continue;
        };
        for item in &implementation.items {
            let syn::ImplItem::Fn(method) = item else {
                continue;
            };
            if implementation.trait_.is_none() && method.sig.ident == "new" {
                constructors
                    .entry(name.clone())
                    .or_default()
                    .push(constructor(method));
            }
            if credential_form_method(method, fields) {
                uses.insert(name.clone());
            }
        }
    }
    for name in uses {
        let Some([Some(line)]) = constructors.get(&name).map(Vec::as_slice) else {
            continue;
        };
        findings.push(AstFinding {
            line: *line,
            pattern_id: RUST_CREDENTIAL_FORM_REDIRECT,
            rule_name: "Credential Form Client Allows Redirect Replay",
            severity: Severity::High,
            message: "A file-local client sends a configured authentication secret in a form to a fixed provider endpoint, but its visible construction permits the standard redirect policy. A 307/308 response may replay the form to another destination.".to_owned(),
            suggested_fix: "Confirm the provider-specific destination contract and reject redirects for credential-bearing forms, including fallback client construction. If redirects are deliberately supported, establish a destination-bound policy that never replays secrets outside the approved authority.".to_owned(),
        });
    }
    for item in items {
        if let Item::Mod(module) = item
            && !is_test_item(&module.attrs)
            && !module
                .attrs
                .iter()
                .any(|attr| attr.path().is_ident("cfg_attr"))
            && let Some((_, nested)) = &module.content
        {
            scan_items(nested, depth - 1, findings);
        }
    }
}

pub(super) fn scan(file: &syn::File) -> Vec<AstFinding> {
    let mut findings = Vec::new();
    scan_items(&file.items, 4, &mut findings);
    findings
}
