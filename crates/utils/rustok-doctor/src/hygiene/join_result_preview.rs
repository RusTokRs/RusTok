//! Test-only D05.2 comparison for the inner result of a spawned task.

use std::path::Path;

use syn::spanned::Spanned;

use crate::{
    catalog::rule::RUST_JOIN_INNER_RESULT_DISCARDED,
    dataflow::{self, SourceMap},
};

use super::{
    ast,
    parity_preview::{Observed, Witness},
};

fn observe(path: &Path, original: &str) -> (Vec<Witness>, bool) {
    let Ok(file) = syn::parse_file(original) else {
        return (Vec::new(), true);
    };
    let Some(map) = SourceMap::new(original, &file) else {
        return (Vec::new(), true);
    };
    let observed = Observed::scan(path, original);
    let starts: Vec<_> = std::iter::once(0)
        .chain(original.match_indices('\n').map(|(offset, _)| offset + 1))
        .collect();
    let mut incomplete = observed.parse_failed;
    let mut witnesses = Vec::new();
    let flow_incomplete = dataflow::visit_discarded_await_origins(
        &file,
        ast::singly_joined_handle,
        ast::result_spawn,
        |origin, join, anchor, conditional| {
            let (Some(source), Some(sink), Some(anchor)) = (
                map.range(origin.span()),
                map.range(join.span()),
                map.range(anchor),
            ) else {
                incomplete = true;
                return;
            };
            let line = starts.partition_point(|start| *start <= anchor.start);
            witnesses.push(Witness {
                key: (RUST_JOIN_INNER_RESULT_DISCARDED.id(), line),
                source,
                sink,
                anchor: anchor.start,
                excluded: !observed.ast.contains(&line),
                conditional,
                guard_uncertain: None,
            });
        },
    );
    witnesses.sort_by_key(|witness| {
        (
            witness.key,
            witness.anchor,
            witness.source.start,
            witness.sink.end,
        )
    });
    witnesses.dedup();
    (witnesses, incomplete || flow_incomplete)
}

#[test]
fn join_result_links_adjacent_and_nonadjacent_discarded_single_awaits() {
    let source = r#"async fn adjacent() -> Result<(), E> {
    let task = tokio::spawn(async { Ok(()) });
    task.await?;
    Ok(())
}
async fn separated() -> Result<(), E> {
    let task = tokio::task::spawn(async move { Err(failure) });
    let marker = 1;
    let _ = task.await?;
    Ok(())
}"#;
    let path = Path::new("src/service.rs");
    let (witnesses, incomplete) = observe(path, source);
    assert!(!incomplete, "{witnesses:?}");
    assert_eq!(
        witnesses.iter().map(|w| w.key.1).collect::<Vec<_>>(),
        vec![3, 9],
        "{witnesses:?}",
    );
    assert_eq!(
        &source[witnesses[1].source.clone()],
        "tokio::task::spawn(async move { Err(failure) })"
    );
    assert_eq!(&source[witnesses[1].sink.clone()], "task.await?");
    assert!(source[witnesses[1].anchor..].starts_with("let _ ="));
    let legacy: Vec<_> = super::scan_source(path, source)
        .iter()
        .filter(|f| f.pattern_id == RUST_JOIN_INNER_RESULT_DISCARDED.id())
        .map(|f| f.line)
        .collect();
    assert_eq!(legacy, vec![3]);
}

#[test]
fn join_result_does_not_confuse_propagated_returned_or_inspected_results_with_discards() {
    let source = r#"async fn propagated() -> Result<(), E> {
    let task = tokio::spawn(async { Ok(()) });
    task.await??;
    Ok(())
}
async fn returned() -> Result<(), E> {
    let task = tokio::spawn(async { Ok(()) });
    task.await?
}
async fn inspected() -> Result<(), E> {
    let task = tokio::spawn(async { Ok(()) });
    let outcome = task.await?;
    inspect(outcome);
    Ok(())
}
async fn unit() -> Result<(), E> {
    let task = tokio::spawn(async { do_work(); });
    task.await?;
    Ok(())
}
async fn other_spawn() -> Result<(), E> {
    let task = other::spawn(async { Ok(()) });
    task.await?;
    Ok(())
}"#;
    let (witnesses, _) = observe(Path::new("src/service.rs"), source);
    assert!(witnesses.is_empty(), "{witnesses:?}");
}

