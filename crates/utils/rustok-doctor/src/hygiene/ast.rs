use crate::catalog::{Rule, rule::*};

mod rust_patterns;
pub(super) use rust_patterns::predicate_method_name;
#[cfg(test)]
pub(super) use rust_patterns::{
    cached_predecessor_pair, cached_predecessor_return, select_cached_predecessor_effect,
};
#[cfg(test)]
pub(super) use rust_patterns::{is_state_effect_source, validation_success_fallback};
#[cfg(test)]
pub(super) use rust_patterns::{ordered_state_effect_rule, select_ordered_state_effect};
#[cfg(test)]
pub(super) use rust_patterns::{result_spawn, singly_joined_handle};
pub(super) use rust_patterns::{stale_validation_pair, validation_result_replacement};
pub(super) mod artifact_http;
pub(super) mod auth_crypto;
pub(super) mod channel_auth;
pub(super) mod http_body_owner;
pub(super) mod mounted_secret;
pub(super) mod permit_owner;
pub(super) mod rbac_scope;
pub(super) mod secret_debug;
pub(super) mod security_gate;
mod suppressions;
pub(super) mod tenant_cache;
pub(super) mod tenant_transport_guard;
pub(super) mod url_owner;

use std::collections::{BTreeMap, BTreeSet};

use proc_macro2::{Spacing, TokenTree};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{
    Attribute, Block, Expr, ExprCall, ExprMethodCall, FnArg, ImplItem, ItemImpl, LitStr, Macro,
    Member, Meta, Pat, Path, Signature, Stmt, Token,
};

use super::Severity;
pub(super) use crate::syntax::is_test_item;
use rust_patterns::{
    conditional_attributes, conditional_statement, expression_attributes, statement_attributes,
};

pub(super) struct AstFinding {
    pub line: usize,
    pub pattern_id: Rule,
    pub rule_name: &'static str,
    pub severity: Severity,
    pub message: String,
    pub suggested_fix: String,
}

