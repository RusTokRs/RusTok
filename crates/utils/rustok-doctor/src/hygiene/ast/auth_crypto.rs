//! Narrow, historical regressions of the Auth credential owner.
//! Not a generic cryptography analyzer or a proof of credential security.
use syn::spanned::Spanned;
use syn::{BinOp, Block, Expr, ExprMethodCall, Item, Lit, Pat, Stmt, UseTree};

use super::{AstFinding, Severity};
use crate::catalog::rule::{AUTH_PHC_REHASH_DIMENSIONS, AUTH_REFRESH_RNG_FAILURE};
use crate::syntax::conditional_attributes;

fn path_is(path: &syn::Path, names: &[&str]) -> bool {
    path.segments.len() == names.len()
        && path
            .segments
            .iter()
            .zip(names)
            .all(|(segment, name)| segment.ident == *name && segment.arguments.is_empty())
}

fn path_expr(expr: &Expr, names: &[&str]) -> bool {
    matches!(expr, Expr::Path(path) if path.qself.is_none() && path_is(&path.path, names))
}

fn method<'a>(expr: &'a Expr, name: &str, args: usize) -> Option<&'a ExprMethodCall> {
    let Expr::MethodCall(call) = expr else {
        return None;
    };
    (call.method == name
        && call.args.len() == args
        && call.turbofish.is_none()
        && !conditional_attributes(&call.attrs))
    .then_some(call)
}

fn call<'a>(expr: &'a Expr, names: &[&str], arity: usize) -> Option<&'a syn::ExprCall> {
    let Expr::Call(call) = expr else {
        return None;
    };
    (call.args.len() == arity
        && path_expr(&call.func, names)
        && !conditional_attributes(&call.attrs))
    .then_some(call)
}

fn statement_expr(stmt: &Stmt) -> Option<&Expr> {
    match stmt {
        Stmt::Expr(expr, _) => Some(expr),
        _ => None,
    }
}

fn returns_true(block: &Block) -> bool {
    matches!(&block.stmts[..], [Stmt::Expr(Expr::Return(ret), _)]
        if matches!(ret.expr.as_deref(), Some(Expr::Lit(lit)) if matches!(&lit.lit, Lit::Bool(value) if value.value)))
}

fn binding(pat: &Pat, name: &str) -> bool {
    matches!(pat, Pat::Ident(binding) if binding.ident == name
        && binding.by_ref.is_none() && binding.subpat.is_none()
        && !conditional_attributes(&binding.attrs))
}

fn field(expr: &Expr, receiver: &str, name: &str) -> bool {
    matches!(expr, Expr::Field(field) if matches!(&field.member, syn::Member::Named(member) if member == name)
        && path_expr(&field.base, &[receiver])
        && !conditional_attributes(&field.attrs))
}

fn canonical_parse(stmt: &Stmt) -> bool {
    let Stmt::Local(local) = stmt else {
        return false;
    };
    let Pat::TupleStruct(outer) = &local.pat else {
        return false;
    };
    let Some(Pat::Tuple(inner)) = outer.elems.first() else {
        return false;
    };
    if conditional_attributes(&local.attrs)
        || !path_is(&outer.path, &["Some"])
        || outer.qself.is_some()
        || outer.elems.len() != 1
        || inner.elems.len() != 2
        || !binding(&inner.elems[0], "parsed")
        || !binding(&inner.elems[1], "params")
    {
        return false;
    }
    let Some(init) = &local.init else {
        return false;
    };
    call(&init.expr, &["parse_bounded_password_hash"], 1)
        .is_some_and(|call| path_expr(&call.args[0], &["password_hash"]))
        && matches!(init.diverge.as_ref().map(|(_, expr)| expr.as_ref()),
            Some(Expr::Block(block)) if returns_true(&block.block))
}

fn canonical_guard(stmt: &Stmt, algorithm: bool) -> bool {
    let Some(Expr::If(guard)) = statement_expr(stmt) else {
        return false;
    };
    if guard.else_branch.is_some()
        || conditional_attributes(&guard.attrs)
        || !returns_true(&guard.then_branch)
    {
        return false;
    }
    let Expr::Binary(compare) = guard.cond.as_ref() else {
        return false;
    };
    if !matches!(compare.op, BinOp::Ne(_)) {
        return false;
    }
    if algorithm {
        method(&compare.left, "as_str", 0)
            .is_some_and(|call| field(&call.receiver, "parsed", "algorithm"))
            && matches!(compare.right.as_ref(), Expr::Lit(lit) if matches!(&lit.lit, Lit::Str(value) if value.value() == "argon2id"))
    } else {
        field(&compare.left, "parsed", "version")
            && call(&compare.right, &["Some"], 1).is_some_and(|call| {
                matches!(&call.args[0], Expr::Lit(lit) if matches!(&lit.lit, Lit::Int(value) if value.base10_parse::<u32>().is_ok_and(|version| version == 19)))
            })
    }
}

