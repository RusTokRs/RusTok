//! Test-only provenance for a retained backend's generation-fenced read.

use std::{ops::Range, path::Path};

use syn::{Expr, ExprMethodCall, Ident, Member, Pat, spanned::Spanned};

use crate::dataflow::{self, SourceMap};

#[derive(Debug, PartialEq, Eq)]
struct RecheckedRead {
    capture: Range<usize>,
    read: Range<usize>,
    check: Range<usize>,
    conditional: bool,
}

fn peel(mut expr: &Expr) -> Option<&Expr> {
    for _ in 0..128 {
        match expr {
            Expr::Paren(value) if value.attrs.is_empty() => expr = &value.expr,
            Expr::Group(value) if value.attrs.is_empty() => expr = &value.expr,
            _ => return Some(expr),
        }
    }
    None
}

fn name(expr: &Expr) -> Option<&Ident> {
    let Expr::Path(path) = peel(expr)? else {
        return None;
    };
    (path.qself.is_none() && path.attrs.is_empty())
        .then(|| path.path.get_ident())
        .flatten()
}

fn method<'a>(expr: &'a Expr, expected: &str) -> Option<&'a ExprMethodCall> {
    let Expr::MethodCall(call) = peel(expr)? else {
        return None;
    };
    (call.attrs.is_empty()
        && call.turbofish.is_none()
        && call.method == expected
        && call.args.len() == 1)
        .then_some(call)
}

fn read_key(expr: &Expr) -> Option<&Expr> {
    let Expr::Await(awaited) = peel(expr)? else {
        return None;
    };
    if !awaited.attrs.is_empty() {
        return None;
    }
    let call = method(&awaited.base, "get")?;
    let Expr::Field(receiver) = peel(&call.receiver)? else {
        return None;
    };
    if !receiver.attrs.is_empty()
        || !matches!(&receiver.member, Member::Named(field) if field == "inner")
        || !name(&receiver.base).is_some_and(|base| base == "self")
    {
        return None;
    }
    let Expr::Reference(arg) = peel(call.args.first()?)? else {
        return None;
    };
    if !arg.attrs.is_empty() || arg.mutability.is_some() {
        return None;
    }
    name(&arg.expr)?;
    Some(&arg.expr)
}

fn check_token(expr: &Expr) -> Option<&Expr> {
    let call = method(expr, "snapshot_is_current")?;
    if !name(&call.receiver).is_some_and(|receiver| receiver == "self") {
        return None;
    }
    let arg = call.args.first()?;
    name(arg)?;
    Some(arg)
}

fn captured_slots(local: &syn::Local, key: &Expr, token: &Expr) -> bool {
    let tuple_ident = |pat: &Pat, expr: &Expr| {
        matches!(pat, Pat::Ident(ident)
        if ident.attrs.is_empty() && ident.by_ref.is_none() && ident.subpat.is_none()
            && name(expr) == Some(&ident.ident))
    };
    let Pat::Tuple(tuple) = &local.pat else {
        return false;
    };
    let mut slots = tuple.elems.iter();
    let (Some(left), Some(right), None) = (slots.next(), slots.next(), slots.next()) else {
        return false;
    };
    if !local.attrs.is_empty()
        || !tuple.attrs.is_empty()
        || !tuple_ident(left, token)
        || !tuple_ident(right, key)
    {
        return false;
    }
    let Some(init) = local.init.as_ref().filter(|init| init.diverge.is_none()) else {
        return false;
    };
    let Some(Expr::Try(tried)) = peel(&init.expr) else {
        return false;
    };
    tried.attrs.is_empty()
        && method(&tried.expr, "key_snapshot")
            .is_some_and(|call| name(&call.receiver).is_some_and(|receiver| receiver == "self"))
}

fn observe(path: &Path, original: &str) -> (Vec<RecheckedRead>, bool) {
    let Ok(file) = syn::parse_file(original) else {
        return (Vec::new(), true);
    };
    let Some(map) = SourceMap::new(original, &file) else {
        return (Vec::new(), true);
    };
    let observed = super::parity_preview::Observed::scan(path, original);
    let starts: Vec<_> = std::iter::once(0)
        .chain(original.match_indices('\n').map(|(offset, _)| offset + 1))
        .collect();
    let mut incomplete = observed.parse_failed;
    let mut reads = Vec::new();
    let flow_incomplete = dataflow::visit_rechecked_cache_reads(
        &file,
        read_key,
        check_token,
        captured_slots,
        |capture, read, check, conditional| {
            let (Some(capture), Some(read), Some(check)) = (
                map.range(capture.span()),
                map.range(read.span()),
                map.range(check.span()),
            ) else {
                incomplete = true;
                return;
            };
            let line = starts.partition_point(|start| *start <= check.start);
            if observed.ast.contains(&line) {
                reads.push(RecheckedRead {
                    capture,
                    read,
                    check,
                    conditional,
                });
            }
        },
    );
    reads.sort_by_key(|read| {
        (
            read.read.start,
            read.capture.start,
            read.check.start,
            read.conditional,
        )
    });
    reads.dedup();
    (reads, incomplete || flow_incomplete)
}