pub(super) fn scan_observed(
    path: &std::path::Path,
    file: &syn::File,
    lines: &[crate::source::SourceLine<'_>],
    test_file: bool,
    scan_production: bool,
    scan_build_io: bool,
    query_rules: bool,
    observe_occurrences: bool,
) -> (
    Vec<AstFinding>,
    Vec<(usize, &'static str, Option<rust_patterns::EvidenceSpans>)>,
) {
    let mut findings = suppressions::scan(file, test_file);
    let mut observations = Vec::new();
    if scan_production {
        let mut visitor = AstVisitor::default();
        visitor.visit_file(file);
        findings.extend(visitor.findings);
        let (patterns, occurrences) = rust_patterns::scan_observed(
            path,
            file,
            lines,
            query_rules,
            observe_occurrences,
            permit_owner::retained_storage_spawn(path, file),
        );
        findings.extend(patterns);
        observations = occurrences;
    } else if scan_build_io {
        let (patterns, occurrences) =
            rust_patterns::scan_build_io(file, lines, observe_occurrences);
        findings.extend(patterns);
        observations = occurrences;
    }
    (findings, observations)
}

#[derive(Default)]
struct AstVisitor {
    findings: Vec<AstFinding>,
}

impl AstVisitor {
    fn add(
        &mut self,
        line: usize,
        pattern_id: Rule,
        rule_name: &'static str,
        severity: Severity,
        message: impl Into<String>,
        suggested_fix: impl Into<String>,
    ) {
        self.findings.push(AstFinding {
            line,
            pattern_id,
            rule_name,
            severity,
            message: message.into(),
            suggested_fix: suggested_fix.into(),
        });
    }

    fn check_ffi_boundary(&mut self, signature: &Signature, block: &Block) {
        if !is_non_unwind_abi(signature) {
            return;
        }

        let mut panic_risk = PanicRiskVisitor::default();
        panic_risk.visit_block(block);
        let Some(operation) = panic_risk.operation else {
            return;
        };

        self.add(
            signature.span().start().line,
            RUST_FFI_UNWIND_BOUNDARY,
            "Panic-Capable Operation at Non-Unwinding FFI Boundary",
            Severity::High,
            format!(
                "Non-unwinding foreign ABI function contains '{operation}'. A Rust panic reaching this boundary aborts rather than propagating to the caller."
            ),
            "Return an explicit status/error across the ABI boundary. Catch Rust panics only when the boundary contract defines a safe recovery policy; do not allow foreign exceptions to enter through a non-unwinding ABI.",
        );
    }

    fn check_unsafe_send_sync(&mut self, item: &ItemImpl) {
        if item.unsafety.is_none() {
            return;
        }

        let Some((trait_path, _)) = item.trait_.as_ref() else {
            return;
        };
        let Some(trait_segment) = trait_path.segments.last() else {
            return;
        };
        let trait_name = trait_segment.ident.to_string();
        if trait_name != "Send" && trait_name != "Sync" {
            return;
        }

        self.add(
            item.span().start().line,
            RUST_UNSAFE_SEND_SYNC_CONTRACT,
            "Manual Unsafe Send/Sync Contract",
            Severity::High,
            format!(
                "Manual 'unsafe impl {trait_name}' overrides compiler-derived thread-safety guarantees. Verify ownership, aliasing, interior mutability, synchronization, and destruction for every reachable value."
            ),
            "Prefer compiler-derived Send/Sync. If a manual implementation is necessary, document the complete safety invariant and add focused compile-time and concurrency/UB regression coverage. A SAFETY comment alone is not proof.",
        );
    }

    fn check_lock_order(&mut self, item: &ItemImpl) {
        // Index the first witness of each directed edge from earlier methods.
        // Do not compare an edge with another edge from the same method.
        let mut prior = BTreeMap::<(String, String), String>::new();
        let mut reported = BTreeSet::new();
        for impl_item in &item.items {
            let ImplItem::Fn(method) = impl_item else {
                continue;
            };
            if is_test_item(&method.attrs)
                || conditional_attributes(&method.attrs)
                || !method
                    .sig
                    .inputs
                    .iter()
                    .any(|argument| matches!(argument, FnArg::Receiver(_)))
            {
                continue;
            }

            let edges = lock_order_edges(&method.block);
            let name = method.sig.ident.to_string();
            for edge in &edges {
                let reverse = (edge.to.clone(), edge.from.clone());
                let Some(earlier) = prior.get(&reverse) else {
                    continue;
                };
                let (first, second) = if edge.from <= edge.to {
                    (edge.from.clone(), edge.to.clone())
                } else {
                    (edge.to.clone(), edge.from.clone())
                };
                if !reported.insert((edge.line, first, second)) {
                    continue;
                }
                self.add(
                    edge.line,
                    RUST_LOCK_ORDER_CYCLE,
                    "Opposite Lock Acquisition Order",
                    Severity::High,
                    format!(
                        "Methods '{earlier}' and '{name}' use lock-like methods on the same self-owned fields in opposite orders: '{}' before '{}' versus '{}' before '{}'. Confirm the receiver types and that the guards overlap on a concurrent execution path.",
                        edge.to, edge.from, edge.from, edge.to
                    ),
                    "Use one canonical order for acquiring these locks. If atomic overlap is unnecessary, release the first guard before acquiring the second.",
                );
            }
            for edge in edges {
                prior
                    .entry((edge.from, edge.to))
                    .or_insert_with(|| name.clone());
            }
        }
    }

    fn check_thiserror_fields(&mut self, fields: &syn::Fields) {
        // Conditional field sets can change which field the derive selects.
        if fields
            .iter()
            .any(|field| conditional_attributes(&field.attrs))
        {
            return;
        }
        let explicit = fields.iter().find(|field| {
            field.attrs.iter().any(|attr| {
                matches!(&attr.meta, Meta::Path(_))
                    && (attr.path().is_ident("source") || attr.path().is_ident("from"))
            })
        });
        let implicit = || {
            fields
                .iter()
                .find(|field| field.ident.as_ref().is_some_and(|ident| ident == "source"))
        };
        let Some(field) = explicit.or_else(implicit) else {
            return;
        };
        if !is_string_error_source(&field.ty) {
            return;
        }
        self.add(
            field.ident.as_ref().map_or_else(|| field.ty.span(), |ident| ident.span()).start().line,
            THISERROR_SOURCE_FIELD_COLLISION,
            "Colliding thiserror Source Field",
            Severity::High,
            "An Error-derived type selects a string-shaped field as its error source. Ordinary String, str and Box<str> payloads are not error causes; confirm the derive and field type.",
            "For a text payload, rename the field to message/details, or use r#source with thiserror 2 when preserving its name and remove any source/from attribute on it. Use a real Error type when retaining a cause. Verify public field and serialization contracts.",
        );
    }

    fn check_split_inherent_impl(&mut self, item: &ItemImpl) {
        if item.trait_.is_some() {
            return;
        }
        let includes: Vec<_> = item
            .items
            .iter()
            .filter_map(|member| {
                let ImplItem::Macro(member) = member else {
                    return None;
                };
                let directive = &member.mac;
                if last_segment(&directive.path).as_deref() != Some("include") {
                    return None;
                }
                let paths = directive
                    .parse_body_with(Punctuated::<LitStr, Token![,]>::parse_terminated)
                    .ok()?;
                (paths.len() == 1 && paths[0].value().ends_with(".rs")).then_some(directive)
            })
            .collect();
        if includes.len() > 1 {
            self.add(
                includes[0].span().start().line,
                SPLIT_INHERENT_IMPL_HACK,
                "Inherent Impl Split Across Includes",
                Severity::High,
                "An inherent impl loads methods or associated items from multiple literal Rust files.",
                "Use ordinary modules for coherent inherent impl blocks or extract helpers with explicit interfaces.",
            );
        }
    }
}

impl<'ast> Visit<'ast> for AstVisitor {
    fn visit_expr(&mut self, expression: &'ast Expr) {
        if !is_test_item(expression_attributes(expression)) {
            visit::visit_expr(self, expression);
        }
    }

    fn visit_stmt(&mut self, statement: &'ast Stmt) {
        if !is_test_item(statement_attributes(statement)) {
            visit::visit_stmt(self, statement);
        }
    }

    fn visit_arm(&mut self, arm: &'ast syn::Arm) {
        if !is_test_item(&arm.attrs) {
            visit::visit_arm(self, arm);
        }
    }

    fn visit_item_struct(&mut self, item: &'ast syn::ItemStruct) {
        if !is_test_item(&item.attrs) {
            if derives_error(&item.attrs) {
                self.check_thiserror_fields(&item.fields);
            }
            visit::visit_item_struct(self, item);
        }
    }

    fn visit_item_enum(&mut self, item: &'ast syn::ItemEnum) {
        if !is_test_item(&item.attrs) {
            if derives_error(&item.attrs) {
                for variant in &item.variants {
                    if !is_test_item(&variant.attrs) {
                        self.check_thiserror_fields(&variant.fields);
                    }
                }
            }
            visit::visit_item_enum(self, item);
        }
    }

    fn visit_item_const(&mut self, item: &'ast syn::ItemConst) {
        if !is_test_item(&item.attrs) {
            visit::visit_item_const(self, item);
        }
    }

    fn visit_item_static(&mut self, item: &'ast syn::ItemStatic) {
        if !is_test_item(&item.attrs) {
            visit::visit_item_static(self, item);
        }
    }

    fn visit_item_trait(&mut self, item: &'ast syn::ItemTrait) {
        if !is_test_item(&item.attrs) {
            visit::visit_item_trait(self, item);
        }
    }

    fn visit_trait_item_fn(&mut self, item: &'ast syn::TraitItemFn) {
        if !is_test_item(&item.attrs) {
            if let Some(block) = &item.default {
                self.check_ffi_boundary(&item.sig, block);
            }
            visit::visit_trait_item_fn(self, item);
        }
    }

    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        let name = item.ident.to_string();
        if is_test_item(&item.attrs) || name == "test" || name == "tests" {
            return;
        }
        visit::visit_item_mod(self, item);
    }

    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        if is_test_item(&item.attrs) {
            return;
        }
        self.check_ffi_boundary(&item.sig, &item.block);
        visit::visit_item_fn(self, item);
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        if is_test_item(&item.attrs) {
            return;
        }
        self.check_ffi_boundary(&item.sig, &item.block);
        visit::visit_impl_item_fn(self, item);
    }

    fn visit_item_impl(&mut self, item: &'ast ItemImpl) {
        if is_test_item(&item.attrs) {
            return;
        }
        self.check_unsafe_send_sync(item);
        self.check_lock_order(item);
        self.check_split_inherent_impl(item);
        visit::visit_item_impl(self, item);
    }

    fn visit_macro(&mut self, item: &'ast Macro) {
        if rust_patterns::path_matches(&item.path, &["select", "tokio::select"])
            && let Some(method) = select_cancel_unsafe_method(&item.tokens)
        {
            self.add(
                item.span().start().line,
                RUST_SELECT_CANCEL_UNSAFE,
                "Cancellation-Unsafe Future in select! Branch",
                Severity::High,
                format!(
                    "A select! branch future calls '{method}', matching a Tokio API documented as cancellation-unsafe. Receiver types are not resolved, so verify this candidate. A losing branch is dropped when another branch completes."
                ),
                "Use a cancellation-safe primitive, preserve partial progress explicitly, or move the operation into a task whose owner controls completion and cancellation.",
            );
        }
        visit::visit_macro(self, item);
    }
}

