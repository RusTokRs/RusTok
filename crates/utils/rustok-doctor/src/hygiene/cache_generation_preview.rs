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
    let Expr::Path(path) = peel(expr)? else { return None; };
    (path.qself.is_none() && path.attrs.is_empty())
        .then(|| path.path.get_ident())
        .flatten()
}

fn method<'a>(expr: &'a Expr, expected: &str) -> Option<&'a ExprMethodCall> {
    let Expr::MethodCall(call) = peel(expr)? else { return None; };
    (call.attrs.is_empty() && call.turbofish.is_none()
        && call.method == expected && call.args.len() == 1).then_some(call)
}

fn read_key(expr: &Expr) -> Option<&Expr> {
    let Expr::Await(awaited) = peel(expr)? else { return None; };
    if !awaited.attrs.is_empty() { return None; }
    let call = method(&awaited.base, "get")?;
    let Expr::Field(receiver) = peel(&call.receiver)? else { return None; };
    if !receiver.attrs.is_empty() || !matches!(&receiver.member, Member::Named(field) if field == "inner")
        || !name(&receiver.base).is_some_and(|base| base == "self")
    {
        return None;
    }
    let Expr::Reference(arg) = peel(call.args.first()?)? else { return None; };
    if !arg.attrs.is_empty() || arg.mutability.is_some() { return None; }
    name(&arg.expr)?;
    Some(&arg.expr)
}

fn check_token(expr: &Expr) -> Option<&Expr> {
    let call = method(expr, "snapshot_is_current")?;
    if !name(&call.receiver).is_some_and(|receiver| receiver == "self") { return None; }
    let arg = call.args.first()?;
    name(arg)?;
    Some(arg)
}

fn captured_slots(local: &syn::Local, key: &Expr, token: &Expr) -> bool {
    let tuple_ident = |pat: &Pat, expr: &Expr| matches!(pat, Pat::Ident(ident)
        if ident.attrs.is_empty() && ident.by_ref.is_none() && ident.subpat.is_none()
            && name(expr) == Some(&ident.ident));
    let Pat::Tuple(tuple) = &local.pat else { return false; };
    let mut slots = tuple.elems.iter();
    let (Some(left), Some(right), None) = (slots.next(), slots.next(), slots.next()) else {
        return false;
    };
    if !local.attrs.is_empty() || !tuple.attrs.is_empty()
        || !tuple_ident(left, token) || !tuple_ident(right, key)
    {
        return false;
    }
    let Some(init) = local.init.as_ref().filter(|init| init.diverge.is_none()) else { return false; };
    let Some(Expr::Try(tried)) = peel(&init.expr) else { return false; };
    tried.attrs.is_empty() && method(&tried.expr, "key_snapshot").is_some_and(|call| {
        name(&call.receiver).is_some_and(|receiver| receiver == "self")
    })
}

fn observe(path: &Path, original: &str) -> (Vec<RecheckedRead>, bool) {
    let Ok(file) = syn::parse_file(original) else { return (Vec::new(), true); };
    let Some(map) = SourceMap::new(original, &file) else { return (Vec::new(), true); };
    let observed = super::parity_preview::Observed::scan(path, original);
    let starts: Vec<_> = std::iter::once(0)
        .chain(original.match_indices('\n').map(|(offset, _)| offset + 1)).collect();
    let mut incomplete = observed.parse_failed;
    let mut reads = Vec::new();
    let flow_incomplete = dataflow::visit_rechecked_cache_reads(
        &file, read_key, check_token, captured_slots,
        |capture, read, check, conditional| {
            let (Some(capture), Some(read), Some(check)) = (
                map.range(capture.span()), map.range(read.span()), map.range(check.span()),
            ) else {
                incomplete = true;
                return;
            };
            let line = starts.partition_point(|start| *start <= check.start);
            if observed.ast.contains(&line) {
                reads.push(RecheckedRead { capture, read, check, conditional });
            }
        },
    );
    reads.sort_by_key(|read| (read.read.start, read.capture.start, read.check.start, read.conditional));
    reads.dedup();
    (reads, incomplete || flow_incomplete)
}

#[test]
fn generation_read_observes_the_owner_backend_loop() {
    let relative = Path::new("crates/modules/rustok-cache/src/backend_generation.rs");
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let source = std::fs::read_to_string(workspace.join(relative)).expect("read owner backend");
    let (reads, _) = observe(relative, &source);
    let [read] = reads.as_slice() else { panic!("expected one owner read: {reads:?}"); };
    assert_eq!(&source[read.capture.clone()], "let (snapshot, physical_key) = self.key_snapshot(key)?;");
    assert_eq!(&source[read.read.clone()], "self.inner.get(&physical_key).await");
    assert_eq!(&source[read.check.clone()], "self.snapshot_is_current(snapshot)");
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
