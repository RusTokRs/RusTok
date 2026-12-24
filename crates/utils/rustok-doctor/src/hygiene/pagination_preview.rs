//! Opt-in review of owner-selected page-offset calculations.
//! The caller supplies the exact owner declaration, not just a type name.

use std::ops::Range;

use syn::{Expr, FnArg, ImplItem, Item, Pat, Stmt, Type, spanned::Spanned, visit::Visit};

use crate::dataflow::SourceMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Bounds(u64, u64);

impl Bounds {
    const U64: Self = Self(u64::MIN, u64::MAX);

    fn apply(self, expr: &syn::ExprMethodCall) -> Option<Self> {
        let mut args = expr.args.iter().map(number);
        let first = args.next()??;
        match (expr.method.to_string().as_str(), args.next(), args.next()) {
            ("min", None, None) => Some(Self(self.0.min(first), self.1.min(first))),
            ("max", None, None) => Some(Self(self.0.max(first), self.1.max(first))),
            ("clamp", Some(Some(upper)), None) if first <= upper => {
                Some(Self(self.0.clamp(first, upper), self.1.clamp(first, upper)))
            }
            ("saturating_sub", None, None) => Some(Self(
                self.0.saturating_sub(first),
                self.1.saturating_sub(first),
            )),
            _ => None,
        }
    }
}

fn number(expr: &Expr) -> Option<u64> {
    let Expr::Lit(literal) = expr else {
        return None;
    };
    let syn::Lit::Int(number) = &literal.lit else {
        return None;
    };
    (literal.attrs.is_empty() && matches!(number.suffix(), "" | "u64"))
        .then(|| number.base10_parse().ok())
        .flatten()
}

fn typed_as(ty: &Type, name: &str) -> bool {
    matches!(ty, Type::Path(path) if path.qself.is_none() && path.path.is_ident(name))
}

fn conditional(attrs: &[syn::Attribute]) -> bool {
    crate::syntax::is_test_item(attrs)
        || attrs
            .iter()
            .any(|a| a.path().is_ident("cfg") || a.path().is_ident("cfg_attr"))
}

fn primitive_pagination_fields(owner: &syn::File, shape: &str) -> bool {
    let mut structs = owner.items.iter().filter_map(|item| match item {
        Item::Struct(item) if item.ident == shape => Some(item),
        _ => None,
    });
    let Some(item) = structs.next() else {
        return false;
    };
    if structs.next().is_some() || conditional(&item.attrs) || !item.generics.params.is_empty() {
        return false;
    }
    ["page", "per_page"].into_iter().all(|name| {
        item.fields.iter().any(|field| {
            field.ident.as_ref().is_some_and(|id| id == name)
                && !conditional(&field.attrs)
                && typed_as(&field.ty, "u64")
        })
    })
}

fn unparen(mut expr: &Expr) -> &Expr {
    while let Expr::Paren(inner) = expr {
        if !inner.attrs.is_empty() {
            break;
        }
        expr = &inner.expr;
    }
    expr
}

fn named(expr: &Expr, name: &str) -> bool {
    matches!(unparen(expr), Expr::Path(p) if p.attrs.is_empty() && p.qself.is_none() && p.path.is_ident(name))
}

fn field_bounds(expr: &Expr, owner: &str, member: &str) -> Option<Bounds> {
    let mut chain = Vec::new();
    let mut expr = unparen(expr);
    while let Expr::MethodCall(call) = expr {
        if !call.attrs.is_empty() || call.turbofish.is_some() || chain.len() == 8 {
            return None;
        }
        chain.push(call);
        expr = unparen(&call.receiver);
    }
    let Expr::Field(field) = expr else {
        return None;
    };
    if !field.attrs.is_empty()
        || !named(&field.base, owner)
        || !matches!(&field.member, syn::Member::Named(id) if id == member)
    {
        return None;
    }
    chain.into_iter().rev().try_fold(Bounds::U64, Bounds::apply)
}

fn initialized<'a>(stmt: &'a Stmt, name: &str) -> Option<&'a Expr> {
    let Stmt::Local(local) = stmt else {
        return None;
    };
    let Pat::Ident(pat) = &local.pat else {
        return None;
    };
    let init = local.init.as_ref()?;
    (pat.ident == name
        && pat.attrs.is_empty()
        && pat.by_ref.is_none()
        && pat.mutability.is_none()
        && pat.subpat.is_none()
        && local.attrs.is_empty()
        && init.diverge.is_none())
    .then_some(init.expr.as_ref())
}

// Earlier whole-owner access, pagination-field access, shadowing or opaque
// syntax defeats this tiny proof. A prior check of a distinct DTO field does not.
struct Prefix<'a> {
    owner: &'a str,
    uncertain: bool,
}

impl<'ast> Visit<'ast> for Prefix<'_> {
    fn visit_expr_field(&mut self, field: &'ast syn::ExprField) {
        if named(&field.base, self.owner) {
            self.uncertain |=
                matches!(&field.member, syn::Member::Named(id) if id == "page" || id == "per_page");
        } else {
            syn::visit::visit_expr_field(self, field);
        }
    }

    fn visit_expr_path(&mut self, expr: &'ast syn::ExprPath) {
        self.uncertain |= expr.path.is_ident(self.owner);
    }

    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        self.uncertain |= pat.ident == self.owner;
        syn::visit::visit_pat_ident(self, pat);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        use syn::parse::Parser;
        let args = (|input: syn::parse::ParseStream<'_>| {
            let scrutinee: Expr = input.parse()?;
            input.parse::<syn::Token![,]>()?;
            let pat = Pat::parse_multi_with_leading_vert(input)?;
            let guard = if input.peek(syn::Token![if]) {
                input.parse::<syn::Token![if]>()?;
                Some(input.parse::<Expr>()?)
            } else {
                None
            };
            Ok((scrutinee, pat, guard))
        })
        .parse2(mac.tokens.clone());
        // Reviewed owners use the conventional matches! predicate for
        // unrelated field checks. Do not look through any other macro.
        if mac.path.is_ident("matches")
            && let Ok((scrutinee, pat, guard)) = args
        {
            self.visit_expr(&scrutinee);
            self.visit_pat(&pat);
            if let Some(guard) = &guard {
                self.visit_expr(guard);
            }
        } else {
            self.uncertain = true;
        }
    }
}

