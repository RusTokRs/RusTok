//! Reusable security-boundary advisories: missing GraphQL enforcement and
//! loss of typed credential-verification outcomes and public error messages.
mod child_environment;
mod credential_errors;
mod credential_form;
mod graphql_public_error;
mod http_local_carrier;
mod http_public_error;
mod public_error_common;
mod server_fn_public_error;
mod siem_diagnostics;
mod siem_lifecycle;
mod siem_redirect;
mod siem_resources;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Expr, Item, Member, Pat, Stmt, UseTree};

use super::{AstFinding, Severity};
use crate::catalog::rule::RUST_RATE_LIMITER_ABSENCE_BYPASS;
use crate::syntax::{conditional_attributes, expression_attributes};

fn path_matches(path: &syn::Path, names: &[&str]) -> bool {
    path.segments.len() == names.len()
        && path
            .segments
            .iter()
            .zip(names)
            .all(|(part, name)| part.ident == *name)
}

fn imports(tree: &UseTree, names: &[&str]) -> bool {
    match (tree, names) {
        (UseTree::Name(name), [expected]) => name.ident == *expected,
        (UseTree::Path(path), [first, rest @ ..]) if path.ident == *first => {
            imports(&path.tree, rest)
        }
        (UseTree::Group(group), _) => group.items.iter().any(|item| imports(item, names)),
        _ => false,
    }
}

fn graphql_import(file: &syn::File, symbol: &str) -> bool {
    file.items.iter().any(|item| {
        matches!(item, Item::Use(item)
        if !conditional_attributes(&item.attrs)
            && imports(&item.tree, &["async_graphql", "extensions", symbol]))
    })
}

fn graphql_type(path: &syn::Path, symbol: &str, imported: bool) -> bool {
    path_matches(path, &["async_graphql", "extensions", symbol])
        || (imported && path_matches(path, &[symbol]))
}

fn binding(pat: &Pat) -> Option<&syn::Ident> {
    let Pat::Ident(binding) = pat else {
        return None;
    };
    (binding.by_ref.is_none()
        && binding.mutability.is_none()
        && binding.subpat.is_none()
        && !conditional_attributes(&binding.attrs))
    .then_some(&binding.ident)
}

fn ident(expr: &Expr) -> Option<&syn::Ident> {
    let Expr::Path(path) = expr else { return None };
    (path.qself.is_none() && !conditional_attributes(&path.attrs))
        .then(|| path.path.get_ident())
        .flatten()
}

fn next_argument(method: &syn::ImplItemFn, imported: bool) -> Option<&syn::Ident> {
    method.sig.inputs.iter().find_map(|arg| {
        let syn::FnArg::Typed(arg) = arg else {
            return None;
        };
        let syn::Type::Path(path) = &*arg.ty else {
            return None;
        };
        (path.qself.is_none() && graphql_type(&path.path, "NextExecute", imported))
            .then(|| binding(&arg.pat))
            .flatten()
    })
}

fn limiter_field(expr: &Expr) -> bool {
    let Expr::Field(field) = expr else {
        return false;
    };
    matches!(&field.member, Member::Named(name) if name == "limiter" || name == "rate_limiter")
        && ident(&field.base).is_some_and(|name| name == "self")
        && !conditional_attributes(&field.attrs)
}

fn continuation(expr: &Expr, next: &syn::Ident) -> bool {
    let Expr::Block(block) = expr else {
        return false;
    };
    if conditional_attributes(&block.attrs) {
        return false;
    }
    let [Stmt::Expr(Expr::Return(ret), _)] = block.block.stmts.as_slice() else {
        return false;
    };
    let Some(Expr::Await(wait)) = ret.expr.as_deref() else {
        return false;
    };
    let Expr::MethodCall(run) = wait.base.as_ref() else {
        return false;
    };
    run.method == "run"
        && run.args.len() == 2
        && run.turbofish.is_none()
        && ident(&run.receiver) == Some(next)
        && run.args.iter().all(|arg| ident(arg).is_some())
        && !conditional_attributes(&ret.attrs)
        && !conditional_attributes(&wait.attrs)
        && !conditional_attributes(&run.attrs)
}

fn missing_limiter<'a>(stmt: &'a Stmt, next: &syn::Ident) -> Option<&'a syn::Ident> {
    let Stmt::Local(local) = stmt else {
        return None;
    };
    let Pat::TupleStruct(some) = &local.pat else {
        return None;
    };
    if !some.path.is_ident("Some")
        || some.elems.len() != 1
        || conditional_attributes(&local.attrs)
        || conditional_attributes(&some.attrs)
    {
        return None;
    }
    let name = binding(&some.elems[0])?;
    let init = local.init.as_ref()?;
    let Expr::MethodCall(access) = init.expr.as_ref() else {
        return None;
    };
    if !(access.method == "as_ref" || access.method == "as_deref")
        || !access.args.is_empty()
        || access.turbofish.is_some()
        || !limiter_field(&access.receiver)
        || conditional_attributes(&access.attrs)
        || !continuation(&init.diverge.as_ref()?.1, next)
    {
        return None;
    }
    Some(name)
}

fn limiter_receiver(mut expr: &Expr, target: &syn::Ident) -> bool {
    for _ in 0..8 {
        if conditional_attributes(expression_attributes(expr)) {
            return false;
        }
        if let Expr::Field(field) = expr {
            expr = &field.base;
        } else {
            return ident(expr) == Some(target);
        }
    }
    false
}

struct RateCheck<'a> {
    target: &'a syn::Ident,
    seen: bool,
    shadow: bool,
}

