//! Narrow JSON-to-SHA256 materialization at a top-level function/method return.
//! The owner still decides whether a streaming digest preserves its byte contract.
use super::{
    conditional_attributes, conditional_expression, is_test_item, json_size::propagated_serializer,
    local_path_name, path_matches, plain_binding, strip_parens,
};
use proc_macro2::{TokenStream, TokenTree};
use syn::parse::Parser;
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{
    Block, Expr, GenericParam, Generics, Ident, Item, Lit, PathArguments, Stmt, Token, UseTree,
};

fn sha256_import(tree: &UseTree) -> bool {
    let UseTree::Path(path) = tree else {
        return false;
    };
    if path.ident != "sha2" {
        return false;
    }
    match &*path.tree {
        UseTree::Name(name) => name.ident == "Sha256",
        UseTree::Group(group) => group
            .items
            .iter()
            .any(|item| matches!(item, UseTree::Name(name) if name.ident == "Sha256")),
        _ => false,
    }
}

fn generic_shadow(generics: &Generics) -> bool {
    generics.params.iter().any(|param| match param {
        GenericParam::Type(param) => param.ident == "Sha256" || param.ident == "sha2",
        GenericParam::Const(param) => param.ident == "Sha256" || param.ident == "sha2",
        GenericParam::Lifetime(_) => false,
    })
}

fn bounded_tokens(tokens: TokenStream, remaining: &mut usize) -> bool {
    for token in tokens {
        let Some(next) = remaining.checked_sub(1) else {
            return false;
        };
        *remaining = next;
        if let TokenTree::Group(group) = token
            && !bounded_tokens(group.stream(), remaining)
        {
            return false;
        }
    }
    true
}

// Only known return wrappers and digest-output formatting are followed. The
// old buffer, if named, must be moved directly into the digest, not borrowed.
fn digest_tail(
    expr: &Expr,
    imported: bool,
    named: Option<(&Ident, usize)>,
    budget: usize,
) -> Option<usize> {
    if budget == 0 || conditional_expression(expr) {
        return None;
    }
    let remaining = budget - 1;
    match strip_parens(expr) {
        Expr::Return(ret) => digest_tail(ret.expr.as_deref()?, imported, named, remaining),
        Expr::Call(call) if call.attrs.is_empty() && call.args.len() == 1 => {
            let Expr::Path(path) = strip_parens(&call.func) else {
                return None;
            };
            if path.qself.is_some()
                || path
                    .path
                    .segments
                    .iter()
                    .any(|part| !matches!(part.arguments, PathArguments::None))
            {
                return None;
            }
            let argument = call.args.first()?;
            if path_matches(&path.path, &["sha2::Sha256::digest"])
                || (imported && path_matches(&path.path, &["Sha256::digest"]))
            {
                if let Some((binding, line)) = named {
                    return (local_path_name(argument) == Some(binding)).then_some(line);
                }
                return propagated_serializer(argument).map(|call| call.span().start().line);
            }
            if path_matches(
                &path.path,
                &[
                    "Ok",
                    "Result::Ok",
                    "std::result::Result::Ok",
                    "core::result::Result::Ok",
                    "hex::encode",
                ],
            ) {
                return digest_tail(argument, imported, named, remaining);
            }
            None
        }
        Expr::MethodCall(call)
            if call.attrs.is_empty()
                && ((call.args.is_empty()
                    && (call.method == "iter" || call.method == "collect"))
                    || (call.method == "map"
                        && call.turbofish.is_none()
                        && call.args.len() == 1
                        && matches!(
                            call.args.first().map(strip_parens),
                            Some(Expr::Closure(_))
                        ))) =>
        {
            digest_tail(&call.receiver, imported, named, remaining)
        }
        Expr::Macro(mac)
            if mac.attrs.is_empty()
                && path_matches(&mac.mac.path, &["format", "std::format", "alloc::format"]) =>
        {
            if !bounded_tokens(mac.mac.tokens.clone(), &mut 64) {
                return None;
            }
            let args = Punctuated::<Expr, Token![,]>::parse_terminated
                .parse2(mac.mac.tokens.clone())
                .ok()?;
            if args.len() != 2 {
                return None;
            }
            let Expr::Lit(literal) = strip_parens(args.first()?) else {
                return None;
            };
            let Lit::Str(format) = &literal.lit else {
                return None;
            };
            if named.is_some_and(|(binding, _)| format.value().contains(&binding.to_string())) {
                return None;
            }
            digest_tail(args.last()?, imported, named, remaining)
        }
        _ => None,
    }
}

fn root_body(block: &Block, imported: bool) -> Option<usize> {
    let Stmt::Expr(tail, semicolon) = block.stmts.last()? else {
        return None;
    };
    if semicolon.is_some() && !matches!(strip_parens(tail), Expr::Return(_)) {
        return None;
    }
    let found = digest_tail(tail, imported, None, 8).or_else(|| {
        let Stmt::Local(local) = block.stmts.get(block.stmts.len().checked_sub(2)?)? else {
            return None;
        };
        if !local.attrs.is_empty() {
            return None;
        }
        let binding = plain_binding(&local.pat)?;
        if binding.to_string().starts_with("r#") {
            return None;
        }
        let init = local.init.as_ref()?;
        if init.diverge.is_some() {
            return None;
        }
        let serializer = propagated_serializer(&init.expr)?;
        digest_tail(
            tail,
            imported,
            Some((binding, serializer.span().start().line)),
            8,
        )
    })?;
    // No local import/type/item can change the meaning of the root SHA name.
    // Nested blocks are not searched, and the named buffer is adjacent to tail.
    (!block.stmts.iter().any(|stmt| matches!(stmt, Stmt::Item(_)))).then_some(found)
}

pub(super) fn scan(file: &syn::File, lines: &[crate::source::SourceLine<'_>]) -> Vec<usize> {
    if is_test_item(&file.attrs)
        || file
            .items
            .iter()
            .any(|item| matches!(item, Item::Mod(module) if module.ident == "sha2"))
        || !lines.iter().any(|line| line.syntax.contains("Sha256"))
        || !lines.iter().any(|line| line.syntax.contains("to_vec"))
    {
        return Vec::new();
    }
    let imported = file.items.iter().any(|item| matches!(item, Item::Use(item) if item.attrs.is_empty() && sha256_import(&item.tree)));
    let mut output = Vec::new();
    let supported = |attrs: &[syn::Attribute], generics: &Generics| {
        !is_test_item(attrs) && !conditional_attributes(attrs) && !generic_shadow(generics)
    };
    for item in &file.items {
        match item {
            Item::Fn(function) if supported(&function.attrs, &function.sig.generics) => {
                output.extend(root_body(&function.block, imported));
            }
            Item::Impl(implementation)
                if supported(&implementation.attrs, &implementation.generics) =>
            {
                for member in &implementation.items {
                    if let syn::ImplItem::Fn(method) = member
                        && supported(&method.attrs, &method.sig.generics)
                    {
                        output.extend(root_body(&method.block, imported));
                    }
                }
            }
            _ => {}
        }
    }
    output
}
