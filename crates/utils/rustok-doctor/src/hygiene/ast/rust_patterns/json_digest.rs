//! Selected-root JSON byte-count, digest and failure-to-fingerprint review.
//! The owner still decides whether a streaming digest preserves its byte contract.
use super::{
    conditional_attributes, conditional_expression, is_test_item,
    json_size::{self, Encoding, propagated_serializer},
    local_path_name, path_matches, plain_binding, root_import, strip_parens,
};
use proc_macro2::{TokenStream, TokenTree};
use syn::parse::Parser;
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{
    Block, Expr, GenericParam, Generics, Ident, Item, Lit, PathArguments, Stmt, Token, UseTree,
};

fn sha256_import(tree: &UseTree) -> bool {
    root_import(tree, "sha2", "Sha256")
}

fn generic_shadow(generics: &Generics, names: &[&str]) -> bool {
    generics.params.iter().any(|param| {
        let name = match param {
            GenericParam::Type(param) => &param.ident,
            GenericParam::Const(param) => &param.ident,
            GenericParam::Lifetime(_) => return false,
        };
        names.iter().any(|expected| name == expected)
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

#[derive(Clone, Copy)]
enum DigestEnd<'a> {
    Inline,
    Buffer(&'a Ident, usize),
    Digest(&'a Ident, usize),
}

// Only known return wrappers and digest-output formatting are followed. The
// old buffer, if named, must be moved directly into the digest, not borrowed.
fn digest_tail(expr: &Expr, imported: bool, end: DigestEnd<'_>, budget: usize) -> Option<usize> {
    if budget == 0 || conditional_expression(expr) {
        return None;
    }
    if let DigestEnd::Digest(binding, line) = end
        && local_path_name(expr) == Some(binding)
    {
        return Some(line);
    }
    let remaining = budget - 1;
    match strip_parens(expr) {
        Expr::Return(ret) => digest_tail(ret.expr.as_deref()?, imported, end, remaining),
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
                return match end {
                    DigestEnd::Buffer(binding, line) => {
                        (local_path_name(argument) == Some(binding)).then_some(line)
                    }
                    DigestEnd::Inline => {
                        propagated_serializer(argument).map(|call| call.span().start().line)
                    }
                    DigestEnd::Digest(..) => None,
                };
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
                return digest_tail(argument, imported, end, remaining);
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
            digest_tail(&call.receiver, imported, end, remaining)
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
            if matches!(end, DigestEnd::Buffer(binding, _) | DigestEnd::Digest(binding, _)
                if format.value().contains(&binding.to_string()))
            {
                return None;
            }
            digest_tail(args.last()?, imported, end, remaining)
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
    let found = digest_tail(tail, imported, DigestEnd::Inline, 8).or_else(|| {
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
            DigestEnd::Buffer(binding, serializer.span().start().line),
            8,
        )
    })?;
    // No local import/type/item can change the meaning of the root SHA name.
    // Nested blocks are not searched, and the named buffer is adjacent to tail.
    (!block.stmts.iter().any(|stmt| matches!(stmt, Stmt::Item(_)))).then_some(found)
}

// Rule-owned admission: only the witnessed stateful SHA-256 return suffix.
// The shared flow query verifies the initializer identity and single use;
// this adapter accounts for the otherwise opaque constructor/prefix effects
// and excludes any independent post-sink or deferred consumer.
enum JsonUse<'a> {
    Stateful {
        constructor: &'a Expr,
        prefix: Option<&'a Expr>,
    },
    NamedDigest,
    LocalDigestHelper,
    DefaultedFingerprint,
    CheckedCount,
    CastGuard,
}

struct JsonCandidate<'a> {
    root: &'a Block,
    sink: &'a Expr,
    origin: &'a Expr,
    kind: JsonUse<'a>,
}

// Keep the shared query's 64-root / 128-accounted-call ceiling. Preserve
// the admitted prefix instead of dropping every candidate when another
// review shape is encountered. All families share this one admission cap.
const MAX_FLOW_CANDIDATES: usize = 64;

#[derive(Default)]
struct JsonCandidates<'a>(Vec<JsonCandidate<'a>>);

impl<'a> JsonCandidates<'a> {
    fn is_full(&self) -> bool {
        self.0.len() == MAX_FLOW_CANDIDATES
    }

    fn push(&mut self, candidate: JsonCandidate<'a>) {
        if !self.is_full() {
            self.0.push(candidate);
        }
    }
}

fn call_argument<'a>(expr: &'a Expr, names: &[&str]) -> Option<&'a Expr> {
    let Expr::Call(call) = strip_parens(expr) else {
        return None;
    };
    let Expr::Path(path) = strip_parens(&call.func) else {
        return None;
    };
    (call.attrs.is_empty()
        && call.args.len() == 1
        && path.qself.is_none()
        && path_matches(&path.path, names)
        && path
            .path
            .segments
            .iter()
            .all(|part| matches!(part.arguments, PathArguments::None)))
    .then(|| call.args.first())
    .flatten()
}

