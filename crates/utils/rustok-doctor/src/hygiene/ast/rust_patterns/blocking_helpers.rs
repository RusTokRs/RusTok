//! Direct imported filesystem calls, empty file-read fallbacks and one direct call to a private
//! synchronous file-local helper. No call graph,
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum DirectFsReview {
    BlockingAlias,
    EmptyReadFallback,
}

fn defaulted_file_read(call: &syn::ExprMethodCall, aliases: &BTreeSet<String>) -> bool {
    if call.method != "unwrap_or_default"
        || !call.attrs.is_empty()
        || call.turbofish.is_some()
        || !call.args.is_empty()
    {
        return false;
    }
    let Expr::Call(read) = super::strip_parens(&call.receiver) else {
        return false;
    };
    if !read.attrs.is_empty() || read.args.len() != 1 || !blocking_fs(read, aliases) {
        return false;
    }
    matches!(super::strip_parens(&read.func), Expr::Path(path)
        if path.path.segments.last().is_some_and(|segment|
           segment.ident == "read" || segment.ident == "read_to_string"))
}

struct ScopeScan<'a> {
    aliases: &'a BTreeSet<String>,
    helpers: Option<&'a BTreeMap<String, usize>>,
    direct_review: Option<DirectFsReview>,
    budget: usize,
    unsupported: bool,
    blocking: bool,
    shadowed: BTreeSet<String>,
    calls: Vec<(usize, String)>,
    direct_lines: Vec<usize>,
}

