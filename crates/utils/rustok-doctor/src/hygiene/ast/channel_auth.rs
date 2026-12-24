//! Narrow review of the canonical host's admitted OAuth Channel facts.
//! Unknown equivalent guards remain owner review; this is not authorization
//! or interprocedural tenant proof.
use syn::spanned::Spanned;
use syn::{
    BinOp, Expr, ExprIf, ExprMethodCall, FnArg, GenericArgument, Item, Member, Pat, Stmt, Type,
};

use super::{AstFinding, Severity};
use crate::catalog::rule::CHANNEL_AUTH_FACT_TENANT_BINDING;
use crate::syntax::conditional_attributes;

const ADMISSION: &[&str] = &["crate", "extractors", "auth", "HttpUserAdmission"];
const AUTHENTICATED: &[&str] = &[
    "crate",
    "extractors",
    "auth",
    "HttpUserAdmission",
    "Authenticated",
];

fn path_is(path: &syn::Path, names: &[&str]) -> bool {
    path.leading_colon.is_none()
        && path.segments.len() == names.len()
        && path
            .segments
            .iter()
            .zip(names)
            .all(|(segment, name)| segment.ident == *name && segment.arguments.is_empty())
}

fn expr_path_is(expr: &Expr, names: &[&str]) -> bool {
    matches!(expr, Expr::Path(p) if p.qself.is_none() && path_is(&p.path, names))
}

fn binding(pat: &Pat) -> Option<&syn::Ident> {
    let Pat::Ident(pat) = pat else {
        return None;
    };
    (pat.by_ref.is_none() && pat.mutability.is_none() && pat.subpat.is_none()).then_some(&pat.ident)
}

fn bare(expr: &Expr, ident: &syn::Ident) -> bool {
    matches!(expr, Expr::Path(p) if p.qself.is_none() && p.path.is_ident(ident))
}

fn method<'a>(expr: &'a Expr, name: &str, argc: usize) -> Option<&'a ExprMethodCall> {
    let Expr::MethodCall(call) = expr else {
        return None;
    };
    (call.method == name && call.args.len() == argc && call.turbofish.is_none()).then_some(call)
}

fn typed_get(expr: &Expr, extensions: &syn::Ident, ty: &[&str]) -> bool {
    let Expr::MethodCall(call) = expr else {
        return false;
    };
    if call.method != "get" || !call.args.is_empty() || !bare(&call.receiver, extensions) {
        return false;
    }
    let Some(args) = &call.turbofish else {
        return false;
    };
    args.args.len() == 1
        && matches!(args.args.first(), Some(GenericArgument::Type(Type::Path(p))) if p.qself.is_none() && path_is(&p.path, ty))
}

fn field_base<'a>(expr: &'a Expr, name: &str) -> Option<&'a Expr> {
    let Expr::Field(field) = expr else {
        return None;
    };
    matches!(&field.member, Member::Named(ident) if ident == name).then_some(&field.base)
}

fn closure(expr: &Expr) -> Option<(&syn::Ident, &Expr)> {
    let Expr::Closure(closure) = expr else {
        return None;
    };
    if closure.inputs.len() != 1 {
        return None;
    }
    Some((binding(closure.inputs.first()?)?, closure.body.as_ref()))
}

fn neq(expr: &Expr, check_a: impl Fn(&Expr) -> bool, check_b: impl Fn(&Expr) -> bool) -> bool {
    let Expr::Binary(binary) = expr else {
        return false;
    };
    matches!(binary.op, BinOp::Ne(_))
        && ((check_a(&binary.left) && check_b(&binary.right))
            || (check_b(&binary.left) && check_a(&binary.right)))
}

fn auth_mismatch(expr: &Expr, extensions: &syn::Ident, tenant: &syn::Ident) -> bool {
    let Some(call) = method(expr, "is_some_and", 1) else {
        return false;
    };
    if !typed_get(&call.receiver, extensions, &["AuthContextExtension"]) {
        return false;
    }
    let Some((auth, body)) = call.args.first().and_then(closure) else {
        return false;
    };
    neq(
        body,
        |expr| {
            let Some(Expr::Field(tuple)) = field_base(expr, "tenant_id") else {
                return false;
            };
            matches!(&tuple.member, Member::Unnamed(index) if index.index == 0)
                && bare(&tuple.base, auth)
        },
        |expr| bare(expr, tenant),
    )
}