#[derive(Default)]
struct PanicRiskVisitor {
    operation: Option<&'static str>,
}

impl<'ast> Visit<'ast> for PanicRiskVisitor {
    fn visit_expr(&mut self, expression: &'ast Expr) {
        if self.operation.is_none() && !is_test_item(expression_attributes(expression)) {
            visit::visit_expr(self, expression);
        }
    }

    fn visit_stmt(&mut self, statement: &'ast Stmt) {
        if self.operation.is_none() && !is_test_item(statement_attributes(statement)) {
            visit::visit_stmt(self, statement);
        }
    }

    fn visit_arm(&mut self, arm: &'ast syn::Arm) {
        if self.operation.is_none() && !is_test_item(&arm.attrs) {
            visit::visit_arm(self, arm);
        }
    }

    fn visit_item(&mut self, _item: &'ast syn::Item) {}

    fn visit_item_fn(&mut self, _item: &'ast syn::ItemFn) {}

    fn visit_impl_item_fn(&mut self, _item: &'ast syn::ImplItemFn) {}

    fn visit_item_impl(&mut self, _item: &'ast ItemImpl) {}

    fn visit_expr_closure(&mut self, _item: &'ast syn::ExprClosure) {}

    fn visit_expr_async(&mut self, _item: &'ast syn::ExprAsync) {}

    fn visit_macro(&mut self, item: &'ast Macro) {
        if self.operation.is_none()
            && let Some(name) = last_segment(&item.path)
        {
            self.operation = panic_macro(&name);
        }
        visit::visit_macro(self, item);
    }

    fn visit_expr_method_call(&mut self, item: &'ast ExprMethodCall) {
        if self.operation.is_none() {
            self.operation = match item.method.to_string().as_str() {
                "unwrap" => Some(".unwrap()"),
                "expect" => Some(".expect()"),
                _ => None,
            };
        }
        visit::visit_expr_method_call(self, item);
    }

    fn visit_expr_call(&mut self, item: &'ast ExprCall) {
        if self.operation.is_none()
            && let Expr::Path(function) = item.func.as_ref()
            && last_segment(&function.path).as_deref() == Some("panic_any")
        {
            self.operation = Some("panic_any()");
        }
        visit::visit_expr_call(self, item);
    }
}

fn panic_macro(name: &str) -> Option<&'static str> {
    match name {
        "panic" => Some("panic!"),
        "assert" => Some("assert!"),
        "assert_eq" => Some("assert_eq!"),
        "assert_ne" => Some("assert_ne!"),
        "debug_assert" => Some("debug_assert!"),
        "debug_assert_eq" => Some("debug_assert_eq!"),
        "debug_assert_ne" => Some("debug_assert_ne!"),
        "todo" => Some("todo!"),
        "unimplemented" => Some("unimplemented!"),
        "unreachable" => Some("unreachable!"),
        _ => None,
    }
}

fn is_non_unwind_abi(signature: &Signature) -> bool {
    let Some(abi) = signature.abi.as_ref() else {
        return false;
    };

    match abi.name.as_ref().map(|name| name.value()) {
        Some(name) => name != "Rust" && !name.ends_with("-unwind"),
        None => true,
    }
}

#[derive(Default)]
pub(super) struct DevImports<'source> {
    items: BTreeMap<usize, usize>,
    pub roots: BTreeMap<usize, &'source str>,
}

impl<'source> DevImports<'source> {
    pub fn from_file(source: &'source str, file: &syn::File, dev_only: &BTreeSet<String>) -> Self {
        use crate::dataflow::SourceMap;
        struct Imports<'source, 'names> {
            source: &'source str,
            spans: SourceMap<'source>,
            dev_only: &'names BTreeSet<String>,
            result: DevImports<'source>,
        }

        impl<'ast> Visit<'ast> for Imports<'_, '_> {
            fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
                let (Some(first), Some(last)) = (
                    self.spans.range(item.use_token.span()),
                    self.spans.range(item.semi_token.span()),
                ) else {
                    return;
                };
                self.result.items.insert(first.start, last.end);
                if is_test_item(&item.attrs) {
                    return;
                }

                // Only a group at the beginning of a branch starts multiple
                // roots. Once a path segment names the root, its whole
                // subtree is relative to that segment.
                let mut pending = vec![&item.tree];
                while let Some(tree) = pending.pop() {
                    let ident = match tree {
                        syn::UseTree::Path(path) => &path.ident,
                        syn::UseTree::Name(name) => &name.ident,
                        syn::UseTree::Rename(rename) => &rename.ident,
                        syn::UseTree::Group(group) => {
                            pending.extend(&group.items);
                            continue;
                        }
                        syn::UseTree::Glob(_) => continue,
                    };
                    if let Some(range) = self.spans.range(ident.span())
                        && let Some(raw) = self.source.get(range.clone())
                    {
                        let name = raw.strip_prefix("r#").unwrap_or(raw);
                        if self.dev_only.contains(name) {
                            self.result.roots.insert(range.start, name);
                        }
                    }
                }
            }
        }

        let Some(spans) = SourceMap::new(source, file) else {
            return Self::default();
        };
        let mut visitor = Imports {
            source,
            spans,
            dev_only,
            result: Self::default(),
        };
        visitor.visit_file(file);
        visitor.result
    }

    pub fn covers(&self, offset: usize) -> bool {
        self.items
            .range(..=offset)
            .next_back()
            .is_some_and(|(_, end)| offset < *end)
    }
}

/// Syntax-backed scope and statement facts for the line-oriented pass.
pub(super) struct LexicalContext<'source> {
    spans: Option<crate::dataflow::SourceMap<'source>>,
    propagating_wildcards: BTreeSet<usize>,
    attribute_ends: BTreeSet<usize>,
    items: Vec<(usize, usize)>,
}

impl<'source> LexicalContext<'source> {
    pub fn from_file(source: &'source str, file: &syn::File) -> Self {
        let mut context = Self {
            spans: crate::dataflow::SourceMap::new(source, file),
            propagating_wildcards: BTreeSet::new(),
            attribute_ends: BTreeSet::new(),
            items: Vec::new(),
        };
        context.visit_file(file);
        context
    }

    pub fn finishes_test_attribute(&self, line: usize) -> bool {
        self.attribute_ends.contains(&line)
    }

    pub fn in_test_item(&self, line: usize) -> bool {
        let index = self.items.partition_point(|&(start, _)| start <= line);
        index > 0 && line <= self.items[index - 1].1
    }

    pub fn wildcard_propagates(&self, offset: usize) -> bool {
        self.propagating_wildcards.contains(&offset)
    }

    fn record_item(&mut self, span: proc_macro2::Span) {
        // Skip children after recording a complete item. This keeps intervals
        // ordered and prevents nested test attributes from changing outer state.
        self.items.push((span.start().line, span.end().line));
    }
}

impl<'ast> Visit<'ast> for LexicalContext<'_> {
    fn visit_local(&mut self, local: &'ast syn::Local) {
        if matches!(local.pat, Pat::Wild(_))
            && let Some(init) = &local.init
            && init.diverge.is_none()
            && propagates_at_tail(&init.expr)
            && let Some(range) = self
                .spans
                .as_ref()
                .and_then(|map| map.range(local.let_token.span))
        {
            self.propagating_wildcards.insert(range.start);
        }
        visit::visit_local(self, local);
    }

    fn visit_attribute(&mut self, attribute: &'ast Attribute) {
        if matches!(attribute.style, syn::AttrStyle::Outer)
            && is_test_item(std::slice::from_ref(attribute))
        {
            self.attribute_ends.insert(attribute.span().end().line);
        }
    }

    fn visit_item_mod(&mut self, module: &'ast syn::ItemMod) {
        let named_test_module = (module.ident == "test" || module.ident == "tests")
            && !crate::syntax::conditional_attributes(&module.attrs);
        if is_test_item(&module.attrs) || named_test_module {
            self.record_item(module.span());
        } else {
            visit::visit_item_mod(self, module);
        }
    }

    fn visit_item_fn(&mut self, function: &'ast syn::ItemFn) {
        if is_test_item(&function.attrs) {
            self.record_item(function.span());
        } else {
            visit::visit_item_fn(self, function);
        }
    }

    fn visit_impl_item_fn(&mut self, function: &'ast syn::ImplItemFn) {
        if is_test_item(&function.attrs) {
            self.record_item(function.span());
        } else {
            visit::visit_impl_item_fn(self, function);
        }
    }

    fn visit_trait_item_fn(&mut self, function: &'ast syn::TraitItemFn) {
        if is_test_item(&function.attrs) {
            self.record_item(function.span());
        } else {
            visit::visit_trait_item_fn(self, function);
        }
    }
}

// Follow only tails that preserve the enclosing error context, and
// require every possible value branch to have a propagating tail.
fn propagates_at_tail(expr: &Expr) -> bool {
    fn block_tail(block: &Block) -> Option<&Expr> {
        match block.stmts.last()? {
            Stmt::Expr(tail, None) => Some(tail),
            _ => None,
        }
    }

    fn check(expr: &Expr, remaining: &mut usize) -> bool {
        let Some(next) = remaining.checked_sub(1) else {
            return false;
        };
        *remaining = next;
        match expr {
            Expr::Try(try_expr) => try_expr.attrs.is_empty(),
            Expr::Paren(paren) if paren.attrs.is_empty() => check(&paren.expr, remaining),
            Expr::Group(group) if group.attrs.is_empty() => check(&group.expr, remaining),
            // A labeled block can yield a different value via break.
            Expr::Block(block) if block.label.is_none() && block.attrs.is_empty() => {
                block_tail(&block.block).is_some_and(|tail| check(tail, remaining))
            }
            Expr::If(branch) if branch.attrs.is_empty() => {
                branch.else_branch.as_ref().is_some_and(|(_, otherwise)| {
                    block_tail(&branch.then_branch).is_some_and(|tail| check(tail, remaining))
                        && check(otherwise, remaining)
                })
            }
            Expr::Match(branch) if branch.attrs.is_empty() && !branch.arms.is_empty() => branch
                .arms
                .iter()
                .all(|arm| arm.attrs.is_empty() && check(&arm.body, remaining)),
            _ => false,
        }
    }

    // One bound for the whole expression, not a fresh budget per arm.
    check(expr, &mut 64)
}

fn derives_error(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path().is_ident("derive")
            && attr
                .parse_args_with(Punctuated::<Path, Token![,]>::parse_terminated)
                .is_ok_and(|paths| {
                    paths.iter().any(|path| {
                        path.is_ident("Error")
                            || (path.segments.len() == 2
                                && path.segments[0].ident == "thiserror"
                                && path.segments[1].ident == "Error")
                    })
                })
    })
}

