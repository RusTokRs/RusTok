//! Explicit managed-child credential configuration is not an ambient
//! environment boundary. Recognize only short, non-escaping command builders.
use super::{AstFinding, Severity, binding, ident, imports, path_matches};
use crate::catalog::rule::RUST_MANAGED_CHILD_AMBIENT_ENVIRONMENT;
use crate::syntax::{conditional_attributes, expression_attributes, is_test_item};
use proc_macro2::{TokenStream, TokenTree};
use std::collections::BTreeSet;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Attribute, Expr, Item, Member, Meta, Pat, Stmt, UseTree};

const MAX_STEPS: usize = 8;
const MAX_BUILDER_CALLS: usize = 16;
const MAX_FIELDS: usize = 5;

fn names_reserved_import(tree: &UseTree) -> bool {
    match tree {
        UseTree::Path(path) => {
            matches!(&*path.tree, UseTree::Name(name) if name.ident == "self"
                && (path.ident == "tokio" || path.ident == "std"))
                || names_reserved_import(&path.tree)
        }
        UseTree::Name(name) => {
            name.ident == "tokio" || name.ident == "std" || name.ident == "format"
        }
        UseTree::Rename(rename) => {
            rename.rename == "tokio" || rename.rename == "std" || rename.rename == "format"
        }
        UseTree::Group(group) => group.items.iter().any(names_reserved_import),
        UseTree::Glob(_) => false,
    }
}

fn competing_root(file: &syn::File) -> bool {
    file.items.iter().any(|item| match item {
        Item::Use(item) => names_reserved_import(&item.tree),
        Item::Mod(item) => item.ident == "tokio" || item.ident == "std" || item.ident == "Command",
        Item::Struct(item) => item.ident == "Command",
        Item::Enum(item) => item.ident == "Command",
        Item::Type(item) => item.ident == "Command",
        Item::Macro(item) => item.ident.as_ref().is_none_or(|name| name == "format"),
        Item::ExternCrate(item) => item
            .rename
            .as_ref()
            .is_some_and(|(_, name)| name == "std" || name == "tokio" || name == "Command"),
        _ => false,
    })
}

fn cfg_key(attrs: &[Attribute]) -> Option<Vec<String>> {
    if is_test_item(attrs) || attrs.iter().any(|attr| attr.path().is_ident("cfg_attr")) {
        return None;
    }
    let mut key = Vec::new();
    for attr in attrs.iter().filter(|attr| attr.path().is_ident("cfg")) {
        let Meta::List(list) = &attr.meta else {
            return None;
        };
        key.push(list.tokens.to_string());
    }
    key.sort_unstable();
    Some(key)
}

fn unknown_command_import(tree: &UseTree) -> bool {
    match tree {
        UseTree::Path(path) => unknown_command_import(&path.tree),
        UseTree::Name(name) => name.ident == "Command",
        UseTree::Rename(rename) => rename.rename == "Command",
        UseTree::Group(group) => group.items.iter().any(unknown_command_import),
        UseTree::Glob(_) => true,
    }
}

fn explicit_command_import(tree: &UseTree) -> bool {
    imports(tree, &["tokio", "process", "Command"]) || imports(tree, &["std", "process", "Command"])
}

fn command_import_key(file: &syn::File) -> Option<Vec<String>> {
    let mut key = None;
    for item in &file.items {
        let Item::Use(item) = item else { continue };
        if explicit_command_import(&item.tree) {
            if key.is_some() {
                return None;
            }
            key = Some(cfg_key(&item.attrs)?);
        } else if unknown_command_import(&item.tree) {
            return None;
        }
    }
    key
}

fn direct(mut expr: &Expr) -> Option<&Expr> {
    loop {
        if conditional_attributes(expression_attributes(expr)) {
            return None;
        }
        expr = match expr {
            Expr::Paren(paren) => &paren.expr,
            Expr::Group(group) => &group.expr,
            _ => return Some(expr),
        };
    }
}

