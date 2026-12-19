//! Test-only, owner-selected replay of unchecked Chrono date addition.

use std::ops::Range;

use syn::{Expr, FnArg, Item, Pat, Stmt, Type, UseTree, spanned::Spanned, visit::Visit};

use crate::{dataflow::SourceMap, syntax};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    SuppliedDate,
    ClockWithSuppliedDuration,
}

#[derive(Debug, PartialEq, Eq)]
struct Evidence {
    range: Range<usize>,
    origin: Origin,
}

fn unparen(mut expr: &Expr) -> &Expr {
    while let Expr::Paren(paren) = expr {
        if !paren.attrs.is_empty() {
            break;
        }
        expr = &paren.expr;
    }
    expr
}

fn identifier(expr: &Expr) -> Option<&syn::Ident> {
    match unparen(expr) {
        Expr::Path(expr) if expr.qself.is_none() && expr.attrs.is_empty() => expr.path.get_ident(),
        _ => None,
    }
}

fn scope_attributes(attrs: &[syn::Attribute]) -> bool {
    !syntax::is_test_item(attrs) && !syntax::conditional_attributes(attrs)
}

fn imported(items: &[Item], name: &str) -> bool {
    fn defines(tree: &UseTree, name: &str) -> bool {
        match tree {
            UseTree::Name(item) => item.ident == name,
            UseTree::Rename(item) => item.rename == name,
            UseTree::Group(group) => group.items.iter().any(|item| defines(item, name)),
            UseTree::Path(path) => defines(&path.tree, name),
            UseTree::Glob(_) => true,
        }
    }
    fn direct(tree: &UseTree, name: &str) -> bool {
        match tree {
            UseTree::Name(item) => item.ident == name,
            UseTree::Group(group) => group.items.iter().any(|item| direct(item, name)),
            _ => false,
        }
    }

    let mut source = None;
    for item in items {
        if let Item::Use(item) = item
            && defines(&item.tree, name)
        {
            if source.is_some() {
                return false;
            }
            source = Some(
                scope_attributes(&item.attrs)
                    && matches!(&item.tree, UseTree::Path(path)
                    if path.ident == "chrono" && direct(&path.tree, name)),
            );
        }
        // Do not assign Chrono semantics to a visibly local type or module.
        if matches!(item, Item::Type(item) if item.ident == name)
            || matches!(item, Item::Struct(item) if item.ident == name)
            || matches!(item, Item::Enum(item) if item.ident == name)
            || matches!(item, Item::Mod(item) if item.ident == name || item.ident == "chrono")
            || matches!(item, Item::ExternCrate(item) if item.rename.as_ref().is_some_and(|(_, alias)| alias == "chrono"))
        {
            return false;
        }
    }
    source == Some(true)
}

fn chrono_type(items: &[Item], path: &syn::Path, name: &str) -> bool {
    fn imports_chrono_name(tree: &UseTree) -> bool {
        match tree {
            UseTree::Name(item) => item.ident == "chrono",
            UseTree::Rename(item) => item.rename == "chrono",
            UseTree::Path(item) => imports_chrono_name(&item.tree),
            UseTree::Group(group) => group.items.iter().any(imports_chrono_name),
            UseTree::Glob(_) => true,
        }
    }
    if items.iter().any(|item| {
        matches!(item, Item::Mod(item) if item.ident == "chrono")
            || matches!(item, Item::Use(item) if imports_chrono_name(&item.tree))
            || matches!(item, Item::ExternCrate(item)
                if item.rename.as_ref().is_some_and(|(_, alias)| alias == "chrono"))
    }) {
        return false;
    }

    match path.segments.len() {
        1 => {
            path.leading_colon.is_none() && path.segments[0].ident == name && imported(items, name)
        }
        2 => {
            path.segments[0].ident == "chrono"
                && path.segments[0].arguments.is_none()
                && path.segments[1].ident == name
                && !items
                    .iter()
                    .any(|item| matches!(item, Item::Mod(module) if module.ident == "chrono"))
        }
        _ => false,
    }
}

fn typed(items: &[Item], ty: &Type, name: &str) -> bool {
    let Type::Path(path) = ty else { return false };
    if path.qself.is_some() || !chrono_type(items, &path.path, name) {
        return false;
    }
    let Some(segment) = path.path.segments.last() else {
        return false;
    };
    if name != "DateTime" {
        return segment.arguments.is_none();
    }
    let syn::PathArguments::AngleBracketed(args) = &segment.arguments else {
        return false;
    };
    args.args.len() == 1
        && matches!(args.args.first(), Some(syn::GenericArgument::Type(ty))
            if typed(items, ty, "Utc") || typed(items, ty, "FixedOffset"))
}