fn finalized_tail(expr: &Expr, hasher: &Ident) -> bool {
    let expr = match strip_parens(expr) {
        Expr::Return(ret) if ret.attrs.is_empty() => {
            let Some(expr) = ret.expr.as_deref() else {
                return false;
            };
            expr
        }
        _ => expr,
    };
    let Some(mut encoded) = call_argument(expr, &["Ok", "Result::Ok"]) else {
        return false;
    };
    // No format capture or extra argument is permitted after the buffer move.
    let args;
    if let Expr::Macro(mac) = strip_parens(encoded) {
        if !mac.attrs.is_empty()
            || !path_matches(&mac.mac.path, &["format", "std::format", "alloc::format"])
            || !bounded_tokens(mac.mac.tokens.clone(), &mut 64)
        {
            return false;
        }
        let Ok(parsed) =
            Punctuated::<Expr, Token![,]>::parse_terminated.parse2(mac.mac.tokens.clone())
        else {
            return false;
        };
        args = parsed;
        if args.len() != 2
            || !matches!(args.first(), Some(Expr::Lit(lit))
                if lit.attrs.is_empty() && matches!(&lit.lit, Lit::Str(text) if text.value() == "sha256:{}"))
        {
            return false;
        }
        let Some(arg) = args.last() else {
            return false;
        };
        encoded = arg;
    }
    let Some(finalized) = call_argument(encoded, &["hex::encode"]) else {
        return false;
    };
    matches!(strip_parens(finalized), Expr::MethodCall(call)
        if call.attrs.is_empty() && call.method == "finalize" && call.turbofish.is_none()
            && call.args.is_empty() && local_path_name(&call.receiver) == Some(hasher))
}

fn update_argument<'a>(stmt: &'a Stmt, hasher: &Ident) -> Option<(&'a Expr, &'a Expr)> {
    let Stmt::Expr(expr @ Expr::MethodCall(call), Some(_)) = stmt else {
        return None;
    };
    if !call.attrs.is_empty()
        || call.method != "update"
        || call.turbofish.is_some()
        || call.args.len() != 1
        || local_path_name(&call.receiver) != Some(hasher)
    {
        return None;
    }
    Some((expr, call.args.first()?))
}

fn byte_prefix(
    arg: &Expr,
    file: &syn::File,
    sig: &syn::Signature,
    preceding: &[Stmt],
    outer: Option<&Generics>,
) -> bool {
    if matches!(arg, Expr::Lit(lit) if lit.attrs.is_empty() && matches!(lit.lit, Lit::ByteStr(_))) {
        return true;
    }
    let Some(name) = local_path_name(arg) else {
        return false;
    };
    // A root constant is eligible only with no preceding local bindings,
    // macro statements or parameter/generic spelling that could shadow it.
    if preceding
        .iter()
        .any(|stmt| !matches!(stmt, Stmt::Expr(expr, _) if !matches!(expr, Expr::Macro(_))))
        || sig.inputs.iter().any(|arg| match arg {
            syn::FnArg::Receiver(_) => false,
            syn::FnArg::Typed(arg) => plain_binding(&arg.pat).is_none_or(|param| param == name),
        })
        || std::iter::once(&sig.generics).chain(outer).any(|generics| {
            generics
                .params
                .iter()
                .any(|param| matches!(param, GenericParam::Const(param) if &param.ident == name))
        })
    {
        return false;
    }
    file.items.iter().any(|item| matches!(item, Item::Const(constant)
        if &constant.ident == name && constant.attrs.is_empty()
        && matches!(&*constant.expr, Expr::Lit(lit) if lit.attrs.is_empty() && matches!(lit.lit, Lit::ByteStr(_)))))
}

enum StatefulUpdate<'a> {
    Inline(usize),
    Named(JsonCandidate<'a>),
}