const LOCALE_CACHE_OWNER: &str = "apps/server/src/middleware/locale.rs";

// The LocalCache port returns Option<V>; this adapter is limited to the
// explicitly selected locale owner and its LocalCache field. It does not
// resolve arbitrary .filter methods or run closure bodies in the CFG.
fn locale_get(file: &syn::File) -> Option<(&syn::ImplItemFn, &syn::Type)> {
    use syn::{ImplItem, Item, Type, UseTree};

    let imports_local_cache = file.items.iter().any(|item| {
        matches!(item,
        Item::Use(item) if item.attrs.is_empty() && matches!(&item.tree,
            UseTree::Path(path) if path.ident == "rustok_cache"
                && matches!(path.tree.as_ref(), UseTree::Name(name) if name.ident == "LocalCache")))
    });
    if !imports_local_cache {
        return None;
    }
    let mut owners = file.items.iter().filter_map(|item| {
        let Item::Struct(item) = item else {
            return None;
        };
        (item.ident == "TenantLocaleCache").then_some(item)
    });
    let owner = owners.next()?;
    if owners.next().is_some()
        || !owner
            .attrs
            .iter()
            .all(|attr| attr.path().is_ident("derive"))
    {
        return None;
    }
    let cache = owner.fields.iter().find(|field| {
        field.attrs.is_empty()
            && field.ident.as_ref().is_some_and(|ident| ident == "cache")
            && matches!(&field.ty, Type::Path(ty) if ty.qself.is_none()
                && ty.path.leading_colon.is_none() && ty.path.segments.len() == 1
                && ty.path.segments[0].ident == "LocalCache")
    })?;
    let mut methods = file
        .items
        .iter()
        .filter_map(|item| {
            let Item::Impl(item) = item else {
                return None;
            };
            if item.trait_.is_some() || !item.attrs.is_empty() {
                return None;
            }
            let Type::Path(ty) = item.self_ty.as_ref() else {
                return None;
            };
            (ty.qself.is_none() && ty.path.is_ident("TenantLocaleCache")).then_some(item)
        })
        .flat_map(|item| &item.items)
        .filter_map(|item| {
            let ImplItem::Fn(function) = item else {
                return None;
            };
            (function.sig.ident == "get"
                && function.sig.asyncness.is_some()
                && !crate::syntax::is_test_item(&function.attrs))
            .then_some(function)
        });
    let method = methods.next()?;
    methods.next().is_none().then_some((method, &cache.ty))
}

// This is an explicit Copy control, not an inference about arbitrary
// types or aliases. The real owner currently stores Arc snapshots.
fn explicit_copy_test_shape(cache: &syn::Type, output: &syn::ReturnType) -> bool {
    use syn::{GenericArgument::Type as TypeArgument, PathArguments, ReturnType, Type};

    fn explicit_u64(ty: &Type) -> bool {
        let Type::Path(ty) = ty else {
            return false;
        };
        ty.qself.is_none()
            && ty.path.leading_colon.is_some()
            && ty.path.segments.len() == 3
            && ty
                .path
                .segments
                .iter()
                .zip(["core", "primitive", "u64"])
                .all(|(segment, name)| segment.ident == name && segment.arguments.is_empty())
    }

    let Type::Path(cache) = cache else {
        return false;
    };
    let Some(cache) = cache.path.segments.last() else {
        return false;
    };
    let PathArguments::AngleBracketed(cache_args) = &cache.arguments else {
        return false;
    };
    let mut args = cache_args.args.iter();
    let (Some(TypeArgument(_)), Some(TypeArgument(value)), None) =
        (args.next(), args.next(), args.next())
    else {
        return false;
    };
    if !explicit_u64(value) {
        return false;
    }

    let ReturnType::Type(_, output) = output else {
        return false;
    };
    let Type::Path(output) = output.as_ref() else {
        return false;
    };
    if output.qself.is_some()
        || output.path.leading_colon.is_none()
        || output.path.segments.len() != 3
    {
        return false;
    }
    let (core, option, result) = (
        &output.path.segments[0],
        &output.path.segments[1],
        &output.path.segments[2],
    );
    if core.ident != "core"
        || !core.arguments.is_empty()
        || option.ident != "option"
        || !option.arguments.is_empty()
        || result.ident != "Option"
    {
        return false;
    }
    let PathArguments::AngleBracketed(result_args) = &result.arguments else {
        return false;
    };
    result_args.args.len() == 1
        && matches!(result_args.args.first(), Some(TypeArgument(ty)) if explicit_u64(ty))
}