fn field_path(expr: &Expr) -> Option<Vec<String>> {
    let mut expr = direct(expr)?;
    if let Expr::Reference(reference) = expr {
        if reference.mutability.is_some() {
            return None;
        }
        expr = direct(&reference.expr)?;
    }
    let mut fields = Vec::new();
    while let Expr::Field(field) = expr {
        let Member::Named(name) = &field.member else {
            return None;
        };
        fields.push(name.to_string());
        if fields.len() > MAX_FIELDS {
            return None;
        }
        expr = direct(&field.base)?;
    }
    fields.push(ident(expr)?.to_string());
    fields.reverse();
    Some(fields)
}

fn configured_program(expr: &Expr, imported: bool) -> Option<Vec<String>> {
    let Expr::Call(call) = direct(expr)? else {
        return None;
    };
    let Expr::Path(path) = direct(&call.func)? else {
        return None;
    };
    if path.qself.is_some()
        || call.args.len() != 1
        || !((imported && path_matches(&path.path, &["Command", "new"]))
            || path_matches(&path.path, &["tokio", "process", "Command", "new"])
            || path_matches(&path.path, &["std", "process", "Command", "new"]))
    {
        return None;
    }
    let path = field_path(call.args.first()?)?;
    (path.len() >= 2 && path.last()?.as_str() == "executable").then_some(path)
}

#[derive(Default)]
struct BodyBindings {
    names: BTreeSet<String>,
    local_items: bool,
}

impl BodyBindings {
    fn shadows(&self, owner: &str) -> bool {
        self.local_items
            || self.names.contains(owner)
            || ["Command", "tokio", "std"]
                .iter()
                .any(|name| self.names.contains(*name))
    }
}

impl<'ast> Visit<'ast> for BodyBindings {
    fn visit_item(&mut self, _: &'ast Item) {
        self.local_items = true;
    }
    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        self.names.insert(pat.ident.to_string());
        visit::visit_pat_ident(self, pat);
    }
}

fn token_mentions(tokens: TokenStream, target: &syn::Ident) -> bool {
    let mut stack = vec![tokens.into_iter()];
    let mut remaining = 128;
    while let Some(iter) = stack.last_mut() {
        let Some(token) = iter.next() else {
            stack.pop();
            continue;
        };
        if remaining == 0 || stack.len() > 16 {
            // Do not infer absence from an unexamined argument.
            return true;
        }
        remaining -= 1;
        match token {
            TokenTree::Ident(name) if name == *target => return true,
            TokenTree::Group(group) => stack.push(group.stream().into_iter()),
            _ => {}
        }
    }
    false
}

struct Mentions<'a> {
    target: &'a syn::Ident,
    found: bool,
}

impl<'ast> Visit<'ast> for Mentions<'_> {
    fn visit_expr_path(&mut self, path: &'ast syn::ExprPath) {
        self.found |= path
            .path
            .segments
            .iter()
            .any(|segment| segment.ident == *self.target);
        if !self.found {
            visit::visit_expr_path(self, path);
        }
    }
    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        // Opaque item/argument macros could hide additional command effects.
        self.found |= !(path_matches(&mac.path, &["format"])
            || path_matches(&mac.path, &["std", "format"]))
            || token_mentions(mac.tokens.clone(), self.target);
    }
}

fn mentions(expr: &Expr, target: &syn::Ident) -> bool {
    let mut check = Mentions {
        target,
        found: false,
    };
    check.visit_expr(expr);
    check.found
}

#[derive(Default)]
struct Evidence {
    explicit_map: bool,
    explicit_credential: bool,
}

fn credential_key(expr: &Expr, field: &str) -> bool {
    let Some(Expr::Lit(lit)) = direct(expr) else {
        return false;
    };
    let syn::Lit::Str(key) = &lit.lit else {
        return false;
    };
    let key = key.value();
    let suffix = match field {
        "password" => "PASSWORD",
        "token" => "TOKEN",
        "secret" => "SECRET",
        "api_key" => "API_KEY",
        _ => return false,
    };
    key == suffix
        || key
            .strip_suffix(suffix)
            .is_some_and(|prefix| prefix.ends_with('_'))
}

