//! Historical URL-boundary regressions in the OAuth and remote-secret owners.
//! Deliberately not generic URL validation, taint analysis or reachability proof.
use std::path::Path;

use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Expr, Item, Member, Stmt, Token, UnOp};

use super::{AstFinding, Severity};
use crate::catalog::rule::{OAUTH_REGISTERED_CALLBACK_POLICY, REMOTE_SECRET_URL_CONSTRUCTION};
use crate::syntax::{conditional_attributes, expression_attributes};

fn path_is(path: &syn::Path, names: &[&str]) -> bool {
    path.segments.len() == names.len()
        && path
            .segments
            .iter()
            .zip(names)
            .all(|(part, name)| part.ident == *name && part.arguments.is_empty())
}

fn path_expr(expr: &Expr, names: &[&str]) -> bool {
    matches!(expr, Expr::Path(path) if path.qself.is_none() && !conditional_attributes(&path.attrs) && path_is(&path.path, names))
}

fn field(expr: &Expr, base: &str, name: &str) -> bool {
    matches!(expr, Expr::Field(field) if matches!(&field.member, Member::Named(member) if member == name)
        && path_expr(&field.base, &[base]) && !conditional_attributes(&field.attrs))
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

fn borrowed(expr: &Expr) -> Option<&Expr> {
    match expr {
        Expr::Reference(reference)
            if reference.mutability.is_none() && !conditional_attributes(&reference.attrs) =>
        {
            Some(&reference.expr)
        }
        _ => None,
    }
}

fn rejected_guard(stmt: &Stmt) -> Option<&Expr> {
    let Stmt::Expr(Expr::If(guard), _) = stmt else {
        return None;
    };
    let Expr::Unary(condition) = guard.cond.as_ref() else {
        return None;
    };
    if guard.else_branch.is_some()
        || conditional_attributes(&guard.attrs)
        || conditional_attributes(&condition.attrs)
        || !matches!(condition.op, UnOp::Not(_))
    {
        return None;
    }
    let [Stmt::Expr(Expr::Return(ret), _)] = &guard.then_branch.stmts[..] else {
        return None;
    };
    let Some(Expr::Call(call)) = ret.expr.as_deref() else {
        return None;
    };
    (path_expr(&call.func, &["Err"])
        && call.args.len() == 1
        && !conditional_attributes(&ret.attrs)
        && !conditional_attributes(&call.attrs))
    .then_some(condition.expr.as_ref())
}

#[derive(Clone, Copy)]
struct CallbackBoundary {
    app: &'static str,
    code: bool,
}

impl CallbackBoundary {
    fn uri(self, expr: &Expr) -> bool {
        borrowed(expr).is_some_and(|expr| {
            if self.code {
                field(expr, "code", "redirect_uri")
            } else {
                path_expr(expr, &["redirect_uri"])
            }
        })
    }

    fn membership(self, expr: &Expr) -> bool {
        method(expr, "contains", 1).is_some_and(|contains| {
            self.uri(&contains.args[0])
                && method(&contains.receiver, "redirect_uris_list", 0)
                    .is_some_and(|list| path_expr(&list.receiver, &[self.app]))
        })
    }

    fn current_policy(self, expr: &Expr) -> bool {
        matches!(expr, Expr::Call(call) if path_expr(&call.func, &["registered_redirect_is_allowed"])
            && call.args.len() == 2 && !conditional_attributes(&call.attrs)
            && (path_expr(&call.args[0], &[self.app])
                || borrowed(&call.args[0]).is_some_and(|arg| path_expr(arg, &[self.app])))
            && self.uri(&call.args[1]))
    }

    fn review(self, block: &syn::Block) -> Option<AstFinding> {
        // A direct canonical policy guard alongside the earlier membership
        // guard is not the witnessed regression. Do not reason about other
        // branches, helpers or arbitrary application bindings.
        if block
            .stmts
            .iter()
            .filter_map(rejected_guard)
            .any(|guard| self.current_policy(guard))
        {
            return None;
        }
        let condition = block
            .stmts
            .iter()
            .filter_map(rejected_guard)
            .find(|guard| self.membership(guard))?;
        Some(AstFinding {
            line: condition.span().start().line,
            pattern_id: OAUTH_REGISTERED_CALLBACK_POLICY,
            rule_name: "OAuth Callback Membership Without Current Policy",
            severity: Severity::High,
            message: "The recognized OAuth admission guard checks only exact registered callback membership. A stored URI may predate or no longer satisfy the current app and manifest policy.".to_owned(),
            suggested_fix: "Revalidate exact registration and the current callback policy through registered_redirect_is_allowed, including inside code issuance and exchange settlement under the app fence.".to_owned(),
        })
    }
}

#[derive(Clone, Copy)]
enum RemoteOperation {
    VaultLogin,
    VaultRead,
    KubernetesRead,
}

fn trim_path(expr: &Expr, receiver: impl Fn(&Expr) -> bool) -> bool {
    method(expr, "trim_matches", 1).is_some_and(|call| {
        receiver(&call.receiver)
            && matches!(&call.args[0], Expr::Lit(lit) if matches!(&lit.lit, syn::Lit::Char(c) if c.value() == '/'))
    })
}

impl RemoteOperation {
    fn raw_format(self, call: &syn::ExprMethodCall) -> bool {
        let verb = match self {
            Self::VaultLogin => "post",
            _ => "get",
        };
        if call.method != verb
            || call.args.len() != 1
            || call.turbofish.is_some()
            || conditional_attributes(&call.attrs)
            || !field(&call.receiver, "self", "client")
        {
            return false;
        }
        let Expr::Macro(mac) = &call.args[0] else {
            return false;
        };
        if conditional_attributes(&mac.attrs)
            || !(path_is(&mac.mac.path, &["format"]) || path_is(&mac.mac.path, &["std", "format"]))
        {
            return false;
        }
        // Match only the literal owner templates, not arbitrary format strings.
        let Ok(args) = mac
            .mac
            .parse_body_with(Punctuated::<Expr, Token![,]>::parse_terminated)
        else {
            return false;
        };
        let Some(Expr::Lit(lit)) = args.first() else {
            return false;
        };
        let syn::Lit::Str(template) = &lit.lit else {
            return false;
        };
        match self {
            Self::VaultLogin => {
                template.value() == "{}/v1/auth/{}/login"
                    && args.len() == 3
                    && field(&args[1], "self", "endpoint")
                    && trim_path(&args[2], |expr| path_expr(expr, &["auth_mount"]))
            }
            Self::VaultRead => {
                template.value() == "{}/v1/{}/data/{}"
                    && args.len() == 4
                    && field(&args[1], "self", "endpoint")
                    && trim_path(&args[2], |expr| field(expr, "self", "kv_mount"))
                    && trim_path(&args[3], |expr| {
                        path_expr(expr, &["path"]) || path_expr(expr, &["secret_path"])
                    })
            }
            Self::KubernetesRead => {
                template.value() == "{}/api/v1/namespaces/{}/secrets/{}"
                    && args.len() == 4
                    && field(&args[1], "self", "api_server")
                    && field(&args[2], "self", "namespace")
                    && path_expr(&args[3], &["name"])
            }
        }
    }
}

struct RemoteReview {
    operation: RemoteOperation,
    findings: Vec<AstFinding>,
}

impl<'ast> Visit<'ast> for RemoteReview {
    fn visit_expr(&mut self, expr: &'ast Expr) {
        if !conditional_attributes(expression_attributes(expr)) {
            visit::visit_expr(self, expr);
        }
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if self.operation.raw_format(call) {
            self.findings.push(AstFinding {
                line: call.method.span().start().line,
                pattern_id: REMOTE_SECRET_URL_CONSTRUCTION,
                rule_name: "Remote Secret URL Interpolates Raw Path Segments",
                severity: Severity::High,
                message: "A recognized credential-bearing secret resolver request constructs the URL by interpolating raw mount, path or namespace components. URL parsing can change the selected path or introduce query or fragment syntax.".to_owned(),
                suggested_fix: "Validate the endpoint and the owner's path segments or DNS names, then append them through append_url_path before making the credential-bearing request.".to_owned(),
            });
        }
        visit::visit_expr_method_call(self, call);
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

    fn visit_item(&mut self, _: &'ast Item) {}
    fn visit_expr_async(&mut self, _: &'ast syn::ExprAsync) {}
    fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
}

fn remote_scan(file: &syn::File) -> Vec<AstFinding> {
    let mut findings = Vec::new();
    for item in &file.items {
        let Item::Impl(implementation) = item else {
            continue;
        };
        if conditional_attributes(&implementation.attrs) {
            continue;
        }
        let syn::Type::Path(ty) = implementation.self_ty.as_ref() else {
            continue;
        };
        if ty.qself.is_some() {
            continue;
        }
        let vault = path_is(&ty.path, &["VaultResolver"]);
        let kubernetes = path_is(&ty.path, &["KubernetesSecretResolver"]);
        let resolver = implementation
            .trait_
            .as_ref()
            .is_some_and(|(path, _)| path_is(path, &["SecretResolver"]));
        for item in &implementation.items {
            let syn::ImplItem::Fn(method) = item else {
                continue;
            };
            if conditional_attributes(&method.attrs) {
                continue;
            }
            let operation =
                if vault && implementation.trait_.is_none() && method.sig.ident == "token" {
                    RemoteOperation::VaultLogin
                } else if vault && resolver && method.sig.ident == "resolve" {
                    RemoteOperation::VaultRead
                } else if kubernetes && resolver && method.sig.ident == "resolve" {
                    RemoteOperation::KubernetesRead
                } else {
                    continue;
                };
            let mut review = RemoteReview {
                operation,
                findings: Vec::new(),
            };
            review.visit_block(&method.block);
            findings.extend(review.findings);
        }
    }
    findings
}

pub(in crate::hygiene) fn scan(path: &Path, file: &syn::File) -> Vec<AstFinding> {
    if path.ends_with("crates/utils/rustok-secrets/src/remote.rs") {
        return remote_scan(file);
    }
    if ![
        "apps/server/src/controllers/oauth.rs",
        "apps/server/src/services/oauth_app.rs",
        "apps/server/src/services/oauth_token_service.rs",
    ]
    .iter()
    .any(|owner| path.ends_with(owner))
    {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for item in &file.items {
        if let Item::Fn(function) = item
            && !conditional_attributes(&function.attrs)
        {
            let boundary = if path.ends_with("apps/server/src/controllers/oauth.rs")
                && function.sig.ident == "validate_authorize_request"
            {
                CallbackBoundary {
                    app: "app",
                    code: false,
                }
            } else if path.ends_with("apps/server/src/services/oauth_token_service.rs")
                && function.sig.ident == "validate_authorization_code"
            {
                CallbackBoundary {
                    app: "app",
                    code: true,
                }
            } else if path.ends_with("apps/server/src/services/oauth_token_service.rs")
                && function.sig.ident == "commit_authorization_code_exchange"
            {
                CallbackBoundary {
                    app: "current_app",
                    code: true,
                }
            } else {
                continue;
            };
            findings.extend(boundary.review(&function.block));
        } else if let Item::Impl(implementation) = item
            && path.ends_with("apps/server/src/services/oauth_app.rs")
            && implementation.trait_.is_none()
            && !conditional_attributes(&implementation.attrs)
            && matches!(implementation.self_ty.as_ref(), syn::Type::Path(ty)
                if ty.qself.is_none() && path_is(&ty.path, &["OAuthAppService"]))
        {
            for item in &implementation.items {
                if let syn::ImplItem::Fn(method) = item
                    && method.sig.ident == "generate_authorization_code"
                    && !conditional_attributes(&method.attrs)
                {
                    findings.extend(
                        CallbackBoundary {
                            app: "app",
                            code: false,
                        }
                        .review(&method.block),
                    );
                }
            }
        }
    }
    findings
}