fn rejects(branch: &ExprIf) -> bool {
    if branch.else_branch.is_some() || conditional_attributes(&branch.attrs) {
        return false;
    }
    let [Stmt::Expr(Expr::Return(ret), _)] = branch.then_branch.stmts.as_slice() else {
        return false;
    };
    matches!(ret.expr.as_deref(), Some(Expr::Call(err)) if expr_path_is(&err.func, &["Err"]) && err.args.len() == 1)
}

// Only the historical/current top-level prefix is understood. A different
// guard or helper before projection might bind authority; skip it.
fn auth_guard(prefix: &[Stmt], extensions: &syn::Ident, tenant: &syn::Ident) -> Option<bool> {
    match prefix {
        [] => Some(false),
        [Stmt::Expr(Expr::If(branch), _)]
            if !conditional_attributes(&branch.attrs)
                && auth_mismatch(&branch.cond, extensions, tenant) =>
        {
            if rejects(branch) {
                Some(true)
            } else if branch.then_branch.stmts.is_empty() && branch.else_branch.is_none() {
                Some(false)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn direct_projection(expr: &Expr, user: &syn::Ident) -> bool {
    method(expr, "oauth_app_id", 0).is_some_and(|call| bare(&call.receiver, user))
}

fn historical_chain(expr: &Expr, extensions: &syn::Ident) -> bool {
    let Some(last) = method(expr, "and_then", 1) else {
        return false;
    };
    let Some((user, body)) = last.args.first().and_then(closure) else {
        return false;
    };
    if !direct_projection(body, user) {
        return false;
    }
    let Some(first) = method(&last.receiver, "and_then", 1) else {
        return false;
    };
    let Some((admission, body)) = first.args.first().and_then(closure) else {
        return false;
    };
    typed_get(&first.receiver, extensions, ADMISSION)
        && method(body, "current_user", 0).is_some_and(|call| bare(&call.receiver, admission))
}

fn some_tenant(expr: &Expr, tenant: &syn::Ident) -> bool {
    matches!(expr, Expr::Call(call) if expr_path_is(&call.func, &["Some"])
        && call.args.len() == 1 && call.args.first().is_some_and(|arg| bare(arg, tenant)))
}

// Bit 1: admitted tenant binding. Bit 2: principal's tenant. Return None
// for unfamiliar predicates, including other guard formulations.
fn mismatch_bits(
    expr: &Expr,
    bound: &syn::Ident,
    user: &syn::Ident,
    tenant: &syn::Ident,
) -> Option<u8> {
    if let Expr::Binary(binary) = expr
        && matches!(binary.op, BinOp::Or(_))
    {
        let left = mismatch_bits(&binary.left, bound, user, tenant)?;
        let right = mismatch_bits(&binary.right, bound, user, tenant)?;
        return Some(left | right);
    }
    if neq(
        expr,
        |expr| matches!(expr, Expr::Unary(unary) if matches!(unary.op, syn::UnOp::Deref(_)) && bare(&unary.expr, bound)),
        |expr| some_tenant(expr, tenant),
    ) {
        Some(1)
    } else if neq(
        expr,
        |expr| {
            field_base(expr, "tenant_id")
                .and_then(|e| field_base(e, "user"))
                .is_some_and(|e| bare(e, user))
        },
        |expr| bare(expr, tenant),
    ) {
        Some(2)
    } else {
        None
    }
}

fn admitted_match(
    expr: &Expr,
    extensions: &syn::Ident,
    tenant: &syn::Ident,
) -> Option<(usize, u8)> {
    let Expr::Match(matched) = expr else {
        return None;
    };
    if !typed_get(&matched.expr, extensions, ADMISSION) || matched.arms.len() != 2 {
        return None;
    }
    let arm = &matched.arms[0];
    let otherwise = &matched.arms[1];
    if conditional_attributes(&arm.attrs)
        || conditional_attributes(&otherwise.attrs)
        || !matches!(otherwise.pat, Pat::Wild(_))
        || !expr_path_is(&otherwise.body, &["None"])
    {
        return None;
    }
    let Pat::TupleStruct(some) = &arm.pat else {
        return None;
    };
    if !some.path.is_ident("Some") || some.elems.len() != 1 {
        return None;
    }
    let Some(Pat::Struct(authenticated)) = some.elems.first() else {
        return None;
    };
    if !path_is(&authenticated.path, AUTHENTICATED) {
        return None;
    }
    let field = |name: &str| {
        authenticated.fields.iter().find_map(|f| {
            if matches!(&f.member, Member::Named(member) if member == name) {
                binding(&f.pat)
            } else {
                None
            }
        })
    };
    let user = field("user")?;
    let bound = field("tenant_context_id")?;
    let Expr::Block(block) = arm.body.as_ref() else {
        return None;
    };
    let (last, prefix) = block.block.stmts.split_last()?;
    let Stmt::Expr(projection, None) = last else {
        return None;
    };
    if !direct_projection(projection, user) {
        return None;
    }
    let bits = match prefix {
        [] => 0,
        [Stmt::Expr(Expr::If(branch), _)] if rejects(branch) => {
            mismatch_bits(&branch.cond, bound, user, tenant)?
        }
        _ => return None,
    };
    Some((projection.span().start().line, bits))
}

fn typed_parameter<'a>(
    input: &'a FnArg,
    expected: &str,
    reference: bool,
) -> Option<&'a syn::Ident> {
    let FnArg::Typed(arg) = input else {
        return None;
    };
    let ty = if reference {
        let Type::Reference(reference) = arg.ty.as_ref() else {
            return None;
        };
        reference.elem.as_ref()
    } else {
        arg.ty.as_ref()
    };
    let Type::Path(ty) = ty else {
        return None;
    };
    if ty.qself.is_some() || !ty.path.is_ident(expected) {
        return None;
    }
    binding(&arg.pat)
}

pub(in crate::hygiene) fn scan(file: &syn::File) -> Vec<AstFinding> {
    let mut findings = Vec::new();
    for item in &file.items {
        let Item::Fn(f) = item else {
            continue;
        };
        if f.sig.ident != "build_request_facts" || conditional_attributes(&f.attrs) {
            continue;
        }
        let Some(tenant) = f
            .sig
            .inputs
            .first()
            .and_then(|arg| typed_parameter(arg, "Uuid", false))
        else {
            continue;
        };
        let Some(extensions) = f
            .sig
            .inputs
            .last()
            .and_then(|arg| typed_parameter(arg, "Extensions", true))
        else {
            continue;
        };
        let [
            prefix @ ..,
            Stmt::Local(local),
            Stmt::Expr(Expr::Call(delegate), None),
        ] = f.block.stmts.as_slice()
        else {
            continue;
        };
        if conditional_attributes(&local.attrs)
            || !expr_path_is(&delegate.func, &["build_request_facts_for_context"])
            || delegate.args.len() != 7
        {
            continue;
        }
        let Some(app) = binding(&local.pat) else {
            continue;
        };
        let Some(init) = local.init.as_ref() else {
            continue;
        };
        if init.diverge.is_some()
            || !delegate.args.first().is_some_and(|arg| bare(arg, tenant))
            || !delegate
                .args
                .iter()
                .nth(5)
                .is_some_and(|arg| bare(arg, app))
        {
            continue;
        }
        let Some(auth_ok) = auth_guard(prefix, extensions, tenant) else {
            continue;
        };
        let (line, bits) = if historical_chain(&init.expr, extensions) {
            (init.expr.span().start().line, 0)
        } else if let Some(shape) = admitted_match(&init.expr, extensions, tenant) {
            shape
        } else {
            continue;
        };
        if !auth_ok {
            findings.push(AstFinding {
                line: delegate.span().start().line,
                pattern_id: CHANNEL_AUTH_FACT_TENANT_BINDING,
                rule_name: "Channel Auth Context Tenant Binding Missing",
                severity: Severity::High,
                message: "The host Channel fact projection has the recognized OAuth admission shape without the preceding AuthContext tenant mismatch rejection.".into(),
                suggested_fix: "Reject foreign AuthContextExtension evidence against the already admitted tenant before projecting routing facts or reading the app identity.".into(),
            });
        }
        if bits != 3 {
            findings.push(AstFinding {
                line,
                pattern_id: CHANNEL_AUTH_FACT_TENANT_BINDING,
                rule_name: "Channel OAuth Admission Tenant Binding Incomplete",
                severity: Severity::High,
                message: "The host Channel fact projection uses authenticated OAuth app evidence without both visible admitted-tenant and principal-tenant mismatch rejections.".into(),
                suggested_fix: "Bind both the authenticated admission's tenant_context_id and the admitted user's tenant identity to the selected tenant before using oauth_app_id. Reject mismatch; never select tenant from routing evidence.".into(),
            });
        }
    }
    findings
}
