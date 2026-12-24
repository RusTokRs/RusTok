//! Explicit RusToK HTTP internal-error message adapters, including the
//! host's transparent one-argument wrappers and adjacent error aliases.
use super::http_local_carrier::LocalCarriers;
use super::public_error_common::error_arm;
use super::{AstFinding, Severity, binding, ident, imports, path_matches};
use crate::catalog::rule::RUST_HTTP_INTERNAL_ERROR_DISCLOSURE;
use crate::syntax::{conditional_attributes, expression_attributes, is_test_item};
use std::collections::BTreeSet;
use syn::parse::Parser;
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Expr, Item, Stmt, Token};

struct Symbols {
    http_error: bool,
    status: bool,
    host_wrapper: bool,
    helpers: BTreeSet<String>,
    local: LocalCarriers,
}

impl Symbols {
    fn from_file(file: &syn::File) -> Self {
        let imported = |path: &[&str]| {
            file.items.iter().any(|item| {
                matches!(item, Item::Use(item)
                    if !conditional_attributes(&item.attrs) && imports(&item.tree, path))
            })
        };
        let mut symbols = Self {
            http_error: imported(&["rustok_web", "HttpError"]),
            status: imported(&["axum", "http", "StatusCode"]) || imported(&["http", "StatusCode"]),
            host_wrapper: imported(&["crate", "error", "http_error"]),
            helpers: BTreeSet::new(),
            local: LocalCarriers::default(),
        };
        symbols.local = LocalCarriers::discover(file, |expr| symbols.status_500(expr));
        for item in &file.items {
            let Item::Fn(function) = item else { continue };
            if is_test_item(&function.attrs)
                || conditional_attributes(&function.attrs)
                || shadowing_generics(&function.sig.generics)
                || function.sig.inputs.len() != 1
            {
                continue;
            }
            let Some(syn::FnArg::Typed(arg)) = function.sig.inputs.first() else {
                continue;
            };
            let Some(parameter) = binding(&arg.pat) else {
                continue;
            };
            let Some(tail) = block_tail(&function.block) else {
                continue;
            };
            // Prove an exact one-argument adapter from the visible body,
            // not from its name. No recursive discovery of wrapper chains.
            if symbols
                .canonical_message(tail)
                .and_then(direct)
                .and_then(ident)
                == Some(parameter)
            {
                symbols.helpers.insert(function.sig.ident.to_string());
            }
        }
        symbols
    }

    fn status_500(&self, expr: &Expr) -> bool {
        matches!(direct(expr), Some(Expr::Path(path)) if path.qself.is_none()
            && (path_matches(&path.path, &["axum", "http", "StatusCode", "INTERNAL_SERVER_ERROR"])
                || path_matches(&path.path, &["http", "StatusCode", "INTERNAL_SERVER_ERROR"])
                || (self.status && path_matches(&path.path, &["StatusCode", "INTERNAL_SERVER_ERROR"]))))
    }

    fn canonical_call<'b>(&self, call: &'b syn::ExprCall) -> Option<&'b Expr> {
        let Expr::Path(path) = direct(&call.func)? else {
            return None;
        };
        if path.qself.is_some() || conditional_attributes(&call.attrs) {
            return None;
        }
        let method = |name: &str| {
            path_matches(&path.path, &["rustok_web", "HttpError", name])
                || (self.http_error && path_matches(&path.path, &["HttpError", name]))
        };
        if method("internal") && call.args.len() == 1 {
            call.args.first()
        } else if method("new")
            && call.args.len() == 3
            && call.args.first().is_some_and(|arg| self.status_500(arg))
        {
            call.args.last()
        } else {
            None
        }
    }

    fn canonical_message<'b>(&self, expr: &'b Expr) -> Option<&'b Expr> {
        let Expr::Call(call) = direct(expr)? else {
            return None;
        };
        self.canonical_message_expr(call)
    }

    fn message<'b>(&self, expr: &'b Expr) -> Option<(&'b Expr, bool)> {
        let Expr::Call(call) = direct(expr)? else {
            return None;
        };
        let call = if matches!(direct(&call.func), Some(Expr::Path(path)) if path.qself.is_none() && path.path.is_ident("Err"))
            && call.args.len() == 1
        {
            let Expr::Call(inner) = direct(call.args.first()?)? else {
                return None;
            };
            inner
        } else {
            call
        };
        if let Some(message) = self.canonical_message_expr(call) {
            return Some((message, false));
        }
        if let Some(message) = self.local.message(call, |expr| self.status_500(expr)) {
            return Some((message, true));
        }
        if call.args.len() == 1
            && matches!(direct(&call.func), Some(Expr::Path(path)) if path.qself.is_none()
                && path.path.get_ident().is_some_and(|name| self.helpers.contains(&name.to_string())))
        {
            return call.args.first().map(|message| (message, false));
        }
        None
    }

    fn shadowing_generics(&self, generics: &syn::Generics) -> bool {
        shadowing_generics(generics) || generics.params.iter().any(|param| {
            matches!(param, syn::GenericParam::Type(ty) if self.local.contains_type(&ty.ident.to_string()))
        })
    }

    fn canonical_message_expr<'b>(&self, call: &'b syn::ExprCall) -> Option<&'b Expr> {
        if let Some(message) = self.canonical_call(call) {
            return Some(message);
        }
        if matches!(direct(&call.func), Some(Expr::Path(path)) if path.qself.is_none()
            && (path_matches(&path.path, &["crate", "error", "http_error"])
                || (self.host_wrapper && path.path.is_ident("http_error"))))
            && call.args.len() == 1
            && let Some(Expr::Call(inner)) = call.args.first().and_then(direct)
        {
            return self.canonical_call(inner);
        }
        None
    }
}

