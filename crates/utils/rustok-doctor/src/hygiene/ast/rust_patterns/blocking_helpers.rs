//! One direct call to a private synchronous file-local helper. No call graph,
//! alias guessing, nested items, deferred bodies or transitive inference.
use super::{conditional_expression, is_test_item, path_matches};
use std::collections::{BTreeMap, BTreeSet};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Expr, ExprCall, File, ImplItem, Item, ItemFn, PatIdent, Signature, UseTree, Visibility};

#[derive(Clone, Copy)]
pub(super) enum Context {
    Async,
    Drop,
}

pub(super) struct Observation {
    pub line: usize,
    pub helper: String,
    pub context: Context,
}

pub(super) fn fs_aliases(file: &File, grouped_self: bool) -> BTreeSet<String> {
    let mut aliases = BTreeSet::new();
    for item in &file.items {
        let Item::Use(item) = item else { continue };
        if !item.attrs.is_empty() {
            continue;
        }
        let UseTree::Path(root) = &item.tree else {
            continue;
        };
        if root.ident != "std" {
            continue;
        }
        let mut add = |tree: &UseTree| match tree {
            UseTree::Name(name) if name.ident == "fs" => {
                aliases.insert(name.ident.to_string());
            }
            UseTree::Rename(rename) if rename.ident == "fs" => {
                aliases.insert(rename.rename.to_string());
            }
            UseTree::Path(path) if grouped_self && path.ident == "fs" => {
                if let UseTree::Group(group) = path.tree.as_ref() {
                    for item in &group.items {
                        match item {
                            UseTree::Name(name) if name.ident == "self" => {
                                aliases.insert("fs".to_owned());
                            }
                            UseTree::Rename(rename) if rename.ident == "self" => {
                                aliases.insert(rename.rename.to_string());
                            }
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        };
        match root.tree.as_ref() {
            UseTree::Group(group) => group.items.iter().for_each(add),
            tree => add(tree),
        }
    }
    aliases
}

fn blocking_fs(call: &ExprCall, aliases: &BTreeSet<String>) -> bool {
    let Expr::Path(function) = super::strip_parens(&call.func) else {
        return false;
    };
    if function.qself.is_some()
        || function
            .path
            .segments
            .iter()
            .any(|s| !s.arguments.is_empty())
    {
        return false;
    }
    let mut parts = function.path.segments.iter();
    let Some(first) = parts.next() else {
        return false;
    };
    if first.ident == "std" {
        if parts.next().is_none_or(|part| part.ident != "fs") {
            return false;
        }
    } else if function.path.leading_colon.is_some() || !aliases.contains(&first.ident.to_string()) {
        return false;
    }
    let Some(operation) = parts.next() else {
        return false;
    };
    let operation = operation.ident.to_string();
    if operation == "File" {
        return parts
            .next()
            .is_some_and(|part| part.ident == "open" || part.ident == "create")
            && parts.next().is_none();
    }
    parts.next().is_none()
        && matches!(
            operation.as_str(),
            "read"
                | "read_to_string"
                | "write"
                | "remove_file"
                | "remove_dir"
                | "remove_dir_all"
                | "create_dir"
                | "create_dir_all"
                | "copy"
                | "rename"
                | "metadata"
                | "symlink_metadata"
                | "canonicalize"
                | "read_dir"
        )
}

struct ScopeScan<'a> {
    aliases: &'a BTreeSet<String>,
    helpers: Option<&'a BTreeMap<String, usize>>,
    budget: usize,
    unsupported: bool,
    blocking: bool,
    shadowed: BTreeSet<String>,
    calls: Vec<(usize, String)>,
}

impl<'a> ScopeScan<'a> {
    fn new(aliases: &'a BTreeSet<String>, helpers: Option<&'a BTreeMap<String, usize>>) -> Self {
        Self {
            aliases,
            helpers,
            budget: 4096,
            unsupported: false,
            blocking: false,
            shadowed: BTreeSet::new(),
            calls: Vec::new(),
        }
    }
    fn spend(&mut self) -> bool {
        if self.unsupported {
            return false;
        }
        let Some(remaining) = self.budget.checked_sub(1) else {
            self.unsupported = true;
            return false;
        };
        self.budget = remaining;
        true
    }
}

impl<'ast> Visit<'ast> for ScopeScan<'_> {
    fn visit_stmt(&mut self, stmt: &'ast syn::Stmt) {
        if !self.spend() {
            return;
        }
        if super::conditional_statement(stmt) {
            // A conditional binding or import could change resolution.
            self.unsupported = true;
            return;
        }
        visit::visit_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'ast Expr) {
        if !self.spend() {
            return;
        }
        if conditional_expression(expr) {
            self.unsupported = true;
            return;
        }
        visit::visit_expr(self, expr);
    }
    fn visit_pat_ident(&mut self, pat: &'ast PatIdent) {
        if self.spend() {
            if self.helpers.is_some() {
                self.shadowed.insert(pat.ident.to_string());
            }
            visit::visit_pat_ident(self, pat);
        }
    }
    fn visit_item(&mut self, _item: &'ast Item) {
        // Local items/imports can alter resolution for the whole block.
        self.unsupported = true;
    }
    fn visit_expr_closure(&mut self, _closure: &'ast syn::ExprClosure) {}
    fn visit_expr_async(&mut self, _block: &'ast syn::ExprAsync) {}
    fn visit_expr_call(&mut self, call: &'ast ExprCall) {
        if let Some(helpers) = self.helpers {
            if let Some(name) = super::local_path_name(&call.func) {
                let name = name.to_string();
                if helpers
                    .get(&name)
                    .is_some_and(|arity| *arity == call.args.len())
                {
                    self.calls.push((call.span().start().line, name));
                }
            }
        } else if !self.blocking && blocking_fs(call, self.aliases) {
            self.blocking = true;
        }
        visit::visit_expr_call(self, call);
    }
}

fn collect_helper(item: &ItemFn, aliases: &BTreeSet<String>) -> Option<(String, usize)> {
    let sig = &item.sig;
    if !item.attrs.is_empty()
        || !matches!(item.vis, Visibility::Inherited)
        || sig.asyncness.is_some()
        || sig.abi.is_some()
        || !matches!(sig.safety, syn::Safety::Default)
        || !sig.generics.params.is_empty()
        || sig.variadic.is_some()
    {
        return None;
    }
    let mut scope = ScopeScan::new(aliases, None);
    scope.visit_block(&item.block);
    if scope.unsupported {
        return None;
    }
    scope
        .blocking
        .then(|| (sig.ident.to_string(), sig.inputs.len()))
}

fn scan_caller(
    sig: &Signature,
    body: &syn::Block,
    context: Context,
    aliases: &BTreeSet<String>,
    helpers: &BTreeMap<String, usize>,
    output: &mut Vec<Observation>,
) {
    let mut scope = ScopeScan::new(aliases, Some(helpers));
    for argument in &sig.inputs {
        if let syn::FnArg::Typed(argument) = argument {
            scope.visit_pat(&argument.pat);
        }
    }
    scope.visit_block(body);
    if scope.unsupported {
        return;
    }
    for (line, helper) in scope.calls {
        if !scope.shadowed.contains(&helper) && helpers.contains_key(&helper) {
            output.push(Observation {
                line,
                helper,
                context,
            });
        }
    }
}

pub(super) fn scan(file: &File, lines: &[crate::source::SourceLine<'_>]) -> Vec<Observation> {
    if !lines.iter().any(|line| line.syntax.contains("fs")) {
        return Vec::new();
    }
    let aliases = fs_aliases(file, false);
    let helpers: BTreeMap<_, _> = file
        .items
        .iter()
        .filter_map(|item| {
            let Item::Fn(item) = item else { return None };
            collect_helper(item, &aliases)
        })
        .collect();
    if helpers.is_empty() {
        return Vec::new();
    }
    let mut output = Vec::new();
    for item in &file.items {
        match item {
            Item::Fn(f) if f.sig.asyncness.is_some() && !is_test_item(&f.attrs) => scan_caller(
                &f.sig,
                &f.block,
                Context::Async,
                &aliases,
                &helpers,
                &mut output,
            ),
            Item::Impl(implementation) if !is_test_item(&implementation.attrs) => {
                let drop_impl = implementation.trait_.as_ref().is_some_and(|(path, _)| {
                    path_matches(path, &["Drop", "std::ops::Drop", "core::ops::Drop"])
                });
                for member in &implementation.items {
                    let ImplItem::Fn(method) = member else {
                        continue;
                    };
                    if is_test_item(&method.attrs) {
                        continue;
                    }
                    let context = if drop_impl && method.sig.ident == "drop" {
                        Context::Drop
                    } else if method.sig.asyncness.is_some() {
                        Context::Async
                    } else {
                        continue;
                    };
                    scan_caller(
                        &method.sig,
                        &method.block,
                        context,
                        &aliases,
                        &helpers,
                        &mut output,
                    );
                }
            }
            _ => {}
        }
    }
    output
}
