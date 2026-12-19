//! Shared syntactic conditional-compilation policy for Doctor.

use syn::{Attribute, Expr, Meta, Token, parse::Parser, punctuated::Punctuated};

// A deep or unsupported predicate cannot establish test-only coverage.
const MAX_CFG_DEPTH: usize = 64;

pub(crate) fn is_test_item(attributes: &[Attribute]) -> bool {
    attributes.iter().any(|attribute| {
        if attribute
            .path()
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "test")
        {
            return true;
        }

        if !attribute.path().is_ident("cfg") {
            return false;
        }

        let Meta::List(list) = &attribute.meta else {
            return false;
        };
        let parser = Punctuated::<Meta, Token![,]>::parse_terminated;
        parser
            .parse2(list.tokens.clone())
            .map(|nested| {
                nested.len() == 1
                    && nested
                        .iter()
                        .any(|meta| meta_contains_test(meta, MAX_CFG_DEPTH))
            })
            .unwrap_or(false)
    })
}

fn meta_contains_test(meta: &Meta, depth: usize) -> bool {
    if depth == 0 {
        return false;
    }
    match meta {
        Meta::Path(path) => path.is_ident("test"),
        Meta::List(list) => {
            let parser = Punctuated::<Meta, Token![,]>::parse_terminated;
            parser.parse2(list.tokens.clone()).is_ok_and(|nested| {
                if list.path.is_ident("all") {
                    nested
                        .iter()
                        .any(|meta| meta_contains_test(meta, depth - 1))
                } else if list.path.is_ident("any") {
                    !nested.is_empty()
                        && nested
                            .iter()
                            .all(|meta| meta_contains_test(meta, depth - 1))
                } else {
                    false
                }
            })
        }
        _ => false,
    }
}

// Inspect outer attributes on the expression shapes used by the local
// sequence rules. Do not walk a subtree here: nested cfg inside a closure or
// block is not a cfg on the enclosing statement.
pub(crate) fn expression_attributes(expr: &Expr) -> &[syn::Attribute] {
    match expr {
        Expr::Array(expr) => &expr.attrs,
        Expr::Assign(expr) => &expr.attrs,
        Expr::Async(expr) => &expr.attrs,
        Expr::Await(expr) => &expr.attrs,
        Expr::Binary(expr) => &expr.attrs,
        Expr::Block(expr) => &expr.attrs,
        Expr::Break(expr) => &expr.attrs,
        Expr::Call(expr) => &expr.attrs,
        Expr::Cast(expr) => &expr.attrs,
        Expr::Closure(expr) => &expr.attrs,
        Expr::Continue(expr) => &expr.attrs,
        Expr::Const(expr) => &expr.attrs,
        Expr::Field(expr) => &expr.attrs,
        Expr::ForLoop(expr) => &expr.attrs,
        Expr::Group(expr) => &expr.attrs,
        Expr::If(expr) => &expr.attrs,
        Expr::Index(expr) => &expr.attrs,
        Expr::Let(expr) => &expr.attrs,
        Expr::Lit(expr) => &expr.attrs,
        Expr::Loop(expr) => &expr.attrs,
        Expr::Macro(expr) => &expr.attrs,
        Expr::Match(expr) => &expr.attrs,
        Expr::MethodCall(expr) => &expr.attrs,
        Expr::Paren(expr) => &expr.attrs,
        Expr::Path(expr) => &expr.attrs,
        Expr::Range(expr) => &expr.attrs,
        Expr::Reference(expr) => &expr.attrs,
        Expr::Repeat(expr) => &expr.attrs,
        Expr::Return(expr) => &expr.attrs,
        Expr::Struct(expr) => &expr.attrs,
        Expr::Try(expr) => &expr.attrs,
        Expr::Tuple(expr) => &expr.attrs,
        Expr::Unary(expr) => &expr.attrs,
        Expr::Unsafe(expr) => &expr.attrs,
        Expr::While(expr) => &expr.attrs,
        _ => &[],
    }
}

pub(crate) fn statement_attributes(statement: &syn::Stmt) -> &[syn::Attribute] {
    match statement {
        syn::Stmt::Local(local) => &local.attrs,
        syn::Stmt::Expr(expr, _) => expression_attributes(expr),
        syn::Stmt::Macro(item) => &item.attrs,
        syn::Stmt::Item(_) => &[],
    }
}

pub(crate) fn conditional_attributes(attrs: &[syn::Attribute]) -> bool {
    attrs
        .iter()
        .any(|attr| attr.path().is_ident("cfg") || attr.path().is_ident("cfg_attr"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_only(predicate: &str) -> bool {
        let item: syn::ItemFn = syn::parse_str(&format!("#[cfg({predicate})] fn sample() {{}}"))
            .expect("syntactic cfg fixture");
        is_test_item(&item.attrs)
    }

    #[test]
    fn cfg_requires_positive_test_evidence_on_every_alternative() {
        assert!(test_only("test"));
        assert!(test_only("all(test, feature = \"extra\")"));
        assert!(test_only("any(test, all(test, feature = \"extra\"))"));
        assert!(!test_only("any(test, feature = \"extra\")"));
        assert!(!test_only("not(test)"));
        assert!(!test_only("test, feature = \"extra\""));
        assert!(!test_only("any()"));
    }

    #[test]
    fn deep_cfg_predicates_do_not_establish_test_only_coverage() {
        let predicate = format!(
            "{}test{}",
            "all(".repeat(MAX_CFG_DEPTH),
            ")".repeat(MAX_CFG_DEPTH)
        );
        assert!(!test_only(&predicate));
        assert!(test_only(&format!("all(test, {predicate})")));
        assert!(!test_only(&format!("any(test, {predicate})")));
    }
}