// Share the constructor/prefix/finalization checks across immediate
// serialization and a separately declared buffer. Only the named buffer
// requires the selected-root local-origin proof.
fn stateful_candidate<'a>(
    file: &'a syn::File,
    sig: &syn::Signature,
    block: &'a Block,
    outer: Option<&Generics>,
) -> Option<StatefulUpdate<'a>> {
    let Stmt::Expr(tail, semicolon) = block.stmts.last()? else {
        return None;
    };
    if conditional_expression(tail)
        || (semicolon.is_some() && !matches!(strip_parens(tail), Expr::Return(_)))
        || block.stmts.iter().any(|stmt| matches!(stmt, Stmt::Item(_)))
    {
        return None;
    }
    for prefix_count in [0, 1] {
        for named in [true, false] {
            let Some(start) = block
                .stmts
                .len()
                .checked_sub(3 + prefix_count + usize::from(named))
            else {
                continue;
            };
            let (buffer, rest) = if named {
                let [Stmt::Local(buffer), rest @ ..] = &block.stmts[start..] else {
                    continue;
                };
                let Some(bytes) = plain_binding(&buffer.pat) else {
                    continue;
                };
                let Some(init) = &buffer.init else {
                    continue;
                };
                if !buffer.attrs.is_empty()
                    || init.diverge.is_some()
                    || propagated_serializer(&init.expr).is_none()
                {
                    continue;
                }
                (Some((bytes, &*init.expr)), rest)
            } else {
                (None, &block.stmts[start..])
            };
            let [Stmt::Local(hasher), rest @ ..] = rest else {
                continue;
            };
            let syn::Pat::Ident(binding) = &hasher.pat else {
                continue;
            };
            let Some(constructor) = &hasher.init else {
                continue;
            };
            if !hasher.attrs.is_empty()
                || binding.mutability.is_none()
                || binding.by_ref.is_some()
                || binding.subpat.is_some()
                || !binding.attrs.is_empty()
                || buffer.is_some_and(|(bytes, _)| &binding.ident == bytes)
                || constructor.diverge.is_some()
                || !matches!(&*constructor.expr, Expr::Call(call)
                    if call.attrs.is_empty() && call.args.is_empty()
                        && matches!(&*call.func, Expr::Path(path)
                            if path.qself.is_none() && path_matches(&path.path, &["Sha256::new"])
                            && path.path.segments.iter().all(|part| matches!(part.arguments, PathArguments::None))))
                || !finalized_tail(tail, &binding.ident)
            {
                continue;
            }
            let Some((sink, arg)) = update_argument(&rest[prefix_count], &binding.ident) else {
                continue;
            };
            let prefix = if prefix_count == 1 {
                let Some((call, arg)) = update_argument(&rest[0], &binding.ident) else {
                    continue;
                };
                if buffer.is_some_and(|(bytes, _)| local_path_name(arg) == Some(bytes))
                    || local_path_name(arg) == Some(&binding.ident)
                    || !byte_prefix(arg, file, sig, &block.stmts[..start], outer)
                {
                    continue;
                }
                Some(call)
            } else {
                None
            };
            if let Some((bytes, origin)) = buffer {
                if local_path_name(arg) != Some(bytes) {
                    continue;
                }
                return Some(StatefulUpdate::Named(JsonCandidate {
                    root: block,
                    sink,
                    origin: strip_parens(origin),
                    kind: JsonUse::Stateful {
                        constructor: &constructor.expr,
                        prefix,
                    },
                }));
            }
            if let Some(serializer) = propagated_serializer(arg) {
                return Some(StatefulUpdate::Inline(serializer.span().start().line));
            }
        }
    }
    None
}

// Pages browser intent fingerprints first bind the digest and format it
// in the adjacent return. A direct move of a propagated JSON local is
// checked by the same origin query; no arbitrary intermediate call/tail.
fn named_digest_candidate(block: &Block, imported: bool) -> Option<JsonCandidate<'_>> {
    let [
        ..,
        Stmt::Local(buffer),
        Stmt::Local(digest),
        Stmt::Expr(tail, semi),
    ] = block.stmts.as_slice()
    else {
        return None;
    };
    if !buffer.attrs.is_empty()
        || !digest.attrs.is_empty()
        || (semi.is_some() && !matches!(strip_parens(tail), Expr::Return(_)))
        || block.stmts.iter().any(|stmt| matches!(stmt, Stmt::Item(_)))
    {
        return None;
    }
    let bytes = plain_binding(&buffer.pat)?;
    let hash = plain_binding(&digest.pat)?;
    if bytes == hash || bytes.to_string().starts_with("r#") || hash.to_string().starts_with("r#") {
        return None;
    }
    let origin = buffer.init.as_ref()?;
    let init = digest.init.as_ref()?;
    if origin.diverge.is_some() || init.diverge.is_some() {
        return None;
    }
    let serializer = propagated_serializer(&origin.expr)?;
    let sink = strip_parens(&init.expr);
    let arg = call_argument(sink, &["sha2::Sha256::digest"]).or_else(|| {
        imported
            .then(|| call_argument(sink, &["Sha256::digest"]))
            .flatten()
    })?;
    if local_path_name(arg) != Some(bytes) {
        return None;
    }
    digest_tail(
        tail,
        imported,
        DigestEnd::Digest(hash, serializer.span().start().line),
        8,
    )?;
    Some(JsonCandidate {
        root: block,
        sink,
        origin: strip_parens(&origin.expr),
        kind: JsonUse::NamedDigest,
    })
}