fn logging(stmt: &Stmt) -> bool {
    let mac = match stmt {
        Stmt::Macro(mac) if mac.attrs.is_empty() => &mac.mac,
        Stmt::Expr(Expr::Macro(mac), Some(_)) if mac.attrs.is_empty() => &mac.mac,
        _ => return false,
    };
    path_matches(&mac.path, &["tracing", "error"]) || path_matches(&mac.path, &["tracing", "warn"])
}

fn block_tail(block: &syn::Block) -> Option<&Expr> {
    match block.stmts.as_slice() {
        [Stmt::Expr(tail, None)] => Some(tail),
        [Stmt::Expr(Expr::Return(ret), Some(_))] if ret.attrs.is_empty() => ret.expr.as_deref(),
        [log, Stmt::Expr(tail, None)] if logging(log) => Some(tail),
        [log, Stmt::Expr(Expr::Return(ret), Some(_))] if logging(log) && ret.attrs.is_empty() => {
            ret.expr.as_deref()
        }
        _ => None,
    }
}

pub(super) fn direct(mut expr: &Expr) -> Option<&Expr> {
    loop {
        if conditional_attributes(expression_attributes(expr)) {
            return None;
        }
        expr = match expr {
            Expr::Paren(paren) => &paren.expr,
            Expr::Block(block) if block.label.is_none() => block_tail(&block.block)?,
            Expr::Return(ret) if ret.attrs.is_empty() => ret.expr.as_deref()?,
            _ => return Some(expr),
        };
    }
}

fn stringify(expr: &Expr, target: &syn::Ident) -> bool {
    matches!(direct(expr), Some(Expr::MethodCall(call))
        if call.method == "to_string" && call.args.is_empty() && call.turbofish.is_none()
            && direct(&call.receiver).and_then(ident) == Some(target))
}

fn implicit_capture(format: &str, target: &syn::Ident) -> bool {
    let mut chars = format.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '{' {
            continue;
        }
        if chars.peek() == Some(&'{') {
            chars.next();
            continue;
        }
        let mut placeholder = String::new();
        for part in chars.by_ref() {
            if part == '}' {
                break;
            }
            placeholder.push(part);
        }
        if placeholder
            .split(':')
            .next()
            .is_some_and(|name| target == name)
        {
            return true;
        }
    }
    false
}

pub(super) fn raw_message(expr: &Expr, target: &syn::Ident) -> bool {
    let Some(expr) = direct(expr) else {
        return false;
    };
    let expr = if let Expr::Reference(reference) = expr {
        let Some(inner) = direct(&reference.expr) else {
            return false;
        };
        inner
    } else {
        expr
    };
    if ident(expr) == Some(target) || stringify(expr, target) {
        return true;
    }
    let Expr::Macro(mac) = expr else { return false };
    if !path_matches(&mac.mac.path, &["format"]) && !path_matches(&mac.mac.path, &["std", "format"])
    {
        return false;
    }
    // Avoid reparsing an arbitrarily large argument list in this advisory.
    if mac.mac.tokens.clone().into_iter().take(65).count() > 64 {
        return false;
    }
    let Ok(args) = Punctuated::<Expr, Token![,]>::parse_terminated.parse2(mac.mac.tokens.clone())
    else {
        return false;
    };
    if args.len() > 8 {
        return false;
    }
    let Some(Expr::Lit(lit)) = args.first() else {
        return false;
    };
    let syn::Lit::Str(format) = &lit.lit else {
        return false;
    };
    // Explicit named arguments can replace implicit captures.
    let mut overrides = false;
    for arg in args.iter().skip(1) {
        let arg = if let Expr::Assign(assign) = arg {
            overrides |= direct(&assign.left).and_then(ident) == Some(target);
            assign.right.as_ref()
        } else {
            arg
        };
        if direct(arg).and_then(ident) == Some(target) || stringify(arg, target) {
            return true;
        }
    }
    let format = format.value();
    !overrides && format.len() <= 4096 && implicit_capture(&format, target)
}

fn shadowing_generics(generics: &syn::Generics) -> bool {
    generics.params.iter().any(|param| {
        matches!(param, syn::GenericParam::Type(ty) if matches!(ty.ident.to_string().as_str(), "HttpError" | "StatusCode"))
    })
}