fn is_string_error_source(ty: &syn::Type) -> bool {
    match ty {
        syn::Type::Reference(reference) => is_string_error_source(&reference.elem),
        syn::Type::Path(ty) if ty.qself.is_none() => {
            let segments: Vec<_> = ty
                .path
                .segments
                .iter()
                .map(|segment| segment.ident.to_string())
                .collect();
            let names: Vec<_> = segments.iter().map(String::as_str).collect();
            match names.as_slice() {
                ["String"] | ["std" | "alloc", "string", "String"]
                | ["str"] | ["std" | "core", "primitive", "str"] => true,
                ["Box"] | ["std" | "alloc", "boxed", "Box"] => {
                    ty.path.segments.last().is_some_and(|segment| {
                        matches!(&segment.arguments, syn::PathArguments::AngleBracketed(args)
                            if matches!(args.args.first(), Some(syn::GenericArgument::Type(syn::Type::Path(inner)))
                                if inner.qself.is_none() && inner.path.is_ident("str")))
                    })
                }
                _ => false,
            }
        }
        _ => false,
    }
}

fn last_segment(path: &Path) -> Option<String> {
    path.segments
        .last()
        .map(|segment| segment.ident.to_string())
}

fn select_cancel_unsafe_method(tokens: &proc_macro2::TokenStream) -> Option<&'static str> {
    let tokens: Vec<TokenTree> = tokens.clone().into_iter().collect();
    let mut branch_start = 0;
    let mut cursor = 0;

    while cursor + 1 < tokens.len() {
        let Some(arrow) = (cursor..tokens.len() - 1).find(|index| is_fat_arrow(&tokens, *index))
        else {
            break;
        };

        if let Some(method) = unsafe_method_in_branch(&tokens[branch_start..arrow]) {
            return Some(method);
        }

        cursor = arrow + 2;
        let Some(separator) = (cursor..tokens.len()).find(|index| is_punct(&tokens[*index], ','))
        else {
            break;
        };
        branch_start = separator + 1;
        cursor = branch_start;
    }

    None
}