impl<'a> ScopeScan<'a> {
    fn new(aliases: &'a BTreeSet<String>, helpers: Option<&'a BTreeMap<String, usize>>) -> Self {
        Self {
            aliases,
            helpers,
            direct_review: None,
            budget: 4096,
            unsupported: false,
            blocking: false,
            shadowed: BTreeSet::new(),
            calls: Vec::new(),
            direct_lines: Vec::new(),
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
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if self.direct_review == Some(DirectFsReview::EmptyReadFallback)
            && defaulted_file_read(call, self.aliases)
        {
            self.direct_lines.push(call.method.span().start().line);
        }
        visit::visit_expr_method_call(self, call);
    }
    fn visit_expr_call(&mut self, call: &'ast ExprCall) {
        if self.direct_review == Some(DirectFsReview::BlockingAlias) {
            if let Expr::Path(path) = super::strip_parens(&call.func)
                && path.path.leading_colon.is_none()
                && let Some(root) = path.path.segments.first()
                && self.aliases.contains(&root.ident.to_string())
                && blocking_fs(call, self.aliases)
            {
                self.direct_lines.push(call.span().start().line);
            }
        } else if let Some(helpers) = self.helpers {
            if let Some(name) = super::local_path_name(&call.func) {
                let name = name.to_string();
                if helpers
                    .get(&name)
                    .is_some_and(|arity| *arity == call.args.len())
                {
                    self.calls.push((call.span().start().line, name));
                }
            }
        } else if self.direct_review.is_none() && !self.blocking && blocking_fs(call, self.aliases)
        {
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

// The existing qualified-call visitor does not resolve imported module names.
// Review the import-proven, direct async body only, reusing the bounded scope
// walk that deliberately excludes closures, deferred async and local items.
fn generics_shadow_fs(generics: &syn::Generics, aliases: &BTreeSet<String>) -> bool {
    generics.params.iter().any(|parameter| match parameter {
        syn::GenericParam::Type(parameter) => {
            parameter.ident == "std" || aliases.contains(&parameter.ident.to_string())
        }
        syn::GenericParam::Const(parameter) => {
            parameter.ident == "std" || aliases.contains(&parameter.ident.to_string())
        }
        syn::GenericParam::Lifetime(_) => false,
    })
}

fn direct_alias_root(
    signature: &Signature,
    attrs: &[syn::Attribute],
    body: &syn::Block,
    aliases: &BTreeSet<String>,
    output: &mut Vec<usize>,
    review: DirectFsReview,
) {
    if is_test_item(attrs)
        || super::conditional_attributes(attrs)
        || generics_shadow_fs(&signature.generics, aliases)
        // An explicitly annotated runtime entrypoint need not execute its
        // own future on an executor worker. Do not infer the worker boundary.
        || (review == DirectFsReview::BlockingAlias
            && (signature.asyncness.is_none()
                || attrs.iter().any(|attr| path_matches(attr.path(), &["tokio::main", "async_std::main"]))))
    {
        return;
    }
    let mut scope = ScopeScan::new(aliases, None);
    scope.direct_review = Some(review);
    scope.visit_block(body);
    if !scope.unsupported {
        output.extend(scope.direct_lines);
    }
}

pub(in crate::hygiene) fn imports_possible_std_shadow(tree: &UseTree, budget: &mut usize) -> bool {
    imports_possible_root_shadow(tree, "std", budget)
}

pub(in crate::hygiene) fn imports_possible_root_shadow(
    tree: &UseTree,
    root: &str,
    budget: &mut usize,
) -> bool {
    fn binds(tree: &UseTree, parent: Option<&syn::Ident>, root: &str, budget: &mut usize) -> bool {
        let Some(next) = budget.checked_sub(1) else {
            return true;
        };
        *budget = next;
        match tree {
            UseTree::Path(path) => binds(&path.tree, Some(&path.ident), root, budget),
            UseTree::Name(name) => {
                name.ident == root
                    || (name.ident == "self" && parent.is_some_and(|name| name == root))
            }
            UseTree::Rename(rename) => rename.rename == root,
            UseTree::Group(group) => group
                .items
                .iter()
                .any(|item| binds(item, parent, root, budget)),
            // A glob could introduce a local module with the same name.
            UseTree::Glob(_) => true,
        }
    }
    binds(tree, None, root, budget)
}

pub(super) fn direct_imported_calls(
    file: &File,
    lines: &[crate::source::SourceLine<'_>],
) -> Vec<usize> {
    direct_fs_review(file, lines, DirectFsReview::BlockingAlias)
}

pub(super) fn defaulted_file_reads(
    file: &File,
    lines: &[crate::source::SourceLine<'_>],
) -> Vec<usize> {
    direct_fs_review(file, lines, DirectFsReview::EmptyReadFallback)
}

fn direct_fs_review(
    file: &File,
    lines: &[crate::source::SourceLine<'_>],
    review: DirectFsReview,
) -> Vec<usize> {
    let prefilter = match review {
        DirectFsReview::BlockingAlias => "async",
        DirectFsReview::EmptyReadFallback => "unwrap_or_default",
    };
    if is_test_item(&file.attrs)
        || !lines.iter().any(|line| line.syntax.contains("fs"))
        || !lines.iter().any(|line| line.syntax.contains(prefilter))
    {
        return Vec::new();
    }
    let aliases = fs_aliases(file, true);
    if (aliases.is_empty() && review == DirectFsReview::BlockingAlias)
        || file.items.iter().any(|item| match item {
            Item::Mod(module) => {
                module.ident == "std" || aliases.contains(&module.ident.to_string())
            }
            Item::Struct(item) => item.ident == "std" || aliases.contains(&item.ident.to_string()),
            Item::Enum(item) => item.ident == "std" || aliases.contains(&item.ident.to_string()),
            Item::Union(item) => item.ident == "std" || aliases.contains(&item.ident.to_string()),
            Item::Type(item) => item.ident == "std" || aliases.contains(&item.ident.to_string()),
            Item::Trait(item) => item.ident == "std" || aliases.contains(&item.ident.to_string()),
            Item::ExternCrate(item) => item
                .rename
                .as_ref()
                .is_some_and(|(_, name)| name == "std" || aliases.contains(&name.to_string())),
            Item::Use(item) => imports_possible_std_shadow(&item.tree, &mut 256),
            _ => false,
        })
    {
        return Vec::new();
    }
    let mut output = Vec::new();
    for item in &file.items {
        match item {
            Item::Fn(function) => direct_alias_root(
                &function.sig,
                &function.attrs,
                &function.block,
                &aliases,
                &mut output,
                review,
            ),
            Item::Impl(implementation)
                if !is_test_item(&implementation.attrs)
                    && !super::conditional_attributes(&implementation.attrs)
                    && !generics_shadow_fs(&implementation.generics, &aliases) =>
            {
                for member in &implementation.items {
                    if let ImplItem::Fn(method) = member {
                        direct_alias_root(
                            &method.sig,
                            &method.attrs,
                            &method.block,
                            &aliases,
                            &mut output,
                            review,
                        );
                    }
                }
            }
            _ => {}
        }
    }
    output
}

// Build scripts use the narrow read-only producer, so there is no other
// selected-root query to duplicate. The existing source observation
// remains authoritative if the additional write consequence is uncertain.
pub(super) fn defaulted_write_origins(
    file: &File,
    fallback_lines: &[usize],
) -> (Vec<(usize, usize)>, bool) {
    if fallback_lines.is_empty() {
        return (Vec::new(), false);
    }
    let aliases = fs_aliases(file, true);
    let mut roots = Vec::new();
    for item in &file.items {
        let Item::Fn(function) = item else { continue };
        let mut observed = Vec::new();
        direct_alias_root(
            &function.sig,
            &function.attrs,
            &function.block,
            &aliases,
            &mut observed,
            DirectFsReview::EmptyReadFallback,
        );
        if observed.iter().any(|line| fallback_lines.contains(line)) {
            roots.push(function.block.as_ref());
            if roots.len() > 64 {
                return (Vec::new(), true);
            }
        }
    }
    let mut pairs = Vec::new();
    let incomplete = crate::dataflow::visit_single_use_call_origins(
        file,
        Some(&roots),
        |expr| {
            let Expr::Call(call) = expr else { return None };
            if call.args.len() != 2 || !blocking_fs(call, &aliases) {
                return None;
            }
            let Expr::Path(path) = super::strip_parens(&call.func) else {
                return None;
            };
            if !path
                .path
                .segments
                .last()
                .is_some_and(|segment| segment.ident == "write")
            {
                return None;
            }
            call.args
                .iter()
                .nth(1)
                .map(crate::dataflow::SingleUseOperand::direct)
        },
        |expr| {
            matches!(expr, Expr::MethodCall(call) if defaulted_file_read(call, &aliases)
            && fallback_lines.contains(&call.method.span().start().line))
        },
        &[],
        |sink, origin| {
            let Expr::MethodCall(call) = origin else {
                return;
            };
            pairs.push((call.method.span().start().line, sink.span().start().line));
        },
    );
    pairs.sort_unstable();
    (pairs, incomplete)
}

#[cfg(test)]
mod flow_preview {
    use super::*;
    use std::path::Path;

    fn observe(source: &str) -> (Vec<(usize, usize)>, bool) {
        let file = syn::parse_file(source).expect("parse owner source");
        let lines: Vec<_> = (1..=source.lines().count()).collect();
        defaulted_write_origins(&file, &lines)
    }

    #[test]
    fn shared_flow_replays_build_read_default_at_write_sink() {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let path = "crates/modules/rustok-pages/build.rs";
        let source = std::fs::read_to_string(workspace.join(path)).expect("owner source");
        let (pairs, incomplete) = observe(&source);
        assert_eq!(pairs.len(), 1, "{pairs:?}, incomplete {incomplete}");
        let lines: Vec<_> = source.lines().collect();
        let (origin, sink) = pairs[0];
        assert!(lines[origin - 1].contains("fs::read(&src).unwrap_or_default()"));
        assert!(lines[sink - 1].contains("fs::write(&bootstrap, content)"));
        assert!(!incomplete, "{path}: unexpected incomplete flow");
        let unrelated = format!(
            "fn unrelated() {{ let _ = {}0{}; }}\n{source}",
            "{ ".repeat(50),
            " }".repeat(50),
        );
        assert_eq!(observe(&unrelated), (vec![(origin + 1, sink + 1)], false));
        let corrected = source.replace("fs::read(&src).unwrap_or_default()", "fs::read(&src)?");
        assert!(observe(&corrected).0.is_empty());
        let reused = source.replace(
            "fs::write(&bootstrap, content)?;",
            "audit(&content);\n            fs::write(&bootstrap, content)?;",
        );
        assert!(observe(&reused).0.is_empty());
        let shadowed = source.replace(
            "fs::write(&bootstrap, content)?;",
            "let content = other();\n            fs::write(&bootstrap, content)?;",
        );
        assert!(observe(&shadowed).0.is_empty());
    }
}