struct PatternBinding<'a> {
    target: &'a syn::Ident,
    found: bool,
}
impl<'ast> Visit<'ast> for PatternBinding<'_> {
    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        self.found |= &pat.ident == self.target;
        visit::visit_pat_ident(self, pat);
    }
}

struct Scope<'a> {
    symbols: &'a Symbols,
    lines: Vec<(usize, bool)>,
    ambiguous: bool,
}

impl Scope<'_> {
    fn report(&mut self, body: &Expr, target: &syn::Ident) {
        if let Some((message, local)) = self.symbols.message(body)
            && raw_message(message, target)
        {
            self.lines.push((body.span().start().line, local));
        }
    }

    fn adjacent_alias(&mut self, pair: &[Stmt]) {
        let [Stmt::Local(local), Stmt::Expr(Expr::Match(item), _)] = pair else {
            return;
        };
        if !local.attrs.is_empty() || !item.attrs.is_empty() {
            return;
        }
        let Some(alias) = binding(&local.pat) else {
            return;
        };
        let Some(init) = &local.init else { return };
        let Some(error) = direct(&item.expr).and_then(ident) else {
            return;
        };
        if init.diverge.is_some() || alias == error || !stringify(&init.expr, error) {
            return;
        }
        for arm in &item.arms {
            if conditional_attributes(&arm.attrs) {
                continue;
            }
            let mut shadow = PatternBinding {
                target: alias,
                found: false,
            };
            shadow.visit_pat(&arm.pat);
            if !shadow.found {
                self.report(&arm.body, alias);
            }
        }
    }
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
    fn visit_item(&mut self, _: &'ast Item) {
        self.ambiguous = true;
    }
    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        let name = pat.ident.to_string();
        self.ambiguous |= matches!(name.as_str(), "HttpError" | "StatusCode" | "http_error")
            || self.symbols.helpers.contains(&name)
            || self.symbols.local.contains_type(&name);
        visit::visit_pat_ident(self, pat);
    }
    fn visit_block(&mut self, block: &'ast syn::Block) {
        for pair in block.stmts.windows(2) {
            self.adjacent_alias(pair);
        }
        visit::visit_block(self, block);
    }
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if call.method == "map_err"
            && call.turbofish.is_none()
            && call.args.len() == 1
            && let Some(Expr::Closure(closure)) = call.args.first().and_then(direct)
            && closure.asyncness.is_none()
            && closure.inputs.len() == 1
            && let Some(error) = closure.inputs.first().and_then(binding)
        {
            self.report(&closure.body, error);
        }
        visit::visit_expr_method_call(self, call);
    }
    fn visit_expr_match(&mut self, item: &'ast syn::ExprMatch) {
        for arm in &item.arms {
            if conditional_attributes(&arm.attrs) {
                continue;
            }
            if let Some((error, _)) = error_arm(&arm.pat) {
                self.report(&arm.body, error);
            }
        }
        visit::visit_expr_match(self, item);
    }
}

pub(super) fn scan(file: &syn::File) -> Vec<AstFinding> {
    let symbols = Symbols::from_file(file);
    let mut findings = Vec::new();
    let mut scan = |sig: &syn::Signature, block: &syn::Block, attrs: &[syn::Attribute]| {
        if is_test_item(attrs)
            || conditional_attributes(attrs)
            || symbols.shadowing_generics(&sig.generics)
        {
            return;
        }
        let mut scope = Scope {
            symbols: &symbols,
            lines: Vec::new(),
            ambiguous: false,
        };
        scope.visit_signature(sig);
        scope.visit_block(block);
        if !scope.ambiguous {
            scope.lines.sort_unstable();
            scope.lines.dedup_by_key(|(line, _)| *line);
            findings.extend(scope.lines.into_iter().map(|(line, local)| AstFinding {
                line,
                pattern_id: RUST_HTTP_INTERNAL_ERROR_DISCLOSURE,
                rule_name: "Internal Diagnostic Forwarded to HTTP Message",
                severity: Severity::High,
                message: if local {
                    "A file-local HTTP 500 carrier visibly retains and serializes the raw bound error, its formatted text or its adjacent string alias as the public message."
                } else {
                    "A recognized RusToK HTTP 500 error constructor or transparent local wrapper forwards the raw bound error, its formatted text or its adjacent string alias into the response message."
                }.to_owned(),
                suggested_fix: "Use the documented bounded public error message and stable status/code. Preserve appropriate internal diagnostic context separately without exposing sensitive values.".to_owned(),
            }));
        }
    };
    for item in &file.items {
        match item {
            Item::Fn(function) => scan(&function.sig, &function.block, &function.attrs),
            Item::Impl(implementation)
                if !conditional_attributes(&implementation.attrs)
                    && !symbols.shadowing_generics(&implementation.generics) =>
            {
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