// Match only a private, unconditional file-root helper with the exact
// borrowed byte-slice -> digest -> lowercase hexadecimal body. No name
// heuristic, arbitrary closure, extra statement or transitive call.
fn digest_helper(item: &syn::ItemFn, imported: bool) -> Option<String> {
    let sig = &item.sig;
    if !item.attrs.is_empty()
        || !matches!(item.vis, syn::Visibility::Inherited)
        || sig.asyncness.is_some()
        || !matches!(sig.safety, syn::Safety::Default)
        || sig.abi.is_some()
        || sig.variadic.is_some()
        || sig.constness.is_some()
        || !sig.generics.params.is_empty()
        || sig.generics.where_clause.is_some()
        || sig.inputs.len() != 1
        || !matches!(&sig.output, syn::ReturnType::Type(_, ty)
            if matches!(&**ty, syn::Type::Path(path) if path.qself.is_none() && path.path.is_ident("String")))
    {
        return None;
    }
    let syn::FnArg::Typed(arg) = sig.inputs.first()? else {
        return None;
    };
    let parameter = plain_binding(&arg.pat)?;
    if !arg.attrs.is_empty()
        || !matches!(&*arg.ty, syn::Type::Reference(reference)
            if reference.mutability.is_none()
                && matches!(&*reference.elem, syn::Type::Slice(slice)
                    if matches!(&*slice.elem, syn::Type::Path(path)
                        if path.qself.is_none() && path.path.is_ident("u8"))))
    {
        return None;
    }
    let [Stmt::Expr(tail, None)] = item.block.stmts.as_slice() else {
        return None;
    };
    let digest = if let Some(digest) = call_argument(tail, &["hex::encode"]) {
        digest
    } else {
        let Expr::MethodCall(collect) = strip_parens(tail) else {
            return None;
        };
        let Expr::MethodCall(map) = strip_parens(&collect.receiver) else {
            return None;
        };
        let Expr::MethodCall(iter) = strip_parens(&map.receiver) else {
            return None;
        };
        if collect.method != "collect"
            || !collect.args.is_empty()
            || collect.turbofish.is_some()
            || !collect.attrs.is_empty()
            || map.method != "map"
            || map.args.len() != 1
            || map.turbofish.is_some()
            || !map.attrs.is_empty()
            || iter.method != "iter"
            || !iter.args.is_empty()
            || iter.turbofish.is_some()
            || !iter.attrs.is_empty()
        {
            return None;
        }
        let Expr::Closure(closure) = strip_parens(map.args.first()?) else {
            return None;
        };
        if !closure.attrs.is_empty() || closure.asyncness.is_some() || closure.inputs.len() != 1 {
            return None;
        }
        let byte = plain_binding(closure.inputs.first()?)?;
        let Expr::Macro(format) = strip_parens(&closure.body) else {
            return None;
        };
        if !format.attrs.is_empty()
            || !path_matches(
                &format.mac.path,
                &["format", "std::format", "alloc::format"],
            )
            || !bounded_tokens(format.mac.tokens.clone(), &mut 8)
        {
            return None;
        }
        let literal = syn::parse2::<syn::LitStr>(format.mac.tokens.clone()).ok()?;
        if literal.value() != format!("{{{byte}:02x}}") {
            return None;
        }
        &iter.receiver
    };
    let argument = call_argument(digest, &["sha2::Sha256::digest"]).or_else(|| {
        imported
            .then(|| call_argument(digest, &["Sha256::digest"]))
            .flatten()
    })?;
    (local_path_name(argument) == Some(parameter)).then(|| sig.ident.to_string())
}

fn local_digest_candidate<'a>(
    block: &'a Block,
    sig: &syn::Signature,
    outer: Option<&Generics>,
    helpers: &std::collections::BTreeSet<String>,
) -> Option<JsonCandidate<'a>> {
    let [.., Stmt::Local(buffer), Stmt::Expr(tail, None)] = block.stmts.as_slice() else {
        return None;
    };
    if !buffer.attrs.is_empty()
        || conditional_expression(tail)
        || block.stmts.iter().any(|stmt| matches!(stmt, Stmt::Item(_)))
    {
        return None;
    }
    let bytes = plain_binding(&buffer.pat)?;
    let origin = buffer.init.as_ref()?;
    if origin.diverge.is_some() || propagated_serializer(&origin.expr).is_none() {
        return None;
    }
    let sink = strip_parens(call_argument(tail, &["Ok", "Result::Ok"])?);
    let Expr::Call(call) = sink else { return None };
    let name = local_path_name(&call.func)?.to_string();
    if !helpers.contains(&name)
        || generic_shadow(&sig.generics, &[&name])
        || outer.is_some_and(|generics| generic_shadow(generics, &[&name]))
        || !call.attrs.is_empty()
        || call.args.len() != 1
    {
        return None;
    }
    let Expr::Reference(reference) = strip_parens(call.args.first()?) else {
        return None;
    };
    if !reference.attrs.is_empty()
        || reference.mutability.is_some()
        || local_path_name(&reference.expr) != Some(bytes)
    {
        return None;
    }
    Some(JsonCandidate {
        root: block,
        sink,
        origin: strip_parens(&origin.expr),
        kind: JsonUse::LocalDigestHelper,
    })
}

