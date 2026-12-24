//! Direct adapters of RusToK's fallible credential verifiers. A negative
//! credential decision and unavailable verification are distinct outcomes.
use super::{AstFinding, Severity, binding, ident, imports, path_matches};
use crate::catalog::rule::RUST_CREDENTIAL_ERROR_AS_DENIAL;
use crate::syntax::{conditional_attributes, expression_attributes, is_test_item};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Expr, Item, Pat, Stmt};

const PASSWORD: [&str; 2] = ["verify_password", "verify_password_async"];
const CLIENT_SECRET: [&str; 2] = ["verify_client_secret", "verify_client_secret_async"];

struct Verifiers {
    password: [bool; 2],
    oauth: bool,
}

impl Verifiers {
    fn from_file(file: &syn::File) -> Self {
        let imported = |path: &[&str]| {
            file.items.iter().any(|item| {
                matches!(item, Item::Use(item)
                    if !conditional_attributes(&item.attrs) && imports(&item.tree, path))
            })
        };
        Self {
            password: PASSWORD
                .map(|name| imported(&["rustok_auth", name]) || imported(&["crate", "auth", name])),
            oauth: imported(&["crate", "services", "oauth_app", "OAuthAppService"]),
        }
    }

    fn matches(&self, path: &syn::Path) -> bool {
        PASSWORD.iter().enumerate().any(|(index, name)| {
            path_matches(path, &["rustok_auth", name])
                || path_matches(path, &["crate", "auth", name])
                || (self.password[index] && path_matches(path, &[name]))
        }) || CLIENT_SECRET.iter().any(|name| {
            path_matches(
                path,
                &["crate", "services", "oauth_app", "OAuthAppService", name],
            ) || (self.oauth && path_matches(path, &["OAuthAppService", name]))
        })
    }

    fn direct_call(&self, expr: &Expr) -> bool {
        let Some(expr) = direct(expr) else {
            return false;
        };
        let (expr, awaited) = if let Expr::Await(wait) = expr {
            let Some(base) = direct(&wait.base) else {
                return false;
            };
            (base, true)
        } else {
            (expr, false)
        };
        let Expr::Call(call) = expr else { return false };
        matches!(direct(&call.func), Some(Expr::Path(path))
            if path.qself.is_none()
                && call.args.len() == 2
                && self.matches(&path.path)
                && path.path.segments.last().is_some_and(|segment|
                    segment.ident.to_string().ends_with("_async") == awaited))
    }
}

// Only transparent parentheses and a single tail expression: no side
// effects, unknown control flow, or conditionally compiled alternatives.
fn direct(mut expr: &Expr) -> Option<&Expr> {
    loop {
        if conditional_attributes(expression_attributes(expr)) {
            return None;
        }
        expr = match expr {
            Expr::Paren(paren) => &paren.expr,
            Expr::Block(block) => match block.block.stmts.as_slice() {
                [Stmt::Expr(tail, None)] => tail,
                _ => return None,
            },
            _ => return Some(expr),
        };
    }
}

fn false_literal(expr: &Expr) -> bool {
    matches!(direct(expr), Some(Expr::Lit(lit)) if matches!(&lit.lit, syn::Lit::Bool(value) if !value.value))
}

fn constant_message(expr: &Expr) -> bool {
    let Some(expr) = direct(expr) else {
        return false;
    };
    match expr {
        Expr::Lit(lit) => matches!(lit.lit, syn::Lit::Str(_)),
        Expr::MethodCall(call) => {
            call.turbofish.is_none()
                && call.args.is_empty()
                && matches!(
                    call.method.to_string().as_str(),
                    "into" | "to_owned" | "to_string"
                )
                && matches!(direct(&call.receiver), Some(Expr::Lit(lit)) if matches!(lit.lit, syn::Lit::Str(_)))
        }
        _ => false,
    }
}

fn denial_variant(path: &syn::Path) -> bool {
    path.segments.len() >= 2
        && path.segments.last().is_some_and(|part| {
            matches!(
                part.ident.to_string().as_str(),
                "InvalidCredentials"
                    | "InvalidClient"
                    | "Unauthorized"
                    | "invalid_client"
                    | "invalid_credentials"
                    | "unauthorized"
            )
        })
}