fn less_than(expr: &Expr) -> Option<(&Expr, &Expr)> {
    let Expr::Binary(compare) = expr else {
        return None;
    };
    matches!(compare.op, BinOp::Lt(_)).then_some((&*compare.left, &*compare.right))
}

fn dimension_leaf(expr: &Expr) -> Option<u8> {
    if let Some((left, right)) = less_than(expr) {
        for (method_name, constant, flag) in [
            ("m_cost", "DEFAULT_M_COST", 1),
            ("t_cost", "DEFAULT_T_COST", 2),
            ("p_cost", "DEFAULT_P_COST", 4),
        ] {
            if method(left, method_name, 0)
                .is_some_and(|call| path_expr(&call.receiver, &["params"]))
                && path_expr(right, &["Params", constant])
            {
                return Some(flag);
            }
        }
        return None;
    }
    let predicate = method(expr, "is_none_or", 1)?;
    let Expr::Closure(closure) = &predicate.args[0] else {
        return None;
    };
    let Some(Pat::Ident(binding)) = closure.inputs.first() else {
        return None;
    };
    if closure.inputs.len() != 1 || binding.subpat.is_some() || binding.by_ref.is_some() {
        return None;
    }
    let (left, right) = less_than(&closure.body)?;
    let local = binding.ident.to_string();
    if method(&predicate.receiver, "output_len", 0)
        .is_some_and(|call| path_expr(&call.receiver, &["params"]))
        && path_expr(left, &[&local])
        && path_expr(right, &["Params", "DEFAULT_OUTPUT_LEN"])
    {
        Some(8)
    } else if method(&predicate.receiver, "as_ref", 0)
        .is_some_and(|call| field(&call.receiver, "parsed", "salt"))
        && method(left, "len", 0).is_some_and(|call| path_expr(&call.receiver, &[&local]))
        && path_expr(right, &["Salt", "RECOMMENDED_LENGTH"])
    {
        Some(16)
    } else {
        None
    }
}

// Return a bit for each recognized canonical decision dimension. Any additional
// expression or different control structure abstains rather than asserting a
// missing check in an independently implemented classifier.
fn dimensions(expr: &Expr) -> Option<u8> {
    let mut pending = vec![expr];
    let mut flags = 0;
    for _ in 0..32 {
        let Some(expr) = pending.pop() else {
            return Some(flags);
        };
        match expr {
            Expr::Paren(paren) if !conditional_attributes(&paren.attrs) => {
                pending.push(&paren.expr)
            }
            Expr::Binary(binary) if matches!(binary.op, BinOp::Or(_)) => {
                if conditional_attributes(&binary.attrs) {
                    return None;
                }
                pending.push(&binary.left);
                pending.push(&binary.right);
            }
            _ => {
                let flag = dimension_leaf(expr)?;
                if flags & flag != 0 {
                    return None;
                }
                flags |= flag;
            }
        }
    }
    None
}

fn rehash(function: &syn::ItemFn) -> Option<AstFinding> {
    let [parse, algorithm, version, Stmt::Expr(tail, None)] = &function.block.stmts[..] else {
        return None;
    };
    if !canonical_parse(parse)
        || !canonical_guard(algorithm, true)
        || !canonical_guard(version, false)
    {
        return None;
    }
    let flags = dimensions(tail)?;
    if flags & 7 != 7 || flags & 24 == 24 {
        return None;
    }
    let (name, missing) = match flags & 24 {
        0 => (
            "Argon2 Rehash Omits Salt And Digest Strength",
            "salt and digest length",
        ),
        8 => ("Argon2 Rehash Omits Salt Strength", "salt length"),
        16 => ("Argon2 Rehash Omits Digest Strength", "digest length"),
        _ => return None,
    };
    Some(AstFinding {
        line: tail.span().start().line,
        pattern_id: AUTH_PHC_REHASH_DIMENSIONS,
        rule_name: name,
        severity: Severity::High,
        message: format!("The recognized Auth rehash classifier checks algorithm, version and work costs but omits the {missing} target."),
        suggested_fix: "Compare the parsed salt length and digest output length against the owner issuance targets; preserve verification of admitted legacy hashes and transparently upgrade weaker credentials on success.".to_owned(),
    })
}