// Historical Fly baseline/snapshot code replaced serialization failure with
// empty bytes and returned an ordinary fingerprint. Unlike a best-effort
// Option conversion, the failure has become indistinguishable from success.
fn defaulted_json_bytes(expr: &Expr) -> Option<&Expr> {
    let Expr::MethodCall(fallback) = strip_parens(expr) else {
        return None;
    };
    if conditional_expression(expr)
        || !fallback.attrs.is_empty()
        || fallback.method != "unwrap_or_default"
        || fallback.turbofish.is_some()
        || !fallback.args.is_empty()
        || call_argument(&fallback.receiver, &["serde_json::to_vec"]).is_none()
    {
        return None;
    }
    Some(strip_parens(&fallback.receiver))
}

fn fingerprint_candidate(block: &Block) -> Option<JsonCandidate<'_>> {
    let [.., Stmt::Local(bytes), Stmt::Expr(tail, None)] = block.stmts.as_slice() else {
        return None;
    };
    if !bytes.attrs.is_empty()
        || conditional_expression(tail)
        || block.stmts.iter().any(|stmt| matches!(stmt, Stmt::Item(_)))
    {
        return None;
    }
    let binding = plain_binding(&bytes.pat)?;
    let init = bytes.init.as_ref()?;
    if init.diverge.is_some() || defaulted_json_bytes(&init.expr).is_none() {
        return None;
    }
    let Expr::MethodCall(hex) = strip_parens(tail) else {
        return None;
    };
    if !hex.attrs.is_empty()
        || hex.method != "hex"
        || hex.turbofish.is_some()
        || !hex.args.is_empty()
    {
        return None;
    }
    let sink = strip_parens(&hex.receiver);
    let arg = call_argument(sink, &["ProjectHash::from_bytes"])?;
    let Expr::Reference(reference) = strip_parens(arg) else {
        return None;
    };
    if !reference.attrs.is_empty()
        || reference.mutability.is_some()
        || local_path_name(&reference.expr) != Some(binding)
    {
        return None;
    }
    Some(JsonCandidate {
        root: block,
        sink,
        origin: strip_parens(&init.expr),
        kind: JsonUse::DefaultedFingerprint,
    })
}

#[derive(Default)]
pub(super) struct JsonFindings {
    pub(super) direct_digests: Vec<usize>,
    pub(super) inline_stateful: Vec<usize>,
    pub(super) named_digests: Vec<usize>,
    pub(super) local_digests: Vec<usize>,
    pub(super) stateful: Vec<usize>,
    pub(super) fingerprints: Vec<usize>,
    pub(super) counts: Vec<(usize, Encoding)>,
    pub(super) cast_guards: Vec<(usize, Encoding)>,
}