fn builder_chain(
    expr: &Expr,
    command: &syn::Ident,
    program: &[String],
    evidence: &mut Evidence,
    branch: bool,
) -> bool {
    let Some(mut expr) = direct(expr) else {
        return false;
    };
    for count in 0..=MAX_BUILDER_CALLS {
        if ident(expr) == Some(command) {
            return count != 0;
        }
        let Expr::MethodCall(call) = expr else {
            return false;
        };
        if !call.attrs.is_empty()
            || call.turbofish.is_some()
            || call.args.iter().any(|arg| mentions(arg, command))
        {
            return false;
        }
        match (call.method.to_string().as_str(), call.args.len()) {
            ("envs", 1) if !branch => {
                let Some(path) = call.args.first().and_then(field_path) else {
                    return false;
                };
                if path.len() != program.len()
                    || path.last().is_none_or(|name| name != "environment")
                    || path[..path.len() - 1] != program[..program.len() - 1]
                {
                    return false;
                }
                evidence.explicit_map = true;
            }
            ("env", 2) => {
                if !branch
                    && let Some(path) = call.args.last().and_then(field_path)
                    && path.first() == program.first()
                    && path.len() >= 2
                    && path.last().is_some_and(|field| {
                        call.args
                            .first()
                            .is_some_and(|key| credential_key(key, field))
                    })
                {
                    evidence.explicit_credential = true;
                }
            }
            (
                "env_remove" | "arg" | "args" | "current_dir" | "kill_on_drop" | "stdin" | "stdout"
                | "stderr",
                1,
            ) => {}
            // env_clear or unknown/escaping calls invalidate the proof.
            _ => return false,
        }
        let Some(receiver) = direct(&call.receiver) else {
            return false;
        };
        expr = receiver;
    }
    false
}

fn branch_builders(block: &syn::Block, command: &syn::Ident, program: &[String]) -> bool {
    block.stmts.len() <= MAX_STEPS && block.stmts.iter().all(|stmt| {
        matches!(stmt, Stmt::Expr(expr, _) if builder_chain(expr, command, program, &mut Evidence::default(), true))
    })
}

fn conditional_builder(expr: &Expr, command: &syn::Ident, program: &[String]) -> bool {
    let Some(Expr::If(item)) = direct(expr) else {
        return false;
    };
    item.attrs.is_empty()
        && !mentions(&item.cond, command)
        && branch_builders(&item.then_branch, command, program)
        && item.else_branch.as_ref().is_none_or(|(_, otherwise)| {
            matches!(direct(otherwise), Some(Expr::Block(block)) if block.attrs.is_empty() && block.label.is_none()
                && branch_builders(&block.block, command, program))
        })
}

fn spawn(expr: &Expr, command: &syn::Ident) -> Option<usize> {
    let mut expr = direct(expr)?;
    for _ in 0..4 {
        expr = match expr {
            Expr::Return(ret) => direct(ret.expr.as_deref()?)?,
            Expr::Try(attempt) => direct(&attempt.expr)?,
            Expr::MethodCall(call)
                if call.method == "map_err" && call.args.len() == 1 && call.turbofish.is_none() =>
            {
                direct(&call.receiver)?
            }
            Expr::MethodCall(call)
                if call.method == "spawn"
                    && call.args.is_empty()
                    && call.turbofish.is_none()
                    && direct(&call.receiver).and_then(ident) == Some(command) =>
            {
                return Some(call.span().start().line);
            }
            _ => return None,
        };
    }
    None
}