#[test]
fn join_result_preserves_binding_and_execution_root_boundaries() {
    let source = r#"async fn reassigned() -> Result<(), E> {
    let mut task = tokio::spawn(async { Ok(()) });
    task = replacement;
    task.await?;
    Ok(())
}
async fn shadowed() -> Result<(), E> {
    let task = tokio::spawn(async { Ok(()) });
    let task = replacement;
    task.await?;
    Ok(())
}
async fn uncertain() -> Result<(), E> {
    let task = tokio::spawn(async { Ok(()) });
    inspect!(&task);
    task.await?;
    Ok(())
}
async fn deferred() -> Result<(), E> {
    let task = tokio::spawn(async { Ok(()) });
    let nested = async move { task.await?; Ok(()) };
    Ok(())
}"#;
    let (witnesses, incomplete) = observe(Path::new("src/service.rs"), source);
    assert!(witnesses.is_empty() && incomplete, "{witnesses:?}");

    let optional = r#"#[cfg(feature = "tasks")]
async fn f() -> Result<(), E> {
    let task = tokio::spawn(async { Ok(()) });
    task.await?;
    Ok(())
}"#;
    let (witnesses, _) = observe(Path::new("src/service.rs"), optional);
    assert_eq!(witnesses.len(), 1, "{witnesses:?}");
    assert!(witnesses[0].conditional && !witnesses[0].excluded);
    let (excluded, _) = observe(Path::new("tests/service.rs"), optional);
    assert_eq!(excluded.len(), 1, "{excluded:?}");
    assert!(excluded[0].excluded);
    assert!(observe(Path::new("src/service.rs"), "fn broken(").1);
}

fn assert_join_owner_control(path: &Path, source: &str, method: &str) {
    let syntax = syn::parse_file(source).expect("parse join owner control");
    let map = SourceMap::new(source, &syntax).expect("map owner source");
    let declaration = syntax
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Fn(function) if function.sig.ident == method => Some(function.span()),
            syn::Item::Impl(item) => item.items.iter().find_map(|item| match item {
                syn::ImplItem::Fn(function) if function.sig.ident == method => {
                    Some(function.span())
                }
                _ => None,
            }),
            _ => None,
        })
        .expect("owner method exists");
    let range = map.range(declaration).expect("owner method source");
    let (witnesses, _) = observe(path, source);
    assert!(
        witnesses.iter().all(|w| !range.contains(&w.anchor)),
        "{path:?}: {witnesses:?}"
    );
    let start = source[..range.start]
        .bytes()
        .filter(|byte| *byte == b'\n')
        .count()
        + 1;
    let end = start + source[range].bytes().filter(|byte| *byte == b'\n').count();
    assert!(
        super::scan_source(path, source)
            .iter()
            .all(|f| f.pattern_id != RUST_JOIN_INNER_RESULT_DISCARDED.id()
                || !(start..=end).contains(&f.line))
    );
}

#[test]
fn join_result_retains_the_live_materializer_and_shutdown_controls() {
    // The former materializer helper from accepted revision f0ba9d7 remains
    // a fixed negative control; the live worker now uses run_process.
    let relative = "crates/workers/rustok-module-build-worker/src/materializer.rs";
    let historical = r#"async fn collect_materializer_output(
    task: tokio::task::JoinHandle<Result<Vec<u8>, DependencyMaterializationError>>,
) -> Result<Vec<u8>, DependencyMaterializationError> {
    task.await.map_err(|error| {
        DependencyMaterializationError::Internal(format!(
            "dependency materializer output reader failed: {error}"
        ))
    })?
}
"#;
    assert_join_owner_control(
        Path::new(relative),
        historical,
        "collect_materializer_output",
    );

    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    for (relative, method) in [
        (relative, "materialize"),
        (
            "apps/server/src/services/event_transport_factory.rs",
            "settle_for_shutdown",
        ),
    ] {
        let path = Path::new(relative);
        let source =
            std::fs::read_to_string(workspace.join(path)).expect("read join owner control");
        assert_join_owner_control(path, &source, method);
    }
}