// All rule-owned shapes share one selected-root discovery and bounded
// analysis pass, even when a file contains multiple families.
fn flow_findings(file: &syn::File, candidates: &[JsonCandidate<'_>]) -> JsonFindings {
    if candidates.is_empty() {
        return JsonFindings::default();
    }
    let mut root_ids = std::collections::BTreeSet::new();
    let roots: Vec<_> = candidates
        .iter()
        .filter_map(|candidate| {
            root_ids
                .insert(std::ptr::from_ref(candidate.root))
                .then_some(candidate.root)
        })
        .collect();
    let by_sink: std::collections::BTreeMap<_, _> = candidates
        .iter()
        .map(|candidate| (std::ptr::from_ref(candidate.sink), candidate))
        .collect();
    let accounted: Vec<_> = candidates
        .iter()
        .flat_map(|candidate| match candidate.kind {
            JsonUse::Stateful {
                constructor,
                prefix,
            } => [Some(constructor), prefix],
            JsonUse::NamedDigest
            | JsonUse::LocalDigestHelper
            | JsonUse::DefaultedFingerprint
            | JsonUse::CheckedCount
            | JsonUse::CastGuard => [None, None],
        })
        .flatten()
        .collect();
    let mut findings = JsonFindings::default();
    crate::dataflow::visit_single_use_call_origins(
        file,
        Some(&roots),
        |expr| {
            let candidate = by_sink.get(&std::ptr::from_ref(expr))?;
            let operand = match candidate.kind {
                JsonUse::Stateful { .. } => {
                    let Expr::MethodCall(call) = expr else {
                        return None;
                    };
                    call.args.first()
                }
                JsonUse::NamedDigest => {
                    call_argument(expr, &["Sha256::digest", "sha2::Sha256::digest"])
                }
                JsonUse::LocalDigestHelper => {
                    let Expr::Call(call) = expr else { return None };
                    call.args.first()
                }
                JsonUse::DefaultedFingerprint => call_argument(expr, &["ProjectHash::from_bytes"]),
                JsonUse::CheckedCount | JsonUse::CastGuard => {
                    let Expr::MethodCall(call) = expr else {
                        return None;
                    };
                    Some(&*call.receiver)
                }
            }?;
            Some(if matches!(candidate.kind, JsonUse::LocalDigestHelper) {
                crate::dataflow::SingleUseOperand::unbound_call(operand)
            } else {
                crate::dataflow::SingleUseOperand::direct(operand)
            })
        },
        |expr| {
            json_size::propagated_encoding(expr).is_some() || defaulted_json_bytes(expr).is_some()
        },
        &accounted,
        |sink, origin| {
            let Some(candidate) = by_sink.get(&std::ptr::from_ref(sink)) else {
                return;
            };
            if !std::ptr::eq(candidate.origin, origin) {
                return;
            }
            match candidate.kind {
                JsonUse::Stateful { .. } => {
                    if let Some(serializer) = propagated_serializer(origin) {
                        findings.stateful.push(serializer.span().start().line);
                    }
                }
                JsonUse::NamedDigest | JsonUse::LocalDigestHelper => {
                    if let Some(serializer) = propagated_serializer(origin) {
                        let target = if matches!(candidate.kind, JsonUse::NamedDigest) {
                            &mut findings.named_digests
                        } else {
                            &mut findings.local_digests
                        };
                        target.push(serializer.span().start().line);
                    }
                }
                JsonUse::DefaultedFingerprint => {
                    if let Some(serializer) = defaulted_json_bytes(origin) {
                        findings.fingerprints.push(serializer.span().start().line);
                    }
                }
                JsonUse::CheckedCount | JsonUse::CastGuard => {
                    if let Some((serializer, encoding)) = json_size::propagated_encoding(origin) {
                        let target = if matches!(candidate.kind, JsonUse::CheckedCount) {
                            &mut findings.counts
                        } else {
                            &mut findings.cast_guards
                        };
                        target.push((serializer.span().start().line, encoding));
                    }
                }
            }
        },
    );
    findings
}

// The checked-size witnesses occur in a direct function body and a direct
// for-loop body. Do not cross nested execution roots. Candidate admission
// and the common query retain a fixed file and lexical-suffix budget.
fn count_candidates<'a>(
    root: &'a Block,
    candidates: &mut JsonCandidates<'a>,
    checked: bool,
    cast_guard: bool,
) {
    if candidates.is_full()
        || root.stmts.len() > 256
        || root.stmts.iter().any(|stmt| matches!(stmt, Stmt::Item(_)))
    {
        return;
    }
    for block in std::iter::once(root).chain(root.stmts.iter().filter_map(|stmt| {
        let Stmt::Expr(Expr::ForLoop(loop_), _) = stmt else {
            return None;
        };
        (!conditional_attributes(&loop_.attrs)).then_some(&loop_.body)
    })) {
        if block.stmts.len() > 256 || block.stmts.iter().any(|stmt| matches!(stmt, Stmt::Item(_))) {
            continue;
        }
        for index in 0..block.stmts.len() {
            if candidates.is_full() {
                return;
            }
            let candidate = checked
                .then(|| json_size::checked_count_candidate(block, index))
                .flatten()
                .map(|(origin, sink)| (origin, sink, JsonUse::CheckedCount))
                .or_else(|| {
                    cast_guard
                        .then(|| json_size::cast_guard_candidate(block, index))
                        .flatten()
                        .map(|(origin, sink)| (origin, sink, JsonUse::CastGuard))
                });
            if let Some((origin, sink, kind)) = candidate {
                candidates.push(JsonCandidate {
                    root,
                    sink,
                    origin,
                    kind,
                });
            }
        }
    }
}