impl<'ast> Visit<'ast> for RateCheck<'_> {
    fn visit_expr(&mut self, expr: &'ast Expr) {
        if !conditional_attributes(expression_attributes(expr)) {
            visit::visit_expr(self, expr);
        }
    }

    fn visit_expr_await(&mut self, wait: &'ast syn::ExprAwait) {
        if !self.shadow
            && let Expr::MethodCall(call) = wait.base.as_ref()
            && call.method == "check_rate_limit"
            && limiter_receiver(&call.receiver, self.target)
            && !conditional_attributes(&call.attrs)
        {
            self.seen = true;
        }
        visit::visit_expr_await(self, wait);
    }

    fn visit_local(&mut self, local: &'ast syn::Local) {
        if !conditional_attributes(&local.attrs) {
            visit::visit_local(self, local);
        }
    }

    fn visit_arm(&mut self, arm: &'ast syn::Arm) {
        if !conditional_attributes(&arm.attrs) {
            visit::visit_arm(self, arm);
        }
    }

    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        self.shadow |= &pat.ident == self.target;
        visit::visit_pat_ident(self, pat);
    }

    fn visit_item(&mut self, _: &'ast Item) {}
    fn visit_expr_async(&mut self, _: &'ast syn::ExprAsync) {}
    fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
}

pub(in crate::hygiene) fn scan(
    path: &std::path::Path,
    file: &syn::File,
    source: &str,
) -> Vec<AstFinding> {
    let extension = graphql_import(file, "Extension");
    let next_execute = graphql_import(file, "NextExecute");
    // The recognized identifiers must occur verbatim in the source. Avoid
    // an additional AST traversal for files without credential verifiers.
    let mut findings =
        if source.contains("verify_password") || source.contains("verify_client_secret") {
            credential_errors::scan(file)
        } else {
            Vec::new()
        };
    if source.contains("reqwest")
        && source.contains("form")
        && (source.contains("secret") || source.contains("password") || source.contains("api_key"))
    {
        findings.extend(credential_form::scan(file));
    }
    if source.contains("Command") && source.contains("envs") && source.contains("spawn") {
        findings.extend(child_environment::scan(file));
    }
    if (source.contains("GraphQLError") || source.contains("async_graphql"))
        && (source.contains("internal_error") || source.contains("new"))
    {
        findings.extend(graphql_public_error::scan(path, file));
    }
    if (source.contains("rustok_web")
        && source.contains("HttpError")
        && (source.contains("internal") || source.contains("INTERNAL_SERVER_ERROR")))
        || (source.contains("IntoResponse") && source.contains("INTERNAL_SERVER_ERROR"))
    {
        findings.extend(http_public_error::scan(file));
    }
    if source.contains("ServerFnError")
        && source.contains("leptos::prelude")
        && (source.contains("map_err")
            || (path.ends_with(
                "crates/modules/rustok-pages/storefront/src/transport/host_route_adapter.rs",
            ) && source.contains("storefront_page_route_native"))
            || (path.ends_with(
                "crates/modules/rustok-profiles/storefront/src/transport/native_server_adapter.rs",
            ) && source.contains("profiles_storefront_profile_native")))
    {
        findings.extend(server_fn_public_error::scan(path, file));
    }
    if source.contains("SiemWebhookExporter") {
        findings.extend(siem_diagnostics::scan(path, file));
        findings.extend(siem_redirect::scan(path, file));
        findings.extend(siem_lifecycle::scan(path, file));
    }
    if source.contains("SiemConfig") && source.contains("with_capacity") {
        findings.extend(siem_resources::scan(path, file));
    }
    for item in &file.items {
        let Item::Impl(implementation) = item else {
            continue;
        };
        if conditional_attributes(&implementation.attrs)
            || !implementation
                .trait_
                .as_ref()
                .is_some_and(|(path, _)| graphql_type(path, "Extension", extension))
        {
            continue;
        }
        for item in &implementation.items {
            let syn::ImplItem::Fn(method) = item else {
                continue;
            };
            if method.sig.ident != "execute"
                || method.sig.asyncness.is_none()
                || conditional_attributes(&method.attrs)
            {
                continue;
            }
            let Some(next) = next_argument(method, next_execute) else {
                continue;
            };
            let Some((index, target)) =
                method
                    .block
                    .stmts
                    .iter()
                    .enumerate()
                    .find_map(|(index, stmt)| {
                        missing_limiter(stmt, next).map(|target| (index, target))
                    })
            else {
                continue;
            };
            let mut usage = RateCheck {
                target,
                seen: false,
                shadow: false,
            };
            for stmt in &method.block.stmts[index + 1..] {
                usage.visit_stmt(stmt);
                if usage.seen || usage.shadow {
                    break;
                }
            }
            if usage.seen && !usage.shadow {
                findings.push(AstFinding {
                    line: method.block.stmts[index].span().start().line,
                    pattern_id: RUST_RATE_LIMITER_ABSENCE_BYPASS,
                    rule_name: "Missing GraphQL Rate Limiter Delegates Execution",
                    severity: Severity::High,
                    message: "The recognized GraphQL execution extension delegates directly when its rate limiter is absent, before the later rate-limit check. Missing enforcement and an explicit disabled policy are distinct states.".to_owned(),
                    suggested_fix: "Determine whether the selected operation needs rate limiting before delegation; reject unavailable required enforcement, and represent an intentionally disabled policy explicitly.".to_owned(),
                });
            }
        }
    }
    findings
}