fn direct_binding(pattern: &Pat) -> Option<&Ident> {
    let Pat::Ident(value) = pattern else {
        return None;
    };
    (value.attrs.is_empty()
        && value.by_ref.is_none()
        && value.mutability.is_none()
        && value.subpat.is_none())
    .then_some(&value.ident)
}

fn self_call<'a>(expr: &'a Expr, expected: &str) -> Option<&'a ExprMethodCall> {
    let call = method(expr, expected)?;
    name(&call.receiver)
        .is_some_and(|receiver| receiver == "self")
        .then_some(call)
}

fn matching_tenant(expr: &Expr, tenant: &Ident) -> bool {
    self_call(expr, "tenant_version")
        .and_then(|call| call.args.first())
        .and_then(name)
        == Some(tenant)
}

fn version_binding<'a>(local: &'a syn::Local, tenant: &Ident) -> Option<&'a Ident> {
    let Pat::TupleStruct(pattern) = &local.pat else {
        return None;
    };
    if !local.attrs.is_empty()
        || !pattern.attrs.is_empty()
        || pattern.qself.is_some()
        || !pattern.path.is_ident("Some")
        || pattern.elems.len() != 1
    {
        return None;
    }
    let init = local.init.as_ref()?;
    if !matching_tenant(&init.expr, tenant) {
        return None;
    }
    let Expr::Block(reject) = peel(&init.diverge.as_ref()?.1)? else {
        return None;
    };
    let syn::Stmt::Expr(Expr::Return(exit), _) = reject.block.stmts.last()? else {
        return None;
    };
    if !reject.attrs.is_empty()
        || !exit.attrs.is_empty()
        || !exit
            .expr
            .as_deref()
            .and_then(name)
            .is_some_and(|ident| ident == "None")
    {
        return None;
    }
    direct_binding(pattern.elems.first()?)
}

fn clean_initializer(local: &syn::Local) -> Option<&Expr> {
    if !local.attrs.is_empty() {
        return None;
    }
    let init = local.init.as_ref().filter(|init| init.diverge.is_none())?;
    peel(&init.expr)
}

fn locale_read(expr: &Expr, tenant: &Ident, version: &Ident) -> bool {
    let Some(Expr::Await(awaited)) = peel(expr) else {
        return false;
    };
    let Some(call) = method(&awaited.base, "get") else {
        return false;
    };
    let Some(Expr::Field(receiver)) = peel(&call.receiver) else {
        return false;
    };
    if !awaited.attrs.is_empty()
        || !receiver.attrs.is_empty()
        || !matches!(&receiver.member, Member::Named(field) if field == "cache")
        || !name(&receiver.base).is_some_and(|ident| ident == "self")
    {
        return false;
    }
    let Some(Expr::Reference(key)) = call.args.first().and_then(peel) else {
        return false;
    };
    let Some(Expr::MethodCall(key_call)) = peel(&key.expr) else {
        return false;
    };
    if !key.attrs.is_empty()
        || key.mutability.is_some()
        || !key_call.attrs.is_empty()
        || key_call.turbofish.is_some()
        || key_call.method != "cache_key"
        || !name(&key_call.receiver).is_some_and(|ident| ident == "self")
    {
        return false;
    }
    let mut args = key_call.args.iter();
    args.next().and_then(name) == Some(tenant)
        && args.next().and_then(name) == Some(version)
        && args.next().is_none()
}

fn some_version(expr: &Expr, version: &Ident) -> bool {
    matches!(peel(expr), Some(Expr::Call(call))
        if call.attrs.is_empty() && name(&call.func).is_some_and(|ident| ident == "Some")
            && call.args.len() == 1 && call.args.first().and_then(name) == Some(version))
}

fn immediate_filter_check<'a>(
    expr: &'a Expr,
    cached: &Ident,
    tenant: &Ident,
    version: &Ident,
) -> Option<&'a Expr> {
    let filter = method(expr, "filter")?;
    if name(&filter.receiver) != Some(cached) {
        return None;
    }
    let Expr::Closure(closure) = peel(filter.args.first()?)? else {
        return None;
    };
    if !closure.attrs.is_empty()
        || closure.asyncness.is_some()
        || closure.capture.is_some()
        || closure.inputs.len() != 1
        || !matches!(closure.inputs.first(), Some(Pat::Wild(wild)) if wild.attrs.is_empty())
    {
        return None;
    }
    let compare = peel(&closure.body)?;
    let Expr::Binary(equal) = compare else {
        return None;
    };
    if !equal.attrs.is_empty() || !matches!(equal.op, syn::BinOp::Eq(_)) {
        return None;
    }
    ((matching_tenant(&equal.left, tenant) && some_version(&equal.right, version))
        || (matching_tenant(&equal.right, tenant) && some_version(&equal.left, version)))
    .then_some(compare)
}

struct LocaleFilterSite<'a> {
    capture: &'a syn::Local,
    read: &'a Expr,
    filter: &'a Expr,
    check: &'a Expr,
}