pub(super) fn scan<'ast>(
    file: &'ast syn::File,
    lines: &[crate::source::SourceLine<'_>],
) -> JsonFindings {
    let has_vec = lines.iter().any(|line| line.syntax.contains("to_vec"));
    let has_string = lines
        .iter()
        .any(|line| line.syntax.contains("serde_json::to_string"));
    if is_test_item(&file.attrs) || (!has_vec && !has_string) {
        return JsonFindings::default();
    }
    let sha_enabled = has_vec
        && lines.iter().any(|line| line.syntax.contains("Sha256"))
        && !file
            .items
            .iter()
            .any(|item| matches!(item, Item::Mod(module) if module.ident == "sha2"));
    let fingerprint_enabled = has_vec && lines.iter().any(|line| line.syntax.contains("ProjectHash"))
        && lines.iter().any(|line| line.syntax.contains("unwrap_or_default"))
        && !file.items.iter().any(|item| matches!(item, Item::Mod(module) if module.ident == "fly"))
        && file.items.iter().any(|item| matches!(item, Item::Use(item) if item.attrs.is_empty()
            && (root_import(&item.tree, "crate", "ProjectHash") || root_import(&item.tree, "fly", "ProjectHash"))));
    let count_enabled = (has_string
        || lines
            .iter()
            .any(|line| line.syntax.contains("serde_json::to_vec")))
        && lines
            .iter()
            .any(|line| line.syntax.contains("u64::try_from"))
        && lines.iter().any(|line| line.syntax.contains("len"));
    let cast_guard_enabled = (has_string
        || lines
            .iter()
            .any(|line| line.syntax.contains("serde_json::to_vec")))
        && lines.iter().any(|line| line.syntax.contains("u64"))
        && lines.iter().any(|line| line.syntax.contains("as"))
        && lines.iter().any(|line| line.syntax.contains("len"))
        && !file
            .items
            .iter()
            .any(|item| matches!(item, Item::Mod(module) if module.ident == "serde_json"));
    if !sha_enabled && !fingerprint_enabled && !count_enabled && !cast_guard_enabled {
        return JsonFindings::default();
    }
    let imported = file.items.iter().any(|item| matches!(item, Item::Use(item) if item.attrs.is_empty() && sha256_import(&item.tree)));
    let helpers = if sha_enabled {
        file.items
            .iter()
            .filter_map(|item| match item {
                Item::Fn(function) => digest_helper(function, imported),
                _ => None,
            })
            .take(65)
            .collect::<std::collections::BTreeSet<_>>()
    } else {
        std::collections::BTreeSet::new()
    };
    let mut direct_digests = Vec::new();
    let mut inline_stateful = Vec::new();
    let mut candidates = JsonCandidates::default();
    let mut visit_root = |sig: &syn::Signature, block: &'ast Block, outer: Option<&Generics>| {
        let unshadowed = |names: &[&str]| {
            !generic_shadow(&sig.generics, names)
                && outer.is_none_or(|generics| !generic_shadow(generics, names))
        };
        if sha_enabled && unshadowed(&["Sha256", "sha2"]) {
            direct_digests.extend(root_body(block, imported));
            if imported && let Some(candidate) = stateful_candidate(file, sig, block, outer) {
                match candidate {
                    StatefulUpdate::Inline(line) => inline_stateful.push(line),
                    StatefulUpdate::Named(candidate) => candidates.push(candidate),
                }
            }
            if !candidates.is_full()
                && let Some(candidate) = named_digest_candidate(block, imported)
            {
                candidates.push(candidate);
            }
            if !candidates.is_full()
                && !helpers.is_empty()
                && helpers.len() <= 64
                && let Some(candidate) = local_digest_candidate(block, sig, outer, &helpers)
            {
                candidates.push(candidate);
            }
        }
        if !candidates.is_full()
            && fingerprint_enabled
            && unshadowed(&["ProjectHash", "fly"])
            && let Some(candidate) = fingerprint_candidate(block)
        {
            candidates.push(candidate);
        }
        if (count_enabled || cast_guard_enabled) && unshadowed(&["u64", "serde_json"]) {
            count_candidates(block, &mut candidates, count_enabled, cast_guard_enabled);
        }
    };
    let supported =
        |attrs: &[syn::Attribute]| !is_test_item(attrs) && !conditional_attributes(attrs);
    for item in &file.items {
        match item {
            Item::Fn(function) if supported(&function.attrs) => {
                visit_root(&function.sig, &function.block, None);
            }
            Item::Impl(implementation) if supported(&implementation.attrs) => {
                for member in &implementation.items {
                    if let syn::ImplItem::Fn(method) = member
                        && supported(&method.attrs)
                    {
                        visit_root(&method.sig, &method.block, Some(&implementation.generics));
                    }
                }
            }
            _ => {}
        }
    }
    let mut findings = flow_findings(file, &candidates.0);
    findings.direct_digests = direct_digests;
    findings.inline_stateful = inline_stateful;
    findings
}

#[cfg(test)]
mod flow_preview {
    use super::*;
    use crate::dataflow;
    use std::path::Path;