fn unsafe_method_in_branch(branch: &[TokenTree]) -> Option<&'static str> {
    let assignment = branch.iter().position(|token| is_punct(token, '='))?;
    let mut expression_end = branch.len();

    for index in assignment + 1..branch.len() {
        if is_punct(&branch[index], ',')
            && matches!(branch.get(index + 1), Some(TokenTree::Ident(ident)) if ident == "if")
        {
            expression_end = index;
            break;
        }
    }

    method_call_in_tokens(&branch[assignment + 1..expression_end])
}

fn method_call_in_tokens(tokens: &[TokenTree]) -> Option<&'static str> {
    for (index, token) in tokens.iter().enumerate() {
        if is_punct(token, '.')
            && let Some(TokenTree::Ident(method)) = tokens.get(index + 1)
            && matches!(tokens.get(index + 2), Some(TokenTree::Group(group))
                if group.delimiter() == proc_macro2::Delimiter::Parenthesis)
            && let Some(unsafe_method) = cancel_unsafe_method(&method.to_string())
        {
            return Some(unsafe_method);
        }

        if let TokenTree::Group(group) = token {
            let nested: Vec<TokenTree> = group.stream().into_iter().collect();
            if let Some(method) = method_call_in_tokens(&nested) {
                return Some(method);
            }
        }
    }
    None
}