fn constructor<'a>(
    items: &[Item],
    expr: &'a Expr,
    owner: &str,
) -> Option<(&'a syn::Ident, &'a syn::ExprCall)> {
    let Expr::Call(call) = unparen(expr) else {
        return None;
    };
    let Expr::Path(fun) = &*call.func else {
        return None;
    };
    if !call.attrs.is_empty() || fun.qself.is_some() || !fun.attrs.is_empty() {
        return None;
    }
    let mut path = fun.path.clone();
    let method = fun.path.segments.last()?;
    if !method.arguments.is_none() {
        return None;
    }
    path.segments.pop()?;
    path.segments.pop_punct();
    if !chrono_type(items, &path, owner) || !path.segments.last()?.arguments.is_none() {
        return None;
    }
    Some((&method.ident, call))
}

fn clock(items: &[Item], expr: &Expr) -> bool {
    let expr = unparen(expr);
    let expr = match expr {
        Expr::MethodCall(call)
            if call.method == "fixed_offset"
                && call.args.is_empty()
                && call.attrs.is_empty()
                && call.turbofish.is_none() =>
        {
            call.receiver.as_ref()
        }
        _ => expr,
    };
    constructor(items, expr, "Utc")
        .is_some_and(|(method, call)| method == "now" && call.args.is_empty())
}

fn constructed_duration(items: &[Item], expr: &Expr) -> bool {
    let Some((method, call)) =
        constructor(items, expr, "Duration").or_else(|| constructor(items, expr, "TimeDelta"))
    else {
        return false;
    };
    if call.args.len() != 1
        || !matches!(
            method.to_string().as_str(),
            "days" | "hours" | "minutes" | "seconds" | "milliseconds"
        )
    {
        return false;
    }
    match call.args.first().map(unparen) {
        Some(Expr::Lit(literal)) => matches!(&literal.lit, syn::Lit::Int(int) if int.base10_parse::<i64>().is_ok_and(|n| n != 0)),
        Some(Expr::Path(path)) if path.qself.is_none() => path.path.segments.last().is_some_and(|segment| {
            // Named constants give review evidence, not a resolved value.
            let name = segment.ident.to_string();
            name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
                && !items.iter().any(|item| matches!(item, Item::Const(item)
                    if item.ident == segment.ident && matches!(&*item.expr, Expr::Lit(lit)
                        if matches!(&lit.lit, syn::Lit::Int(int) if int.base10_parse::<i64>().is_ok_and(|n| n == 0)))))
        }),
        _ => false,
    }
}

// Never mine a closure, branch, nested item or macro for a candidate.
// Lookup only simple immutable bindings in the selected routine.
struct Additions<'a>(Vec<&'a syn::ExprBinary>);

impl<'ast> Visit<'ast> for Additions<'ast> {
    fn visit_expr(&mut self, expr: &'ast Expr) {
        if !scope_attributes(syntax::expression_attributes(expr))
            || matches!(
                expr,
                Expr::Block(_)
                    | Expr::If(_)
                    | Expr::Match(_)
                    | Expr::Loop(_)
                    | Expr::While(_)
                    | Expr::ForLoop(_)
                    | Expr::Closure(_)
                    | Expr::Async(_)
                    | Expr::Const(_)
                    | Expr::TryBlock(_)
                    | Expr::Unsafe(_)
                    | Expr::Macro(_)
            )
        {
            return;
        }
        if let Expr::Binary(binary) = expr
            && matches!(binary.op, syn::BinOp::Add(_))
        {
            self.0.push(binary);
        }
        syn::visit::visit_expr(self, expr);
    }
    fn visit_item(&mut self, _: &'ast Item) {}
}

#[derive(Default)]
struct Prefix<'a> {
    shadows: Vec<&'a syn::Ident>,
    inputs_used: Vec<&'a syn::Ident>,
    local_item: bool,
}

impl<'ast> Visit<'ast> for Prefix<'ast> {
    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        self.shadows.push(&pat.ident);
        syn::visit::visit_pat_ident(self, pat);
    }
    fn visit_expr_path(&mut self, path: &'ast syn::ExprPath) {
        self.inputs_used.extend(path.path.get_ident());
    }
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        // A checked sum does not bound a distinct addition on the same date.
        if call.method == "checked_add_signed" && identifier(&call.receiver).is_some() {
            for arg in &call.args {
                self.visit_expr(arg);
            }
        } else {
            syn::visit::visit_expr_method_call(self, call);
        }
    }
    fn visit_item(&mut self, _: &'ast Item) {
        self.local_item = true;
    }
}