#[derive(Clone, Copy)]
struct Owner<'a> {
    implementation: &'a str,
    method: &'a str,
    input_type: &'a str,
    input_name: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
struct Evidence {
    expression: Range<usize>,
    page_factor: Bounds,
    size_factor: Bounds,
}

fn factor_product<'a>(
    owner: Owner<'_>,
    method: &'a syn::ImplItemFn,
) -> Option<(&'a Expr, Bounds, Bounds)> {
    if conditional(&method.attrs) {
        return None;
    }
    let body = &method.block.stmts;
    if owner.input_name == "self" {
        if !matches!(method.sig.inputs.first(), Some(FnArg::Receiver(_))) {
            return None;
        }
        let [Stmt::Expr(expr, None)] = body.as_slice() else {
            return None;
        };
        let Expr::Binary(product) = unparen(expr) else {
            return None;
        };
        return (product.attrs.is_empty() && matches!(product.op, syn::BinOp::Mul(_))).then_some((
            expr,
            field_bounds(&product.left, "self", "page")?,
            field_bounds(&product.right, "self", "per_page")?,
        ));
    }
    if !method.sig.inputs.iter().any(|argument| {
        matches!(argument, FnArg::Typed(argument)
            if matches!(argument.pat.as_ref(), Pat::Ident(pat)
                if pat.ident == owner.input_name && pat.by_ref.is_none()
                    && pat.mutability.is_none() && pat.subpat.is_none())
                && typed_as(&argument.ty, owner.input_type))
    }) {
        return None;
    }
    let mut prefix = Prefix {
        owner: owner.input_name,
        uncertain: false,
    };
    for (index, window) in body.windows(3).enumerate() {
        if prefix.uncertain {
            return None;
        }
        if let [page, size, offset] = window
            && let (Some(page), Some(size), Some(offset)) = (
                initialized(page, "page"),
                initialized(size, "per_page"),
                initialized(offset, "offset"),
            )
            && let Expr::Binary(product) = unparen(offset)
            && product.attrs.is_empty()
            && matches!(product.op, syn::BinOp::Mul(_))
            && let Expr::MethodCall(base) = unparen(&product.left)
            && base.method == "saturating_sub"
            && base.attrs.is_empty()
            && base.turbofish.is_none()
            && named(&base.receiver, "page")
            && named(&product.right, "per_page")
        {
            return Some((
                offset,
                field_bounds(page, owner.input_name, "page").and_then(|b| b.apply(base))?,
                field_bounds(size, owner.input_name, "per_page")?,
            ));
        }
        prefix.visit_stmt(&body[index]);
    }
    None
}

// Scope is an explicit, reviewed inherent method, with exact DTO fields from
// the supplied owner file. This is not a general range or Rust type resolver.
fn observe(
    source: &str,
    declaration: &str,
    owner: Owner<'_>,
) -> Result<Option<Evidence>, &'static str> {
    use crate::source::{RustParseError, lex};

    let syntax = lex(source).parse_rust().map_err(|error| match error {
        RustParseError::DelimiterDepth { .. } => {
            "source AST delimiter nesting exceeds safety limit"
        }
        RustParseError::RecursivePunctuation { .. } => {
            "source AST recursive punctuation exceeds safety limit"
        }
        RustParseError::RecursiveTokens { .. } => {
            "source AST recursive expression tokens exceed safety limit"
        }
        RustParseError::Syntax(_) => "source parse failed",
    })?;
    let dto = lex(declaration).parse_rust().map_err(|error| match error {
        RustParseError::DelimiterDepth { .. } => "DTO AST delimiter nesting exceeds safety limit",
        RustParseError::RecursivePunctuation { .. } => {
            "DTO AST recursive punctuation exceeds safety limit"
        }
        RustParseError::RecursiveTokens { .. } => {
            "DTO AST recursive expression tokens exceed safety limit"
        }
        RustParseError::Syntax(_) => "DTO parse failed",
    })?;
    if !primitive_pagination_fields(&dto, owner.input_type) {
        return Err("unavailable primitive DTO fields");
    }
    let mut methods = syntax
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Impl(item)
                if item.trait_.is_none()
                    && !conditional(&item.attrs)
                    && typed_as(&item.self_ty, owner.implementation) =>
            {
                Some(&item.items)
            }
            _ => None,
        })
        .flatten()
        .filter_map(|item| match item {
            ImplItem::Fn(method) if method.sig.ident == owner.method => Some(method),
            _ => None,
        });
    let method = methods.next().ok_or("owner method missing")?;
    if methods.next().is_some() {
        return Err("owner method ambiguous");
    }
    let Some((expr, page, size)) = factor_product(owner, method) else {
        return Ok(None);
    };
    if page.1.checked_mul(size.1).is_some() {
        return Ok(None);
    }
    let map = SourceMap::new(source, &syntax).ok_or("source map missing")?;
    let expression = map.range(expr.span()).ok_or("expression range missing")?;
    Ok(Some(Evidence {
        expression,
        page_factor: page,
        size_factor: size,
    }))
}

mod command;
pub(crate) use command::{run, usage};

#[cfg(test)]
mod cases;