fn imports_os_rng(file: &syn::File) -> bool {
    fn os_rng(tree: &UseTree) -> bool {
        match tree {
            UseTree::Name(name) => name.ident == "OsRng",
            UseTree::Group(group) => group
                .items
                .iter()
                .any(|item| matches!(item, UseTree::Name(name) if name.ident == "OsRng")),
            _ => false,
        }
    }
    file.items.iter().any(|item| matches!(item, Item::Use(item)
        if !conditional_attributes(&item.attrs)
            && matches!(&item.tree, UseTree::Path(path) if path.ident == "rand_core" && os_rng(&path.tree))))
}

fn zero_buffer(stmt: &Stmt) -> bool {
    let Stmt::Local(local) = stmt else {
        return false;
    };
    matches!(&local.pat, Pat::Ident(binding) if binding.ident == "bytes" && binding.mutability.is_some())
        && !conditional_attributes(&local.attrs)
        && matches!(local.init.as_ref().map(|init| init.expr.as_ref()),
            Some(Expr::Repeat(array))
                if matches!(array.expr.as_ref(), Expr::Lit(lit) if matches!(&lit.lit, Lit::Int(value) if value.base10_parse::<u8>().is_ok_and(|v| v == 0) && value.suffix() == "u8"))
                && matches!(array.len.as_ref(), Expr::Lit(lit) if matches!(&lit.lit, Lit::Int(value) if value.base10_parse::<usize>().is_ok_and(|v| v == 32))))
}

fn token_encode(expr: &Expr) -> bool {
    let encoded = call(expr, &["Ok"], 1).map_or(expr, |call| &call.args[0]);
    call(encoded, &["hex", "encode"], 1).is_some_and(|call| path_expr(&call.args[0], &["bytes"]))
}

fn rng(function: &syn::ItemFn, imported: bool) -> Option<AstFinding> {
    if !function.sig.inputs.is_empty() {
        return None;
    }
    let Some(Stmt::Expr(tail, None)) = function.block.stmts.last() else {
        return None;
    };
    if !token_encode(tail) {
        return None;
    }
    for (index, statements) in function.block.stmts.windows(2).enumerate() {
        if !zero_buffer(&statements[0])
            || function.block.stmts[..index].iter().any(|stmt| !matches!(stmt, Stmt::Macro(item) if path_is(&item.mac.path, &["tracing", "debug"])))
        {
            continue;
        }
        let Some(fill) =
            statement_expr(&statements[1]).and_then(|expr| method(expr, "fill_bytes", 1))
        else {
            continue;
        };
        if !(path_expr(&fill.receiver, &["rand_core", "OsRng"])
            || (imported && path_expr(&fill.receiver, &["OsRng"])))
            || !matches!(&fill.args[0], Expr::Reference(reference)
                if reference.mutability.is_some() && path_expr(&reference.expr, &["bytes"]))
        {
            continue;
        }
        return Some(AstFinding {
            line: fill.method.span().start().line,
            pattern_id: AUTH_REFRESH_RNG_FAILURE,
            rule_name: "Refresh Token RNG Failure Can Panic",
            severity: Severity::High,
            message: "The canonical refresh-token generator calls the OS RNG's panic-capable fill_bytes operation directly rather than its fallible API.".to_owned(),
            suggested_fix: "Use the owner-defined fallible OS RNG path and propagate a typed generation failure before encoding or issuing a token; retain nonzero and wire-format requirements.".to_owned(),
        });
    }
    None
}

pub(in crate::hygiene) fn scan(file: &syn::File) -> Vec<AstFinding> {
    let imported = imports_os_rng(file);
    file.items
        .iter()
        .filter_map(|item| {
            let Item::Fn(function) = item else {
                return None;
            };
            if conditional_attributes(&function.attrs) {
                return None;
            }
            if function.sig.ident == "password_hash_needs_rehash" {
                rehash(function)
            } else if function.sig.ident == "generate_refresh_token" {
                rng(function, imported)
            } else {
                None
            }
        })
        .collect()
}