fn cancel_unsafe_method(method: &str) -> Option<&'static str> {
    match method {
        "read_exact" => Some("read_exact"),
        "read_to_end" => Some("read_to_end"),
        "read_to_string" => Some("read_to_string"),
        "write_all" => Some("write_all"),
        "lock" => Some("lock"),
        "acquire" => Some("acquire"),
        "notified" => Some("notified"),
        _ => None,
    }
}

fn is_fat_arrow(tokens: &[TokenTree], index: usize) -> bool {
    matches!(
        (tokens.get(index), tokens.get(index + 1)),
        (
            Some(TokenTree::Punct(equals)),
            Some(TokenTree::Punct(greater))
        ) if equals.as_char() == '='
            && equals.spacing() == Spacing::Joint
            && greater.as_char() == '>'
    )
}

fn is_punct(token: &TokenTree, character: char) -> bool {
    matches!(token, TokenTree::Punct(punct) if punct.as_char() == character)
}

#[derive(Clone, Debug)]
struct LockEdge {
    from: String,
    to: String,
    line: usize,
}

fn lock_order_edges(block: &Block) -> Vec<LockEdge> {
    let mut held = Vec::<(String, String)>::new();
    let mut edges = Vec::new();

    for statement in &block.stmts {
        if conditional_statement(statement) {
            // Without an active cfg, a guard may or may not have been acquired or dropped.
            held.clear();
            continue;
        }
        match statement {
            Stmt::Local(local) => {
                let Some(guard) = binding_name(&local.pat) else {
                    // A destructuring binding can hide a previously tracked name.
                    held.clear();
                    continue;
                };
                if held.iter().any(|(name, _)| name == &guard) {
                    // Shadowing is not a drop; the old guard's lifetime is now ambiguous.
                    held.clear();
                }
                let Some(initializer) = local.init.as_ref() else {
                    continue;
                };
                let Some(target) = lock_target(&initializer.expr) else {
                    continue;
                };
                for (_, held_target) in &held {
                    if held_target != &target {
                        edges.push(LockEdge {
                            from: held_target.clone(),
                            to: target.clone(),
                            line: initializer.expr.span().start().line,
                        });
                    }
                }
                held.push((guard, target));
            }
            Stmt::Expr(expression, _) => {
                if let Some(guard) = dropped_guard(expression) {
                    held.retain(|(name, _)| name != &guard);
                }
            }
            _ => {}
        }
    }

    edges
}