fn denial(expr: &Expr) -> bool {
    match direct(expr) {
        Some(Expr::Path(path)) => path.qself.is_none() && denial_variant(&path.path),
        Some(Expr::Call(call)) => {
            matches!(direct(&call.func), Some(Expr::Path(path))
                if path.qself.is_none() && denial_variant(&path.path))
                && (call.args.is_empty()
                    || (call.args.len() == 1 && call.args.first().is_some_and(constant_message)))
        }
        _ => false,
    }
}

fn ignored_error(expr: &Expr) -> Option<&Expr> {
    let Expr::Closure(closure) = direct(expr)? else {
        return None;
    };
    if closure.asyncness.is_some()
        || closure.inputs.len() != 1
        || !closure.inputs.first().is_some_and(|pat| {
            matches!(pat, Pat::Wild(wild) if wild.attrs.is_empty()) || binding(pat).is_some()
        })
    {
        return None;
    }
    direct(&closure.body)
}

fn identity(expr: &Expr) -> bool {
    let Some(Expr::Closure(closure)) = direct(expr) else {
        return false;
    };
    closure.asyncness.is_none()
        && closure.inputs.len() == 1
        && closure
            .inputs
            .first()
            .and_then(binding)
            .is_some_and(|name| direct(&closure.body).and_then(ident) == Some(name))
}

fn collapsed_decision(call: &syn::ExprMethodCall) -> bool {
    if call.turbofish.is_some() {
        return false;
    }
    match (
        call.method.to_string().as_str(),
        call.args.len(),
        call.args.first(),
    ) {
        ("unwrap_or_default", 0, _) => true,
        ("unwrap_or", 1, Some(arg)) => false_literal(arg),
        ("unwrap_or_else", 1, Some(arg)) => ignored_error(arg).is_some_and(false_literal),
        ("map_err", 1, Some(arg)) => ignored_error(arg).is_some_and(denial),
        ("map_or", 2, Some(arg)) => false_literal(arg) && call.args.last().is_some_and(identity),
        _ => false,
    }
}

struct Scope<'a> {
    verifiers: &'a Verifiers,
    lines: Vec<usize>,
    ambiguous: bool,
}

impl<'ast> Visit<'ast> for Scope<'_> {
    fn visit_expr(&mut self, expr: &'ast Expr) {
        if !conditional_attributes(expression_attributes(expr)) {
            visit::visit_expr(self, expr);
        }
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
        self.ambiguous |= pat.ident == "OAuthAppService"
            || PASSWORD.iter().any(|name| pat.ident == *name)
            || pat.ident == "rustok_auth";
        visit::visit_pat_ident(self, pat);
    }

    // Local items (including imports) may change name resolution. Do not
    // associate a nested scope with the file-level import evidence.
    fn visit_item(&mut self, _: &'ast Item) {
        self.ambiguous = true;
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if self.verifiers.direct_call(&call.receiver) && collapsed_decision(call) {
            self.lines.push(call.span().start().line);
        }
        visit::visit_expr_method_call(self, call);
    }
}

pub(super) fn scan(file: &syn::File) -> Vec<AstFinding> {
    let verifiers = Verifiers::from_file(file);
    let mut findings = Vec::new();
    let mut scan = |sig: &syn::Signature, block: &syn::Block, attrs: &[syn::Attribute]| {
        if is_test_item(attrs) || conditional_attributes(attrs) {
            return;
        }
        let mut scope = Scope {
            verifiers: &verifiers,
            lines: Vec::new(),
            ambiguous: false,
        };
        scope.visit_signature(sig);
        scope.visit_block(block);
        if !scope.ambiguous {
            findings.extend(scope.lines.into_iter().map(|line| AstFinding {
                line,
                pattern_id: RUST_CREDENTIAL_ERROR_AS_DENIAL,
                rule_name: "Credential Verification Failure Disguised as Denial",
                severity: Severity::High,
                message: "A direct call to a recognized fallible credential verifier discards its error and returns a negative decision or fixed credential-denial error. Unavailable verification is not evidence of invalid credentials.".to_owned(),
                suggested_fix: "Preserve typed operational failures for retry and availability handling; treat only a successfully completed negative verification as invalid credentials. Keep external messages non-disclosing.".to_owned(),
            }));
        }
    };
    for item in &file.items {
        match item {
            Item::Fn(function) => scan(&function.sig, &function.block, &function.attrs),
            Item::Impl(implementation) if !conditional_attributes(&implementation.attrs) => {
                for item in &implementation.items {
                    if let syn::ImplItem::Fn(method) = item {
                        scan(&method.sig, &method.block, &method.attrs);
                    }
                }
            }
            _ => {}
        }
    }
    findings
}