    fn owner_body<'a>(file: &'a syn::File, name: &str) -> &'a Block {
        file.items
            .iter()
            .find_map(|item| match item {
                Item::Fn(function) if function.sig.ident == name => Some(function.block.as_ref()),
                Item::Impl(implementation) => {
                    implementation.items.iter().find_map(|member| match member {
                        syn::ImplItem::Fn(method) if method.sig.ident == name => {
                            Some(&method.block)
                        }
                        _ => None,
                    })
                }
                _ => None,
            })
            .expect("owner body")
    }

    // Deliberately test-only owner evidence: select a specific non-conditional
    // method, explicit SHA-256 import, fresh constructor and a constant byte
    // prefix. Never blanket-exclude arbitrary intervening calls.
    fn observe(
        source: &str,
        name: &str,
        account_for_digest_calls: bool,
    ) -> (Vec<(usize, usize)>, bool) {
        let file = syn::parse_file(source).expect("valid source");
        assert!(
            file.items
                .iter()
                .any(|item| matches!(item, Item::Use(import)
            if import.attrs.is_empty() && sha256_import(&import.tree)))
        );
        let body = owner_body(&file, name);
        let mut accounted = Vec::new();
        let mut hasher = None;
        let mut buffer = None;
        let mut sink = None;
        for stmt in &body.stmts {
            match stmt {
                Stmt::Local(local) if local.attrs.is_empty() => {
                    let Some(init) = &local.init else {
                        continue;
                    };
                    let syn::Pat::Ident(binding) = &local.pat else {
                        continue;
                    };
                    if propagated_serializer(&init.expr).is_some() {
                        buffer = Some(&binding.ident);
                    }
                    if matches!(strip_parens(&init.expr), Expr::Call(call)
                        if call.attrs.is_empty() && call.args.is_empty()
                        && matches!(strip_parens(&call.func), Expr::Path(path)
                            if path.qself.is_none() && path_matches(&path.path, &["Sha256::new"])))
                    {
                        hasher = Some(&binding.ident);
                        accounted.push(init.expr.as_ref());
                    }
                }
                Stmt::Expr(expr @ Expr::MethodCall(call), Some(_))
                    if call.attrs.is_empty()
                        && call.method == "update"
                        && call.args.len() == 1
                        && local_path_name(&call.receiver) == hasher
                        && hasher.is_some() =>
                {
                    let argument = call.args.first().expect("one argument");
                    if local_path_name(argument) == buffer && buffer.is_some() {
                        sink = Some(expr);
                    } else if matches!(strip_parens(argument), Expr::Path(path)
                        if path.qself.is_none()
                            && path.path.get_ident().is_some_and(|name|
                                file.items.iter().any(|item| matches!(item,
                                    Item::Const(constant) if &constant.ident == name
                                    && constant.attrs.is_empty() && matches!(&*constant.expr,
                                        Expr::Lit(literal) if matches!(literal.lit, Lit::ByteStr(_)))))))
                    {
                        accounted.push(expr);
                    }
                }
                _ => {}
            }
        }
        let sink = sink.expect("selected stateful digest update");
        if !account_for_digest_calls {
            accounted.clear();
        }
        let select = |expr: &Expr| {
            // The identity below is only used as a comparison, never dereferenced.
            std::ptr::eq(expr, sink)
        };
        let mut pairs = Vec::new();
        let incomplete = dataflow::visit_single_use_call_origins(
            &file,
            None,
            |expr| {
                if !select(expr) {
                    return None;
                }
                let Expr::MethodCall(call) = expr else {
                    return None;
                };
                call.args.first().map(dataflow::SingleUseOperand::direct)
            },
            |expr| propagated_serializer(expr).is_some(),
            &accounted,
            |sink, origin| {
                pairs.push((origin.span().start().line, sink.span().start().line));
            },
        );
        (pairs, incomplete)
    }

    #[test]
    fn shared_flow_replays_stateful_json_digest_owner_shapes() {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        for (path, method) in [
            (
                "crates/utils/rustok-installer/src/receipt.rs",
                "checksum_json",
            ),
            (
                "crates/workers/rustok-sandbox/src/harness.rs",
                "canonical_digest",
            ),
        ] {
            let source = std::fs::read_to_string(workspace.join(path)).expect("owner source");
            let (pairs, incomplete) = observe(&source, method, true);
            assert!(!incomplete, "{path}: unexpected incomplete flow");
            assert_eq!(pairs.len(), 1, "{path}: {pairs:?}, incomplete {incomplete}");
            let (without, incomplete) = observe(&source, method, false);
            assert!(without.is_empty() && incomplete, "{path}: {without:?}");
            let findings = crate::scan_source(Path::new(path), &source);
            assert!(
                findings.iter().any(
                    |finding| finding.pattern_id == "P-RUST-INTERMEDIATE-COLLECT"
                        && finding.line == pairs[0].0
                        && finding.message.contains("stateful SHA-256")
                ),
                "{path}: {findings:?}"
            );
        }
    }

    #[test]
    fn shared_flow_digest_retains_uncertainty_and_reuse_boundaries() {
        let source = r#"use sha2::{Digest, Sha256};
fn digest(value: &Value) -> Result<String, Error> {
    let bytes = serde_json::to_vec(value)?;
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    Ok(hex::encode(hasher.finalize()))
}
"#;
        assert_eq!(observe(source, "digest", true).0, [(3, 5)]);
        assert!(observe(source, "digest", false).0.is_empty());
        let conditional = source.replace("fn digest", "#[cfg(feature = \"optional\")]\nfn digest");
        assert!(observe(&conditional, "digest", true).0.is_empty());
        let reassigned = source.replace("let bytes =", "let mut bytes =").replace(
            "    hasher.update(bytes);",
            "    if change { bytes = other(); }\n    hasher.update(bytes);",
        );
        assert!(observe(&reassigned, "digest", true).0.is_empty());
        let file = syn::parse_file(source).expect("parse budget fixture");
        let block = owner_body(&file, "digest");
        let Stmt::Local(local) = &block.stmts[1] else {
            panic!("constructor")
        };
        let expr = local.init.as_ref().expect("constructor init").expr.as_ref();
        assert!(dataflow::visit_single_use_call_origins(
            &file,
            None,
            |_| None,
            |_| true,
            &[expr; 129],
            |_, _| panic!("over-budget query cannot emit")
        ));
        for barrier in [
            "    unrelated();",
            "    audit(&bytes);",
            "    observe!(bytes);",
            "    let bytes = other();",
        ] {
            let changed = source.replace(
                "    hasher.update(bytes);",
                &format!("{barrier}\n    hasher.update(bytes);"),
            );
            assert!(observe(&changed, "digest", true).0.is_empty(), "{barrier}");
        }
    }
}