fn binding_name(pattern: &Pat) -> Option<String> {
    match pattern {
        Pat::Ident(binding)
            if binding.attrs.is_empty() && binding.by_ref.is_none() && binding.subpat.is_none() =>
        {
            Some(binding.ident.to_string())
        }
        Pat::Type(typed) => binding_name(&typed.pat),
        Pat::Paren(paren) => binding_name(&paren.pat),
        _ => None,
    }
}

fn lock_target(expression: &Expr) -> Option<String> {
    if rust_patterns::conditional_expression(expression) {
        return None;
    }
    match expression {
        Expr::Await(awaited) => lock_target(&awaited.base),
        Expr::Try(tried) => lock_target(&tried.expr),
        Expr::Paren(paren) => lock_target(&paren.expr),
        Expr::Group(group) => lock_target(&group.expr),
        Expr::Block(block) if block.attrs.is_empty() && block.label.is_none() => {
            let [statement @ Stmt::Expr(expression, None)] = block.block.stmts.as_slice() else {
                return None;
            };
            if conditional_statement(statement) {
                return None;
            }
            lock_target(expression)
        }
        Expr::MethodCall(call) if call.attrs.is_empty() && call.turbofish.is_none() => {
            let method = call.method.to_string();
            if is_lock_method(&method) && call.args.is_empty() {
                self_field_path(&call.receiver)
            } else if (method == "unwrap" && call.args.is_empty())
                || (method == "expect"
                    && call.args.len() == 1
                    && matches!(call.args.first(), Some(Expr::Lit(lit)) if matches!(&lit.lit, syn::Lit::Str(_))))
            {
                lock_target(&call.receiver)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn is_lock_method(method: &str) -> bool {
    matches!(
        method,
        "lock"
            | "try_lock"
            | "lock_shared"
            | "lock_exclusive"
            | "try_lock_shared"
            | "try_lock_exclusive"
            | "read"
            | "try_read"
            | "write"
            | "try_write"
    )
}

fn self_field_path(expression: &Expr) -> Option<String> {
    match expression {
        Expr::Path(path) if path.path.is_ident("self") => Some("self".to_owned()),
        Expr::Field(field) => {
            let base = self_field_path(&field.base)?;
            let member = match &field.member {
                Member::Named(ident) => ident.to_string(),
                Member::Unnamed(index) => index.index.to_string(),
            };
            Some(format!("{base}.{member}"))
        }
        Expr::Paren(paren) => self_field_path(&paren.expr),
        Expr::Group(group) => self_field_path(&group.expr),
        Expr::Reference(reference) => self_field_path(&reference.expr),
        Expr::MethodCall(call)
            if call.attrs.is_empty()
                && call.args.is_empty()
                && call.turbofish.is_none()
                && matches!(
                    call.method.to_string().as_str(),
                    "clone" | "as_ref" | "as_mut" | "borrow" | "deref"
                ) =>
        {
            self_field_path(&call.receiver)
        }
        _ => None,
    }
}

fn dropped_guard(expression: &Expr) -> Option<String> {
    let Expr::Call(call) = expression else {
        return None;
    };
    let Expr::Path(function) = call.func.as_ref() else {
        return None;
    };
    if function.qself.is_some() || call.args.len() != 1 {
        return None;
    }
    let mut segments = function.path.segments.iter();
    let first = segments.next()?;
    let recognized = if first.ident == "drop" {
        segments.next().is_none()
    } else {
        (first.ident == "std" || first.ident == "core")
            && segments
                .next()
                .is_some_and(|segment| segment.ident == "mem")
            && segments
                .next()
                .is_some_and(|segment| segment.ident == "drop")
            && segments.next().is_none()
    };
    if !recognized {
        return None;
    }

    let argument = call.args.first()?;
    let Expr::Path(path) = argument else {
        return None;
    };
    if path.path.segments.len() != 1 {
        return None;
    }
    path.path
        .segments
        .first()
        .map(|segment| segment.ident.to_string())
}