fn locale_filter_site<'a>(stmts: &'a [syn::Stmt], tenant: &Ident) -> Option<LocaleFilterSite<'a>> {
    let [
        syn::Stmt::Local(capture),
        syn::Stmt::Local(read),
        syn::Stmt::Local(filter),
    ] = stmts
    else {
        return None;
    };
    let version = version_binding(capture, tenant)?;
    let cached = direct_binding(&read.pat)?;
    // The following two initializers are adjacent. The single wildcard
    // closure has no declarations: both captures have the same visible
    // binders as the keyed read, and neither is shadowed by the read local.
    if version == tenant || cached == tenant || cached == version {
        return None;
    }
    let read = clean_initializer(read)?;
    if !locale_read(read, tenant, version) {
        return None;
    }
    let filter = clean_initializer(filter)?;
    let check = immediate_filter_check(filter, cached, tenant, version)?;
    Some(LocaleFilterSite {
        capture,
        read,
        filter,
        check,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum LocaleReturnOrigin {
    Filtered,
    BeforeFilter,
    Unassessed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReviewBlocker {
    UnknownOrigin,
    PartialObservation,
    ConditionalCompilation,
    CopyEvidenceMissing,
    EffectAfterFilter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LocaleReview {
    NotApplicable,
    Unassessed(ReviewBlocker),
    ReviewOriginalReturn,
}

#[derive(Debug, PartialEq, Eq)]
struct LocaleReturned {
    read: Range<usize>,
    filter: Range<usize>,
    exit: Range<usize>,
    origin: LocaleReturnOrigin,
    uncertain: bool,
    conditional: bool,
    clear_after_filter: bool,
    review: LocaleReview,
}

impl LocaleReturned {
    fn review(&self, explicit_copy: bool, incomplete: bool) -> LocaleReview {
        use LocaleReview::{NotApplicable, ReviewOriginalReturn, Unassessed};

        match self.origin {
            LocaleReturnOrigin::Filtered => NotApplicable,
            LocaleReturnOrigin::Unassessed => Unassessed(ReviewBlocker::UnknownOrigin),
            LocaleReturnOrigin::BeforeFilter if incomplete => {
                Unassessed(ReviewBlocker::PartialObservation)
            }
            LocaleReturnOrigin::BeforeFilter if self.conditional => {
                Unassessed(ReviewBlocker::ConditionalCompilation)
            }
            LocaleReturnOrigin::BeforeFilter if !explicit_copy => {
                Unassessed(ReviewBlocker::CopyEvidenceMissing)
            }
            LocaleReturnOrigin::BeforeFilter if !self.clear_after_filter => {
                Unassessed(ReviewBlocker::EffectAfterFilter)
            }
            // The exact adjacent, immediate Option filter receives a copy.
            // Effects at that selected call are not broad permission to
            // treat arbitrary calls or writes after it as transparent.
            LocaleReturnOrigin::BeforeFilter => ReviewOriginalReturn,
        }
    }
}

#[derive(Debug, Default)]
struct LocaleObservation {
    reads: Vec<RecheckedRead>,
    returns: Vec<LocaleReturned>,
    incomplete: bool,
}

fn observe_locale_filter(path: &Path, original: &str) -> LocaleObservation {
    if path != Path::new(LOCALE_CACHE_OWNER) {
        return LocaleObservation::default();
    }
    let Ok(file) = syn::parse_file(original) else {
        return LocaleObservation {
            incomplete: true,
            ..LocaleObservation::default()
        };
    };
    let Some(map) = SourceMap::new(original, &file) else {
        return LocaleObservation {
            incomplete: true,
            ..LocaleObservation::default()
        };
    };
    let Some((owner, cache)) = locale_get(&file) else {
        return LocaleObservation::default();
    };
    let explicit_copy = explicit_copy_test_shape(cache, &owner.sig.output);
    let mut args = owner.sig.inputs.iter();
    let (Some(syn::FnArg::Receiver(receiver)), Some(syn::FnArg::Typed(tenant)), None) =
        (args.next(), args.next(), args.next())
    else {
        return LocaleObservation::default();
    };
    if !receiver.attrs.is_empty()
        || !matches!(&receiver.kind, syn::ReceiverKind::Reference(_, _, None))
        || !tenant.attrs.is_empty()
    {
        return LocaleObservation::default();
    }
    let Some(tenant) = direct_binding(&tenant.pat) else {
        return LocaleObservation::default();
    };
    let sites: Vec<_> = owner
        .block
        .stmts
        .windows(3)
        .filter_map(|stmts| locale_filter_site(stmts, tenant))
        .collect();
    if sites.is_empty() {
        return LocaleObservation::default();
    }
    let filters: std::collections::BTreeSet<_> = sites
        .iter()
        .map(|site| std::ptr::from_ref(site.filter))
        .collect();
    let readings: std::collections::BTreeMap<_, _> = sites
        .iter()
        .enumerate()
        .map(|(index, site)| (std::ptr::from_ref(site.read), index))
        .collect();
    let observed = super::parity_preview::Observed::scan(path, original);
    let starts: Vec<_> = std::iter::once(0)
        .chain(original.match_indices('\n').map(|(offset, _)| offset + 1))
        .collect();
    let mut incomplete = observed.parse_failed;
    let mut reads = Vec::new();
    let mut attached = Vec::new();
    let flow_incomplete = dataflow::visit_named_call_origins(
        &file,
        |expr| {
            if !filters.contains(&std::ptr::from_ref(expr)) {
                return None;
            }
            method(expr, "filter").map(|call| call.receiver.as_ref())
        },
        |expr| readings.get(&std::ptr::from_ref(expr)).copied(),
        |call, _, index, conditional| {
            let site = &sites[index];
            if !std::ptr::eq(site.filter, call) {
                return;
            }
            let (Some(capture), Some(read), Some(check), Some(anchor)) = (
                map.range(site.capture.span()),
                map.range(site.read.span()),
                map.range(site.check.span()),
                map.range(call.span()),
            ) else {
                incomplete = true;
                return;
            };
            let line = starts.partition_point(|start| *start <= anchor.start);
            if observed.ast.contains(&line) {
                reads.push(RecheckedRead {
                    capture,
                    read,
                    check,
                    conditional,
                });
                attached.push((index, conditional));
            }
        },
    );
    reads.sort_by_key(|read| {
        (
            read.read.start,
            read.capture.start,
            read.check.start,
            read.conditional,
        )
    });
    reads.dedup();
    let mut returns = Vec::new();
    if !attached.is_empty() {
        let calls: Vec<_> = attached
            .iter()
            .map(|(index, _)| sites[*index].filter)
            .collect();
        let return_incomplete =
            dataflow::visit_returns_after_calls(&file, &calls, |index, returned| {
                let (site_index, filter_conditional) = attached[index];
                let site = &sites[site_index];
                let origin = match returned.initializer.and_then(peel) {
                    Some(initializer) if std::ptr::eq(initializer, site.filter) => {
                        LocaleReturnOrigin::Filtered
                    }
                    Some(initializer) if std::ptr::eq(initializer, site.read) => {
                        LocaleReturnOrigin::BeforeFilter
                    }
                    _ => LocaleReturnOrigin::Unassessed,
                };
                let (Some(read), Some(filter), Some(exit)) = (
                    map.range(site.read.span()),
                    map.range(site.filter.span()),
                    map.range(returned.exit.span()),
                ) else {
                    incomplete = true;
                    return;
                };
                let line = starts.partition_point(|start| *start <= exit.start);
                if observed.ast.contains(&line) {
                    incomplete |= origin == LocaleReturnOrigin::Unassessed;
                    returns.push(LocaleReturned {
                        read,
                        filter,
                        exit,
                        origin,
                        uncertain: returned.uncertain || origin == LocaleReturnOrigin::Unassessed,
                        conditional: filter_conditional || returned.conditional,
                        clear_after_filter: returned.clear_after_call,
                        review: LocaleReview::NotApplicable,
                    });
                }
            });
        incomplete |= return_incomplete;
    }
    returns.sort_by_key(|item| {
        (
            item.exit.start,
            item.filter.start,
            item.origin,
            item.uncertain,
            item.conditional,
        )
    });
    returns.dedup();
    let incomplete = incomplete || flow_incomplete;
    for returned in &mut returns {
        returned.review = returned.review(explicit_copy, incomplete);
    }
    LocaleObservation {
        reads,
        returns,
        incomplete,
    }
}

#[test]
fn locale_filter_observes_the_historical_immediate_option_filter() {
    let path = Path::new(LOCALE_CACHE_OWNER);
    // Relevant unmodified declaration and method from accepted revision
    // f0ba9d7; the live owner now uses SnapshotCache, not this LocalCache shape.
    let source = r#"use rustok_cache::LocalCache;
#[derive(Clone)]
struct TenantLocaleCache {
    cache: LocalCache<TenantLocaleCacheKey, Arc<TenantLocaleSnapshot>>,
    versions: TenantCacheVersions,
    hits: Arc<AtomicU64>,
    misses: Arc<AtomicU64>,
    db_queries: Arc<AtomicU64>,
    invalidations: Arc<AtomicU64>,
}
impl TenantLocaleCache {
    async fn get(&self, tenant_id: Uuid) -> Option<Arc<TenantLocaleSnapshot>> {
        let Some(version) = self.tenant_version(tenant_id) else {
            self.misses.fetch_add(1, Ordering::Relaxed);
            return None;
        };
        let cached = self.cache.get(&self.cache_key(tenant_id, version)).await;
        // An invalidation may have advanced the token while the cache lookup
        // was pending. A hit is only admissible under its original token.
        let cached = cached.filter(|_| self.tenant_version(tenant_id) == Some(version));
        if cached.is_some() {
            self.hits.fetch_add(1, Ordering::Relaxed);
        } else {
            self.misses.fetch_add(1, Ordering::Relaxed);
        }
        cached
    }
}
"#;
    let observed = observe_locale_filter(path, source);
    let [read] = observed.reads.as_slice() else {
        panic!("expected one locale read: {observed:?}");
    };
    assert!(
        source[read.capture.clone()]
            .starts_with("let Some(version) = self.tenant_version(tenant_id)")
    );
    assert_eq!(
        &source[read.read.clone()],
        "self.cache.get(&self.cache_key(tenant_id, version)).await"
    );
    assert_eq!(
        &source[read.check.clone()],
        "self.tenant_version(tenant_id) == Some(version)"
    );
    assert!(!read.conditional);
    let [returned] = observed.returns.as_slice() else {
        panic!("expected one returned value: {observed:?}");
    };
    assert_eq!(returned.origin, LocaleReturnOrigin::Filtered);
    assert_eq!(returned.review, LocaleReview::NotApplicable);
    assert_eq!(&source[returned.exit.clone()], "cached");
    // Report the static filter origin but retain unknown effects from the
    // intervening calls rather than certifying value preservation.
    assert!(returned.uncertain && !returned.conditional);

    // Keep the current owner in the control and explicitly acknowledge
    // that the narrower historical observer does not assess this shape.
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let current = std::fs::read_to_string(workspace.join(path)).expect("read locale cache owner");
    assert!(current.contains("cache: SnapshotCache<"));
    assert!(current.contains("async fn get_or_load_with"));
    let observed = observe_locale_filter(path, &current);
    assert!(observed.reads.is_empty() && observed.returns.is_empty());
    assert!(!observed.incomplete);
}

fn locale_fixture(recheck: &str) -> String {
    format!(
        r#"use rustok_cache::LocalCache;
struct TenantLocaleCache {{ cache: LocalCache<Key, Value> }}
impl TenantLocaleCache {{
    async fn get(&self, tenant: Tenant) -> Option<Value> {{
        let Some(version) = self.tenant_version(tenant) else {{ return None; }};
        let cached = self.cache.get(&self.cache_key(tenant, version)).await;
        {recheck}
        cached
    }}
}}"#
    )
}

#[test]
fn locale_filter_keeps_deferred_and_shadowed_checks_outside_the_owner_observation() {
    let path = Path::new(LOCALE_CACHE_OWNER);
    for recheck in [
        "let check = || self.tenant_version(tenant) == Some(version);",
        "let check = |_| self.tenant_version(tenant) == Some(version); let cached = cached.filter(check);",
        "let cached = cached.filter(|version| self.tenant_version(tenant) == Some(version));",
        "let cached = cached.filter(|_| self.tenant_version(other) == Some(version));",
        "let cached = cached.filter(|_| self.tenant_version(tenant) == Some(other));",
        "let version = other; let cached = cached.filter(|_| self.tenant_version(tenant) == Some(version));",
        "let cached = replacement; let cached = cached.filter(|_| self.tenant_version(tenant) == Some(version));",
        "let cached = cached.filter(|_| async { self.tenant_version(tenant) == Some(version) });",
    ] {
        let observed = observe_locale_filter(path, &locale_fixture(recheck));
        assert!(
            observed.reads.is_empty() && observed.returns.is_empty(),
            "{recheck}: {observed:?}"
        );
    }
}

#[test]
fn locale_filter_requires_the_local_cache_owner_and_marks_optional_methods() {
    let path = Path::new(LOCALE_CACHE_OWNER);
    let fixture = locale_fixture(
        "let cached = cached.filter(|_| Some(version) == self.tenant_version(tenant));",
    );
    assert_eq!(observe_locale_filter(path, &fixture).reads.len(), 1);
    let optional = fixture.replace("async fn get", "#[cfg(feature = \"locale\")] async fn get");
    let observed = observe_locale_filter(path, &optional);
    assert_eq!(observed.reads.len(), 1, "{observed:?}");
    assert_eq!(observed.returns.len(), 1, "{observed:?}");
    assert!(observed.reads[0].conditional && observed.returns[0].conditional);
    assert!(
        observe_locale_filter(Path::new("src/unrelated.rs"), &fixture)
            .reads
            .is_empty()
    );
    let custom = fixture.replace("use rustok_cache::LocalCache", "use other::LocalCache");
    assert!(observe_locale_filter(path, &custom).reads.is_empty());
    let unrelated = fixture.replace("cache_key(tenant, version)", "cache_key(other, version)");
    assert!(observe_locale_filter(path, &unrelated).reads.is_empty());
    assert!(observe_locale_filter(path, "fn broken(").incomplete);
}

#[test]
fn locale_filter_distinguishes_filtered_and_raw_returns_on_separate_paths() {
    let path = Path::new(LOCALE_CACHE_OWNER);
    // Option<u64> is Copy so both branches are legal value shapes; this
    // does not change the live owner Option<Arc<_>> check above.
    let fixture = locale_fixture(
        "let filtered = cached.filter(|_| self.tenant_version(tenant) == Some(version));
        if self.choose_filtered() { return filtered; }",
    )
    .replace("LocalCache<Key, Value>", "LocalCache<Key, u64>")
    .replace("Option<Value>", "Option<u64>");
    let observed = observe_locale_filter(path, &fixture);
    let [filtered, raw] = observed.returns.as_slice() else {
        panic!("expected both return paths: {observed:?}");
    };
    assert_eq!(filtered.origin, LocaleReturnOrigin::Filtered);
    assert_eq!(&fixture[filtered.exit.clone()], "return filtered");
    assert_eq!(raw.origin, LocaleReturnOrigin::BeforeFilter);
    assert_eq!(&fixture[raw.exit.clone()], "cached");
}

fn explicit_copy_fixture(recheck: &str) -> String {
    locale_fixture(recheck)
        .replace(
            "LocalCache<Key, Value>",
            "LocalCache<Key, ::core::primitive::u64>",
        )
        .replace(
            "Option<Value>",
            "::core::option::Option<::core::primitive::u64>",
        )
}

#[test]
fn locale_review_requires_an_explicit_copy_and_preserves_source_evidence() {
    let path = Path::new(LOCALE_CACHE_OWNER);
    let filter = "let filtered = cached.filter(|_| self.tenant_version(tenant) == Some(version));";
    let fixture = explicit_copy_fixture(filter);
    let observation = observe_locale_filter(path, &fixture);
    let [item] = observation.returns.as_slice() else {
        panic!("{observation:?}");
    };
    assert_eq!(
        item.review,
        LocaleReview::ReviewOriginalReturn,
        "{observation:?}"
    );
    assert!(item.uncertain && item.clear_after_filter);
    assert_eq!(
        &fixture[item.read.clone()],
        "self.cache.get(&self.cache_key(tenant, version)).await"
    );
    assert_eq!(
        &fixture[item.filter.clone()],
        "cached.filter(|_| self.tenant_version(tenant) == Some(version))"
    );
    assert_eq!(&fixture[item.exit.clone()], "cached");

    for unproven in [
        locale_fixture(filter),
        fixture.replace(
            "LocalCache<Key, ::core::primitive::u64>",
            "LocalCache<Key, u64>",
        ),
        fixture.replace(
            "::core::option::Option<::core::primitive::u64>",
            "Option<::core::primitive::u64>",
        ),
    ] {
        let observation = observe_locale_filter(path, &unproven);
        let [item] = observation.returns.as_slice() else {
            panic!("{observation:?}");
        };
        assert_eq!(item.origin, LocaleReturnOrigin::BeforeFilter);
        assert_eq!(
            item.review,
            LocaleReview::Unassessed(ReviewBlocker::CopyEvidenceMissing)
        );
    }
}

#[test]
fn locale_review_does_not_promote_opaque_or_conditional_paths() {
    let path = Path::new(LOCALE_CACHE_OWNER);
    let filter = "let filtered = cached.filter(|_| self.tenant_version(tenant) == Some(version));";
    for after in [
        "audit();",
        "refresh().await;",
        "if self.refresh_needed() {}",
        "self.counter.value = 1;",
    ] {
        let fixture = explicit_copy_fixture(&format!("{filter} {after}"));
        let observation = observe_locale_filter(path, &fixture);
        let [item] = observation.returns.as_slice() else {
            panic!("{after}: {observation:?}");
        };
        assert_eq!(item.origin, LocaleReturnOrigin::BeforeFilter, "{after}");
        assert_eq!(
            item.review,
            LocaleReview::Unassessed(ReviewBlocker::EffectAfterFilter),
            "{after}"
        );
    }
    let optional = explicit_copy_fixture(filter)
        .replace("async fn get", r#"#[cfg(feature = "locale")] async fn get"#);
    let observation = observe_locale_filter(path, &optional);
    let [item] = observation.returns.as_slice() else {
        panic!("{observation:?}");
    };
    assert_eq!(
        item.review,
        LocaleReview::Unassessed(ReviewBlocker::ConditionalCompilation)
    );

    let mixed = explicit_copy_fixture(&format!(
        "{filter} if self.replacement_needed() {{ return fallback(); }}"
    ));
    let observation = observe_locale_filter(path, &mixed);
    assert!(observation.incomplete, "{observation:?}");
    assert!(
        observation
            .returns
            .iter()
            .all(|item| item.review != LocaleReview::ReviewOriginalReturn)
    );
}

#[test]
fn locale_filter_keeps_replaced_and_indirect_returns_unassessed() {
    let path = Path::new(LOCALE_CACHE_OWNER);
    for after in [
        "let filtered = replacement; return filtered;",
        "filtered = replacement; return filtered;",
        "let copied = filtered; return copied;",
        "return transform(filtered);",
    ] {
        let fixture = locale_fixture(&format!(
            "let mut filtered = cached.filter(|_| self.tenant_version(tenant) == Some(version)); {after}"
        ));
        let observed = observe_locale_filter(path, &fixture);
        let [returned] = observed.returns.as_slice() else {
            panic!("{after}: {observed:?}");
        };
        assert_eq!(returned.origin, LocaleReturnOrigin::Unassessed, "{after}");
        assert!(returned.uncertain, "{after}");
    }
}

#[test]
fn locale_filter_does_not_import_returns_from_a_deferred_root() {
    let path = Path::new(LOCALE_CACHE_OWNER);
    let fixture = locale_fixture(
        "let filtered = cached.filter(|_| self.tenant_version(tenant) == Some(version)); let later = || { return cached; }; return filtered;",
    ).replace("LocalCache<Key, Value>", "LocalCache<Key, u64>").replace("Option<Value>", "Option<u64>");
    let observed = observe_locale_filter(path, &fixture);
    let [returned] = observed.returns.as_slice() else {
        panic!("unexpected deferred return: {observed:?}");
    };
    assert_eq!(returned.origin, LocaleReturnOrigin::Filtered);
    assert_eq!(&fixture[returned.exit.clone()], "return filtered");
}

#[test]
fn generation_read_observes_the_owner_backend_loop() {
    let relative = Path::new("crates/modules/rustok-cache/src/backend_generation.rs");
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let source = std::fs::read_to_string(workspace.join(relative)).expect("read owner backend");
    let (reads, _) = observe(relative, &source);
    let [read] = reads.as_slice() else {
        panic!("expected one owner read: {reads:?}");
    };
    assert_eq!(
        &source[read.capture.clone()],
        "let (snapshot, physical_key) = self.key_snapshot(key)?;"
    );
    assert_eq!(
        &source[read.read.clone()],
        "self.inner.get(&physical_key).await"
    );
    assert_eq!(
        &source[read.check.clone()],
        "self.snapshot_is_current(snapshot)"
    );
    assert!(!read.conditional);
}

#[test]
fn generation_read_rejects_replaced_tokens_foreign_keys_and_missing_dominance() {
    let path = Path::new("src/service.rs");
    let source = r#"impl Cache {
    async fn token(&self, key: Key, replacement: Snapshot) {
        let (mut version, physical) = self.key_snapshot(key)?;
        let hit = self.inner.get(&physical).await;
        version = replacement;
        if self.snapshot_is_current(version) { use_hit(hit); }
    }
    async fn sibling(&self, key: Key) {
        let (version, physical) = self.key_snapshot(key)?;
        let (other, second) = self.key_snapshot(key)?;
        let hit = self.inner.get(&second).await;
        if self.snapshot_is_current(version) { use_hit(hit); }
    }
    async fn swapped(&self, key: Key) {
        let (version, physical) = self.key_snapshot(key)?;
        let hit = self.inner.get(&version).await;
        if self.snapshot_is_current(physical) { use_hit(hit); }
    }
    async fn bypass(&self, key: Key, flag: bool) {
        let (version, physical) = self.key_snapshot(key)?;
        if flag { self.inner.get(&physical).await; }
        if self.snapshot_is_current(version) {}
    }
    async fn intervening(&self, key: Key) {
        let (version, physical) = self.key_snapshot(key)?;
        self.inner.get(&physical).await;
        inspect();
        if self.snapshot_is_current(version) {}
    }
    async fn aliased_key(&self, key: Key) {
        let (version, physical) = self.key_snapshot(key)?;
        let alias = physical;
        self.inner.get(&alias).await;
        if self.snapshot_is_current(version) {}
    }
    async fn check_before(&self, key: Key) {
        let (version, physical) = self.key_snapshot(key)?;
        if self.snapshot_is_current(version) {
            self.inner.get(&physical).await;
        }
    }
}"#;
    let (reads, _) = observe(path, source);
    assert!(reads.is_empty(), "{reads:?}");
}

#[test]
fn generation_read_preserves_cfg_scope_and_does_not_import_deferred_checks() {
    let source = r#"impl Cache {
    #[cfg(feature = "owned")]
    async fn conditional(&self, key: Key) {
        let (version, physical) = self.key_snapshot(key)?;
        self.inner.get(&physical).await;
        if self.snapshot_is_current(version) {}
    }
    async fn deferred(&self, key: Key) {
        let (version, physical) = self.key_snapshot(key)?;
        self.inner.get(&physical).await;
        let check = || { if self.snapshot_is_current(version) {} };
    }
}"#;
    let path = Path::new("src/service.rs");
    let (reads, _) = observe(path, source);
    assert_eq!(reads.len(), 1, "{reads:?}");
    assert!(reads[0].conditional);
    assert!(observe(Path::new("tests/service.rs"), source).0.is_empty());
    assert!(observe(path, "fn broken(").1);
}