fn observe(
    source: &str,
    implementation: Option<&str>,
    method: &str,
) -> Result<Vec<Evidence>, &'static str> {
    let file = syn::parse_file(source).map_err(|_| "source parse failed")?;
    let map = SourceMap::new(source, &file).ok_or("source map missing")?;
    let mut routines = file.items.iter().flat_map(|item| match item {
        Item::Fn(item) if implementation.is_none() && item.sig.ident == method && scope_attributes(&item.attrs) => {
            vec![(&item.sig, item.block.as_ref())]
        }
        Item::Impl(item) if item.trait_.is_none() && item.generics.params.is_empty()
            && scope_attributes(&item.attrs)
            && matches!(&*item.self_ty, Type::Path(ty)
                if ty.qself.is_none() && implementation.is_some_and(|name| ty.path.is_ident(name))) =>
        {
            item.items.iter().filter_map(|item| match item {
                syn::ImplItem::Fn(item) if item.sig.ident == method && scope_attributes(&item.attrs) =>
                    Some((&item.sig, &item.block)),
                _ => None,
            }).collect()
        }
        _ => Vec::new(),
    });
    let (signature, body) = routines.next().ok_or("owner routine missing")?;
    if routines.next().is_some()
        || !signature.generics.params.is_empty()
        || !scope_attributes(&file.attrs)
    {
        return Err("owner routine ambiguous");
    }
    let args: Vec<_> = signature
        .inputs
        .iter()
        .filter_map(|argument| {
            let FnArg::Typed(argument) = argument else {
                return None;
            };
            let Pat::Ident(pat) = argument.pat.as_ref() else {
                return None;
            };
            (pat.attrs.is_empty()
                && pat.by_ref.is_none()
                && pat.mutability.is_none()
                && pat.subpat.is_none())
            .then_some((&pat.ident, argument.ty.as_ref()))
        })
        .collect();

    // Local type and import items are in scope even before their statement.
    if body.stmts.iter().any(|stmt| matches!(stmt, Stmt::Item(_))) {
        return Ok(Vec::new());
    }
    let mut clocks = Vec::new();
    let mut prefix = Prefix::default();
    let mut evidence = Vec::new();
    for stmt in &body.stmts {
        if prefix.local_item {
            break;
        }
        let mut additions = Additions(Vec::new());
        if scope_attributes(syntax::statement_attributes(stmt)) {
            additions.visit_stmt(stmt);
        }
        for add in additions.0 {
            let Some(date) = identifier(&add.left) else {
                continue;
            };
            let date_input = args
                .iter()
                .any(|(name, ty)| *name == date && typed(&file.items, ty, "DateTime"))
                && !prefix.shadows.contains(&date)
                && !prefix.inputs_used.contains(&date);
            let duration_input = identifier(&add.right).is_some_and(|duration| {
                !prefix.shadows.contains(&duration)
                    && !prefix.inputs_used.contains(&duration)
                    && args.iter().any(|(name, ty)| {
                        *name == duration
                            && (typed(&file.items, ty, "Duration")
                                || typed(&file.items, ty, "TimeDelta"))
                    })
            });
            let origin = if date_input
                && (duration_input || constructed_duration(&file.items, &add.right))
            {
                Some(Origin::SuppliedDate)
            } else if duration_input && clocks.contains(&date) {
                Some(Origin::ClockWithSuppliedDuration)
            } else {
                None
            };
            if let Some(origin) = origin {
                evidence.push(Evidence {
                    range: map.range(add.span()).ok_or("expression range missing")?,
                    origin,
                });
            }
        }
        let prior_shadows = prefix.shadows.len();
        prefix.visit_stmt(stmt);
        clocks.retain(|name| !prefix.shadows[prior_shadows..].contains(name));
        if let Stmt::Local(local) = stmt
            && local.attrs.is_empty()
            && let Pat::Ident(pat) = &local.pat
            && pat.attrs.is_empty()
            && pat.mutability.is_none()
            && pat.by_ref.is_none()
            && pat.subpat.is_none()
            && let Some(init) = &local.init
            && init.diverge.is_none()
            && clock(&file.items, &init.expr)
        {
            clocks.push(&pat.ident);
        }
    }
    Ok(evidence)
}

mod cases;