fn scan_body(
    import_key: Option<&[String]>,
    sig: &syn::Signature,
    block: &syn::Block,
    attrs: &[Attribute],
) -> Vec<AstFinding> {
    let Some(key) = cfg_key(attrs) else {
        return Vec::new();
    };
    if !sig.generics.params.is_empty() {
        return Vec::new();
    }
    let imported = import_key.is_some_and(|import| import.is_empty() || import == key);
    let mut findings = Vec::new();
    let mut bindings = None;
    for (index, stmt) in block.stmts.iter().enumerate() {
        let Stmt::Local(local) = stmt else { continue };
        if !local.attrs.is_empty() {
            continue;
        }
        let Pat::Ident(var) = &local.pat else {
            continue;
        };
        if var.mutability.is_none()
            || var.by_ref.is_some()
            || var.subpat.is_some()
            || !var.attrs.is_empty()
        {
            continue;
        }
        let Some(init) = &local.init else { continue };
        if init.diverge.is_some() {
            continue;
        }
        let Some(program) = configured_program(&init.expr, imported) else {
            continue;
        };
        let Some(owner) = program.first() else {
            continue;
        };
        if !sig.inputs.iter().any(|arg| {
            matches!(arg, syn::FnArg::Typed(arg) if binding(&arg.pat).is_some_and(|name| name == owner))
        }) {
            continue;
        }
        let names = bindings.get_or_insert_with(|| {
            let mut names = BodyBindings::default();
            names.visit_block(block);
            names
        });
        if names.shadows(owner) {
            continue;
        }
        let mut evidence = Evidence::default();
        for next in block.stmts.iter().skip(index + 1).take(MAX_STEPS) {
            let expr = match next {
                Stmt::Expr(expr, _) => expr,
                Stmt::Local(local) if local.attrs.is_empty() => {
                    let Some(init) = &local.init else { break };
                    if init.diverge.is_some() {
                        break;
                    }
                    // A local is allowed only for the terminal direct spawn.
                    if let Some(line) = spawn(&init.expr, &var.ident)
                        && evidence.explicit_map
                        && evidence.explicit_credential
                    {
                        findings.push(finding(line));
                    }
                    break;
                }
                _ => break,
            };
            if let Some(line) = spawn(expr, &var.ident) {
                if evidence.explicit_map && evidence.explicit_credential {
                    findings.push(finding(line));
                }
                break;
            }
            if !builder_chain(expr, &var.ident, &program, &mut evidence, false)
                && !conditional_builder(expr, &var.ident, &program)
            {
                break;
            }
        }
    }
    findings
}

fn finding(line: usize) -> AstFinding {
    AstFinding {
        line,
        pattern_id: RUST_MANAGED_CHILD_AMBIENT_ENVIRONMENT,
        rule_name: "Managed Child Inherits Ambient Environment",
        severity: Severity::High,
        message: "The configured child executable is started with an explicit sibling environment map and a configured credential, but no environment clear occurs in the visible non-escaping command builder. Other parent environment variables remain inherited.".to_owned(),
        suggested_fix: "Review the child's least-authority environment contract; clear inherited variables before supplying the approved environment and explicitly required deployment inputs. Preserve the supported executable lookup and platform requirements.".to_owned(),
    }
}

pub(super) fn scan(file: &syn::File) -> Vec<AstFinding> {
    if competing_root(file) {
        return Vec::new();
    }
    let import_key = command_import_key(file);
    let mut findings = Vec::new();
    for item in &file.items {
        match item {
            Item::Fn(function) => findings.extend(scan_body(
                import_key.as_deref(),
                &function.sig,
                &function.block,
                &function.attrs,
            )),
            Item::Impl(implementation)
                if !conditional_attributes(&implementation.attrs)
                    && !is_test_item(&implementation.attrs)
                    && implementation.generics.params.is_empty() =>
            {
                for item in &implementation.items {
                    if let syn::ImplItem::Fn(method) = item {
                        findings.extend(scan_body(
                            import_key.as_deref(),
                            &method.sig,
                            &method.block,
                            &method.attrs,
                        ));
                    }
                }
            }
            _ => {}
        }
    }
    findings
}
